//! The `bbox` device: two lines per page to stderr with the box of the marks,
//! `%%BoundingBox:` in whole points and `%%HiResBoundingBox:` by the pixels touched at the
//! resolution of the run. No page is rendered: the box comes from
//! [`PageGeometry::extent`](ifpdf_geometry::PageGeometry).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_color::{Converter, Intent, Painted, Target};
use ifpdf_content::{ColorSpace, Inks};
use ifpdf_geometry::{ExtentQuery, PageGeometry};
use ifpdf_model::{BoxKind, Document, Page, Warning};
use ifpdf_render::Geometry;

use super::cond;
use super::exec::{Opened, Report, repair_code};
use super::plan::{Plan, Source};
use super::raster::{last, page_box, remove_user_units, resources};
use super::txtwrite::{geometry, line, stop};
use crate::CliError;

/// The steps of a pixel a side is rounded to before it goes out to whole pixels.
///
const GRID: f64 = 256.0;

/// A page of the run.
struct Job<'a> {
    source: &'a Source,
    doc: &'a Document,
    label: &'a str,
    number: u32,
}

/// What a page gives: its two lines and its warnings.
struct Lines {
    pair: [String; 2],
    warnings: Vec<String>,
}

/// The box of the marks in pixels of the raster from its lower left corner, `[x0, y0, x1, y1]`.
type Pixels = Option<[f64; 4]>;

pub fn run(plan: &Plan, opened: &mut [Opened], report: &mut Report) -> Result<(), CliError> {
    remove_user_units(plan, opened)?;
    let mut jobs = Vec::new();
    // The progress line of an input goes before the first of its pages.
    let mut heads = Vec::new();
    for (source, o) in plan.inputs.iter().zip(opened.iter()) {
        let Some(doc) = &o.doc else { continue };
        let (Some(first), Some(last_page)) = (o.pages.first(), o.pages.last()) else {
            continue;
        };
        heads.push((
            jobs.len(),
            format!("Processing pages {first} through {last_page}."),
        ));
        jobs.extend(o.pages.iter().map(|&number| Job {
            source,
            doc,
            label: &o.label,
            number,
        }));
    }
    let cancel = report.cancel.clone();
    let mut heads = heads.into_iter().peekable();
    for (index, made) in pages(plan, &jobs, &cancel).into_iter().enumerate() {
        while let Some((_, head)) = heads.next_if(|(at, _)| *at <= index) {
            report.progress.push(head);
        }
        if let Some(job) = jobs.get(index) {
            report.progress.push(format!("Page {}", job.number));
        }
        let made = made?;
        report.boxes.extend(made.pair);
        report.warnings.extend(made.warnings);
    }
    Ok(())
}

/// The pages on the threads of the run, in page order up to the first error: the same at any
/// number of threads.
fn pages(
    plan: &Plan,
    jobs: &[Job<'_>],
    cancel: &ifpdf_host::Cancel,
) -> Vec<Result<Lines, CliError>> {
    // The profiles are parsed once for the run; a page has a converter of its own, whose limits
    // are those of a page.
    let colour = ifpdf_color::Options::default();
    let next = AtomicUsize::new(0);
    // The first page with an error: no page after it is begun.
    let end = AtomicUsize::new(jobs.len());
    let done = Mutex::new(Vec::new());
    let worker = || {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(job) = jobs
                .get(index)
                .filter(|_| index <= end.load(Ordering::Relaxed))
            else {
                return;
            };
            let made = page(plan, job, &colour, cancel);
            if made.is_err() {
                end.fetch_min(index, Ordering::Relaxed);
            }
            done.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((index, made));
        }
    };
    let threads = resources(plan).threads.min(jobs.len());
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // A thread that is not created leaves its pages to the others.
            if std::thread::Builder::new()
                .spawn_scoped(scope, worker)
                .is_err()
            {
                break;
            }
        }
        worker();
    });
    let mut done = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    done.sort_by_key(|(index, _)| *index);
    done.truncate(end.into_inner().saturating_add(1));
    done.into_iter().map(|(_, made)| made).collect()
}

