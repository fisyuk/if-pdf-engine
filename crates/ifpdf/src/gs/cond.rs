//! Conditions on a file: the class of a key is decided by the selected pages of the input. The
//! information is the document model and `ifpdf-info`, without render (principle 2).
//!

use std::sync::Arc;

use ifpdf_model::filter::Work;
use ifpdf_model::{
    AnnotationChoice, Document, LayerChoice, LayerChoiceError, ObjId, Object, Read, Warning,
};

use super::devices::Family;
use super::parse::{Switch, Value};
use super::plan::InputKeys;

use crate::{CliError, PREFIX};

fn model(e: ifpdf_model::Error) -> CliError {
    CliError::new(e.kind.code(), e.message)
}

/// The annotations the input draws by its keys: none with `-dShowAnnots=false`, else those of the
/// screen with `-dPrinted=false`.
pub fn annotations(keys: &InputKeys) -> AnnotationChoice {
    match (keys.hide_annots, keys.screen) {
        (true, _) => AnnotationChoice::None,
        (false, true) => AnnotationChoice::Screen,
        (false, false) => AnnotationChoice::Print,
    }
}

/// The layers the input draws by its keys: those of the screen with `-dPrinted=false`.
pub fn layers(keys: &InputKeys) -> LayerChoice {
    match keys.screen {
        true => LayerChoice::Screen,
        false => LayerChoice::Document,
    }
}

/// An interpreter over [`layers`], with the warnings of their reading; `Interpreter::new` reads the
/// layers of a print whatever the keys.
pub fn interpreter<'d>(
    doc: &'d Document,
    keys: &InputKeys,
    options: ifpdf_content::Options,
) -> Result<Read<ifpdf_content::Interpreter<'d>>, ifpdf_model::Error> {
    let (layers, warnings) = match doc.chosen_layers(&layers(keys)) {
        Ok(read) => read,
        Err(LayerChoiceError::Pdf(error)) => return Err(error),
        // Only `LayerChoice::States` and `Configuration` name layers.
        Err(_) => (doc.layers()?, Vec::new()),
    };
    Ok(Read {
        value: ifpdf_content::Interpreter::with_layers(doc, layers, options),
        warnings,
    })
}

/// `-dPrinted=false` beside a black step (`gs/black.rs`): the reason for refusal or `None` (R5; ISO
/// 32000-2 §12.5.3, Table 167; measurement §3 A). The step edits the annotations a print draws and
/// asks the layers of a print, so it is refused where the screen differs: an annotation without
/// Hidden whose Print and NoView are both cleared or both set. The border of a `/Link` without `/AP`
/// is no exception: with Print alone set both draw it alike. None is counted if the input has
/// `-dShowAnnots=false`. `/AS` in `/OCProperties /D` is always counted.
pub fn printed(
    doc: &Document,
    pages: &[u32],
    show_annots: bool,
) -> Result<Option<String>, CliError> {
    if d_has_as(doc) {
        return Ok(Some(
            "/OCProperties /D has /AS: screen and print layers differ".into(),
        ));
    }
    if !show_annots {
        return Ok(None);
    }
    for &number in pages {
        let Some(page) = doc.page(number as usize) else {
            continue;
        };
        let annotations = page.map_err(model)?.annotations().map_err(model)?.value;
        for a in annotations {
            let (hidden, print, no_view) = (a.flags & 2 != 0, a.flags & 4 != 0, a.flags & 32 != 0);
            if hidden {
                continue;
            }
            if print == no_view {
                return Ok(Some(format!(
                    "page {number}: /{} annotation with /F {} is drawn differently on screen",
                    String::from_utf8_lossy(a.subtype.as_bytes()),
                    a.flags
                )));
            }
        }
    }
    Ok(None)
}

/// A dictionary by object, direct or indirect.
fn dict(doc: &Document, object: Option<&Object>) -> Option<ifpdf_model::Dict> {
    match object? {
        Object::Dict(d) => Some(d.clone()),
        Object::Ref(id) => doc.value(*id).ok()??.dict().cloned(),
        _ => None,
    }
}

