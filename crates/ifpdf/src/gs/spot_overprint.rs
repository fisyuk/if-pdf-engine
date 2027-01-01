//! The sign of a document that a CMYK composite device draws as in print: a spot ink takes part in
//! overprint on one of its pages.
//!
//! One census a page with a sink. A page has the sign when a visible object outside soft mask
//! groups is painted with overprint on, and
//! - its colour space names a spot ink, or
//! - a visible object painted before it put a spot ink, and it is not covering ([`Class`]).
//!
//! A reader that converts a spot colour into the process inks does it in one way "for all
//! Separation and DeviceN instances in the document" (ISO 15930-7, 6.4.3.4; ISO 32000-2, 8.6.6.5),
//! so the answer is one of the document, over all its pages.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ifpdf_content::{
    Color, ColorSpace, Feature, Flow, Force, GState, Interpreter, Omitted, Paint, PaintKind, Scope,
    Sink, compositor,
};
use ifpdf_model::{Document, ErrorKind};

use super::plan::InputKeys;
use super::raster::interpreter;
use crate::CliError;

/// Where the sign of a document stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Sign {
    /// The first page with it, from 1.
    pub page: usize,
    /// The content of the page is over a limit, and the sign is taken as present.
    pub limit: bool,
}

/// How an input is read.
pub(super) struct Reading<'a> {
    pub keys: &'a InputKeys,
    pub force: Force,
    /// Process inks may reach the plates as others: a black step stands after the reading, or a
    /// key names a profile of DeviceCMYK. Nothing is covering.
    pub converted: bool,
    pub threads: usize,
    pub cancel: &'a ifpdf_host::Cancel,
    pub label: &'a str,
}

/// The first page of `doc` with the sign, the same at any number of threads. An error only for a
/// cancelled run: a page that cannot be read gives no sign, since its render reports it.
pub(super) fn find(doc: &Document, reading: &Reading<'_>) -> Result<Option<Sign>, CliError> {
    if reading.force.overprint_off {
        return Ok(None);
    }
    // Without a graphics state that turns overprint on there is no sign and no walk.
    let limits = ifpdf_content::Limits::default();
    let Some(state) = compositor::overprint(doc, &limits) else {
        return Ok(None);
    };
    let made = interpreter(doc, reading.keys, true, reading.force, reading.cancel);
    let Ok(mut run) = made else {
        return Ok(None);
    };
    // A form that is met again runs again where it takes something new from outside.
    run.set_census_values(true);
    let last = doc.page_count();
    let next = AtomicUsize::new(state.page);
    // The first page with a sign: no page after it is begun.
    let end = AtomicUsize::new(last);
    let found = Mutex::new(BTreeMap::new());
    let worker = || {
        loop {
            let number = next.fetch_add(1, Ordering::Relaxed);
            if number > end.load(Ordering::Relaxed) || reading.cancel.is_cancelled() {
                return;
            }
            if let Some(limit) = page(doc, &run, number, reading.converted) {
                end.fetch_min(number, Ordering::Relaxed);
                found
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(number, limit);
            }
        }
    };
    let threads = reading.threads.min((last + 1).saturating_sub(state.page));
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // A thread that is not created leaves its pages to the others.
            let made = std::thread::Builder::new().spawn_scoped(scope, worker);
            if made.is_err() {
                break;
            }
        }
        worker();
    });
    if reading.cancel.is_cancelled() {
        return Err(CliError::new(
            ErrorKind::Limit.code(),
            format!("{}: the run is cancelled", reading.label),
        ));
    }
    let found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    Ok(found
        .first_key_value()
        .map(|(&page, &limit)| Sign { page, limit }))
}

/// `Some` where the page `number` has the sign: whether it is taken as present over a limit.
fn page(doc: &Document, run: &Interpreter<'_>, number: usize, converted: bool) -> Option<bool> {
    let page = doc.page(number)?.ok()?;
    let mut walk = Walk {
        converted,
        ..Walk::default()
    };
    match run.census(&page, &mut walk) {
        _ if walk.sign => Some(false),
        Ok(outcome) => {
            let transparent = [
                Feature::ConstantAlpha,
                Feature::BlendMode,
                Feature::SoftMaskLuminosity,
                Feature::SoftMaskAlpha,
                Feature::ImageSoftMask,
            ]
            .iter()
            .any(|feature| outcome.features.contains(feature));
            let unknown = walk.unknown || walk.cell;
            (walk.covered && (transparent || walk.group) || unknown && walk.spot).then_some(false)
        }
        Err(error) => (error.kind == ErrorKind::Limit).then_some(true),
    }
}

