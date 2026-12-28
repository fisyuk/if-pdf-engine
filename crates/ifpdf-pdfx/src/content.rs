//! Content receiver of P4 (design "P4", step 1): one `Interpreter::census` per page, with
//! annotations, feeds every `Content` rule. Built lazily
//! ([`Facts::content`](crate::facts::Facts::content)) when the first such rule runs.
//!
//! Printing class by scope (T2, decision B2): the page and what hangs from it (forms, patterns,
//! Type 3 glyphs, soft-mask groups) and the appearances of `/TrapNet` and `/PrinterMark`; other
//! appearances are non-printing and skipped (15930-7 §6.2). Content under hidden optional content
//! is printing (§6.1.3): `visible` is ignored.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_conform::{Cause, Collector};
use ifpdf_content::{
    ColorSpace, Font, Interpreter, Lookup, Operator, Options, Paint, PaintKind, Scope, Sink,
    StreamRef,
};
use ifpdf_host::Cancel;
use ifpdf_model::{Category, Dict, Document, ObjId, Object};

use crate::facts::{Got, got};

/// What a colour use paints with (T40).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Painted {
    Fill,
    Stroke,
    Image,
    Shading,
    /// `/CS` of a page or form transparency group (15930-7 §6.20).
    Group,
}

/// A colour space a printing element is painted with.
#[derive(Clone, Debug)]
pub(crate) struct Use {
    /// Page number, from 1.
    pub(crate) page: u32,
    pub(crate) space: Arc<ColorSpace>,
    pub(crate) painted: Painted,
    /// Overprint of this use (`op` for fill, image and shading, `OP` for stroke) and `OPM`.
    pub(crate) overprint: Option<u8>,
    /// Every occurrence is inside an annotation appearance (TrapNet, PrinterMark):
    /// X-3:2002 leaves their colour free (15930-3 §6.2.9, T2).
    pub(crate) annotation: bool,
}

/// A `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` the interpreter found in the resources
/// of a printing stream (T24).
#[derive(Clone, Debug)]
pub(crate) struct DefaultSpace {
    pub(crate) page: u32,
    /// The resource name: `DefaultGray`, `DefaultRGB` or `DefaultCMYK`.
    pub(crate) key: &'static str,
    pub(crate) value: ifpdf_model::Value,
    /// Found inside an annotation appearance (see [`Use::annotation`]).
    pub(crate) annotation: bool,
}

/// Most distinct codes kept per font: a Type0 font has at most 65 536 (two-byte CIDs).
const CODES: usize = 1 << 16;

/// A font of printing text (design "P5", step 1).
#[derive(Clone, Debug)]
pub(crate) struct TextFont {
    pub(crate) font: Arc<Font>,
    /// First page that shows it.
    pub(crate) page: u32,
    /// Some glyph is shown with a rendering mode other than 3 (15930-7 §6.5.1).
    pub(crate) shown: bool,
    /// Codes shown (`Glyph::code`: the byte of a simple font, the CID of a Type0), at most
    /// [`CODES`].
    pub(crate) codes: BTreeSet<u32>,
}