/// `/OCProperties /D` has an `/AS` with a dictionary in it: no other item applies.
fn d_has_as(doc: &Document) -> bool {
    let Some(d) =
        dict(doc, doc.catalog().get(b"OCProperties")).and_then(|oc| dict(doc, oc.get(b"D")))
    else {
        return false;
    };
    let items = match d.get(b"AS") {
        Some(Object::Array(a)) => a.clone(),
        Some(Object::Ref(id)) => {
            let value = doc.value(*id).ok().flatten();
            match value.and_then(|v| v.object().cloned()) {
                Some(Object::Array(a)) => a,
                _ => return false,
            }
        }
        _ => return false,
    };
    items.iter().any(|item| dict(doc, Some(item)).is_some())
}

fn on(ranges: &[[u32; 2]], pages: &[u32]) -> Option<u32> {
    pages
        .iter()
        .copied()
        .find(|p| ranges.iter().any(|[a, b]| (*a..=*b).contains(p)))
}

/// The file information of one input for the font and spot conditions: one full `ifpdf-info`
/// pass. `exec::checks` computes it once per input and passes it to [`fonts`], [`spots`] and
/// [`cid_type0`].
///
/// The annotations are those the device draws, as it draws them. The raster devices, `bbox`, and
/// `pdfwrite` with `-dPreserveAnnots=false` draw them into the page: the font of an appearance the
/// engine makes itself counts, and with `-dShowAnnots=false` no annotation does. `pdfwrite`
/// otherwise, `txtwrite` and `nullpage` draw no such appearance: the annotations are read as
/// written, without that font, and the printed ones count, under `-dShowAnnots=false` too, but with
/// `-dPrinted=false`, where those of [`annotations`] do.
pub fn facts(
    doc: &Document,
    keys: &InputKeys,
    family: Family,
) -> Result<ifpdf_info::Data, CliError> {
    let drawn = match family {
        Family::Cmyk | Family::Rgb | Family::Gray | Family::Bbox => true,
        Family::Pdfwrite => keys.flatten_annots,
        Family::Text | Family::Null => false,
    };
    let mut request = ifpdf_info::Request::default();
    request.annotations_as_written = !drawn;
    if drawn || keys.screen {
        request.annotations = annotations(keys);
    }
    request.screen_layers = keys.screen;
    ifpdf_info::info_request(doc, &request, &ifpdf_host::Cancel::new())
        .map(|r| r.data)
        .map_err(|e| match e {
            ifpdf_info::Error::Pdf(e) => model(e),
            e => CliError::new(e.code(), e.to_string()),
        })
}

/// Substitution fonts: the first non-embedded font of the selected pages (R5).
pub fn fonts(data: &ifpdf_info::Data, pages: &[u32]) -> Option<String> {
    data.fonts.iter().find_map(|f| {
        let page = on(&f.pages, pages)?;
        (!f.embedded).then(|| {
            format!(
                "page {page}: font {} is not embedded; substitute glyphs differ",
                f.name.as_deref().unwrap_or("?")
            )
        })
    })
}

/// `-dNOCACHE`: the first font of the selected pages whose Type 0 descendant is `CIDFontType0`,
/// embedded or not.
pub fn cid_type0(data: &ifpdf_info::Data, pages: &[u32]) -> Option<String> {
    data.fonts.iter().find_map(|f| {
        let page = on(&f.pages, pages)?;
        (f.descendant.as_deref() == Some("CIDFontType0")).then(|| {
            format!(
                "page {page}: font {} is CIDFontType0: its glyphs without the glyph cache are not supported yet",
                f.name.as_deref().unwrap_or("?")
            )
        })
    })
}

/// `-dMaxSpots=N`: the first selected page with more than N spot inks (R5; per page —
/// §3 C).
pub fn spots(data: &ifpdf_info::Data, pages: &[u32], max: i64) -> Option<String> {
    for &page in pages {
        let n = data
            .inks
            .iter()
            .filter(|i| i.kind == ifpdf_info::InkKind::Spot)
            .filter(|i| {
                i.plates
                    .as_deref()
                    .is_some_and(|r| on(r, &[page]).is_some())
            })
            .count();
        if i64::try_from(n).unwrap_or(i64::MAX) > max {
            return Some(format!(
                "page {page} has {n} spot colours, more than MaxSpots={max}"
            ));
        }
    }
    None
}

/// The number of the output intent by the keys (measurement P3, P3-A): `-dUsePDFX3Profile` and `=0`
/// — the first,
/// `=N` — the (N+1)-th; `=false`, negative — no key. `-sUseOutputIntent` changes the choice neither
/// alone nor with `-dUsePDFX3Profile` (P3-A) — for us no action.
pub fn intent_index(switches: &[Switch]) -> Option<usize> {
    let s = switches
        .iter()
        .rev()
        .find(|s| s.name == "UsePDFX3Profile")?;
    match &s.value {
        Value::Bool(true) | Value::None => Some(0),
        v => v.int().and_then(|n| usize::try_from(n).ok()),
    }
}

