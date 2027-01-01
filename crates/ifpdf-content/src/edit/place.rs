//! Isolation of the original page content by the scanner: a plan without an edit ([`plan_pages`])
//! and the edit [`isolate`]. Overlay above and below the page is a product (`pdfe-overlay`): the
//! plan and the write helpers ([`check_pages`], [`part`], [`spread`], [`PREFIX`], [`LEAD`]) are
//! open to it, the same ones that [`isolate`] calls, so that the object numbers and the warnings
//! do not diverge.
use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;
use std::sync::Arc;

use ifpdf_model::{
    Bytes, Dict, Document, EditOptions, Error, ErrorKind, Name, ObjId, PageEdit, Put, StreamData,
    Warning,
};

use super::names::Taken;
use super::scan::Scan;
use super::{Budget, Held};

/// Page isolation: whether the `q` prefix is set, the bytes of the tail.
#[derive(Clone, Debug, PartialEq)]
pub struct Isolated {
    pub page: usize,
    pub prefix: bool,
    pub tail: Vec<u8>,
    pub warnings: Vec<Warning>,
}

/// The isolation plan of a page of a call without an edit ([`plan_pages`]): whether the
/// prefix [`PREFIX`] is needed, the tail (without [`LEAD`]), the `edit.isolate` warnings and
/// the taken `/XObject` names of the page.
#[derive(Clone, Debug, PartialEq)]
pub struct PagePlan {
    /// The page number (from 1).
    pub page: usize,
    /// The page object.
    pub id: ObjId,
    pub prefix: bool,
    pub tail: Vec<u8>,
    pub warnings: Vec<Warning>,
    /// The content ends with operands without an operator: the first operator after it gets them.
    pub operands: bool,
    /// The taken `/XObject` names (as in [`super::taken_names`]); empty if they were not asked for.
    /// Pages of a call with equal names share one set.
    pub taken: Arc<BTreeSet<Name>>,
}

/// The isolation prefix and the constant strings (R1, R11).
pub const PREFIX: &[u8] = b"q\n";

/// The start of the tail and the parts of the form call: the original last part may end with a
/// comment without an end-of-line (ISO 32000-2, 7.2.4: a comment runs to the end of the line), and a reader may
/// join the parts without a separator (Table 30: the parts are one stream); LF closes the comment
/// and separates the token.
pub const LEAD: &[u8] = b"\n";

fn argument(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Argument, message)
}

fn unsupported(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Unsupported,
        message: message.into(),
        object,
        offset: None,
    }
}

fn warning(code: &'static str, object: Option<ObjId>, text: String) -> Warning {
    Warning {
        code,
        text,
        object,
        offset: None,
    }
}

/// The page numbers of a call: non-empty, without repeats, in range.
pub fn check_pages(doc: &Document, pages: &[usize]) -> Result<(), Error> {
    if pages.is_empty() {
        return Err(argument("empty list of pages"));
    }
    let mut seen = BTreeSet::new();
    for &page in pages {
        if page == 0 || page > doc.page_count() {
            return Err(argument(format!(
                "page number {page} is outside 1..={}",
                doc.page_count()
            )));
        }
        if !seen.insert(page) {
            return Err(argument(format!("page {page} appears in the list twice")));
        }
    }
    Ok(())
}

/// The isolation plan of a page by the scanner (R11): a prefix, a tail, the warnings; a refusal is
/// an extra `Q`, `BMC`/`BDC` without `EMC`, a truncated token or an image at the end.
struct Plan {
    prefix: bool,
    tail: Vec<u8>,
    warnings: Vec<Warning>,
}

