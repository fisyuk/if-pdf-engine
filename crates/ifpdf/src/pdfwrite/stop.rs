//! `-dPDFSTOPONERROR` before an input of `pdfwrite` (brief S1-130): gs `pdfwrite` interprets every
//! page it writes and stops where its raster devices stop, but for the annotations it keeps
//! (measures `s1130_pw`, `s1130_pw2`, `s1130_pw125`). gs writes its file all the same; the engine
//! refuses the run before it writes (D2).
//!
//! The check (D3) reads a second document from the same bytes, of the stop variant of the gs
//! reading, with the pages and sizes of the raster route (`gs::exec::gs_selection`), and runs the
//! content interpreter on each written page once, no drawing: the page content alone, then each
//! annotation by the fate the `pdfwrite` plan gives it (D1). The document `build` writes is not
//! this one; this one is only read and dropped.
//!
//! Which outcome stops (D4, `crate::gs::stop`): a note or error whose text ends with [`GS_STOP`],
//! but a note with the never-stops mark (`Outcome::lenient`); any other model
//! error, and any refusing `pdf.gs_repair` note but those gs `pdfwrite` writes the file on
//! (`Outcome::lenient`) and the absent `/Parent` chain of a widget ([`Annotation::no_field`]); with
//! an annotation key on the command line, a flattened annotation without an appearance that the
//! engine does not draw (`Feature::AnnotationSynth`; one it draws is checked as the write draws
//! it, brief S1-179 P2 D10, measure `s1179_p2_keyed`), but where ISO 32000-2 §12.5.2, Table 166,
//! needs none (without one `pdfwrite` copies it, brief S1-162 D3). A kept annotation stops only on its own entries read in the
//! kept form ([`Page::annotations_kept`]) and on a name its appearance misses with the category
//! null ([`Interpreter::annotation_inks`]). A page whose content gs ends at a fault
//! (`Outcome::cut`, brief S1-139 D5) stops on an annotation gs runs an appearance stream of
//! ([`ifpdf_content::stops_after_cut`], brief S1-150 D3): a kept one whatever its `/F`, a
//! flattened one when shown; `pdfwrite` writes it whole. A cut in a flattened annotation's
//! appearance ends the page's check there (briefs S1-150 D4, S1-162 D2 (c)). The entries the stop
//! variant marks ([`Annotation::entry_stop`]) stop by the cuts before them (S1-162 D2 (c)). A page with
//! a mark only `pdfwrite` stops on (`Outcome::pdfwrite_stops`, brief S1-149 D2 (d)) stops after
//! the page's own refusal.

use ifpdf_content::edit::annots::{Annotations, GsKeys, Types};
use ifpdf_content::{Feature, Interpreter, Options, PageWork};
use ifpdf_model::{
    Annotation, Document, EntryStop, Error, ErrorKind, GS_STOP, Limits, LinkApBorder, Name, Page,
};

use crate::CliError;
use crate::gs::exec::{Opened, canvas, gs_selection, repair_set};
use crate::gs::plan::{InputKeys, Plan};
use crate::gs::stop::{known, note, refusal, stopped};

/// The subtypes whose own appearance ISO 32000-2 §12.5.2, Table 166 (`AP`) does not require.
const NO_APPEARANCE: [&[u8]; 3] = [b"Popup", b"Projection", b"Link"];

/// The check of every input with `-dPDFSTOPONERROR` before it (D3): the first refusal in the
/// order of the inputs and their written pages (D1 "Pages", D2).
pub(super) fn check(plan: &Plan, inputs: &[(usize, &InputKeys, &Opened)]) -> Result<(), CliError> {
    for (_, keys, o) in inputs {
        if keys.stop {
            input(plan, keys, o)?;
        }
    }
    Ok(())
}

/// The annotation plan of an input: the gs mode by its keys, their gs defaults without a key, as
/// `pdfwrite` takes them (`super::annotations`).
fn fates(keys: &InputKeys) -> Annotations {
    Annotations::gs(&GsKeys {
        preserve: !keys.flatten_annots,
        show: !keys.hide_annots,
        printed: !keys.screen,
        preserve_types: None,
        show_types: None,
    })
}