/// Whether an object leaves the four channels the same with a spot ink under it as a plane and
/// through its alternate: every process ink it paints is at 100 %, as long as nothing converts it
/// ([`Reading::converted`], [`Walk::group`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Class {
    Never,
    /// Under `/OPM 1`: DeviceCMYK with each component 0 or 1 (ISO 32000-2, 8.6.7: a component of 0
    /// leaves its ink).
    ModeOne,
    /// Separation and DeviceN of process inks alone at full tint.
    Always,
}

impl Class {
    fn of(color: &Color<'_>) -> Class {
        let full = |v: &f64| *v == 1.0;
        let components = &color.components;
        match &*color.space {
            _ if color.pattern.is_some() => Class::Never,
            ColorSpace::DeviceCMYK if components.iter().all(|v| *v == 0.0 || full(v)) => {
                Class::ModeOne
            }
            space @ (ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. })
                if components.iter().all(full)
                    && (0..space.components()).all(|i| space.process_plane(i).is_some()) =>
            {
                Class::Always
            }
            _ => Class::Never,
        }
    }

    fn covers(self, mode: u8) -> bool {
        self == Class::Always || (self == Class::ModeOne && mode == 1)
    }
}

/// The colour space paints a spot ink: a name of its own, not a `/Colorants` entry beside them.
fn spot(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { .. } => !space.spots().is_empty(),
        ColorSpace::DeviceN { names, .. } => names.iter().enumerate().any(|(index, name)| {
            space.process_plane(index).is_none()
                && (ifpdf_content::spot(name.as_bytes()) || space.cut_name(index))
        }),
        ColorSpace::Indexed { base, .. } => spot(base),
        ColorSpace::Pattern { base: Some(base) } => spot(base),
        _ => false,
    }
}

/// The colour space paints every ink of the device or none: `/All`, `/None`.
fn special(space: &ColorSpace) -> bool {
    let none = |names: &[ifpdf_model::Name]| {
        names
            .iter()
            .enumerate()
            .all(|(index, name)| ifpdf_content::no_ink(name.as_bytes()) && !space.cut_name(index))
    };
    match space {
        ColorSpace::Separation { name, .. } => space.is_all() || none(std::slice::from_ref(name)),
        ColorSpace::DeviceN { names, .. } => space.is_all() || none(names),
        ColorSpace::Indexed { base, .. } => special(base),
        ColorSpace::Pattern { base: Some(base) } => special(base),
        _ => false,
    }
}

/// The sink of one page.
#[derive(Default)]
struct Walk {
    /// See [`Reading::converted`].
    converted: bool,
    /// The page has the sign, whatever comes after.
    sign: bool,
    /// A visible object put a spot ink.
    spot: bool,
    /// A covering object was painted with overprint on over a spot ink: the sign of a page with
    /// transparency, where the sum of the inks is cut at 100 % before a later or enclosing blend
    /// on one way and after it on the other, and of a page with [`Walk::group`].
    covered: bool,
    /// The page or an isolated group in it is composed in a space other than DeviceCMYK, a
    /// `/DefaultCMYK` in its place too: its process inks are converted when it closes, the planes
    /// of spot inks are not.
    group: bool,
    /// An object with overprint on whose inks are not known: the sign of a page with a spot ink.
    unknown: bool,
    /// The last tiling pattern painted with overprint on; its cell has not come yet.
    cell: bool,
    masks: usize,
    /// Type 3 glyphs that are not shown (`Tr` 3 and 7).
    hidden: usize,
}

impl Walk {
    /// An object in the colour `color`; `on`: overprint for it.
    fn solid(&mut self, on: bool, mode: u8, color: &Color<'_>) {
        let class = Class::of(color);
        match &color.pattern {
            Some(pattern) => match &pattern.shading {
                Some((space, _)) => self.object(on, false, space),
                None => {
                    if pattern.uncolored && spot(&color.space) {
                        self.object(on, false, &color.space);
                    }
                    // The cell paints by its own states; until it comes nothing is known of it.
                    self.unknown |= self.cell;
                    self.cell = on;
                }
            },
            None => self.object(on, class.covers(mode) && !self.converted, &color.space),
        }
    }