/// What the census of all pages gave.
#[derive(Debug, Default)]
pub(crate) struct Content {
    /// Colour uses of printing content, one per (page, space object, painted, overprint).
    pub(crate) uses: Vec<Use>,
    /// Stream objects the census executed in printing scopes, in every scope under the old
    /// parts (T2: only colour is exempt) (forms, cells, glyphs, soft-mask
    /// groups, appearances), first page that reached each.
    pub(crate) streams: BTreeMap<ObjId, u32>,
    /// Pages run (number, object).
    pub(crate) pages: Vec<(u32, Option<ObjId>)>,
    /// Deepest `q` nesting per page: the stack of the page with its forms (T16).
    pub(crate) q_depth: Vec<(u32, usize, Option<ObjId>)>,
    /// Pages the census could not run: page and reason (`unchecked` `File`, T4).
    pub(crate) failed: Vec<(u32, String)>,
    /// Largest code shown with a Type0 font per page (T16, `cid`).
    pub(crate) cid: Vec<(u32, u32)>,
    /// `/TrapNet` or `/PrinterMark` without the Print flag: the interpreter does not run
    /// them (T2) — page and subtype.
    pub(crate) unprinted: Vec<(u32, String)>,
    /// Old parts only: pages whose annotation list cannot be read, and appearances the
    /// interpreter does not run (no Print flag); `unchecked` for the rules over all objects
    /// (operators, fonts), not for colour — page, reason, cause.
    pub(crate) unrun: Vec<(u32, String, Cause)>,
    /// Fonts of printing text, under hidden optional content too (§6.24), in order of
    /// first use.
    pub(crate) fonts: Vec<TextFont>,
    /// Index in `fonts` by font object; a direct font dictionary by its address in the run.
    font_at: BTreeMap<(Option<ObjId>, usize), usize>,
    /// `wx` of the first `d0` or `d1` of a Type 3 glyph procedure, by font object and code
    /// (T8).
    pub(crate) type3: BTreeMap<(ObjId, u32), f64>,
    /// Image XObjects with `JPXDecode` and no `/ColorSpace` drawn by printing content, with the
    /// first page that draws each (design "P5", step 5: their `colr` decides the space).
    pub(crate) jpx: BTreeMap<ObjId, u32>,
    /// Pages whose printing streams run `rg` or `RG` (15930-1 §6.3.1, 15930-4 §6.2.1).
    pub(crate) rgb_operators: BTreeSet<u32>,
    /// `/Default*` spaces found in printing resources (T24), one per page, key and holder.
    pub(crate) defaults: Vec<DefaultSpace>,
    defaults_seen: BTreeSet<(u32, &'static str, ObjId)>,
}

/// Run the census of every page of `doc`.
///
/// A page whose annotation list cannot be read (`Page::annotations`) runs a second time with an
/// interpreter that does not run annotations: only TrapNet and PrinterMark appearances print
/// (T2), so the page is `unchecked` (`failed`) only if its raw `/Annots` holds one of them, or
/// an entry that cannot be read.
///
/// `all` (the old parts, T2): non-printing appearances run too, for every rule but colour.
pub(crate) fn read(doc: &Document, all: bool, cancel: &Cancel) -> Content {
    let mut content = Content::default();
    let mut interpreter = match Interpreter::new(doc, Options::default()) {
        Ok(read) => read.value,
        Err(error) => {
            content
                .failed
                .push((0, format!("content interpreter: {error}")));
            return content;
        }
    };
    interpreter.set_cancel(cancel.clone());
    let mut plain: Option<Interpreter<'_>> = None;
    let mut seen = BTreeMap::new();
    for number in 1..=doc.page_count() {
        if cancel.is_cancelled() {
            break;
        }
        let page_no = u32::try_from(number).unwrap_or(u32::MAX);
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            Some(Err(error)) => {
                content
                    .failed
                    .push((page_no, format!("page {number}: {error}")));
                continue;
            }
            None => break,
        };
        let mut annotations = true;
        match page.annotations() {
            Ok(read) => {
                for annotation in &read.value {
                    let subtype = annotation.subtype.as_bytes();
                    let printing = subtype == b"TrapNet" || subtype == b"PrinterMark";
                    if printing && !annotation.printed() {
                        content
                            .unprinted
                            .push((page_no, String::from_utf8_lossy(subtype).into_owned()));
                    } else if all && !annotation.printed() && annotation.appearance.is_some() {
                        content.unrun.push((
                            page_no,
                            format!(
                                "/{} without the Print flag is not run",
                                String::from_utf8_lossy(subtype)
                            ),
                            Cause::Engine,
                        ));
                    }
                }
            }
            Err(error) => {
                annotations = false;
                if all {
                    content.unrun.push((
                        page_no,
                        format!("annotations of page {number}: {error}"),
                        Cause::File,
                    ));
                }
                if let Some(reason) = raw_printing(doc, page.dict()) {
                    content.failed.push((
                        page_no,
                        format!("annotations of page {number}: {error} ({reason})"),
                    ));
                }
            }
        }
        let run = if annotations {
            &interpreter
        } else {
            if plain.is_none() {
                let options = Options {
                    annotations: ifpdf_model::AnnotationChoice::None,
                    ..Options::default()
                };
                match Interpreter::new(doc, options) {
                    Ok(mut read) => {
                        read.value.set_cancel(cancel.clone());
                        plain = Some(read.value);
                    }
                    Err(error) => {
                        content
                            .failed
                            .push((page_no, format!("content interpreter: {error}")));
                        continue;
                    }
                }
            }
            match &plain {
                Some(run) => run,
                None => continue,
            }
        };
        let mut sink = Receiver {
            page: page_no,
            all,
            scopes: Vec::new(),
            annots: Vec::new(),
            depth: 0,
            deepest: 0,
            cid: 0,
            saved: Vec::new(),
            glyphs: Vec::new(),
            seen: &mut seen,
            content: &mut content,
        };
        let outcome = run.census(&page, &mut sink);
        let deepest = sink.deepest;
        let cid = sink.cid;
        content.cid.push((page_no, cid));
        content.q_depth.push((page_no, deepest, page.id()));
        content.pages.push((page_no, page.id()));
        if let Err(error) = outcome {
            content
                .failed
                .push((page_no, format!("content of page {number}: {error}")));
        }
    }
    content
}