/// The chosen output intent: the ICC profile and the CMYK flag by the header (ICC.1:2010 §7.2.6,
/// the data colour space field, bytes 16–19). `None` — no key, the number is past the end of the
/// array or the intent has no `/DestOutputProfile`, or, in a document with the gs reading, one
/// that is not a stream: the default profile, as in gs (P3-A; `GhostscriptColorManagement.html`
/// — an intent without an embedded profile is not taken).
///
///
/// The notes of the `/OutputIntents` read go to the run with the answer ([`Chosen::notes`]): a
/// null item read as gs reads it is printed as any other gs repair.
pub fn output_profile(doc: &Document, switches: &[Switch]) -> Result<Chosen, CliError> {
    let Some(index) = intent_index(switches) else {
        return Ok(Chosen::default());
    };
    // The key counts places of the array: a place that holds a null item selects nothing, as a
    // number past the end.
    let read = doc.output_intents().map_err(model)?;
    let notes = read.warnings;
    let none = |notes| {
        Ok(Chosen {
            profile: None,
            notes,
        })
    };
    let Some(id) = read
        .value
        .iter()
        .find(|intent| intent.place == index)
        .and_then(|intent| intent.profile)
    else {
        return none(notes);
    };
    let bytes = match embedded(doc, id, &mut Budget::new()).map_err(model)? {
        Embedded::Bytes(bytes) => bytes,
        Embedded::Missing => return none(notes),
        Embedded::NotStream => {
            return Err(CliError::new(
                "pdf.malformed",
                format!(
                    "output intent {}: /DestOutputProfile is not a stream",
                    index + 1
                ),
            ));
        }
    };
    let cmyk = icc_space(&bytes) == Some(b"CMYK".as_slice());
    Ok(Chosen {
        profile: Some((cmyk, Arc::from(bytes))),
        notes,
    })
}

/// The object an intent names as its profile.
pub(crate) enum Embedded {
    /// Null, or an object the file does not define.
    Missing,
    NotStream,
    Bytes(Vec<u8>),
}

/// What the profiles read with it may take together: [`PROFILE_BUDGET`]. `Work` is charged by the
/// filters only, so the bytes handed out have a counter of their own, as in the transfer budget of
/// `ifpdf-model`; a read that fails is charged too.
#[derive(Clone)]
pub(crate) struct Budget {
    work: Work,
    left: usize,
}

impl Budget {
    pub(crate) fn new() -> Self {
        Self::of(PROFILE_BUDGET)
    }

    /// A budget of `bytes`.
    pub(crate) fn of(bytes: usize) -> Self {
        Budget {
            work: Work::new(bytes),
            left: bytes,
        }
    }
}

/// The decoded profile stream `id`, within what is left of `budget`.
pub(crate) fn embedded(
    doc: &Document,
    id: ObjId,
    budget: &mut Budget,
) -> Result<Embedded, ifpdf_model::Error> {
    let Some(value) = doc.value(id)? else {
        return Ok(Embedded::Missing);
    };
    let Some(stream) = value.stream() else {
        return Ok(Embedded::NotStream);
    };
    let mut bytes = Vec::new();
    let cap = budget.left.min(budget.work.left());
    let read = doc.decode(stream, cap, &mut budget.work, |block| {
        bytes.extend_from_slice(block)
    });
    budget.left = budget.left.saturating_sub(bytes.len());
    read?;
    Ok(Embedded::Bytes(bytes))
}

/// The answer of [`output_profile`].
#[derive(Default)]
pub struct Chosen {
    /// The profile of the chosen output intent; `None` — the default profile.
    pub profile: Option<IntentProfile>,
    /// The warnings of the `/OutputIntents` read; empty without the key, where nothing is read.
    pub notes: Vec<Warning>,
}

/// The data space of a profile by the ICC header (ICC.1:2010 §7.2.6, bytes 16–19: `GRAY`,
/// `RGB `, `CMYK` …).
pub fn icc_space(head: &[u8]) -> Option<&[u8]> {
    head.get(16..20)
}

