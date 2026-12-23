//! Isolation of the original page content by the scanner: a plan without an edit ([`plan_pages`])
//! and the edit [`isolate`]. Overlay above and below the page is a product (`pdfe-overlay`): the
//! plan and the write helpers ([`check_pages`], [`part`], [`spread`], [`PREFIX`], [`LEAD`]) are
//! open to it, the same ones that [`isolate`] calls, so that the object numbers and the warnings
//! do not diverge.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{
    Bytes, Category, Dict, Document, EditOptions, Error, ErrorKind, Name, ObjId, PageEdit, Put,
    StreamData, Warning,
};

use super::Budget;
use super::names::Taken;
use super::scan::Scan;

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
    pub taken: BTreeSet<Name>,
}

/// The isolation prefix and the constant strings (R1, R11).
pub const PREFIX: &[u8] = b"q\n";

/// The start of the tail and the parts of the form call: the original last part may end with a
/// comment without an end-of-line (§7.2.3: a comment runs to the end of the line), and a reader may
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

fn plan(scan: &Scan, page: usize, id: ObjId) -> Result<Plan, Error> {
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
    let mut tail = Vec::new();
    let mut open = Vec::new();
    if scan.path {
        tail.extend_from_slice(b"n\n");
    }
    if scan.text {
        tail.extend_from_slice(b"ET\n");
        open.push("BT".to_string());
    }
    for _ in 0..scan.depth {
        tail.extend_from_slice(b"Q\n");
    }
    if scan.depth > 0 {
        open.push(format!("q × {}", scan.depth));
    }
    if prefix {
        tail.extend_from_slice(b"Q\n");
    }
    let mut warnings = Vec::new();
    if !open.is_empty() {
        warnings.push(warning(
            "edit.isolate",
            Some(id),
            format!(
                "the content of page {page} ends with an unclosed {}: closed before the overlay (class A)",
                open.join(" and ")
            ),
        ));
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
pub fn plan_pages(
    doc: &Document,
    pages: &[usize],
    isolate: bool,
    taken: bool,
) -> Result<Vec<PagePlan>, Error> {
    let mut names = Taken::new(doc, pages)?;
    let limits = names.limits;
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
        let scan = if isolate {
            Some(names.content(&page, &mut budget)?)
        } else {
            None
        };
        let plan = match &scan {
            Some(scan) => self::plan(scan, number, id)?,
            None => Plan {
                prefix: false,
                tail: Vec::new(),
                warnings: Vec::new(),
            },
        };
        let taken = if taken {
            names
                .page(&page, scan.as_ref(), &mut budget)?
                .into_iter()
                .filter(|(category, _)| *category == Category::XObject)
                .map(|(_, name)| name)
                .collect()
        } else {
            BTreeSet::new()
        };
        out.push(PagePlan {
            page: number,
            id,
            prefix: plan.prefix,
            tail: plan.tail,
            warnings: plan.warnings,
            operands: scan.as_ref().is_some_and(|scan| scan.operands),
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
    doc.edit_pages(|edit| {
        let mut parts = BTreeMap::new();
        let mut changed = Vec::new();
        let mut out = Vec::with_capacity(before.len());
        for page in &before {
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
                tail: page.tail.clone(),
                warnings: page.warnings.clone(),
            });
        }
        let touched = edit.touch_contents(&changed, &[], options)?;
        let ids: Vec<ObjId> = before.iter().map(|page| page.id).collect();
        let mut each: Vec<Vec<Warning>> = vec![Vec::new(); out.len()];
        spread(touched.warnings, &ids, &mut each);
        for (isolated, extra) in out.iter_mut().zip(each) {
            isolated.warnings.extend(extra);
        }
        Ok(out)
    })
}