/// Why the raw `/Annots` of a page may hold a printing appearance (T2): a `/TrapNet` or
/// `/PrinterMark` entry, or a list or entry that cannot be read. `None`: none of them.
fn raw_printing(doc: &Document, page: &Dict) -> Option<String> {
    let list = got(doc, page.get(b"Annots"));
    let items = match (&list, list.object()) {
        (Got::Missing, _) => return None,
        (Got::Broken(reason), _) => return Some(reason.clone()),
        (_, Some(Object::Array(items))) => items,
        _ => return None,
    };
    for item in items {
        let annot = got(doc, Some(item));
        if let Got::Broken(reason) = &annot {
            return Some(reason.clone());
        }
        let Some(dict) = annot.dict() else { continue };
        let subtype = got(doc, dict.get(b"Subtype"));
        if let Got::Broken(reason) = &subtype {
            return Some(reason.clone());
        }
        if let Some(Object::Name(name)) = subtype.object() {
            let name = name.as_bytes();
            if name == b"TrapNet" || name == b"PrinterMark" {
                return Some(format!("/{} present", String::from_utf8_lossy(name)));
            }
        }
    }
    None
}

/// Receiver of one page run.
struct Receiver<'c> {
    page: u32,
    /// The old parts: non-printing scopes run for streams and fonts, not colour (T2).
    all: bool,
    /// Printing class of each open scope.
    scopes: Vec<bool>,
    /// Each open scope is an annotation appearance or inside one.
    annots: Vec<bool>,
    /// `q` nesting now, and the deepest on this page.
    depth: usize,
    deepest: usize,
    /// Largest code shown with a Type0 font.
    cid: u32,
    /// `depth` at each scope entry: a scope's unbalanced `q` end with it.
    saved: Vec<usize>,
    /// Type 3 glyph of each open scope (font object, code), for `d0`/`d1`.
    glyphs: Vec<Option<(ObjId, u32)>>,
    /// Index in `uses` of each (page, space address, painted, overprint).
    seen: &'c mut BTreeMap<(u32, usize, Painted, Option<u8>), usize>,
    content: &'c mut Content,
}