/// The tail and the warnings are charged to `held` before they are built.
fn plan(scan: &Scan, page: usize, id: ObjId, held: &mut Held) -> Result<Plan, Error> {
    if scan.lowest < 0 {
        return Err(unsupported(
            Some(id),
            format!(
                "the content of page {page} has an extra Q (class G): its repair is not supported yet"
            ),
        ));
    }
    if scan.marks > 0 {
        return Err(unsupported(
            Some(id),
            format!(
                "the content of page {page} ends with BMC/BDC without EMC: the overlay would land in the sequence, closing it changes the visibility (§14.6.1)"
            ),
        ));
    }
    if scan.broken {
        return Err(unsupported(
            Some(id),
            format!("the content of page {page} ends with a truncated token or an image"),
        ));
    }
    let prefix = scan.touches;
    let closing: [(&[u8], usize); 4] = [
        (b"n\n", usize::from(scan.path)),
        (b"ET\n", usize::from(scan.text)),
        (b"Q\n", scan.depth),
        (b"Q\n", usize::from(prefix)),
    ];
    let length = closing.iter().fold(0usize, |sum, (operator, count)| {
        sum.saturating_add(operator.len().saturating_mul(*count))
    });
    held.charge(length, Some(id))?;
    let mut tail = Vec::with_capacity(length);
    for (operator, count) in closing {
        for _ in 0..count {
            tail.extend_from_slice(operator);
        }
    }
    let mut open = Vec::new();
    if scan.text {
        open.push("BT".to_string());
    }
    if scan.depth > 0 {
        open.push(format!("q × {}", scan.depth));
    }
    let mut warnings = Vec::new();
    if !open.is_empty() {
        let text = format!(
            "the content of page {page} ends with an unclosed {}: closed before the overlay (class A)",
            open.join(" and ")
        );
        held.charge(size_of::<Warning>().saturating_add(text.len()), Some(id))?;
        warnings.push(warning("edit.isolate", Some(id), text));
    }
    Ok(Plan {
        prefix,
        tail,
        warnings,
    })
}

/// The isolation plan of the pages `pages` without an edit: `isolate` is isolation by the scanner
/// (otherwise there is no prefix and no tail), `taken` is the taken `/XObject` names (otherwise
/// empty). One walk over the taken names per call: the stream cache is per call, the decompression
/// budget is per page and shared by the isolation scanner and the taken names. The numbers are
/// checked by [`check_pages`] first; out of range is `edit.argument`, a page that cannot be read
/// gives its error, a refusal of the plan is `Unsupported`.
///
///
/// What the plans of the call keep together (the tails, the sets of names, the lists and passes of
/// the walk) is at most `Limits::held` bytes, beyond that `Limit`.
pub fn plan_pages(
    doc: &Document,
    pages: &[usize],
    isolate: bool,
    taken: bool,
) -> Result<Vec<PagePlan>, Error> {
    plans(&mut Taken::new(doc, pages, taken)?, pages, isolate, taken)
}

/// [`plan_pages`] by the walk `names` of the call: what it keeps, the lookup steps and the re-reads
/// are those of all the plans made by this walk.
pub(crate) fn plans(
    names: &mut Taken<'_>,
    pages: &[usize],
    isolate: bool,
    taken: bool,
) -> Result<Vec<PagePlan>, Error> {
    let doc = names.doc;
    let limits = names.limits;
    let size = size_of::<PagePlan>().saturating_mul(pages.len());
    names.held().charge(size, None)?;
    let mut out = Vec::with_capacity(pages.len());
    for &number in pages {
        let mut budget = Budget::new(limits.decoded);
        let page = doc
            .page(number)
            .ok_or_else(|| argument(format!("page number {number} is outside the range")))??;
        let Some(id) = page.id() else {
            return Err(unsupported(
                None,
                format!(
                    "dictionary of page {number} is direct in /Kids: the edit is not supported"
                ),
            ));
        };
        let pass = if isolate {
            Some(names.content(&page, &mut budget)?)
        } else {
            None
        };
        let scan = pass.as_ref().map(|pass| &*pass.scan);
        let plan = match scan {
            Some(scan) => self::plan(scan, number, id, names.held())?,
            None => Plan {
                prefix: false,
                tail: Vec::new(),
                warnings: Vec::new(),
            },
        };
        let taken = if taken {
            let found = names.page(&page, pass.as_ref(), &mut budget)?;
            names.forms(found, Some(id))?
        } else {
            Arc::default()
        };
        out.push(PagePlan {
            page: number,
            id,
            prefix: plan.prefix,
            tail: plan.tail,
            warnings: plan.warnings,
            operands: scan.is_some_and(|scan| scan.operands),
            taken,
        });
    }
    Ok(out)
}

/// A content part: the same byte content in one call is one object.
pub fn part(
    edit: &mut PageEdit<'_>,
    parts: &mut BTreeMap<Vec<u8>, ObjId>,
    bytes: Vec<u8>,
) -> Result<ObjId, Error> {
    if let Some(id) = parts.get(&bytes) {
        return Ok(*id);
    }
    let id = edit.batch().add(Put::Stream {
        dict: Dict::default(),
        data: StreamData::Plain(Bytes::from(bytes.clone())),
    })?;
    parts.insert(bytes, id);
    Ok(id)
}