fn page(
    plan: &Plan,
    job: &Job<'_>,
    colour: &ifpdf_color::Options,
    cancel: &ifpdf_host::Cancel,
) -> Result<Lines, CliError> {
    let &Job {
        source,
        doc,
        label: input,
        number,
    } = job;
    let label = format!("{input}: page {number}");
    let model =
        |e: ifpdf_model::Error| CliError::new(e.kind.code(), format!("{label}: {}", e.message));
    let page = doc
        .page(number as usize)
        .ok_or_else(|| CliError::new("pages.not_found", label.clone()))?
        .map_err(model)?;
    let placed = geometry(plan, source, doc, number, &page, &label)?;
    if source.keys.stop {
        stop(source, doc, input, number, &page, placed.value.device)?;
    }
    let failed = |e: ifpdf_geometry::Error| CliError::new(e.code(), format!("{label}: {e}"));
    let mut options = ifpdf_geometry::Options::default();
    options.annotations = cond::annotations(&source.keys);
    options.layers = cond::layers(&source.keys);
    options.cancel = cancel.clone();
    let content = PageGeometry::for_extent(doc, &page, &options).map_err(failed)?;
    let kind = page_box(&source.keys, doc, number, plan, &label)?;
    let shown = shown(&page, kind).map_err(model)?;
    let mut found = Vec::new();
    let mut bounds: Pixels = None;
    if let Some(areas) = areas(&placed.value, shown) {
        let opaque = last(&plan.switches, "WhiteIsOpaque")
            .is_some_and(|s| s.value != super::parse::Value::Bool(false));
        let mut test = White::new(doc, colour);
        let mut white =
            |space: &Arc<ColorSpace>, components: &[f64]| !opaque && test.is(space, components);
        let extent = content
            .extent(&mut ExtentQuery {
                region: areas.region,
                lines: areas.lines,
                tolerance: areas.tolerance,
                white: &mut white,
                cancel: cancel.clone(),
            })
            .map_err(failed)?;
        bounds = extent
            .bounds
            .and_then(|b| pixels(mapped(&placed.value.device, b), &placed.value));
        found = extent.warnings;
    }
    let mut warnings: Vec<&Warning> = Vec::new();
    for w in placed
        .warnings
        .iter()
        .chain(content.warnings())
        .chain(&found)
    {
        if !repair_code(w.code) && !warnings.contains(&w) {
            warnings.push(w);
        }
    }
    let resolution = plan
        .resolution
        .unwrap_or([f64::from(plan.ppi), f64::from(plan.ppi)]);
    Ok(Lines {
        pair: pair(bounds, resolution),
        warnings: warnings.iter().map(|w| line(w, input, number)).collect(),
    })
}

/// The part of the page the devices show, in default user space: the page box of the keys; where
/// that is the MediaBox, cut to the CropBox (ISO 32000-2, 14.11.2.1), as the raster devices do.
/// `None`: nothing of the page.
fn shown(page: &Page<'_>, kind: BoxKind) -> Result<Option<[f64; 4]>, ifpdf_model::Error> {
    let ordered = |c: [f64; 4]| {
        [
            c[0].min(c[2]),
            c[1].min(c[3]),
            c[0].max(c[2]),
            c[1].max(c[3]),
        ]
    };
    let corners = |kind| Ok(page.gs_box(kind)?.value.map(|b| b.corners));
    let Some(media) = corners(BoxKind::Media)?.map(ordered) else {
        return Ok(None);
    };
    if kind != BoxKind::Media
        && let Some(own) = corners(kind)?
        && own[0] != own[2]
        && own[1] != own[3]
    {
        return Ok(Some(ordered(ifpdf_render::page_box(own, media).0)));
    }
    Ok(match corners(BoxKind::Crop)? {
        Some(crop) => meet(media, ordered(crop)),
        None => Some(media),
    })
}

/// The common part of two boxes; `None`: it has no area.
fn meet(a: [f64; 4], b: [f64; 4]) -> Option<[f64; 4]> {
    let c = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (c[0] < c[2] && c[1] < c[3]).then_some(c)
}

/// The areas of [`ExtentQuery`] and its tolerance.
struct Areas {
    region: [f64; 4],
    lines: [f64; 4],
    tolerance: f64,
}