impl Receiver<'_> {
    fn printing(&self) -> bool {
        self.scopes.last().copied().unwrap_or(true)
    }

    fn in_annotation(&self) -> bool {
        self.annots.last().copied().unwrap_or(false)
    }

    fn add(&mut self, space: &Arc<ColorSpace>, painted: Painted, overprint: Option<u8>) {
        self.add_with(space.as_ref(), || space.clone(), painted, overprint);
    }

    /// One use per (page, space object, painted, overprint): the key is the address of the
    /// space the interpreter holds for the run; the first use keeps a copy.
    fn add_with(
        &mut self,
        space: &ColorSpace,
        own: impl FnOnce() -> Arc<ColorSpace>,
        painted: Painted,
        overprint: Option<u8>,
    ) {
        let key = (
            self.page,
            std::ptr::from_ref(space) as usize,
            painted,
            overprint,
        );
        let annotation = self.in_annotation();
        match self.seen.get(&key) {
            Some(&at) => {
                if !annotation && let Some(found) = self.content.uses.get_mut(at) {
                    found.annotation = false;
                }
            }
            None => {
                self.seen.insert(key, self.content.uses.len());
                self.content.uses.push(Use {
                    page: self.page,
                    space: own(),
                    painted,
                    overprint,
                    annotation,
                });
            }
        }
    }
}

impl Receiver<'_> {
    /// A text show: its font, codes and rendering mode (decision C2). The Helvetica drawn for a
    /// `Tf` whose name is not found is a repair of the rendering, no font of the document: no
    /// font rule sees it.
    fn text(&mut self, font: &Arc<Font>, glyphs: &[ifpdf_content::Glyph], render: u8) {
        if font.stands_in() {
            return;
        }
        let id = font.value.id();
        let key = (
            id,
            if id.is_some() {
                0
            } else {
                Arc::as_ptr(font) as usize
            },
        );
        let fonts = &mut self.content.fonts;
        let at = *self.content.font_at.entry(key).or_insert_with(|| {
            fonts.push(TextFont {
                font: font.clone(),
                page: self.page,
                shown: false,
                codes: BTreeSet::new(),
            });
            fonts.len() - 1
        });
        let Some(entry) = fonts.get_mut(at) else {
            return;
        };
        entry.shown |= render != 3;
        for glyph in glyphs {
            if entry.codes.len() >= CODES {
                break;
            }
            entry.codes.insert(glyph.code);
        }
    }
}

