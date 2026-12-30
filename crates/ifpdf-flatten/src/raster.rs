//! Raster of a page to flatten (T3, T5, T6, T8, T13, T16, T18).
//!
//! Preparation — on `&Document`: the colourant census of the page with the same annotations as the
//! render (at a CMYK target a spot colourant beyond the capacity — `flatten.spots` before the
//! render, T13), the
//! `render_rows` render in page space (`Options::page_space`, T3), samples row by row from top to
//! bottom with the PNG Up predictor and Flate by bands (T6). The page raster is not held whole in
//! memory: in memory is the render pass and the compressed stream.
use std::collections::BTreeSet;
use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use ifpdf_content::{Feature, Interpreter};
use ifpdf_model::{AnnotationChoice, Bytes, Dict, Document, Name, Object, Page, Put, StreamData};
use ifpdf_render::{Bits, Plates, Samples};

use crate::error::{Error, LIMIT, RENDER, SPOTS};
use crate::{Flatten, Limits, Target};

/// The share of the render's `limits.memory` for the raster of one pass: the render's memory peak
/// with one pass ≈ 2.4 × the pass raster (b2-05, 22,485 × 12,519 × 9 at 300 ppi — raster 2.53 GB,
/// peak 6.10 GB), so the pass raster is at most a quarter of the limit.
///
const PASS_SHARE: u64 = 4;

/// Names and CMYK equivalents of the raster channels.
type Head = (Vec<Name>, Vec<[u16; 4]>);

/// Rows per render pass: the largest number at which the pass raster (W × `max_channels` bytes per
/// row, at a gray or RGB target W × planes) is at most `memory / PASS_SHARE`, but at least 1.
///
fn per_pass(memory: u64, width: u32, flatten: &Flatten) -> u32 {
    let channels = match flatten.color.target {
        Target::Cmyk => u64::from(flatten.max_channels),
        target => process(target).len() as u64,
    };
    let row = u64::from(width).saturating_mul(channels);
    let rows = (memory / PASS_SHARE) / row.max(1);
    u32::try_from(rows.max(1)).unwrap_or(u32::MAX)
}

/// Process colourants of a CMYK raster (reserved DeviceN names, ISO 32000-2 §8.6.6.5).
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// The planes the render gives first: all planes at a gray or RGB target.
fn process(target: Target) -> &'static [&'static str] {
    match target {
        Target::Cmyk => &PROCESS,
        Target::Rgb => &["Red", "Green", "Blue"],
        Target::Gray => &["Gray"],
    }
}

/// The compressed page raster and everything the write needs.
pub(crate) struct Raster {
    /// Page (from 0).
    pub(crate) page: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The space of the raster.
    pub(crate) target: Target,
    /// Channels: Cyan, Magenta, Yellow, Black, spot colourants in order of registration (T5); the
    /// additive planes at a gray or RGB target.
    pub(crate) names: Vec<Name>,
    /// CMYK equivalents of the channels in frac 0…32760 (in the same order); empty at a gray or RGB
    /// target.
    pub(crate) equivalents: Vec<[u16; 4]>,
    /// A Flate stream with the PNG Up predictor.
    pub(crate) data: Vec<u8>,
    /// The `cm` matrix of form `A` (T18): `W·72/(ppi·U) 0 0 H·72/(ppi·U) x0 y0`.
    pub(crate) matrix: [f64; 6],
    /// The `unavailable` colourants that were on the page (by the census; P2, R5).
    pub(crate) unavailable: Vec<Name>,
}

impl Raster {
    /// Spot colourants of the raster (channels after the process ones).
    pub(crate) fn spots(&self) -> Vec<Name> {
        self.names.iter().skip(PROCESS.len()).cloned().collect()
    }

