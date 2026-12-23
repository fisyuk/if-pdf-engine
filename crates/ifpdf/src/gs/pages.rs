//! The choice of the input pages: `-dFirstPage`, `-dLastPage`, `-sPageList` (`Use.html`;
//! measurements §2 E, §3 C, part P1, Table E).
//!
//! `-sPageList` is read by the walk gs 10.08.0 does:
//!
//!
//!
//! - An item is a range `a`, `a-b` or `a-` walked with step 1, or `even:R` / `odd:R` walked with
//!   step 2 from the start whatever its parity (`even:1-4` is 1, 3: `s1126_parity`); `even` and
//!   `odd` alone are `even:2-` and `odd:1-` (`s1126_short`). A number is decimal digits with an
//!   optional leading `+` (`s1126_plus`), 1 to 2147483647.
//! - Refused (`pages.list`): a written range with a > b; an item whose start is not above the
//!   written end of the item before it (`even:1-4,4`: `s1126_order`); any item after an open one
//!   (`s1126_open`); a leading `-`, `0`, a non-number, an empty item; a number above 2147483647
//!   (D4: gs reads numbers modulo 2^32, `s1126_more`; the engine does not repeat the wrap).
//! - An open end is the page count, under a parity the last page of that parity (0 for `even` on
//!   one page). An open item whose start is past its end walks down to it (`5-` on three pages is
//!   5, 4, 3: `s1126_more`), so the last item may repeat or precede an earlier page (`2,3-` on two
//!   pages draws 2, 2: `s1126_back`, `s1126_down`).
//! - A walked number in 1…count is a page, in walk order; any other is a page past the count (D2):
//!   counted, the first kept, never visited one by one.
//!
//! `nullpage` (and `-dNODISPLAY`) walks a list the other devices refuse ([`select_nullpage`]): no
//! rule between items (`6,2` is 6, then 2; an item after an open range is walked); a written range
//! whose start is above its end is walked down by its step (`3-1` is 3, 2, 1; `even:6-2` is 6, 4,
//! 2); a whole item that is the number 0 or a word with no digit (`0`, `x`) is the number 0, a page
//! past the count. A leading `-`, an empty item, a number above 2147483647, a range or parity item
//! with an end 0 or not a number, and a word mixing digits and others stay refused there.
//!

use crate::CliError;

/// The pages of an input and the listed numbers that are not pages of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// The pages to draw, in drawing order; a page may repeat.
    pub pages: Vec<u32>,
    /// How many walked numbers are not in 1…count (`-sPageList` only).
    pub past: u64,
    /// The first of them in walk order.
    pub first_past: Option<u64>,
}

/// The pages of an input by its keys; `count` is the number of pages of the document. No pages —
/// nothing to do (`FirstPage > LastPage`, `FirstPage` greater than the number of pages, every
/// listed number past the count).
pub fn select(
    first: Option<i64>,
    last: Option<i64>,
    list: Option<&str>,
    count: u32,
) -> Result<Selection, CliError> {
    select_in(first, last, list, count, false)
}

/// [`select`] for the `nullpage` device: `-sPageList` by [`page_list_nullpage`].
pub fn select_nullpage(
    first: Option<i64>,
    last: Option<i64>,
    list: Option<&str>,
    count: u32,
) -> Result<Selection, CliError> {
    select_in(first, last, list, count, true)
}

/// [`select`], with the list walked in the `nullpage` mode if `nullpage`.
fn select_in(
    first: Option<i64>,
    last: Option<i64>,
    list: Option<&str>,
    count: u32,
    nullpage: bool,
) -> Result<Selection, CliError> {
    if let Some(list) = list {
        return walk_list(list, count, nullpage);
    }
    let first = first.unwrap_or(1).max(1);
    // `LastPage` past the end of the document is cut silently, as in gs (§3 C).
    let last = last.unwrap_or(i64::from(count)).min(i64::from(count));
    let pages = if first > last {
        Vec::new()
    } else {
        (first..=last)
            .filter_map(|p| u32::try_from(p).ok())
            .collect()
    };
    Ok(Selection {
        pages,
        ..Selection::default()
    })
}

/// The largest page number a list may name: gs reads a number modulo 2^32 as signed (D4).
const MAX_NUMBER: i64 = 2_147_483_647;

/// `PageList`: comma-separated items walked as gs walks them (module doc). A refused list is
/// `pages.list` (gs: 'Bad PageList', 255); numbers past the page count are counted in
/// [`Selection::past`], the caller decides between a warning and an error (D2, D3).
pub fn page_list(list: &str, count: u32) -> Result<Selection, CliError> {
    walk_list(list, count, false)
}

/// [`page_list`] as gs `nullpage` walks it (module doc): no order between items, a decreasing
/// written range walked down, a whole item `0` or a word with no digit the number 0.
pub fn page_list_nullpage(list: &str, count: u32) -> Result<Selection, CliError> {
    walk_list(list, count, true)
}