impl Sink for Receiver<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn enter(&mut self, scope: &Scope<'_>) -> ifpdf_content::Flow {
        let printing = match scope {
            Scope::Annotation { annotation, .. } => {
                let subtype = annotation.subtype.as_bytes();
                subtype == b"TrapNet" || subtype == b"PrinterMark"
            }
            _ => self.printing(),
        };
        self.scopes.push(printing);
        let annotation = self.in_annotation() || matches!(scope, Scope::Annotation { .. });
        self.annots.push(annotation);
        self.saved.push(self.depth);
        self.glyphs.push(match scope {
            Scope::Glyph { font, code, .. } => font.id().map(|id| (id, *code)),
            _ => None,
        });
        if !printing {
            return if self.all {
                ifpdf_content::Flow::Continue
            } else {
                ifpdf_content::Flow::Skip
            };
        }
        let group = match scope {
            // The `/CS` of a soft-mask group is a use too (15930-7 §6.20).
            Scope::Page { group } | Scope::Form { group, .. } | Scope::SoftMask { group, .. } => {
                *group
            }
            _ => None,
        };
        if let Some(group) = group {
            for space in [&group.space, &group.color_space].into_iter().flatten() {
                self.add(space, Painted::Group, None);
            }
        }
        ifpdf_content::Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.scopes.pop();
        self.annots.pop();
        self.glyphs.pop();
        if let Some(depth) = self.saved.pop() {
            self.depth = depth;
        }
    }

    fn operator(&mut self, op: &Operator<'_>) -> ifpdf_content::Flow {
        if !self.printing() {
            if self.all
                && let StreamRef::Object(id) = op.span.from.stream
            {
                self.content.streams.entry(id).or_insert(self.page);
            }
            return ifpdf_content::Flow::Continue;
        }
        if let StreamRef::Object(id) = op.span.from.stream {
            self.content.streams.entry(id).or_insert(self.page);
        }
        match op.name {
            b"q" => {
                self.depth += 1;
                self.deepest = self.deepest.max(self.depth);
            }
            b"Q" => self.depth = self.depth.saturating_sub(1),
            b"rg" | b"RG" => {
                self.content.rgb_operators.insert(self.page);
            }
            b"d0" | b"d1" => {
                let wx = match op.operands.first() {
                    Some(Object::Int(value)) => Some(*value as f64),
                    Some(Object::Real(real)) => Some(real.value()),
                    _ => None,
                };
                if let (Some(Some(key)), Some(wx)) = (self.glyphs.last(), wx) {
                    self.content.type3.entry(*key).or_insert(wx);
                }
            }
            _ => {}
        }
        ifpdf_content::Flow::Continue
    }

    /// `/Default*` found in the resources of a printing stream (T24): the interpreter looks
    /// them up in the stream's own resources (ISO 32000-2 §8.6.5.6).
    fn lookup(&mut self, lookup: &Lookup<'_>) {
        if lookup.category != Category::ColorSpace || !self.printing() {
            return;
        }
        let key = match lookup.name {
            b"DefaultGray" => "DefaultGray",
            b"DefaultRGB" => "DefaultRGB",
            b"DefaultCMYK" => "DefaultCMYK",
            _ => return,
        };
        let Some((value, _)) = lookup.found else {
            return;
        };
        let annotation = self.in_annotation();
        if self
            .content
            .defaults_seen
            .insert((self.page, key, value.holder()))
        {
            self.content.defaults.push(DefaultSpace {
                page: self.page,
                key,
                value: value.clone(),
                annotation,
            });
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> ifpdf_content::Flow {
        if !self.printing() {
            // The old parts: fonts of non-printing text count (T22), colour does not (T2).
            if self.all
                && let PaintKind::Text { font, glyphs } = &paint.kind
            {
                self.text(font, glyphs, paint.state.text.render);
            }
            return ifpdf_content::Flow::Continue;
        }
        let state = paint.state;
        let over = |on: bool| on.then_some(state.overprint.mode);
        let fill = over(state.overprint.fill);
        let stroke = over(state.overprint.stroke);
        match &paint.kind {
            PaintKind::Path {
                fill: filled,
                stroke: stroked,
                ..
            } => {
                if filled.is_some() {
                    self.add(&state.fill.space, Painted::Fill, fill);
                }
                if *stroked {
                    self.add(&state.stroke.space, Painted::Stroke, stroke);
                }
            }
            PaintKind::Text { font, glyphs } => {
                if font.kind == ifpdf_content::FontKind::Type0 {
                    let top = glyphs.iter().map(|g| g.code).max().unwrap_or(0);
                    self.cid = self.cid.max(top);
                }
                let render = state.text.render;
                self.text(font, glyphs, render);
                if matches!(render, 0 | 2 | 4 | 6) {
                    self.add(&state.fill.space, Painted::Fill, fill);
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    self.add(&state.stroke.space, Painted::Stroke, stroke);
                }
            }
            PaintKind::Image(image) => {
                // A soft mask of an image is not colour (T40): only the image space, or
                // the fill space of a stencil mask.
                if image.masks.stencil {
                    self.add(&state.fill.space, Painted::Fill, fill);
                } else if let Some(space) = &image.space {
                    self.add(space, Painted::Image, fill);
                } else if image.filters.iter().any(|f| f.as_bytes() == b"JPXDecode")
                    && let ifpdf_content::Src::Value(value) = &image.dict
                    && let Some(id) = value.id()
                {
                    self.content.jpx.entry(id).or_insert(self.page);
                }
            }
            PaintKind::Shading { space, .. } => {
                self.add_with(space, || Arc::new((*space).clone()), Painted::Shading, fill);
            }
        }
        ifpdf_content::Flow::Continue
    }
}

/// Old parts (T2, DD8): `unchecked` of `rule`, a rule over all objects, for every page whose
/// annotations cannot be read and every appearance not run. Empty in X-4.
pub(crate) fn unrun(content: &Content, rule: &'static str, out: &mut Collector) {
    for (page, reason, cause) in &content.unrun {
        out.unchecked(rule, format!("page {page}: {reason}"), *cause);
    }
}