/// The `touch_contents` warnings go to the page with the same object, the others to the first.
pub fn spread(warnings: Vec<Warning>, ids: &[ObjId], each: &mut [Vec<Warning>]) {
    for warning in warnings {
        let index = warning
            .object
            .and_then(|object| ids.iter().position(|id| *id == object))
            .unwrap_or(0);
        if let Some(slot) = each.get_mut(index) {
            slot.push(warning);
        }
    }
}

/// Isolation of the original page content (R11) without an overlay: the `q` prefix at the start of
/// `/Contents` and the tail as a separate part at the end (with LF at the start, [`LEAD`]); a page
/// with no need gets nothing.
pub fn isolate(
    doc: &mut Document,
    pages: &[usize],
    options: &EditOptions,
) -> Result<Vec<Isolated>, Error> {
    check_pages(doc, pages)?;
    let before = plan_pages(doc, pages, true, false)?;
    let ids: Vec<ObjId> = before.iter().map(|page| page.id).collect();
    doc.edit_pages(|edit| {
        let mut parts = BTreeMap::new();
        let mut changed = Vec::new();
        let mut out = Vec::with_capacity(before.len());
        for page in before {
            if page.prefix || !page.tail.is_empty() {
                let mut list = Vec::new();
                if page.prefix {
                    list.push(part(edit, &mut parts, PREFIX.to_vec())?);
                }
                list.extend(edit.contents(page.page)?);
                if !page.tail.is_empty() {
                    let mut tail = LEAD.to_vec();
                    tail.extend_from_slice(&page.tail);
                    list.push(part(edit, &mut parts, tail)?);
                }
                edit.set_contents(page.page, &list)?;
                changed.push(page.page);
            }
            out.push(Isolated {
                page: page.page,
                prefix: page.prefix,
                tail: page.tail,
                warnings: page.warnings,
            });
        }
        let touched = edit.touch_contents(&changed, &[], options)?;
        let mut each: Vec<Vec<Warning>> = vec![Vec::new(); out.len()];
        spread(touched.warnings, &ids, &mut each);
        for (isolated, extra) in out.iter_mut().zip(each) {
            isolated.warnings.extend(extra);
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Document, ErrorKind};

    use super::super::files::{document, least, stream};
    use super::super::names::Taken;
    use super::{PagePlan, plans};

    fn planned(doc: &Document, pages: &[usize], held: usize) -> Result<Vec<PagePlan>, ErrorKind> {
        let limits = crate::Limits {
            held,
            ..super::super::limits(doc)
        };
        Taken::within(doc, pages, true, limits)
            .and_then(|mut names| plans(&mut names, pages, true, true))
            .map_err(|error| error.kind)
    }

    /// T1: the plans of a call are kept together, so they share one budget: the least budget that
    /// passes grows by at least one tail per page.
    #[test]
    fn plans_of_all_pages_share_one_budget() {
        let doc = document(
            &[stream("", &"q ".repeat(1_000))],
            &vec!["/Contents 3 0 R".to_string(); 3],
        );
        let need =
            |doc: &Document, pages: &[usize]| least(|held| planned(doc, pages, held).is_ok());
        let tail = planned(&doc, &[1], crate::Limits::default().held).unwrap()[0]
            .tail
            .len();
        assert_eq!(tail, 2_000);
        let (one, three) = (need(&doc, &[1]), need(&doc, &[1, 2, 3]));
        assert!(three - one >= 2 * tail, "{one} {three}");
        assert_eq!(
            planned(&doc, &[1, 2, 3], three - 1).map(|_| ()),
            Err(ErrorKind::Limit)
        );
        // An honest long document: one open `q` and a `/Resources` object per page with ten shared
        // Type 3 fonts of 100 glyphs; 20,000 such pages stay within the budget.
        let glyphs: String = (0..100).map(|k| format!("/g{k} 4 0 R ")).collect();
        let font = format!("<< /Type /Font /Subtype /Type3 /CharProcs << {glyphs} >> >>");
        let fonts: String = (0..10).map(|k| format!("/T{k} {} 0 R ", 8 + k)).collect();
        let mut objects = vec![stream("", "q"), stream("", "")];
        objects.extend(vec![format!("<< /Font << {fonts} >> >>"); 3]);
        objects.extend(vec![font; 10]);
        let pages: Vec<String> = (0..3)
            .map(|k| format!("/Contents 3 0 R /Resources {} 0 R", 5 + k))
            .collect();
        let doc = document(&objects, &pages);
        let page = (need(&doc, &[1, 2, 3]) - need(&doc, &[1])).div_ceil(2);
        assert!(page * 20_000 < crate::Limits::default().held, "{page}");
    }
}