/// One input: its written pages, each once, in the order `pdfwrite` writes them.
fn input(plan: &Plan, keys: &InputKeys, o: &Opened) -> Result<(), CliError> {
    let label = o.label.as_str();
    let model = |e: Error| CliError::new(e.kind.code(), format!("{label}: {}", e.message));
    let mut doc = Document::open_gs_reading_stop(
        o.bytes.clone(),
        &Limits::default(),
        repair_set(keys.stop, keys.repair),
    )
    .map_err(model)?;
    doc.set_external_files(o.external_files.clone());
    let mut pages = o.pages.clone();
    gs_selection(&mut doc, keys, &mut pages, canvas(plan));
    let mut seen = std::collections::BTreeSet::new();
    pages.retain(|&page| seen.insert(page));
    // The four settings of the raster route (`gs::raster`, `ifpdf-render`), as it builds them
    // for a `pdfwrite` command line: no gs mode and no colour rollback set (`gs_mode`,
    // `form_resources_gs` off), the gs reading, and the viewer's appearances, off there only under
    // the draft black step `pdfwrite` has not. `set_force` stays at its default: `pdfwrite`
    // refuses the keys it comes from (D3 item 2). A kept annotation is answered with the border of
    // a `Link` only; a flattened one as the flattening census answers it, every own appearance
    // (brief S1-179 P2, D10): `flat`.
    let make = |border_only: bool| -> Result<Interpreter<'_>, CliError> {
        let mut interpreter = Interpreter::new(
            &doc,
            Options {
                annotations: false,
                ..Options::default()
            },
        )
        .map_err(model)?
        .value;
        interpreter.set_gs_mode(false);
        interpreter.set_gs_reading(true);
        interpreter.set_viewer_appearances(true);
        interpreter.set_link_border_only(border_only);
        interpreter.set_form_resources_gs(false);
        // The tint check of `pdfwrite` (brief S1-184, D2; measure `s1184_dev`): every colourant.
        interpreter.set_tint_check(ifpdf_color::function::tint_check(
            ifpdf_color::Limits::default(),
            ifpdf_color::function::TintTarget::Every,
        ));
        Ok(interpreter)
    };
    let interpreter = make(true)?;
    let flat = make(false)?;
    let fates = fates(keys);
    // S1-162 D3: without an annotation key `pdfwrite` copies every annotation (S1-57 R5).
    let keyed = plan
        .switches
        .iter()
        .any(|s| super::ANNOT_KEYS.contains(&s.name.as_str()));
    for number in pages {
        let at = |e: Error| {
            CliError::new(
                e.kind.code(),
                format!("{label}: page {number}: {}", e.message),
            )
        };
        let Some(page) = doc.page(number as usize) else {
            continue;
        };
        let page = page.map_err(at)?;
        // The page content and its annotations' runs share one budget, as the raster route's one
        // run of them (the coordinator's ruling before landing).
        let mut work = PageWork::default();
        let outcome = interpreter.inks_shared(&page, &mut work).map_err(at)?;
        if let Some(text) = refusal(&outcome) {
            return Err(note(label, number, &text));
        }
        // S1-149 D2 (d) (measure `s1149_bdc`: `gpwstop` 1, the raster devices, `nullpage` and
        // `txtwrite` 0): a mark gs `pdfwrite` alone stops on; no mark comes from an appearance.
        if let Some(text) = outcome.pdfwrite_stops.first() {
            return Err(note(label, number, text));
        }
        let cut = outcome.cut.as_deref();
        annotations(
            (&interpreter, &flat),
            &page,
            (&fates, keyed),
            (label, number, cut),
            &mut work,
        )?;
    }
    Ok(())
}