    /// Image space: the target's Device space without spot colourants, otherwise DeviceN with alternate DeviceCMYK
    /// through the function `function` (T5); there is no attributes dictionary.
    pub(crate) fn space(&self, function: Option<ifpdf_model::ObjId>) -> Object {
        match function {
            None => Object::Name(Name::new(match self.target {
                Target::Cmyk => "DeviceCMYK",
                Target::Rgb => "DeviceRGB",
                Target::Gray => "DeviceGray",
            })),
            Some(function) => Object::Array(vec![
                Object::Name(Name::new("DeviceN")),
                Object::Array(self.names.iter().cloned().map(Object::Name).collect()),
                Object::Name(Name::new("DeviceCMYK")),
                Object::Ref(function),
            ]),
        }
    }

    /// A type 4 function of the DeviceN alternate (T5), if there are spot colourants: for k ∈ {C,
    /// M, Y, K} output_k = min(1, p_k + Σⱼ sⱼ·eⱼ,k), eⱼ,k = equivalent / 32760 with 5 digits.
    pub(crate) fn function(&self) -> Option<Put> {
        let n = self.names.len();
        if n <= PROCESS.len() {
            return None;
        }
        let mut program = String::from("{");
        for k in 0..PROCESS.len() {
            // Above the inputs lie k ready outputs: the process component k — at depth n − 1.
            program.push_str(&format!(" {} index", n - 1));
            for (j, equivalent) in self.equivalents.iter().enumerate().skip(PROCESS.len()) {
                let e = fraction(equivalent.get(k).copied().unwrap_or(0));
                if e == "0" {
                    continue;
                }
                // Input j — at depth (n − 1 − j) + k + 1 (the sum on top).
                program.push_str(&format!(" {} index {e} mul add", n - j + k));
            }
            program.push_str(" dup 1 gt { pop 1 } if");
        }
        program.push_str(&format!(" {} 4 roll", n + 4));
        for _ in 0..n {
            program.push_str(" pop");
        }
        program.push_str(" }");
        let mut dict = Dict::default();
        dict.insert(Name::new("FunctionType"), Object::Int(4));
        dict.insert(Name::new("Domain"), unit_ranges(n));
        dict.insert(Name::new("Range"), unit_ranges(PROCESS.len()));
        Some(Put::Stream {
            dict,
            data: StreamData::Plain(Bytes::from(program.into_bytes())),
        })
    }

    /// The raster image: 8 bits, Flate with `/Predictor 15`, without `/Interpolate` and `/Decode`
    /// (T6).
    pub(crate) fn image(&mut self, space: Object) -> Put {
        let colors = i64::try_from(self.names.len()).unwrap_or(i64::MAX);
        let mut parms = Dict::default();
        parms.insert(Name::new("Predictor"), Object::Int(15));
        parms.insert(Name::new("Colors"), Object::Int(colors));
        parms.insert(Name::new("BitsPerComponent"), Object::Int(8));
        parms.insert(Name::new("Columns"), Object::Int(i64::from(self.width)));
        let mut dict = Dict::default();
        dict.insert(Name::new("Type"), Object::Name(Name::new("XObject")));
        dict.insert(Name::new("Subtype"), Object::Name(Name::new("Image")));
        dict.insert(Name::new("Width"), Object::Int(i64::from(self.width)));
        dict.insert(Name::new("Height"), Object::Int(i64::from(self.height)));
        dict.insert(Name::new("BitsPerComponent"), Object::Int(8));
        dict.insert(Name::new("ColorSpace"), space);
        dict.insert(Name::new("Filter"), Object::Name(Name::new("FlateDecode")));
        dict.insert(Name::new("DecodeParms"), Object::Dict(parms));
        let data = Bytes::from(std::mem::take(&mut self.data));
        let all = data.slice(0..data.len());
        Put::Stream {
            dict,
            data: StreamData::Encoded(all),
        }
    }

    /// Page content: `q a 0 0 d e f cm /<name> Do Q` (T18).
    pub(crate) fn content(&self, name: &Name) -> Put {
        let [a, b, c, d, e, f] = self.matrix;
        let text = format!(
            "q {a} {b} {c} {d} {e} {f} cm /{} Do Q",
            String::from_utf8_lossy(name.as_bytes())
        );
        Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(text.into_bytes())),
        }
    }
}