/// The profile of the chosen output intent: whether it is CMYK, and the ICC bytes.
pub type IntentProfile = (bool, Arc<[u8]>);

/// Inflate limit of the output intent profile — as in `ifpdf-info` (64 MiB).
pub(crate) const PROFILE_BUDGET: usize = 64 << 20;

/// `-dUsePDFX3Profile`: the reason for refusal (R5; measurement P3, P3-A). The chosen profile is
/// not CMYK
/// or `-sOutputICCProfile` is also given — gs takes the intent as the proof profile and the output
/// is
/// different; there is no mechanism; on an RGB or gray device (`additive`) that key names the
/// profile of the device and not the press, and stands beside the intent. Without an intent — the
/// default profile, as in gs. `notes` gets the warnings of the `/OutputIntents` read.
///
pub fn intent(
    doc: &Document,
    switches: &[Switch],
    additive: bool,
    notes: &mut Vec<Warning>,
) -> Result<Option<String>, CliError> {
    let chosen = output_profile(doc, switches)?;
    notes.extend(chosen.notes);
    let Some((cmyk, _)) = chosen.profile else {
        return Ok(None);
    };
    if !cmyk {
        return Ok(Some("the output intent profile is not CMYK".to_owned()));
    }
    if !additive && switches.iter().any(|s| s.name == "OutputICCProfile") {
        return Ok(Some(
            "with -sOutputICCProfile the output intent profile acts as a proof profile".to_owned(),
        ));
    }
    Ok(None)
}

/// `-dUsePDFX3Profile` on RGB and grey devices without the print proof (M27): the selected
/// intent has a profile — refused, gs proofs with it; none — no action, gs output is as
/// without the switch. `notes` gets the warnings of the `/OutputIntents` read.
///
pub fn device_intent(
    doc: &Document,
    switches: &[Switch],
    notes: &mut Vec<Warning>,
) -> Result<Option<String>, CliError> {
    let chosen = output_profile(doc, switches)?;
    notes.extend(chosen.notes);
    Ok(chosen.profile.map(|_| {
        format!("the output intent profile acts as a proof profile here; use -d{PREFIX}Proof -dUsePDFX3Profile")
    }))
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Bytes, Limits, Repair};

    use super::super::parse::Form;
    use super::*;

    /// The bytes of the profile stream of the intent: `output_profile` returns them as they are.
    const PROFILE: &str = "profile bytes of the intent";

    /// A one-page file whose catalog has `/OutputIntents {intents}`; object 4 is an output intent
    /// with the profile stream 5.
    fn file(intents: &str) -> Vec<u8> {
        let bodies = [
            format!("<< /Type /Catalog /Pages 2 0 R /OutputIntents {intents} >>"),
            String::from("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
            String::from("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
            String::from(
                "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) \
                 /DestOutputProfile 5 0 R >>",
            ),
            format!(
                "<< /Length {} >>\nstream\n{PROFILE}\nendstream",
                PROFILE.len()
            ),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (index, body) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", index + 1).bytes());
        }
        let xref = out.len();
        let size = bodies.len() + 1;
        out.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").bytes());
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        out.extend(
            format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").bytes(),
        );
        out
    }

    /// The profile `-dUsePDFX3Profile=N` selects in a document with the gs reading.
    fn selected(intents: &str, place: i64) -> Option<Vec<u8>> {
        let doc = Document::open_gs_reading(
            Bytes::from(file(intents)),
            &Limits::default(),
            Repair::off(),
        )
        .expect("the document opens");
        let switch = Switch {
            raw: format!("-dUsePDFX3Profile={place}"),
            name: String::from("UsePDFX3Profile"),
            value: Value::Int(place),
            form: Form::D,
        };
        output_profile(&doc, &[switch])
            .expect("the profile reads")
            .profile
            .map(|(_, bytes)| bytes.to_vec())
    }

    /// The key counts places of the `/OutputIntents` array, as gs does: a null item keeps its
    /// place and selects no profile, and the intent after or before it is found at its own
    /// place.
    #[test]
    fn use_pdfx3_profile_counts_array_places() {
        let profile = Some(PROFILE.as_bytes().to_vec());
        assert_eq!(selected("[null 4 0 R]", 0), None);
        assert_eq!(selected("[null 4 0 R]", 1), profile);
        assert_eq!(selected("[4 0 R null]", 0), profile);
        assert_eq!(selected("[4 0 R null]", 1), None);
    }
}