/// The areas of a page: what of `shown` lies on the raster, for a line without the raster's right
/// and top sides, whose pixels are past it (ISO 32000-2, 10.7.4: the pixel of a point is its
/// `floor`, here from the lower left corner). `None`: nothing of the page is on the raster.
fn areas(geometry: &Geometry, shown: Option<[f64; 4]>) -> Option<Areas> {
    let [a, b, c, d, tx, ty] = geometry.device;
    let det = a * d - b * c;
    if !(det.is_finite() && det != 0.0) {
        return None;
    }
    let inverse = [
        d / det,
        -b / det,
        -c / det,
        a / det,
        (c * ty - d * tx) / det,
        (b * tx - a * ty) / det,
    ];
    let (width, height) = (f64::from(geometry.width), f64::from(geometry.height));
    let region = meet(shown?, mapped(&inverse, [0.0, 0.0, width, height]))?;
    let step = 1.0 / GRID;
    let lines = meet(region, mapped(&inverse, [0.0, step, width - step, height]))?;
    // An eighth of a pixel of the finer axis.
    let finer = (a.abs() + c.abs()).max(b.abs() + d.abs());
    Some(Areas {
        region,
        lines,
        tolerance: 0.125 / finer,
    })
}

/// The box of `b` through a matrix of quarter turns, scales and shifts.
fn mapped(m: &[f64; 6], b: [f64; 4]) -> [f64; 4] {
    let at = |x: f64, y: f64| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
    let ([x0, y0], [x1, y1]) = (at(b[0], b[1]), at(b[2], b[3]));
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

/// The pixels a box of the device touches, counted from the lower left corner; `None`: none of
/// the raster's.
fn pixels(b: [f64; 4], geometry: &Geometry) -> Pixels {
    let (width, height) = (f64::from(geometry.width), f64::from(geometry.height));
    let axis = |low: f64, high: f64, side: f64| {
        let [low, high] = [low, high].map(|v| (v * GRID).round() / GRID);
        let (from, mut to) = (low.floor(), high.ceil());
        if from == to {
            to += 1.0;
        }
        (from.max(0.0), to.min(side))
    };
    let (x0, x1) = axis(b[0], b[2], width);
    let (y0, y1) = axis(height - b[3], height - b[1], height);
    (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
}

/// The two lines of a page.
fn pair(found: Pixels, [rx, ry]: [f64; 2]) -> [String; 2] {
    // The scale is a number in single precision, the division is in double, as in gs
    // (`s1400_marks`: 2500 pixels at 4000 ppi are 44.999999).
    let scale = |ppi: f64| f64::from((ppi / 72.0) as f32);
    let [x0, y0, x1, y1] = found.unwrap_or_default();
    let [x0, x1] = [x0, x1].map(|v| v / scale(rx));
    let [y0, y1] = [y0, y1].map(|v| v / scale(ry));
    [
        format!(
            "%%BoundingBox: {} {} {} {}",
            x0.floor(),
            y0.floor(),
            x1.ceil(),
            y1.ceil()
        ),
        format!("%%HiResBoundingBox: {x0:.6} {y0:.6} {x1:.6} {y1:.6}"),
    ]
}

/// The test for white: 255 in each value of the 8-bit RGB of the engine's RGB devices.
struct White<'a> {
    doc: &'a Document,
    options: &'a ifpdf_color::Options,
    /// Made at the first colour; the inner `None`: it cannot be made, and nothing is white.
    converter: Option<Option<(Converter<'a>, Vec<u16>)>>,
}

impl<'a> White<'a> {
    fn new(doc: &'a Document, options: &'a ifpdf_color::Options) -> White<'a> {
        White {
            doc,
            options,
            converter: None,
        }
    }

    fn make(
        doc: &'a Document,
        options: &'a ifpdf_color::Options,
    ) -> Option<(Converter<'a>, Vec<u16>)> {
        let planes = ifpdf_color::planes(&Inks::default(), &options.limits).ok()?;
        let mut converter = Converter::new(doc, &planes, options).ok()?;
        let group = converter.group_space(&ColorSpace::DeviceRGB).ok()?.ok()?;
        converter.set_target(Target::Process(group));
        Some((converter, vec![0; planes.count()]))
    }

    /// A colour that cannot be converted, or paints nothing, is not white: a box must not lose a
    /// mark for it.
    fn is(&mut self, space: &Arc<ColorSpace>, components: &[f64]) -> bool {
        let (doc, options) = (self.doc, self.options);
        let Some((converter, out)) = self
            .converter
            .get_or_insert_with(|| White::make(doc, options))
        else {
            return false;
        };
        let components: Vec<f32> = components.iter().map(|&v| v as f32).collect();
        matches!(
            converter.convert(space, &components, Intent::RelativeColorimetric, out),
            Ok(Painted::Ink)
        ) && out.get(..3).is_some_and(|rgb| {
            rgb.iter()
                .all(|&v| ifpdf_color::quant::device_eight(v) == 255)
        })
    }
}