    fn object(&mut self, on: bool, covering: bool, space: &ColorSpace) {
        if special(space) {
            return;
        }
        let spot = spot(space);
        if on && (spot || self.spot) {
            match covering {
                true => self.covered = true,
                false => self.sign = true,
            }
        }
        self.spot |= spot;
    }
}

impl Sink for Walk {
    fn omitted(&mut self, _: Omitted) {}

    // As the render: else text in a Type 0 font without a CMap never comes here.
    fn draws_broken_cmaps(&self) -> bool {
        true
    }

    /// A bit for each combination of what the region takes from outside: 24 for the fill, then 24
    /// for the stroke. Raw facts, since the region can set the others itself; a bit for each fact
    /// would hide the run that has two of them at once.
    fn inherited(&mut self, scope: &Scope<'_>, state: &GState<'_>) -> u128 {
        if self.masks > 0 || matches!(scope, Scope::SoftMask { .. }) {
            return 0;
        }
        // A cell that is skipped as a repeat has told all it can.
        self.cell &= !matches!(scope, Scope::Pattern { .. });
        let overprint = &state.overprint;
        let bit = |on: bool, color: &Color<'_>| {
            let class = match Class::of(color) {
                Class::Never => 0,
                Class::ModeOne => 1,
                Class::Always => 2,
            };
            let place = class * 8
                + usize::from(on) * 4
                + usize::from(overprint.mode == 1) * 2
                + usize::from(self.spot);
            1u128 << place
        };
        bit(overprint.fill, &state.fill) | bit(overprint.stroke, &state.stroke) << 24
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let group = match scope {
            Scope::Page { group } => *group,
            // The `/CS` of a group that is not isolated has no effect (ISO 32000-2, Table 145).
            Scope::Form { group, .. } => group.filter(|group| group.isolated),
            _ => None,
        };
        let space = group.and_then(|group| group.space.as_ref().or(group.color_space.as_ref()));
        self.group |= self.masks == 0
            && space.is_some_and(|space| !matches!(**space, ColorSpace::DeviceCMYK));
        match scope {
            Scope::SoftMask { .. } => self.masks += 1,
            Scope::Glyph { render: 3 | 7, .. } => self.hidden += 1,
            Scope::Pattern { .. } => self.cell = false,
            _ => {}
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        match scope {
            Scope::SoftMask { .. } => self.masks = self.masks.saturating_sub(1),
            Scope::Glyph { render: 3 | 7, .. } => self.hidden = self.hidden.saturating_sub(1),
            _ => {}
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if !paint.visible || self.masks > 0 || self.hidden > 0 {
            return Flow::Continue;
        }
        let state = paint.state;
        let overprint = &state.overprint;
        let (fill, stroke) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            // The glyphs of a Type 3 font paint by themselves.
            PaintKind::Text { font, .. } if font.type3.is_some() => (false, false),
            PaintKind::Text { .. } => match state.text.render {
                0 | 4 => (true, false),
                1 | 5 => (false, true),
                2 | 6 => (true, true),
                _ => (false, false),
            },
            PaintKind::Image(image) => {
                match &image.space {
                    _ if image.masks.stencil => match &state.fill.pattern {
                        Some(_) => self.solid(overprint.fill, 0, &state.fill),
                        None => self.object(overprint.fill, false, &state.fill.space),
                    },
                    Some(space) => self.object(overprint.fill, false, space),
                    // The space is in the data (JPEG 2000) or cannot be read.
                    None => self.unknown |= overprint.fill,
                }
                (false, false)
            }
            PaintKind::Shading { space, .. } => {
                self.object(overprint.fill, false, space);
                (false, false)
            }
        };
        if fill {
            self.solid(overprint.fill, overprint.mode, &state.fill);
        }
        if stroke {
            self.solid(overprint.stroke, overprint.mode, &state.stroke);
        }
        match self.sign {
            true => Flow::Stop,
            false => Flow::Continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Bytes, Limits, Repair};

    use super::*;

    const SPOT: &str = "/A cs 1 scn 0 0 9 9 re f ";
    const BLACK: &str = "/O gs 0 0 0 1 k 0 0 9 9 re f ";
    /// `/O`: overprint of mode 1, `/Z`: of mode 0, `/F` and `/S`: of the fill and of the stroke
    /// alone, `/N`: none, `/H`: a fill at half its opacity, `/M`: a soft mask whose group
    /// overprints a spot ink. `/F0` paints in the state of its caller, `/F1` turns overprint on
    /// first, `/F2` is a group with a covering black, `/F3` paints gray, `/F4` is an isolated group
    /// in DeviceRGB with a spot ink and a covering black.
    const RESOURCES: &str = "<< /ExtGState << /O << /OP true /op true /OPM 1 >> \
        /Z << /OP true /op true /OPM 0 >> /F << /OP false /op true >> /S << /OP true /op false >> \
        /N << /OP false /op false /OPM 0 >> /H << /ca .5 >> \
        /M << /SMask << /S /Luminosity /G 12 0 R >> >> >> \
        /ColorSpace << /A 4 0 R /B [/Separation /Black /DeviceCMYK 5 0 R] \
        /L [/Separation /All /DeviceCMYK 5 0 R] /E [/Separation /None /DeviceCMYK 5 0 R] \
        /D [/DeviceN [/Cyan /A] /DeviceCMYK 6 0 R] /C [/DeviceN [/Cyan /Black] /DeviceCMYK 6 0 R] \
        /I [/Indexed 4 0 R 1 <00FF>] /P [/Pattern 4 0 R] >> \
        /Shading << /A << /ShadingType 2 /ColorSpace 4 0 R /Coords [0 0 9 0] /Function 7 0 R >> >> \
        /Pattern << /A << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace 4 0 R \
        /Coords [0 0 9 0] /Function 7 0 R >> >> /U 13 0 R /K 14 0 R /O 15 0 R >> \
        /XObject << /F0 8 0 R /F1 9 0 R /F2 10 0 R /F3 11 0 R /F4 25 0 R /A 16 0 R /K 17 0 R /M 18 0 R >> \
        /Font << /T 19 0 R /Y 21 0 R /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
        /Properties << /Off 24 0 R >> >>";

    /// The document of these pages with the `keys` in each; the last of them has an annotation, and
    /// `broken` a stream that cannot be decoded in place of the content of the first.
    fn document(pages: &[&str], keys: &str, annotation: &str, broken: bool) -> Document {
        let stream = |keys: &str, data: &str| {
            format!(
                "<< {keys} /Length {} >>\nstream\n{data}\nendstream",
                data.len()
            )
        };
        let form = |keys: &str, data: &str| {
            let keys = format!("/Subtype /Form /BBox [0 0 9 9] /Resources 3 0 R {keys}");
            stream(&keys, data)
        };
        let cell = |paint: u8, data: &str| {
            let keys = format!(
                "/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 \
                 /Resources 3 0 R"
            );
            stream(&keys, data)
        };
        let tint =
            |c1: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1 >>");
        let image = |keys: &str| {
            stream(
                &format!("/Subtype /Image /Width 1 /Height 1 {keys}"),
                "abcd",
            )
        };
        let group = "/Group << /S /Transparency >>";
        let count = pages.len();
        let kids: Vec<String> = (0..count).map(|i| format!("{} 0 R", 26 + 2 * i)).collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [24 0 R] /D << /OFF [24 0 R] >> \
             >> >>"
                .to_owned(),
            format!("<< /Type /Pages /Kids [{}] /Count {count} >>", kids.join(" ")),
            RESOURCES.to_owned(),
            "[/Separation /A /DeviceCMYK 5 0 R]".to_owned(),
            tint("0 .5 1 .1"),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                "{ 0 exch 0 exch }",
            ),
            "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_owned(),
            form("", "0 0 9 9 re f"),
            form("", "/O gs 0 0 9 9 re f"),
            form(group, BLACK),
            form("", "0.5 g 0 0 9 9 re f"),
            form(group, "/O gs /A cs 1 scn 0 0 9 9 re f"),
            cell(2, "0 0 3 3 re f"),
            cell(1, "0.5 g 0 0 3 3 re f"),
            cell(1, "/O gs 0.5 g 0 0 3 3 re f"),
            image("/BitsPerComponent 8 /ColorSpace 4 0 R"),
            image("/BitsPerComponent 8 /ColorSpace /DeviceCMYK"),
            image("/BitsPerComponent 1 /ImageMask true"),
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] /FontMatrix [.1 0 0 .1 0 0] \
             /CharProcs << /a 20 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 \
             /LastChar 97 /Widths [9] /Resources 3 0 R >>"
                .to_owned(),
            stream("", "9 0 0 0 9 9 d1 0 0 9 9 re f"),
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /DescendantFonts [22 0 R] \
             >>"
                .to_owned(),
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo << /Registry (Adobe) \
             /Ordering (Identity) /Supplement 0 >> /DW 1000 /FontDescriptor << /Type \
             /FontDescriptor /FontName /X /Flags 4 >> >>"
                .to_owned(),
            form("", annotation),
            "<< /Type /OCG /Name (off) >>".to_owned(),
            form(
                "/Group << /S /Transparency /I true /CS /DeviceRGB >>",
                &format!("{SPOT}{BLACK}"),
            ),
        ];
        for (index, content) in pages.iter().enumerate() {
            let annotated = match index + 1 == count && !annotation.is_empty() {
                true => "/Annots [<< /Subtype /Stamp /Rect [0 0 9 9] /F 4 /AP << /N 23 0 R >> >>]",
                false => "",
            };
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources 3 0 R /Contents {} 0 R \
                 {annotated} {keys} >>",
                27 + 2 * index
            ));
            let keys = match broken && index == 0 {
                true => "/Filter /FlateDecode",
                false => "",
            };
            objects.push(stream(keys, content));
        }
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for (index, body) in objects.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", index + 1).bytes());
        }
        let trailer = format!(
            "{table}trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            out.len()
        );
        out.extend(trailer.bytes());
        Document::open_gs_reading(Bytes::from(out), &Limits::default(), Repair::off())
            .expect("the document opens")
    }

    fn sign(doc: &Document, converted: bool, threads: usize) -> Option<Sign> {
        let reading = Reading {
            keys: &InputKeys::default(),
            force: Force::default(),
            converted,
            threads,
            cancel: &ifpdf_host::Cancel::new(),
            label: "test",
        };
        find(doc, &reading).expect("not cancelled")
    }

    fn has(content: &str, keys: &str, converted: bool) -> bool {
        sign(&document(&[content], keys, "", false), converted, 1).is_some()
    }

    /// Contents with the sign and without it, each a branch of the walk.
    #[test]
    fn contents() {
        let square = "0 0 9 9 re f ";
        let spot = |rest: &str| format!("{SPOT}{rest}");
        let yes = [
            // The object itself has a spot ink.
            ("a tint", format!("/O gs /A cs .5 scn {square}")),
            ("a stroke", "/S gs /A CS 1 SCN 0 0 m 9 9 l S".to_owned()),
            ("Indexed", format!("/O gs /I cs 1 scn {square}")),
            ("DeviceN", format!("/O gs /D cs 1 0 scn {square}")),
            ("an image", "/O gs /A Do".to_owned()),
            ("sh", "/O gs /A sh".to_owned()),
            (
                "a shading pattern",
                format!("/O gs /Pattern cs /A scn {square}"),
            ),
            (
                "an uncoloured pattern",
                format!("/O gs /P cs 1 /U scn {square}"),
            ),
            (
                "a Type 3 glyph",
                "/O gs /A cs 1 scn BT /T 9 Tf (a) Tj ET".to_owned(),
            ),
            (
                "a Type 0 font without a CMap",
                "/O gs /A cs 1 scn BT /Y 9 Tf (abcd) Tj ET".to_owned(),
            ),
            ("text", "/O gs /A cs 1 scn BT /H 9 Tf (a) Tj ET".to_owned()),
            // The object under it has.
            ("gray", spot("/O gs 0.5 g 0 0 9 9 re f")),
            ("gray 0", spot("/O gs 0 g 0 0 9 9 re f")),
            ("half black", spot("/O gs 0 0 0 .5 k 0 0 9 9 re f")),
            ("black, mode 0", spot("/Z gs 0 0 0 1 k 0 0 9 9 re f")),
            ("Black at .5", spot("/Z gs /B cs .5 scn 0 0 9 9 re f")),
            ("an image over it", spot("/O gs /K Do")),
            ("a stencil over it", spot("/O gs 0 0 0 1 k /M Do")),
            (
                "a cell that overprints",
                spot("/Pattern cs /O scn 0 0 9 9 re f"),
            ),
            // Covering, on a page with transparency.
            ("black at .5", spot(&format!("/H gs {BLACK}"))),
            (
                "a later object at .5",
                spot(&format!("{BLACK}/N gs /H gs 0 0 0 0 k {square}")),
            ),
            ("a group at .5", spot("/H gs /F2 Do")),
            ("an isolated group in RGB", "/F4 Do".to_owned()),
            // Repeats of a form.
            (
                "without overprint, with it",
                "/A cs 1 scn /F0 Do /O gs /F0 Do".to_owned(),
            ),
            (
                "before the spot ink, after it",
                format!("/O gs 0.5 g /F0 Do /N gs {SPOT}/O gs 0.5 g /F0 Do"),
            ),
            (
                "overprint alone, a spot ink alone, both",
                format!("/O gs 0.5 g /F3 Do /N gs {SPOT}0.5 g /F3 Do /O gs /F3 Do"),
            ),
            (
                "covering, then not",
                spot("0 0 0 1 k /F1 Do 0 0 0 .5 k /F1 Do"),
            ),
            (
                "on a layer that is off, then shown",
                "/O gs /A cs 1 scn /OC /Off BDC /F0 Do EMC /F0 Do".to_owned(),
            ),
        ];
        let no = [
            ("no state used", SPOT.to_owned()),
            (
                "overprint of the stroke alone, a fill",
                format!("/S gs {SPOT}"),
            ),
            (
                "overprint of the fill alone, a stroke",
                "/F gs /A CS 1 SCN 0 0 m 9 9 l S".to_owned(),
            ),
            (
                "before the spot ink",
                format!("/O gs 0.5 g {square}/N gs {SPOT}"),
            ),
            ("black", spot(BLACK)),
            ("Black", spot("/Z gs /B cs 1 scn 0 0 9 9 re f")),
            ("Cyan and Black", spot("/Z gs /C cs 1 1 scn 0 0 9 9 re f")),
            ("a group at 1", spot("/F2 Do")),
            ("a form that covers", spot("0 0 0 1 k /F1 Do")),
            ("/All", spot("/O gs /L cs .5 scn 0 0 9 9 re f")),
            ("/None", spot("/O gs /E cs .5 scn 0 0 9 9 re f")),
            ("a soft mask", format!("/M gs /O gs 0.5 g {square}")),
            (
                "Tr 3",
                "/O gs /A cs 1 scn BT /H 9 Tf 3 Tr (a) Tj /T 9 Tf (a) Tj ET".to_owned(),
            ),
            (
                "a layer that is off",
                format!("/O gs /OC /Off BDC {SPOT}EMC 0.5 g {square}"),
            ),
            // Its cell does not take the state of the object.
            (
                "a cell without overprint, twice",
                spot("/O gs /Pattern cs /K scn 0 0 9 9 re f 0 0 9 9 re f"),
            ),
        ];
        let wrong: Vec<&str> = (yes.iter().filter(|(_, content)| !has(content, "", false)))
            .chain(no.iter().filter(|(_, content)| has(content, "", false)))
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(wrong, Vec::<&str>::new());
        assert!(
            has(&spot(BLACK), "", true),
            "a key converts the process inks"
        );
        let cyan = "/O gs 1 0 0 0 k 0 0 9 9 re f";
        let separation = "/O gs /B cs 1 scn 0 0 9 9 re f";
        for over in [BLACK, cyan, separation] {
            for (space, want) in [("RGB", true), ("CMYK", false)] {
                let group = format!("/Group << /S /Transparency /CS /Device{space} >>");
                assert_eq!(has(&spot(over), &group, false), want, "{space}: {over}");
            }
        }
    }

    /// The sign is that of the document: its first page, at any number of threads; a page with an
    /// error gives none, a page over a limit does, and an appearance counts as the page does.
    #[test]
    fn pages() {
        let over = format!("/O gs {SPOT}");
        let deep = "q ".repeat(100_001);
        let at = |page, limit| Some(Sign { page, limit });
        for threads in [1, 4] {
            let found = |pages: &[&str], annotation: &str, broken: bool| {
                sign(&document(pages, "", annotation, broken), false, threads)
            };
            assert_eq!(found(&[SPOT, &over, &over], "", false), at(2, false));
            assert_eq!(found(&[&over, &over], "", true), at(2, false), "an error");
            assert_eq!(found(&[SPOT, &deep, &over], "", false), at(2, true));
            assert_eq!(found(&[SPOT, SPOT], &over, false), at(2, false));
            assert_eq!(found(&[SPOT, SPOT], SPOT, false), None);
        }
    }
}