/// `[0 1 0 1 …]` of `n` pairs.
fn unit_ranges(n: usize) -> Object {
    Object::Array(
        (0..n)
            .flat_map(|_| [Object::Int(0), Object::Int(1)])
            .collect(),
    )
}

/// A frac share 0…32760 with 5 digits, without trailing zeros.
fn fraction(value: u16) -> String {
    let text = format!("{:.5}", f64::from(value) / 32760.0);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// Raster of page `number` (from 0): colourant census, render, compression. `spent` — bytes of the
/// document's compressed rasters before this page (limit `Limits::bytes`, T16).
pub(crate) fn render(
    doc: &Document,
    page: &Page<'_>,
    number: u32,
    flatten: &Flatten,
    limits: &Limits,
    spent: u64,
) -> Result<Raster, Error> {
    render_in_passes(doc, page, (number, None), flatten, limits, spent)
}

/// [`render`]; `rows` — rows per render pass instead of the calculation from the memory limit (a
/// test of output equality at different numbers of passes).
///
fn render_in_passes(
    doc: &Document,
    page: &Page<'_>,
    (number, rows): (u32, Option<u32>),
    flatten: &Flatten,
    limits: &Limits,
    spent: u64,
) -> Result<Raster, Error> {
    let fail = |text: String| Error::new(RENDER, text).on_page(number);
    let mut options = ifpdf_render::Options::new(flatten.ppi);
    options.page_space = true;
    options.bits = Bits::Eight;
    // P2, R1: with `Render` drawn annotations are stamped in; the census — with them too.
    let annotated = flatten.annotations == crate::Annotations::Render;
    options.annotations = if annotated {
        AnnotationChoice::Print
    } else {
        AnnotationChoice::None
    };
    let target = flatten.color.target;
    options.process = match target {
        Target::Cmyk => ifpdf_render::Process::Cmyk,
        Target::Rgb => ifpdf_render::Process::Rgb,
        Target::Gray => ifpdf_render::Process::Gray,
    };
    // An additive device has no plate for a spot colourant: all go through their alternates (ISO
    // 32000-2, 8.6.6.4), so nothing about their number or their planes is asked of the page.
    let plates = target == Target::Cmyk;
    options.bpc = flatten.color.bpc;
    if plates {
        // P2, R5: the plan's spot colourants — through the alternate.
        options.unavailable = crate::unavailable(flatten);
    }
    // T8: the source of the target's space is P itself, its numbers go into the raster without
    // conversion.
    options.profiles = ifpdf_render::Profiles::new(
        flatten.color.gray.clone(),
        flatten.color.rgb.clone(),
        flatten.color.cmyk.clone(),
        flatten.color.output().clone(),
    );
    let geometry = ifpdf_render::geometry(page, &options)
        .map_err(|error| fail(error.to_string()))?
        .value;
    let (width, height) = (geometry.width, geometry.height);
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > limits.pixels {
        return Err(Error::new(
            LIMIT,
            format!(
                "raster {width} × {height}: {pixels} pixels, limit {}",
                limits.pixels
            ),
        )
        .on_page(number));
    }

    // Step 2: the colourant census with the same annotations and limits as the render — a spot
    // colourant beyond the capacity (`InkDrop`) refuses before the render (T13).
    let mut interpreter = Interpreter::new(
        doc,
        ifpdf_content::Options {
            limits: ifpdf_content::Limits {
                tiles: options.limits.tiles,
                ..options.content
            },
            annotations: options.annotations,
            device: geometry.device,
        },
    )?
    .value;
    // The views the engine draws, as in the render.
    interpreter.set_viewer_appearances(annotated);
    let census = interpreter.inks(page)?;
    if plates && census.features.contains(&Feature::InkDrop) {
        return Err(Error::new(
            SPOTS,
            format!(
                "spot colourants beyond the render capacity: {}",
                names(&census.inks.dropped)
            ),
        )
        .on_page(number));
    }
    // P2, R5: the raster has no planes for `unavailable` colourants — they do not count in the
    // channel count.
    let (unavailable, spots): (Vec<Name>, Vec<Name>) = census
        .inks
        .spots
        .iter()
        .cloned()
        .partition(|name| options.unavailable.iter().any(|u| u == name.as_bytes()));
    let channels = PROCESS.len().saturating_add(spots.len());
    if plates && channels > usize::from(flatten.max_channels) {
        return Err(spots_over(&spots, channels, flatten).on_page(number));
    }
    let unavailable: Vec<Name> = unavailable
        .into_iter()
        .collect::<BTreeSet<Name>>()
        .into_iter()
        .collect();
    // An annotation the render draws itself is painted and removed: ISO 32000-2 §12.5.4 has the
    // border of a `Link` printed, and gs `pdfwrite -dHaveTransparency=false` loses it. A view the
    // render does not draw refuses the page: painted without it, the page would lose it.
    //
    if census.features.contains(&Feature::AnnotationSynth) {
        let synth = BTreeSet::from([Feature::AnnotationSynth]);
        let missing = ifpdf_render::missing(&synth);
        return Err(fail(ifpdf_render::Error::NotReady(missing).to_string()));
    }

    // Rows per pass — so that the pass raster (W × max_channels bytes per row) is at most
    // `limits.memory / PASS_SHARE`.
    options.pass_rows = rows.unwrap_or_else(|| per_pass(options.limits.memory, width, flatten));

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    let mut head: Option<Head> = None;
    let mut previous: Vec<u8> = Vec::new();
    let mut stop: Option<Error> = None;
    let room = limits.bytes.saturating_sub(spent);
    let rendered = ifpdf_render::render_rows(doc, page, &options, &mut |_, plates| match pass(
        &plates,
        (&mut head, &mut previous, &mut encoder),
        flatten,
        room,
    ) {
        Ok(()) => Ok(()),
        Err(error) => {
            stop = Some(error);
            Err(ifpdf_render::Error::Limit {
                what: "flatten",
                need: 0,
                limit: 0,
            })
        }
    });
    if let Some(error) = stop {
        return Err(error.on_page(number));
    }
    let rendered = rendered.map_err(|error| fail(error.to_string()))?;
    let data = encoder
        .finish()
        .map_err(|error| fail(format!("compression: {error}")))?;
    if (data.len() as u64) > room {
        return Err(bytes_over(data.len() as u64, spent, limits).on_page(number));
    }
    let (names, equivalents) = match head {
        Some(head) => head,
        // A page without rows (the render did not call the sink): the names — from the result.
        None => heads(&rendered.plates, flatten)?,
    };
    if rendered.plates.width != width || rendered.plates.height != height {
        return Err(fail(format!(
            "raster size {} × {} is not equal to the geometry {width} × {height}",
            rendered.plates.width, rendered.plates.height
        )));
    }
    let unit = page.user_unit();
    let media = page.media_box();
    let scale = 72.0 / (f64::from(flatten.ppi) * unit);
    Ok(Raster {
        page: number,
        width,
        height,
        target,
        names,
        equivalents,
        data,
        matrix: [
            f64::from(width) * scale,
            0.0,
            0.0,
            f64::from(height) * scale,
            media.left,
            media.bottom,
        ],
        unavailable,
    })
}

/// One render pass: names and equivalents — at the first (step 3), rows — into the stream (step 4).
fn pass(
    plates: &Plates,
    (head, previous, encoder): (&mut Option<Head>, &mut Vec<u8>, &mut ZlibEncoder<Vec<u8>>),
    flatten: &Flatten,
    room: u64,
) -> Result<(), Error> {
    if head.is_none() {
        *head = Some(heads(plates, flatten)?);
    }
    let n = plates.planes.len();
    let width = plates.width as usize;
    let stride = width.saturating_mul(n);
    if previous.len() != stride {
        *previous = vec![0; stride];
    }
    let mut planes: Vec<&[u8]> = Vec::with_capacity(n);
    for plane in &plates.planes {
        match &plane.samples {
            Samples::U8(values) => planes.push(values),
            Samples::U16(_) => return Err(Error::new(RENDER, "plates are not 8 bits")),
        }
    }
    let rows = planes.first().map_or(0, |plane| plane.len()) / width.max(1);
    let mut line = vec![0u8; stride.saturating_add(1)];
    for y in 0..rows {
        // PNG filter byte 2 (Up), then differences with the row above (the first — with a zero one;
        // the previous crosses the pass boundary).
        if let Some(first) = line.first_mut() {
            *first = 2;
        }
        let start = y.saturating_mul(width);
        for (c, plane) in planes.iter().enumerate() {
            let Some(values) = plane.get(start..start.saturating_add(width)) else {
                return Err(Error::new(RENDER, "plate is shorter than a row"));
            };
            for (x, value) in values.iter().enumerate() {
                let i = x * n + c;
                if let (Some(out), Some(above)) = (line.get_mut(i + 1), previous.get_mut(i)) {
                    *out = value.wrapping_sub(*above);
                    *above = *value;
                }
            }
        }
        encoder
            .write_all(&line)
            .map_err(|error| Error::new(RENDER, format!("compression: {error}")))?;
    }
    // The compressed raster limit (T16) — on the way, not waiting for the end of the page.
    if (encoder.get_ref().len() as u64) > room {
        return Err(Error::new(
            LIMIT,
            format!("compressed raster exceeds the rest of the bytes limit {room}"),
        ));
    }
    Ok(())
}

/// Names and equivalents of the channels (step 3): all planes, zero ones too; beyond `max_channels`
/// — `flatten.spots`; no equivalent — `flatten.render`. At a gray or RGB target: exactly the
/// planes of the device, without equivalents.
fn heads(plates: &Plates, flatten: &Flatten) -> Result<Head, Error> {
    let names: Vec<Name> = plates.planes.iter().map(|p| p.name.clone()).collect();
    let target = flatten.color.target;
    if target != Target::Cmyk {
        let wanted = process(target).iter().map(|name| name.as_bytes());
        if !names.iter().map(Name::as_bytes).eq(wanted) {
            return Err(Error::new(
                RENDER,
                format!(
                    "render planes are not {}: {}",
                    process(target).join(", "),
                    self::names(&names)
                ),
            ));
        }
        return Ok((names, Vec::new()));
    }
    if names.len() > usize::from(flatten.max_channels) {
        let spots: Vec<Name> = names.iter().skip(PROCESS.len()).cloned().collect();
        return Err(spots_over(&spots, names.len(), flatten));
    }
    let process_first = names
        .iter()
        .take(PROCESS.len())
        .map(Name::as_bytes)
        .eq(PROCESS.iter().map(|name| name.as_bytes()));
    if !process_first {
        return Err(Error::new(
            RENDER,
            "render planes do not start with Cyan, Magenta, Yellow, Black",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut equivalents = Vec::with_capacity(names.len());
    for plane in &plates.planes {
        if !seen.insert(plane.name.clone()) {
            return Err(Error::new(RENDER, "plane name is repeated"));
        }
        let Some(equivalent) = plane.equivalent else {
            return Err(Error::new(
                RENDER,
                format!(
                    "equivalent of plane {} is not computed",
                    String::from_utf8_lossy(plane.name.as_bytes())
                ),
            ));
        };
        equivalents.push(equivalent);
    }
    Ok((names, equivalents))
}

fn spots_over(spots: &[Name], channels: usize, flatten: &Flatten) -> Error {
    Error::new(
        SPOTS,
        format!(
            "raster channels {channels} exceed max_channels {}: spot colourants {}",
            flatten.max_channels,
            names(spots)
        ),
    )
}

fn bytes_over(size: u64, spent: u64, limits: &Limits) -> Error {
    Error::new(
        LIMIT,
        format!(
            "compressed rasters {} bytes exceed the bytes limit {}",
            spent.saturating_add(size),
            limits.bytes
        ),
    )
}

fn names(list: &[Name]) -> String {
    list.iter()
        .map(|name| String::from_utf8_lossy(name.as_bytes()).into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ifpdf_cos::testing::{document, stream_object};
    use ifpdf_model::{Bytes, Document};

    use super::*;
    use crate::{Annotations, Color};

    fn params() -> Flatten {
        Flatten {
            ppi: 72,
            color: Color {
                gray: Arc::from(&include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..]),
                rgb: Arc::from(&include_bytes!("../../ifpdf-color/profiles/sRGB.icc")[..]),
                cmyk: Arc::from(
                    &include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC")[..],
                ),
                target: Target::Cmyk,
                bpc: false,
            },
            annotations: Annotations::Keep,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 8,
        }
    }

    fn limits() -> Limits {
        Limits {
            content: ifpdf_content::Limits::default(),
            walk: 1 << 20,
            bytes: u64::MAX,
            pixels: u64::MAX,
        }
    }

    /// The compressed raster of one page at `rows` rows per pass and at the calculation.
    fn raster(doc: &Document, number: usize, flatten: &Flatten, rows: Option<u32>) -> Raster {
        let page = doc.page(number).expect("page").expect("is readable");
        render_in_passes(doc, &page, (0, rows), flatten, &limits(), 0).expect("raster")
    }

    fn same(a: &Raster, b: &Raster) {
        assert_eq!((a.width, a.height), (b.width, b.height));
        assert_eq!(a.names, b.names);
        assert_eq!(a.equivalents, b.equivalents);
        assert!(
            a.data == b.data,
            "the compressed raster is the same byte for byte"
        );
    }

    #[test]
    fn output_does_not_depend_on_passes() {
        // One pass (all rows) and at least three passes give the same bytes; synthetic data with
        // spot colourants.
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100.3 70.7] /Contents 4 0 R \
              /Resources << /ExtGState << /G << /ca 0.5 >> >> /ColorSpace << /S [/Separation \
              /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [0 0.6 1 0] /N 1 >>] >> >> >>"
                .to_vec(),
            stream_object(
                b"0.2 0 0 0 k 0 0 100 70 re f /G gs /S cs 1 scn 10 5 60 60 re f \
                  0 0 0 1 k 40 20 50 40 re f",
                "",
            ),
        ];
        let doc = Document::open(
            Bytes::from(document(&objects)),
            &ifpdf_model::Limits::default(),
        )
        .expect("synthetic");
        let flatten = params();
        let all = raster(&doc, 1, &flatten, Some(u32::MAX));
        let third = all.height.div_ceil(3);
        same(&all, &raster(&doc, 1, &flatten, Some(third)));
        same(&all, &raster(&doc, 1, &flatten, Some(7)));
        same(&all, &raster(&doc, 1, &flatten, None));
        assert_eq!(all.spots().len(), 1);
    }

    #[test]
    #[ignore = "real file: S159_PAGE=<file>:<page from 1>:<ppi>"]
    fn corpus_page_does_not_depend_on_passes() {
        let spec = std::env::var("S159_PAGE").expect("S159_PAGE");
        let parts: Vec<&str> = spec.rsplitn(3, ':').collect();
        let (ppi, number, path) = (parts[0], parts[1], parts[2]);
        let bytes = std::fs::read(path).expect("file");
        let doc =
            Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("opening");
        let mut flatten = params();
        flatten.ppi = ppi.parse().expect("ppi");
        flatten.max_channels = 32;
        let number: usize = number.parse().expect("page");
        let all = raster(&doc, number, &flatten, Some(u32::MAX));
        let third = all.height.div_ceil(3);
        same(&all, &raster(&doc, number, &flatten, Some(third)));
    }

    #[test]
    fn rows_per_pass_follow_memory_share() {
        let flatten = params();
        // Pass raster ≤ memory / 4: 4 GiB, W 22,485, 8 components — 5,969 rows.
        let rows = per_pass(4 << 30, 22_485, &flatten);
        assert!(u64::from(rows) * 22_485 * 8 <= (4u64 << 30) / PASS_SHARE);
        assert!(u64::from(rows + 1) * 22_485 * 8 > (4u64 << 30) / PASS_SHARE);
        assert_eq!(per_pass(10, 1_000_000, &flatten), 1, "at least one row");
    }
}