/// The walk of [`page_list`], in the `nullpage` mode of [`page_list_nullpage`] if `nullpage`.
fn walk_list(list: &str, count: u32, nullpage: bool) -> Result<Selection, CliError> {
    let bad = |why: &str| CliError::new("pages.list", format!("-sPageList={list}: {why}"));
    let number = |s: &str| -> Result<i64, CliError> {
        let digits = s.strip_prefix('+').unwrap_or(s);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad("not a page range"));
        }
        // Leading zeros carry no value: the length alone does not decide the size.
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() {
            return Err(bad("not a page range"));
        }
        match digits.parse::<i64>() {
            Ok(n) if n <= MAX_NUMBER => Ok(n),
            _ => Err(bad("a page number above 2147483647")),
        }
    };
    let count = i64::from(count);
    let mut selection = Selection::default();
    // The written end of the item before; `None` after an open item, which ends the list.
    let mut before: Option<Option<i64>> = None;
    for item in list.split(',') {
        let (parity, range) = match item.split_once(':') {
            Some((p @ ("even" | "odd"), r)) => (Some(p == "even"), r),
            None if matches!(item, "even" | "odd") => (Some(item == "even"), ""),
            _ => (None, item),
        };
        // `nullpage` reads a whole item `0` or a word with no digit as the number 0, a page
        // past the count.
        if nullpage && parity.is_none() && zero_item(range) {
            skip(&mut selection, 0, 1);
            continue;
        }
        // Start and written end; `None` — an open end.
        let (start, end) = match (parity, range.split_once('-')) {
            (Some(even), _) if range.is_empty() => (if even { 2 } else { 1 }, None),
            (_, Some(("", _))) => return Err(bad("reverse ranges are not supported")),
            (_, Some((a, ""))) => (number(a)?, None),
            (_, Some((a, b))) => (number(a)?, Some(number(b)?)),
            (_, None) => {
                let n = number(range)?;
                (n, Some(n))
            }
        };
        match before {
            _ if nullpage => {}
            Some(None) => return Err(bad("an item after an open range")),
            Some(Some(prev)) if start <= prev => {
                return Err(bad("pages must be in increasing order"));
            }
            _ => {}
        }
        // `nullpage` walks a decreasing written range down.
        if !nullpage && end.is_some_and(|end| start > end) {
            return Err(bad("pages must be in increasing order"));
        }
        before = Some(end);
        let step = if parity.is_some() { 2 } else { 1 };
        let end = match (end, parity) {
            (Some(end), _) => end,
            (None, None) => count,
            // The last page of the keyword's parity, whatever the parity of the start.
            (None, Some(even)) => {
                if (count % 2 == 0) == even {
                    count
                } else {
                    count - 1
                }
            }
        };
        walk(start, end, step, count, &mut selection);
    }
    Ok(selection)
}

/// Whether the whole item `item` (no `-`, no parity) is the number 0 to `nullpage`: a number of
/// zeros, or a word with no digit. An empty item is not.
fn zero_item(item: &str) -> bool {
    let digits = item.strip_prefix('+').unwrap_or(item);
    let number_zero = !digits.is_empty() && digits.bytes().all(|b| b == b'0');
    let word = !item.is_empty() && !item.contains('-') && !item.bytes().any(|b| b.is_ascii_digit());
    number_zero || word
}

/// Walk from `start` by `step` to `end`: upwards when `start <= end`, else downwards (an open
/// item, or a decreasing written range on `nullpage`). Only numbers in 0…`count` are visited one by one; the numbers above `count` are counted.
fn walk(start: i64, end: i64, step: i64, count: i64, selection: &mut Selection) {
    if start <= end {
        let mut n = start;
        while n <= end && n <= count {
            selection.pages.push(u32::try_from(n).unwrap_or(u32::MAX));
            n += step;
        }
        if n <= end {
            skip(selection, n, (end - n) / step + 1);
        }
        return;
    }
    // Downwards: first the numbers above the count, then the ones from it down to the end.
    let mut n = start;
    if n > count {
        let above = (n - count - 1) / step + 1;
        skip(selection, n, above);
        n -= above * step;
    }
    while n >= end {
        if n >= 1 {
            selection.pages.push(u32::try_from(n).unwrap_or(u32::MAX));
        } else {
            skip(selection, n, 1);
        }
        n -= step;
    }
}

/// `k` walked numbers past the count, the first of them `n`.
fn skip(selection: &mut Selection, n: i64, k: i64) {
    selection.past = selection.past.saturating_add(u64::try_from(k).unwrap_or(0));
    selection
        .first_past
        .get_or_insert(u64::try_from(n).unwrap_or(0));
}