/// The annotations of a page by their fates (D1, D3 item 3); `keyed`: an annotation key is on the
/// command line; `cut`: the base text of the fault where gs ends the page content
/// (`Outcome::cut`).
fn annotations<'d>(
    (interpreter, flat): (&Interpreter<'d>, &Interpreter<'d>),
    page: &Page<'d>,
    (fates, keyed): (&Annotations, bool),
    (label, number, cut): (&str, u32, Option<&str>),
    work: &mut PageWork<'d>,
) -> Result<(), CliError> {
    // `-dShowAnnots=false`: every annotation is removed, nothing of them is read.
    if fates.keep == Types::None && fates.stamp == Types::None {
        return Ok(());
    }
    let at = |e: Error| {
        CliError::new(
            e.kind.code(),
            format!("{label}: page {number}: {}", e.message),
        )
    };
    let kept = |subtype: &Name| fates.keep.contains(subtype);
    // One read of the list per page, in the kept form and the reading mode of the plan, for every
    // annotation of it (diff review P1, items 1 to 3).
    let read = page.annotations_kept(fates.purpose, &kept).map_err(at)?;
    let list = std::sync::Arc::new(read.value);
    // S1-162 D2 (c): whether a kept annotation before has an appearance gs ends at a fault, asked
    // only on a page with a mark it decides.
    let asked = list.iter().any(|annotation| {
        matches!(
            annotation.entry_stop(),
            Some((EntryStop::Flags | EntryStop::Parent, _))
        )
    });
    let mut kept_cut = false;
    for (index, annotation) in list.iter().enumerate() {
        // S1-162 D2 (c) (measures `s1162_cut`, `re_s1150_after`): the entries the stop variant
        // marks stop by the cuts before them on the page: `/Rect` always (`kc_rectn`, `j_rectn`,
        // `kk_rectnp`), `/F` and a widget `/Parent` only with no kept cut before (`kc_fm`,
        // `kc_wm`; `j_fm`, `j_wm`); after a flattened cut the loop has ended (`k_`).
        if let Some((kind, error)) = annotation.entry_stop()
            && (kind == EntryStop::Rect || !kept_cut)
        {
            return Err(at(error.clone()));
        }
        // S1-139 D5 (measures `s1139_cut`, `s1139_cut2`: `gpwstop_p1`, `gpwstop_flat_p1` 1;
        // `s1139_cut4` `gpwstop_hide_p1` 0): after a cut gs stops on a kept or flattened
        // annotation of the page, where it runs its appearance stream (S1-150 D3, measure
        // `s1150_annots`: `pwstop` 1 on `hidden`, 0 on `link`; `pwflat` 0 on `linkp`). The kept
        // form chooses the appearance of every annotation, shown or not; no `/OC` is read.
        let flattened = fates.stamp.contains(&annotation.subtype) && annotation.shown();
        if let Some(base) = cut
            && (kept(&annotation.subtype) || flattened)
            && ifpdf_content::stops_after_cut(annotation)
        {
            return Err(note(label, number, &format!("{base}{GS_STOP}")));
        }
        // D4, table row 11: the absent chain never stops; the widget alone is skipped.
        if annotation.no_field() {
            continue;
        }
        if kept(&annotation.subtype) {
            if let Some(text) = annotation.repair().filter(|text| text.ends_with(GS_STOP)) {
                return Err(note(label, number, text));
            }
            // Its own repair note stops as on the raster device, but where D4 marks it; nothing
            // of its appearance stops but a name missing with the category null, its errors
            // included (D1); but the page's limits, spent by all its runs together, refuse as on
            // the raster route.
            match interpreter.annotation_inks(page, &list, index, true, work) {
                Ok(outcome) => {
                    let own = annotation.repair().filter(|text| {
                        known(&outcome.refused, text) && !known(&outcome.lenient, text)
                    });
                    if let Some(text) = stopped(&outcome).or(own.map(str::to_owned)) {
                        return Err(note(label, number, &text));
                    }
                }
                Err(e) if e.kind == ErrorKind::Limit => return Err(at(e)),
                Err(_) => {}
            }
            // The run of a kept appearance never cuts (S1-130 D1): its cut is the one of the same
            // run as flattened, on a budget of its own, so the page's limits stay as before.
            if asked && !kept_cut {
                kept_cut = interpreter
                    .annotation_inks(page, &list, index, false, &mut PageWork::default())
                    .is_ok_and(|outcome| outcome.cut.is_some());
            }
        } else if flattened {
            // S1-308 P2, D8 (measure `p2_cut`, `cut_k_num`, `cut_k_dneg`): after a cut of the page
            // content gs draws nothing of a `Link` whose `/Border` it stops on, and does not stop;
            // the run of one annotation has no page content and knows of no cut.
            if cut.is_some() && annotation.link_ap_border() == Some(LinkApBorder::Stop) {
                continue;
            }
            let outcome = flat
                .annotation_inks(page, &list, index, false, work)
                .map_err(at)?;
            if let Some(text) = refusal(&outcome) {
                return Err(note(label, number, &text));
            }
            // S1-162 D3 (measure `s1162_cut`, `n_polygon`, `n_tx`: gs `pwstop` 0): without an
            // annotation key the write copies the annotation, so its missing appearance does not
            // refuse; with one the write refuses it too (`annots.own_view`) where the engine does
            // not draw it (S1-179 P2 D10, measure `s1179_p2_keyed`: a drawn one does not refuse).
            if keyed
                && outcome.features.contains(&Feature::AnnotationSynth)
                && needs_appearance(annotation)
            {
                let text = format!(
                    "annotation /{} has no appearance stream to flatten (ISO 32000-2 §12.5.2, Table 166)",
                    String::from_utf8_lossy(annotation.subtype.as_bytes())
                );
                return Err(note(label, number, &text));
            }
            // S1-150 D4 (measure `s1150_after`, `top`: gs `pwflat` page 1 0, page 2 1): a cut in
            // a flattened appearance ends the page, no later annotation is run or checked; in
            // every route (S1-162 D2 (c), measure `s1162_cut`: plain `pdfwrite` `k_flat`, `k_fm`).
            if outcome.cut.is_some() {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Whether ISO 32000-2 §12.5.2, Table 166 (`AP`) requires an appearance of the annotation: all
/// but a `/Rect` whose width and height are both zero and [`NO_APPEARANCE`] (D4).
fn needs_appearance(annotation: &Annotation) -> bool {
    let empty = annotation
        .rect
        .is_some_and(|r| r.right == r.left && r.top == r.bottom);
    !empty && !NO_APPEARANCE.contains(&annotation.subtype.as_bytes())
}
