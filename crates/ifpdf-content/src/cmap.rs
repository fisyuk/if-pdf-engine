//! Type0 CMap: the predefined CMaps from the Adobe `cmap-resources` blob (release 20171205, with
//! which the gs 10.08.0 tables matched entirely) and CMap streams share one parser.
//!
//!
//! The division of a string into codes follows ISO 32000-1 §9.7.6.2 (a match with a codespace range
//! is byte by byte) and §9.7.6.3 (an invalid code: a is the length of the shortest range, b is the
//! longest partial match, on a tie the shortest range; a code with no mapping is a notdef entry,
//! otherwise CID 0). Where the standard is silent, as gs does (measurement 2.1): a later entry wins
//! over an earlier one; a range `lo…hi` is a rectangle (each byte within its own limits, the CID is
//! the number in the rectangle, the last byte fastest); `/WMode` comes from the body of the CMap
//! and is not inherited from `usecmap`. gs reads codes longer than 4 bytes (a violation of
//! §9.7.6.2); we read up to 8 bytes the same way, with a note; for longer ones the entry is
//! dropped.
//!
//! A CMap stream that breaks the rules of ISO 32000-2 9.7.5.4 is read as gs reads it, with a
//! `pdf.gs_repair` note: the sections closed before it breaks off stay, a name drops the record it
//! stands in, `bfchar` and `bfrange` entries with 2-byte destinations are CID entries, and without
//! a codespace range the entries give the code lengths. What stays unreadable is a [`CMapFault`].
//!
//!
//! The index of entries is sorted pieces without overlaps, searched by bisection (R13); a range is
//! stored as a range. The base of `usecmap` is a shared `Arc`.
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};

use ifpdf_model::{Error, ErrorKind, ObjId, Object, Value, Warning};

use crate::run::quoted;

/// Longest code length, in bytes (gs reads longer ones too; the standard allows up to 4).
pub(crate) const MAX_CODE: usize = 8;
/// Limit on the number of codespace ranges (the 141 Adobe CMaps have at most 5 with the base).
pub(crate) const MAX_SPACES: usize = 64;
/// Limit on rectangles where more than the last byte changes and which cannot be split into rows
/// (Adobe has 0): CID entries and notdef entries each have their own, over the whole chain of bases
/// (the code lookup goes along the chain).
pub(crate) const MAX_WIDE: usize = 64;
/// Depth of `usecmap` among the predefined CMaps (Adobe has at most 2).
pub(crate) const MAX_DEPTH: usize = 8;
/// Depth of the `/UseCMap` chain of CMap streams: gs reads chains of 40 and 100 streams.
/// [`CMap::hops`] is held to it too, since a code lookup recurses along the chain.
///
pub(crate) const MAX_STREAM_DEPTH: usize = 128;
/// Limit on the CID and notdef entries of one CMap body: Adobe's largest is `UniCNS-UTF8-H`
/// with 18 569 entry lines; the headroom is 56×. The index is built fully before the count in
/// `held`; the limit holds the build memory (~220 MB per 1 million entries).
///
pub const MAX_RECORDS: usize = 1 << 20;
/// Lines of one rectangle that are expanded into one-dimensional pieces.
const SPLIT_ROWS: u64 = 256;
/// Lines of all rectangles of a CMap that are expanded into pieces (beyond that, a linear search).
const SPLIT_BUDGET: u64 = 1 << 16;

/// Blob of the predefined CMaps: brotli of the concatenation of the files; the order and the sums
/// are in `index.txt`.
static BLOB: &[u8] = include_bytes!("../cmaps/cmaps.br");
/// 'name offset length SHA-256' per file.
static INDEX: &str = include_str!("../cmaps/index.txt");

/// What the code of a string gave.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// A valid code with a CID entry.
    Mapped,
    /// A valid code with a notdef entry.
    Notdef,
    /// A valid code with no entries: CID 0.
    Unmapped,
    /// An invalid code (§9.7.6.3): a notdef entry or CID 0.
    Invalid,
    /// An incomplete last code: CID 0, as gs does.
    Partial,
}

/// The code of a string after the CMap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Decoded {
    /// The value of the code (big-endian).
    pub(crate) code: u64,
    /// The length of the code in bytes of the string.
    pub(crate) len: usize,
    pub(crate) cid: u32,
    pub(crate) kind: Kind,
    /// gs may divide or map differently: a code with no entries and an invalid code, except where
    /// the measurement gave the same as the standard.
    pub(crate) gs_differs: bool,
}

/// Why a Type0 font has no CMap of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CMapFaultKind {
    /// The font's `/Encoding`: absent, neither a name nor a stream, or a name outside the
    /// predefined CMaps (ISO 32000-2 9.7.5.2).
    UnknownName,
    /// The body of the font's CMap stream bases itself (`usecmap`) on a name outside the
    /// predefined CMaps (ISO 32000-2 9.7.5.3).
    UnknownBase,
    /// A broken CMap stream that maps no code, neither itself nor through its bases.
    NoMapping,
    /// CMap streams based on one another in a circle.
    Cycle,
    /// A CMap stream broken in another way, or based on one.
    Broken,
    /// Over a limit of the engine.
    Limit,
}

/// A refusal of a Type0 font by its CMap: the kind and the text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CMapFault {
    pub kind: CMapFaultKind,
    pub text: String,
}

impl CMapFault {
    pub(crate) fn new(kind: CMapFaultKind, text: impl Into<String>) -> CMapFault {
        CMapFault {
            kind,
            text: text.into(),
        }
    }

    /// A limit of the engine.
    fn limit(text: impl Into<String>) -> CMapFault {
        CMapFault::new(CMapFaultKind::Limit, text)
    }
}

impl std::fmt::Display for CMapFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// Whether `warning` is a `pdf.gs_repair` note of the CMap of a Type0 font set by `Tf` or loaded
/// (ISO 32000-2 9.7.5): it tells which codes and glyphs the font has, not that an operator was
/// changed or left out, so a converter that refuses a repair inside a text object may let it pass.
/// The note of an ExtGState `/Font` that is not set is not one of them.
pub fn repaired(warning: &ifpdf_model::Warning) -> bool {
    warning.code == "pdf.gs_repair"
        && (warning.text.starts_with("CMap ") || warning.text.starts_with("Tf: "))
        && warning.text.contains("(ISO 32000-2 9.7.5.")
}

/// Codespace range: the length and the limits of each byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Space {
    len: usize,
    lo: [u8; MAX_CODE],
    hi: [u8; MAX_CODE],
}

impl Space {
    /// How many of the first bytes of `bytes` lie within the limits (up to the length of the
    /// range).
    fn prefix(&self, bytes: &[u8]) -> usize {
        bytes
            .iter()
            .take(self.len)
            .zip(self.lo.iter().zip(&self.hi))
            .take_while(|&(&b, (&lo, &hi))| lo <= b && b <= hi)
            .count()
    }
}

/// A rectangle where more than the last byte changes: searched by linear search.
#[derive(Clone, Debug)]
struct Wide {
    seq: u32,
    len: usize,
    /// The code limits as a number (big-endian, `len` bytes): byte `k` has shift `8·(len−1−k)`.
    lo: u64,
    hi: u64,
    cid: u64,
}

impl Wide {
    /// The number of the code in the rectangle.
    fn get(&self, len: usize, code: u64) -> Option<u64> {
        if len != self.len {
            return None;
        }
        let mut index = 0u64;
        let mut shift = 8 * len.min(MAX_CODE);
        while shift > 0 {
            shift -= 8;
            let byte = |v: u64| (v >> shift) & 0xFF;
            let (b, lo, hi) = (byte(code), byte(self.lo), byte(self.hi));
            if b < lo || b > hi {
                return None;
            }
            index = index * (hi - lo + 1) + (b - lo);
        }
        Some(index)
    }
}

/// The CMap entries (CID or notdef) with the rule 'a later one wins'.
#[derive(Clone, Debug, Default)]
struct Table {
    /// The start of a one-dimensional range (the key is the length and the code) and its CID.
    starts: Vec<(u128, u64, u32)>,
    /// Pieces `[first, last]` → the number of the range in `starts`, ascending, without overlaps.
    pieces: Vec<(u128, u128, u32)>,
    wide: Vec<Wide>,
    /// notdef entries: the whole range is one CID (§9.7.6.3), without a shift by the code.
    same: bool,
}

/// Code key: the length in the high bits, the value in the low 64.
fn key(len: usize, code: u64) -> u128 {
    (len as u128) << 64 | u128::from(code)
}

impl Table {
    /// Entries `(seq, len, lo, hi, cid)` in file order.
    fn new(records: Vec<Record>, same: bool) -> Result<Table, String> {
        let mut runs: Vec<(u32, u128, u128, u64)> = Vec::new();
        let mut wide = Vec::new();
        let mut budget = SPLIT_BUDGET;
        for r in records {
            let n = r.len;
            let (Some((&lo_last, lo_head)), Some((&hi_last, hi_head))) = (
                r.lo.get(..n).and_then(<[u8]>::split_last),
                r.hi.get(..n).and_then(<[u8]>::split_last),
            ) else {
                continue;
            };
            let last = n - 1;
            let fixed = lo_head == hi_head;
            let width = u64::from(hi_last - lo_last) + 1;
            let rows: u64 = lo_head
                .iter()
                .zip(hi_head)
                .map(|(&l, &h)| u64::from(h - l) + 1)
                .try_fold(1u64, |acc, v| acc.checked_mul(v))
                .unwrap_or(u64::MAX);
            if fixed || (rows <= SPLIT_ROWS && rows <= budget) {
                if !fixed {
                    budget -= rows;
                }
                // The lines of a rectangle are one-dimensional pieces: line number × width.
                let mut prefix = r.lo;
                for row in 0..rows {
                    let head = value(prefix.get(..last).unwrap_or_default()) << 8;
                    let (a, b) = (head | u64::from(lo_last), head | u64::from(hi_last));
                    let cid = if same { r.cid } else { r.cid + row * width };
                    runs.push((r.seq, key(n, a), key(n, b), cid));
                    // The next prefix: the low byte of the prefix changes fastest.
                    for (p, (&l, &h)) in prefix
                        .iter_mut()
                        .zip(r.lo.iter().zip(&r.hi))
                        .take(last)
                        .rev()
                    {
                        if *p < h {
                            *p += 1;
                            break;
                        }
                        *p = l;
                    }
                }
            } else {
                if wide.len() >= MAX_WIDE {
                    return Err(format!(
                        "more than {MAX_WIDE} CMap ranges that change more than the last byte"
                    ));
                }
                wide.push(Wide {
                    seq: r.seq,
                    len: n,
                    lo: (value(lo_head) << 8) | u64::from(lo_last),
                    hi: (value(hi_head) << 8) | u64::from(hi_last),
                    cid: r.cid,
                });
            }
        }
        // 'A later one wins': from the end, a piece goes to the first one that covers it.
        let mut covered: BTreeMap<u128, u128> = BTreeMap::new();
        let mut starts = Vec::with_capacity(runs.len());
        let mut pieces = Vec::new();
        for &(seq, a, b, cid) in runs.iter().rev() {
            let mut overlap: Vec<(u128, u128)> = Vec::new();
            if let Some((&s, &e)) = covered.range(..a).next_back()
                && e >= a
            {
                overlap.push((s, e));
            }
            overlap.extend(covered.range(a..=b).map(|(&s, &e)| (s, e)));
            let index = starts.len() as u32;
            let mut cursor = a;
            let mut used = false;
            for &(s, e) in &overlap {
                if s > cursor {
                    pieces.push((cursor, s - 1, index));
                    used = true;
                }
                cursor = cursor.max(e.saturating_add(1));
            }
            if cursor <= b {
                pieces.push((cursor, b, index));
                used = true;
            }
            let lo = overlap.first().map_or(a, |&(s, _)| s.min(a));
            let hi = overlap.last().map_or(b, |&(_, e)| e.max(b));
            for (s, _) in &overlap {
                covered.remove(s);
            }
            covered.insert(lo, hi);
            if used {
                starts.push((a, cid, seq));
            }
        }
        pieces.sort_unstable_by_key(|p| p.0);
        Ok(Table {
            starts,
            pieces,
            wide,
            same,
        })
    }

    /// The CID of a code and the number of the entry.
    fn get(&self, len: usize, code: u64) -> Option<(u64, u32)> {
        let k = key(len, code);
        let mut found = None;
        let at = self.pieces.partition_point(|p| p.0 <= k);
        if let Some(&(_, last, index)) = at.checked_sub(1).and_then(|i| self.pieces.get(i))
            && k <= last
            && let Some(&(start, cid, seq)) = self.starts.get(index as usize)
        {
            let shift = if self.same { 0 } else { (k - start) as u64 };
            found = Some((cid + shift, seq));
        }
        for w in &self.wide {
            if found.is_some_and(|(_, seq)| seq > w.seq) {
                continue;
            }
            if let Some(index) = w.get(len, code) {
                let shift = if self.same { 0 } else { index };
                // An 8-byte code: the number up to 2⁶⁴ − 1; a CID beyond `u32` is CID 0
                // (`decoded`).
                found = Some((w.cid.saturating_add(shift), w.seq));
            }
        }
        found
    }

    fn weight(&self) -> usize {
        std::mem::size_of::<(u128, u64, u32)>() * self.starts.len()
            + std::mem::size_of::<(u128, u128, u32)>() * self.pieces.len()
            + std::mem::size_of::<Wide>() * self.wide.len()
    }

    fn len(&self) -> usize {
        self.starts.len() + self.wide.len()
    }
}

/// A number from the bytes of a code (big-endian).
fn value(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, b| acc << 8 | u64::from(*b))
}

/// An entry of a range in file order.
#[derive(Clone, Copy, Debug)]
struct Record {
    seq: u32,
    len: usize,
    lo: [u8; MAX_CODE],
    hi: [u8; MAX_CODE],
    cid: u64,
}

/// A parsed CMap.
#[derive(Debug)]
pub struct CMap {
    /// `/WMode` of the body (0 is horizontal).
    pub(crate) wmode: u8,
    /// The codespace ranges of the base and its own, without repeats (the last one stays).
    spaces: Vec<Space>,
    /// The lengths of the codespace ranges ascending, without repeats.
    lens: Vec<usize>,
    cids: Table,
    notdefs: Table,
    base: Option<Arc<CMap>>,
    /// The number of bases below it, predefined ones included.
    hops: usize,
    /// The number of 'wide' CID and notdef rectangles: its own and of all bases.
    wide: [usize; 2],
    /// The notes of the parse (dropped entries, violations), without repeats.
    pub(crate) notes: Vec<String>,
    /// What was read past ISO 32000-2 9.7.5.3 and 9.7.5.4 as gs reads it: its own,
    /// [`CMap::repairs`] adds those of the bases.
    repairs: Vec<String>,
    /// A CID or notdef entry, its own or of a base.
    mapped: bool,
    /// [`CMap::unmapped`].
    by_four: bool,
}

impl CMap {
    /// What gs reads a broken CMap stream without any mapping as: codes of 4 bytes, the last one
    /// of the bytes left, each CID 0, horizontal whatever `/WMode` says.
    ///
    pub(crate) fn unmapped() -> CMap {
        CMap {
            wmode: 0,
            spaces: Vec::new(),
            lens: Vec::new(),
            cids: Table::default(),
            notdefs: Table::default(),
            base: None,
            hops: 0,
            wide: [0, 0],
            notes: Vec::new(),
            repairs: Vec::new(),
            mapped: false,
            by_four: true,
        }
    }

    /// The repairs of the stream and of its bases, without repeats.
    pub(crate) fn repairs(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut at = Some(self);
        while let Some(cmap) = at {
            for repair in &cmap.repairs {
                if !out.contains(repair) {
                    out.push(repair.clone());
                }
            }
            at = cmap.base.as_deref();
        }
        out
    }

    /// The next code of the string `bytes` (non-empty).
    pub(crate) fn decode(&self, bytes: &[u8]) -> Decoded {
        self.decode_with(bytes, true)
    }

    /// Without the partial match of §9.7.6.3 b) (an invalid code is always the length of the
    /// shortest range).
    fn decode_with(&self, bytes: &[u8], partial: bool) -> Decoded {
        let avail = bytes.len();
        if self.by_four {
            let head = bytes.get(..4).unwrap_or(bytes);
            return self.decoded(value(head), head.len(), 0, Kind::Unmapped, false);
        }
        // gs reads a CMap without any mapping by codes of 4 bytes.
        let shorter = |n: usize| n < avail.min(4);
        // §9.7.6.2: the first byte goes with the 1-byte ranges, then 2 bytes with the 2-byte ones,
        // and so on.
        for &n in &self.lens {
            let Some(head) = bytes.get(..n) else {
                break;
            };
            if self
                .spaces
                .iter()
                .any(|s| s.len == n && s.prefix(bytes) == n)
            {
                let code = value(head);
                return match self.cid(n, code) {
                    Some(cid) => self.decoded(code, n, cid, Kind::Mapped, false),
                    None => match self.notdef(n, code) {
                        Some(cid) => self.decoded(code, n, cid, Kind::Notdef, false),
                        // gs divides a code with no entry differently (byte by byte and so on) only
                        // for a multi-byte code with different code lengths; a 1-byte one (`05 41
                        // 80`, measurement 2.1) and a single code length are as the standard.
                        //
                        None => {
                            let differs = if self.mapped {
                                n > 1 && self.lens.len() > 1
                            } else {
                                shorter(n)
                            };
                            self.decoded(code, n, 0, Kind::Unmapped, differs)
                        }
                    },
                };
            }
        }
        // §9.7.6.3: an invalid code is a partial match.
        let Some(&first) = bytes.first() else {
            return Decoded {
                code: 0,
                len: 0,
                cid: 0,
                kind: Kind::Partial,
                gs_differs: false,
            };
        };
        let matched = self
            .spaces
            .iter()
            .filter(|s| s.lo[0] <= first && first <= s.hi[0]);
        let mut best: Option<(usize, usize)> = None;
        let mut last = None;
        for s in matched {
            let p = s.prefix(bytes);
            best = match best {
                Some((bp, bl)) if bp > p || (bp == p && bl <= s.len) => Some((bp, bl)),
                _ => Some((p, s.len)),
            };
            last = Some(s.len);
        }
        let n = match best {
            Some((_, len)) if partial => len,
            _ => self.lens.first().copied().unwrap_or(1),
        };
        let Some(head) = bytes.get(..n) else {
            return Decoded {
                code: value(bytes),
                len: avail,
                cid: 0,
                kind: Kind::Partial,
                gs_differs: false,
            };
        };
        let code = value(head);
        let notdef = self.notdef(n, code);
        // gs goes from the entries (measurement 2.1): an entry of a code of any length applies
        // outside the codespace ranges too; without entries, with a 1-byte range it goes one byte
        // at a time, otherwise by the length of the last range in order with the same first byte.
        // The measurement gave the same as the standard only here: there are no entries and the
        // length is the same, or the code is under a notdef entry.
        let mapped = self.lens.iter().any(|&k| {
            bytes
                .get(..k)
                .is_some_and(|h| self.cid(k, value(h)).is_some())
        });
        let same_len = match best {
            None => true,
            Some(_) => self.lens.first() != Some(&1) && last == Some(n),
        };
        let gs_same = if self.mapped {
            !mapped && (notdef.is_some() || same_len)
        } else {
            !shorter(n)
        };
        self.decoded(code, n, notdef.unwrap_or(0), Kind::Invalid, !gs_same)
    }

    /// A CID beyond `u32` is CID 0.
    fn decoded(&self, code: u64, len: usize, cid: u64, kind: Kind, gs_differs: bool) -> Decoded {
        Decoded {
            code,
            len,
            cid: u32::try_from(cid).unwrap_or(0),
            kind,
            gs_differs,
        }
    }

    fn cid(&self, len: usize, code: u64) -> Option<u64> {
        match self.cids.get(len, code) {
            Some((cid, _)) => Some(cid),
            None => self.base.as_ref()?.cid(len, code),
        }
    }

    fn notdef(&self, len: usize, code: u64) -> Option<u64> {
        match self.notdefs.get(len, code) {
            Some((cid, _)) => Some(cid),
            None => self.base.as_ref()?.notdef(len, code),
        }
    }

    /// Whether a stream based on it would have a chain longer than [`MAX_STREAM_DEPTH`].
    pub(crate) fn is_deepest(&self) -> bool {
        self.hops >= MAX_STREAM_DEPTH
    }

    /// The bytes of its own indexes for `Spent::held` (the base separately, once).
    pub(crate) fn weight(&self) -> usize {
        64 + self.cids.weight()
            + self.notdefs.weight()
            + std::mem::size_of::<Space>() * self.spaces.len()
            + (self.notes.iter().chain(&self.repairs))
                .map(|n| 32 + n.len())
                .sum::<usize>()
    }

    /// The CMap it is based on.
    pub(crate) fn base(&self) -> Option<&Arc<CMap>> {
        self.base.as_ref()
    }

    /// The numbers of entries: CID ranges (after merging) and notdef, for tests.
    #[doc(hidden)]
    pub fn counts(&self) -> (usize, usize) {
        (self.cids.len(), self.notdefs.len())
    }

    /// The CID of the whole code `bytes` (for tests): `None` means it is not one code or not
    /// mapped.
    #[doc(hidden)]
    pub fn lookup(&self, bytes: &[u8]) -> Option<(u32, usize)> {
        let d = self.decode(bytes);
        matches!(d.kind, Kind::Mapped | Kind::Notdef).then_some((d.cid, d.len))
    }

    /// `/WMode` of the body.
    #[doc(hidden)]
    pub fn wmode(&self) -> u8 {
        self.wmode
    }

    /// The CID of the code `bytes` by a CID entry (with the `usecmap` base), without codespace
    /// ranges and notdef entries: the Uni-CMap inversion for the CID font substitution.
    ///
    #[doc(hidden)]
    pub fn mapped(&self, bytes: &[u8]) -> Option<u32> {
        if !(1..=MAX_CODE).contains(&bytes.len()) {
            return None;
        }
        self.cid(bytes.len(), value(bytes))
            .and_then(|cid| u32::try_from(cid).ok())
    }

    /// The notdef entry of a code of length `len` (with the base): a CID without a glyph in the
    /// CIDFont (§9.7.6.3, paragraph 1).
    pub fn notdef_of(&self, len: usize, code: u64) -> Option<u32> {
        self.notdef(len, code)
            .and_then(|cid| u32::try_from(cid).ok())
    }
}

/// `/ToUnicode` of a font (ISO 32000-2 §9.10.3). Two readings of one stream:
/// - [`ToUnicode::get`], for choosing the glyph that substitutes a non-embedded CID font (gs
///   measurement): a destination of 1–2 bytes is Unicode (the value); for a longer one (a
///   surrogate pair, several characters) gs finds no glyph (GID 0); a `bfrange` string grows as
///   a number, with carry;
/// - [`ToUnicode::text`], for text extraction: a destination of 2–512 bytes, even, is UTF-16BE;
///   a `bfrange` string grows byte by byte without carry; broken destinations and ranges are
///   read as gs 10.08, with a `pdf.gs_reading` warning per kind (`warnings`).
///
///
/// Only `bfchar`/`bfrange` are read; a repeated code is a later entry. Ranges are stored as
/// ranges, so the stored entries are bounded by the stream.
#[derive(Debug, Default)]
pub struct ToUnicode {
    /// The entries of `get`.
    subst: Spans<Subst>,
    /// The entries of `text`.
    text: Spans<Dest>,
    /// The warnings of the load: `pdf.gs_reading`, at most one per kind and body, and those of a
    /// `/UseCMap`; without an object from [`load_tounicode`].
    warnings: Vec<Warning>,
}

/// An entry of `get`: the value of its first code, and whether it grows over the range.
#[derive(Clone, Copy, Debug)]
struct Subst {
    base: Option<u32>,
    grows: bool,
}

/// An entry of `text`.
#[derive(Debug)]
enum Dest {
    /// The scalars of one code, and whether a lone surrogate gave U+FFFD.
    Fixed(Box<[char]>, bool),
    /// The stored bytes of a `bfrange` string (or one-element array) destination; the code at
    /// offset d from the first one adds the bytes of d, aligned at the low end, each modulo 256.
    /// An odd count (3, from gs's reading) gives the first byte as a unit of its own.
    Grow(Box<[u8]>),
}

/// Entries of ranges of code keys with the rule 'a later one wins', as [`Table`].
#[derive(Debug)]
struct Spans<T> {
    /// The first code key of an entry and its value.
    starts: Vec<(u128, T)>,
    /// Pieces `[first, last]` → the number of the entry in `starts`, ascending, without overlaps.
    pieces: Vec<(u128, u128, u32)>,
}

impl<T> Default for Spans<T> {
    fn default() -> Self {
        Spans {
            starts: Vec::new(),
            pieces: Vec::new(),
        }
    }
}

impl<T> Spans<T> {
    /// Entries `(first, last, value)` in file order.
    fn new(runs: Vec<(u128, u128, T)>) -> Spans<T> {
        let mut covered: BTreeMap<u128, u128> = BTreeMap::new();
        let mut starts = Vec::new();
        let mut pieces = Vec::new();
        for (a, b, value) in runs.into_iter().rev() {
            let mut overlap: Vec<(u128, u128)> = Vec::new();
            if let Some((&s, &e)) = covered.range(..a).next_back()
                && e >= a
            {
                overlap.push((s, e));
            }
            overlap.extend(covered.range(a..=b).map(|(&s, &e)| (s, e)));
            let index = starts.len() as u32;
            let mut cursor = a;
            let mut used = false;
            for &(s, e) in &overlap {
                if s > cursor {
                    pieces.push((cursor, s - 1, index));
                    used = true;
                }
                cursor = cursor.max(e.saturating_add(1));
            }
            if cursor <= b {
                pieces.push((cursor, b, index));
                used = true;
            }
            let lo = overlap.first().map_or(a, |&(s, _)| s.min(a));
            let hi = overlap.last().map_or(b, |&(_, e)| e.max(b));
            for (s, _) in &overlap {
                covered.remove(s);
            }
            covered.insert(lo, hi);
            if used {
                starts.push((a, value));
            }
        }
        pieces.sort_unstable_by_key(|p| p.0);
        Spans { starts, pieces }
    }

    /// The entry of a code key and the offset of the key from the entry's first code.
    fn get(&self, k: u128) -> Option<(u64, &T)> {
        let at = self.pieces.partition_point(|p| p.0 <= k);
        let &(_, last, index) = at.checked_sub(1).and_then(|i| self.pieces.get(i))?;
        if k > last {
            return None;
        }
        let (start, value) = self.starts.get(index as usize)?;
        Some(((k - start) as u64, value))
    }

    /// The codes covered.
    fn codes(&self) -> usize {
        self.pieces
            .iter()
            .map(|&(a, b, _)| usize::try_from(b - a + 1).unwrap_or(usize::MAX))
            .fold(0usize, usize::saturating_add)
    }

    fn weight(&self, each: impl Fn(&T) -> usize) -> usize {
        self.starts
            .iter()
            .map(|(_, v)| std::mem::size_of::<(u128, T)>() + each(v))
            .sum::<usize>()
            + self.pieces.len() * std::mem::size_of::<(u128, u128, u32)>()
    }
}

impl ToUnicode {
    /// The destination of the code `code` of length `len` for the CID substitution: `None` means
    /// no entry; `Some(None)` an entry longer than two bytes; `Some(Some(u))` a Unicode value.
    pub fn get(&self, len: usize, code: u64) -> Option<Option<u32>> {
        let (offset, entry) = self.subst.get(key(len, code))?;
        Some(entry.base.map(|u| {
            if entry.grows {
                u.saturating_add(u32::try_from(offset).unwrap_or(u32::MAX))
            } else {
                u
            }
        }))
    }

    /// The Unicode scalars of the code `code` of length `len` for text extraction, appended to
    /// `out`. `None` means no entry (the code goes on down the chain of §9.10.2); `Some(true)`
    /// means a lone surrogate was written as U+FFFD.
    pub fn text(&self, len: usize, code: u64, out: &mut Vec<char>) -> Option<bool> {
        let (offset, entry) = self.text.get(key(len, code))?;
        Some(match entry {
            Dest::Fixed(chars, replaced) => {
                out.extend_from_slice(chars);
                *replaced
            }
            Dest::Grow(bytes) => {
                let mut grown = bytes.to_vec();
                for (b, d) in grown.iter_mut().rev().zip(offset.to_le_bytes()) {
                    *b = b.wrapping_add(d);
                }
                scalars(&units(&grown), out)
            }
        })
    }

    /// The first code, as its value and length, whose destination of [`ToUnicode::text`] is the one
    /// scalar `c`: shorter codes first, then by value; a code inside a growing range counts.
    pub fn find(&self, c: char) -> Option<(u64, usize)> {
        self.text.pieces.iter().find_map(|&(first, last, index)| {
            let (start, dest) = self.text.starts.get(index as usize)?;
            let at = match dest {
                Dest::Fixed(chars, replaced) => (!replaced && **chars == [c]).then_some(first),
                Dest::Grow(bytes) => {
                    let least = first - start;
                    let offset = least + grown_offset(bytes, least, c)?;
                    (offset <= last - start).then_some(start + offset)
                }
            }?;
            Some((at as u64, (at >> 64) as usize))
        })
    }

    /// The answers of [`ToUnicode::find`] for every scalar, made in one pass in code order, the
    /// first code of a scalar kept; `spend` takes the work and the bytes of each run as it is
    /// tried, so that a limit ends the map while it grows.
    pub(crate) fn inverted(&self, spend: &mut Spend<'_>) -> Result<Inverse, Error> {
        let mut out = Inverse::default();
        for &(first, last, index) in &self.text.pieces {
            spend(1, 0)?;
            let Some((start, dest)) = self.text.starts.get(index as usize) else {
                continue;
            };
            match dest {
                Dest::Fixed(chars, false) => {
                    if let [c] = **chars {
                        out.add(u32::from(c), u32::from(c), first, spend)?;
                    }
                }
                Dest::Fixed(_, true) => {}
                Dest::Grow(bytes) => {
                    grown_runs(
                        bytes,
                        first - start,
                        last - start,
                        &mut |offset, run| match run {
                            Some((a, b)) => out.add(a, b, start + offset, spend),
                            None => spend(1, 0),
                        },
                    )?;
                }
            }
        }
        Ok(out)
    }

    /// The warnings of the load: one per kind of broken destination or range of a body, and those of
    /// a `/UseCMap`. Each names its stream after [`tounicode_chain`], none after
    /// [`load_tounicode`].
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// The bytes of the entries for `Spent::held`.
    pub fn weight(&self) -> usize {
        64 + self.subst.weight(|_| 0)
            + self.text.weight(|d| match d {
                Dest::Fixed(chars, _) => chars.len() * std::mem::size_of::<char>(),
                Dest::Grow(bytes) => bytes.len(),
            })
            + self
                .warnings
                .iter()
                .map(|w| std::mem::size_of::<Warning>() + w.text.len())
                .sum::<usize>()
    }

    /// Codes with an entry of `get`.
    pub fn len(&self) -> usize {
        self.subst.codes()
    }

    /// No entries of `get`.
    pub fn is_empty(&self) -> bool {
        self.subst.pieces.is_empty()
    }
}

/// The destination of `bfchar`/`bfrange`: 1–2 bytes are Unicode, otherwise none.
fn unit(dest: &[u8]) -> Option<u32> {
    match dest {
        [a] => Some(u32::from(*a)),
        [a, b] => Some(u32::from(*a) << 8 | u32::from(*b)),
        _ => None,
    }
}

/// UTF-16 units of stored bytes: pairs, big-endian; an odd count gives the first byte as a unit
/// of its own (one byte, today's meaning; three bytes, gs's 0x00hh).
fn units(bytes: &[u8]) -> Vec<u16> {
    let (head, pairs) = if bytes.len() % 2 == 1 {
        bytes.split_at(1)
    } else {
        bytes.split_at(0)
    };
    head.iter()
        .map(|&b| u16::from(b))
        .chain(
            pairs
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&p| u16::from_be_bytes(p)),
        )
        .collect()
}

/// How far past the offset `least` a growing destination of `bytes` first is the one scalar `c`:
/// the offset's bytes are added at the low end, each modulo 256, so the answer repeats with the
/// period of the destination's length. `None`: no offset gives it.
fn grown_offset(bytes: &[u8], least: u128, c: char) -> Option<u128> {
    let mut pair = [0; 2];
    let mut wanted = Vec::with_capacity(4);
    for unit in c.encode_utf16(&mut pair) {
        wanted.extend_from_slice(&unit.to_be_bytes());
    }
    // One stored byte is a unit of its own ([`units`]).
    if let ([_], [0, low]) = (bytes, wanted.as_slice()) {
        wanted = vec![*low];
    }
    if wanted.len() != bytes.len() {
        return None;
    }
    let offset = wanted.iter().zip(bytes).fold(0u128, |offset, (w, b)| {
        offset << 8 | u128::from(w.wrapping_sub(*b))
    });
    let period = 1u128 << (8 * bytes.len());
    Some((offset + period - least % period) % period)
}

/// Takes the items of work and the bytes held of one step of [`ToUnicode::inverted`].
pub(crate) type Spend<'s> = dyn FnMut(usize, usize) -> Result<(), Error> + 's;

/// The first code of each scalar of a [`ToUnicode`]: the first scalar of a run → its last scalar
/// and the code key of the first one; the codes of a run are consecutive, as its scalars are.
#[derive(Debug, Default)]
pub(crate) struct Inverse {
    runs: BTreeMap<u32, (u32, u128)>,
}

impl Inverse {
    /// The answer of [`ToUnicode::find`].
    pub(crate) fn find(&self, c: char) -> Option<(u64, usize)> {
        let c = u32::from(c);
        let (&first, &(last, code)) = self.runs.range(..=c).next_back()?;
        let at = code + u128::from(c - first);
        (c <= last).then_some((at as u64, (at >> 64) as usize))
    }

    /// The scalars `first..=last` from the code key `code` on, those without a code yet.
    fn add(
        &mut self,
        first: u32,
        last: u32,
        code: u128,
        spend: &mut Spend<'_>,
    ) -> Result<(), Error> {
        let mut at = first;
        while at <= last {
            spend(1, 0)?;
            if let Some((_, &(known, _))) = self.runs.range(..=at).next_back()
                && known >= at
            {
                at = known + 1;
                continue;
            }
            let end = (self.runs.range(at..=last).next()).map_or(last, |(&next, _)| next - 1);
            spend(0, crate::memo::ENTRY)?;
            self.runs.insert(at, (end, code + u128::from(at - first)));
            at = end + 1;
        }
        Ok(())
    }
}

/// The offsets `least..=end` of a growing destination of `bytes` that give one scalar, in order, as
/// runs of consecutive scalars: `each` takes the first offset of a run and its scalars, or `None`
/// for offsets passed over. A byte grows without carry, so a run ends where the last one wraps, and
/// the answers repeat with the period of the length, past which no offset is tried. A pair of
/// units is walked by its valid surrogate pairs only.
fn grown_runs(
    bytes: &[u8],
    least: u128,
    end: u128,
    each: &mut dyn FnMut(u128, Option<(u32, u32)>) -> Result<(), Error>,
) -> Result<(), Error> {
    let stored = match *bytes {
        [d] => [0, 0, 0, d],
        [c, d] => [0, 0, c, d],
        [a, b, c, d] => [a, b, c, d],
        _ => return Ok(()),
    };
    let end = end.min(least + (1u128 << (8 * bytes.len())) - 1);
    let mut at = least;
    while at <= end {
        let grow = (at as u32).to_be_bytes();
        let [a, b, c, d] = std::array::from_fn(|i| {
            let (stored, grow): (Option<&u8>, Option<&u8>) = (stored.get(i), grow.get(i));
            (stored.copied().unwrap_or(0)).wrapping_add(grow.copied().unwrap_or(0))
        });
        let low = u32::from(d);
        // The next offset to try where this one gives no scalar.
        let (scalar, next) = match bytes.len() {
            1 => (Some(low), 0),
            2 if !(0xD8..=0xDF).contains(&c) => (Some(u32::from(c) << 8 | low), 0),
            2 => (None, ((at >> 8) + 1) << 8),
            _ if !(0xD8..=0xDB).contains(&a) => (None, ((at >> 24) + 1) << 24),
            _ if !(0xDC..=0xDF).contains(&c) => {
                let there = ((at >> 8) + u128::from(0xDCu8.wrapping_sub(c))) << 8;
                (None, there.min(((at >> 16) + 1) << 16))
            }
            _ => {
                let high = u32::from(a & 3) << 8 | u32::from(b);
                let low = u32::from(c & 3) << 8 | low;
                (Some(0x1_0000 + (high << 10 | low)), 0)
            }
        };
        let Some(first) = scalar else {
            each(at, None)?;
            at = next;
            continue;
        };
        let room = (0xFF - (at & 0xFF)).min(u128::from(0xFF - d)).min(end - at);
        each(at, Some((first, first + room as u32)))?;
        at += room + 1;
    }
    Ok(())
}

/// Unicode scalars of UTF-16 units (§9.10.3): a surrogate pair is one scalar, a lone surrogate
/// U+FFFD; `true` when one was replaced.
fn scalars(units: &[u16], out: &mut Vec<char>) -> bool {
    let mut replaced = false;
    for c in char::decode_utf16(units.iter().copied()) {
        out.push(c.unwrap_or_else(|_| {
            replaced = true;
            char::REPLACEMENT_CHARACTER
        }));
    }
    replaced
}

/// A kind of broken destination or range, read as gs with a `pdf.gs_reading` warning.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Broken {
    /// D5: an empty destination.
    Empty,
    /// D6: a destination of an odd length of 3 bytes or more.
    Odd,
    /// A destination over 512 bytes.
    Long,
    /// A `bfrange` string range past the bound of §9.10.3.
    Bound,
    /// A `bfrange` whose first code is above its last, or whose array has other than
    /// srcCode2 − srcCode1 + 1 elements.
    Shape,
    /// A `bfrange` destination, or an item of its destination array, that is a name: skipped, as
    /// gs does.
    Name,
    /// An item of a `bfrange` destination array that is neither a hexadecimal string nor a name, a
    /// nested array as one item: skipped, as gs does.
    Item,
}

const KINDS: [Broken; 7] = [
    Broken::Empty,
    Broken::Odd,
    Broken::Long,
    Broken::Bound,
    Broken::Shape,
    Broken::Name,
    Broken::Item,
];

/// The count and the first code of each kind, cut to [`MAX_CODE`] bytes.
#[derive(Debug, Default)]
struct Tally {
    kinds: [(usize, Vec<u8>); 7],
    /// The map breaks off: its closed sections are read.
    cut: bool,
}

impl Tally {
    fn add(&mut self, kind: Broken, code: &[u8]) {
        if let Some((count, first)) = self.kinds.get_mut(kind as usize) {
            if *count == 0 {
                *first = code.get(..MAX_CODE).unwrap_or(code).to_vec();
            }
            *count += 1;
        }
    }

    /// The counts of a closed section after those of the sections before it.
    fn join(&mut self, section: Self) {
        for ((count, first), (more, code)) in self.kinds.iter_mut().zip(section.kinds) {
            if *count == 0 {
                *first = code;
            }
            *count += more;
        }
    }

    fn warnings(&self) -> Vec<Warning> {
        let cut = self.cut.then(|| {
            "ToUnicode: the stream breaks off; standard (ISO 32000-2 §9.10.3): a CMap file by \
             9.7.5.4; taken: the sections closed before"
                .to_string()
        });
        KINDS
            .iter()
            .zip(&self.kinds)
            .filter(|(_, (count, _))| *count > 0)
            .map(|(&kind, (count, first))| {
                let code: String = first.iter().map(|b| format!("{b:02X}")).collect();
                let (what, standard, taken) = match kind {
                    Broken::Empty => (
                        "empty destination",
                        "an empty string maps to nothing",
                        "the empty string is no object and its block is re-paired from its end",
                    ),
                    Broken::Odd => (
                        "destination of an odd length of 3 bytes or more",
                        "UTF-16BE, an even length",
                        "the bytes folded into 32 bits by groups of four from the end",
                    ),
                    Broken::Long => (
                        "destination over 512 bytes",
                        "at most 512 bytes",
                        "the bytes folded into 32 bits by groups of four from the end",
                    ),
                    Broken::Bound => (
                        "bfrange string range past the bound",
                        "the last byte at most 255 - (srcCode2 - srcCode1)",
                        "each byte grows without carry, modulo 256",
                    ),
                    Broken::Shape => (
                        "bfrange range of undefined shape",
                        "srcCode1 at most srcCode2 and an array of srcCode2 - srcCode1 + 1 strings",
                        "a one-element array grows like a string, other ranges apply in part or not at all",
                    ),
                    Broken::Name => (
                        "bfrange destination is a name (or an item of its array)",
                        "a string or an array of strings",
                        "skipped: its codes have no text",
                    ),
                    Broken::Item => (
                        "bfrange destination array with an item that is no hexadecimal string",
                        "an array of strings",
                        "the item skipped: its code has no text",
                    ),
                };
                format!(
                    "ToUnicode: {count} {what}, the first at code <{code}>; standard \
                     (ISO 32000-2 §9.10.3): {standard}; taken: {taken}"
                )
            })
            .chain(cut)
            .map(|text| Warning {
                code: "pdf.gs_reading",
                text,
                object: None,
                offset: None,
            })
            .collect()
    }
}

/// The items of a destination array: a string, or the kind of the item that is skipped
/// ([`Broken::Name`], [`Broken::Item`]).
type Items = Vec<Result<Vec<u8>, Broken>>;

/// The items of the array `lex` stands in, and whether its bracket closes it: `false`, the end
/// word `end` of the section comes first. `None`: the map breaks off. More than `room` items are an
/// error: an item is the destination of one code, and a map holds [`MAX_RECORDS`] codes.
///
fn array(lex: &mut Lexer<'_>, end: &[u8], room: usize) -> Result<Option<(Items, bool)>, String> {
    let mut items = Items::new();
    let mut depth = 1usize;
    loop {
        let Ok(Some(token)) = lex.next() else {
            return Ok(None);
        };
        let item = match token {
            Tok::Word(w) if w == end => return Ok(Some((items, false))),
            Tok::Word(b"]") => {
                depth -= 1;
                if depth == 0 {
                    return Ok(Some((items, true)));
                }
                continue;
            }
            Tok::Word(b"[") => {
                depth += 1;
                if depth > 2 {
                    continue;
                }
                Err(Broken::Item)
            }
            _ if depth > 1 => continue,
            Tok::Hex(h) => Ok(h),
            Tok::Name(_) => Err(Broken::Name),
            _ => Err(Broken::Item),
        };
        if items.len() >= room {
            return Err(too_many_entries());
        }
        items.push(item);
    }
}

/// An object of a `bfchar`/`bfrange` block for `text`, after empty strings drop out.
#[derive(Debug)]
enum Obj {
    Hex(Vec<u8>),
    /// The items of an array without its empty strings.
    Array(Items),
    /// A name.
    Name,
    Other,
}

/// One 32-bit number of a broken destination: bytes grouped by four from the end, the groups
/// added modulo 2³² (`bfchar`) or OR-ed (`bfrange`); the stored bytes by the value: 2 up to
/// 0xFFFF, 3 up to 0xFFFFFF, else 4.
fn fold(bytes: &[u8], sum: bool) -> Vec<u8> {
    let mut v = 0u32;
    for group in bytes.rchunks(4) {
        let g = group.iter().fold(0u32, |acc, &b| acc << 8 | u32::from(b));
        v = if sum { v.wrapping_add(g) } else { v | g };
    }
    let size = if v <= 0xFFFF {
        2
    } else if v <= 0xFF_FFFF {
        3
    } else {
        4
    };
    v.to_be_bytes().get(4 - size..).unwrap_or_default().to_vec()
}

/// The stored bytes of a destination: valid ones as they are (one byte as a 16-bit unit), broken
/// ones by gs's folding, counted in `tally`.
fn stored(dest: &[u8], sum: bool, code: &[u8], tally: &mut Tally) -> Vec<u8> {
    if let [b] = dest {
        return vec![0, *b];
    }
    match dest.len() {
        n if n > 512 => {
            tally.add(Broken::Long, code);
            fold(dest, sum)
        }
        n if n % 2 == 1 => {
            tally.add(Broken::Odd, code);
            fold(dest, sum)
        }
        _ => dest.to_vec(),
    }
}

fn fixed(bytes: &[u8]) -> Dest {
    let mut chars = Vec::new();
    let replaced = scalars(&units(bytes), &mut chars);
    Dest::Fixed(chars.into_boxed_slice(), replaced)
}

/// The `text` entries of one block: the objects are taken in pairs or triples from the end of
/// the block; leftover objects at its start are dropped; `bfchar` with an odd count applies
/// nothing. `room`: the entries `runs` may hold.
fn block(
    objs: &[Obj],
    range: bool,
    tally: &mut Tally,
    runs: &mut Vec<(u128, u128, Dest)>,
    room: usize,
) -> Result<(), String> {
    let codes = |o: &Obj| match o {
        Obj::Hex(h) if (1..=MAX_CODE).contains(&h.len()) => Some(h.clone()),
        _ => None,
    };
    if !range {
        if objs.len() % 2 == 1 {
            return Ok(());
        }
        for [c, d] in objs.as_chunks::<2>().0 {
            if let Obj::Hex(dest) = d
                && let Some(code) = codes(c)
            {
                let bytes = stored(dest, true, &code, tally);
                let k = key(code.len(), value(&code));
                runs.push((k, k, fixed(&bytes)));
            }
        }
    } else {
        let skip = objs.len() % 3;
        for [o0, o1, o2] in objs.get(skip..).unwrap_or_default().as_chunks::<3>().0 {
            let (Some(lo), Some(hi)) = (codes(o0), codes(o1)) else {
                continue;
            };
            if lo.len() != hi.len() {
                continue;
            }
            let (a, b) = (value(&lo), value(&hi));
            let (ka, kb) = (key(lo.len(), a), key(lo.len(), b));
            for kind in [Broken::Name, Broken::Item] {
                let held = match o2 {
                    Obj::Name => kind == Broken::Name,
                    Obj::Array(list) => list.contains(&Err(kind)),
                    _ => false,
                };
                if held {
                    tally.add(kind, &lo);
                }
            }
            let string = match o2 {
                Obj::Hex(dest) => Some(dest),
                Obj::Array(list) if list.len() == 1 => {
                    // A reversed range is counted once, below.
                    if a < b {
                        tally.add(Broken::Shape, &lo);
                    }
                    list.first().and_then(|item| item.as_ref().ok())
                }
                Obj::Array(list) => {
                    let m = u128::from(b.saturating_sub(a)) + 1;
                    let n = list.len() as u128;
                    if n != m || b < a {
                        tally.add(Broken::Shape, &lo);
                    }
                    if b <= a || n + 1 < m {
                        continue;
                    }
                    for (i, dest) in list.iter().enumerate().take(m.min(n) as usize) {
                        // A skipped item: its code has no text, the next items keep their codes.
                        let Ok(dest) = dest else {
                            continue;
                        };
                        let bytes = stored(dest, false, &lo, tally);
                        let k = key(lo.len(), a + i as u64);
                        runs.push((k, k, fixed(&bytes)));
                    }
                    None
                }
                // A name destination falls back for every code of the range.
                _ => None,
            };
            let Some(dest) = string else {
                continue;
            };
            if a > b {
                tally.add(Broken::Shape, &lo);
                continue;
            }
            let bytes = stored(dest, false, &lo, tally);
            let last = bytes.last().copied().map_or(0, u64::from);
            if b - a > 255 - last.min(255) && matches!(o2, Obj::Hex(_)) {
                tally.add(Broken::Bound, &lo);
            }
            runs.push((ka, kb, Dest::Grow(bytes.into_boxed_slice())));
        }
    }
    if runs.len() > room {
        return Err(too_many_entries());
    }
    Ok(())
}

fn too_many_entries() -> String {
    format!("more than {MAX_RECORDS} ToUnicode entries")
}

/// Entries of a body in file order: the first and the last code key and the value.
type Runs<T> = Vec<(u128, u128, T)>;

/// The `text` entries, at most `room`, and warnings of a ToUnicode stream.
fn text_entries(data: &[u8], room: usize) -> Result<(Runs<Dest>, Vec<Warning>), String> {
    let mut lex = Lexer { data, at: 0 };
    let mut tally = Tally::default();
    let mut runs: Runs<Dest> = Vec::new();
    loop {
        let (end, range): (&[u8], bool) = match lex.next() {
            Ok(Some(Tok::Word(b"beginbfchar"))) => (b"endbfchar", false),
            Ok(Some(Tok::Word(b"beginbfrange"))) => (b"endbfrange", true),
            Ok(Some(_)) => continue,
            Ok(None) => break,
            Err(_) => {
                tally.cut = true;
                break;
            }
        };
        // A section without its end word gives nothing, its warnings included.
        let mut own = Tally::default();
        let Some(objs) = objects(&mut lex, end, &mut own)? else {
            tally.cut = true;
            break;
        };
        block(&objs, range, &mut own, &mut runs, room)?;
        tally.join(own);
    }
    Ok((runs, tally.warnings()))
}

/// The objects of a `bfchar` or `bfrange` section up to its end word; `None`: it has none.
fn objects(lex: &mut Lexer<'_>, end: &[u8], tally: &mut Tally) -> Result<Option<Vec<Obj>>, String> {
    let mut objs: Vec<Obj> = Vec::new();
    // The last two strings of the block, for the code that a warning names.
    let mut last: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
    // The section holds the items of all its arrays at once.
    let mut room = MAX_RECORDS;
    loop {
        let Ok(Some(t)) = lex.next() else {
            return Ok(None);
        };
        match t {
            Tok::Word(w) if w == end => return Ok(Some(objs)),
            Tok::Hex(h) if h.is_empty() => tally.add(Broken::Empty, &last[1]),
            Tok::Hex(h) => {
                last = [std::mem::take(&mut last[1]), h.clone()];
                objs.push(Obj::Hex(h));
            }
            Tok::Word(b"[") => {
                let Some((mut items, closed)) = array(lex, end, room)? else {
                    return Ok(None);
                };
                room -= items.len();
                if !closed {
                    objs.push(Obj::Other);
                    return Ok(Some(objs));
                }
                items.retain(|item| {
                    let empty = matches!(item, Ok(h) if h.is_empty());
                    if empty {
                        tally.add(Broken::Empty, &last[0]);
                    }
                    !empty
                });
                objs.push(Obj::Array(items));
            }
            Tok::Name(_) => objs.push(Obj::Name),
            _ => objs.push(Obj::Other),
        }
        if objs.len() > 3 * MAX_RECORDS + 2 {
            return Err(too_many_entries());
        }
    }
}

/// Parse the one body of a `/ToUnicode` (`bfchar`, `bfrange` with a string or array destination):
/// the entries of `get` (for a string, the value of the range grows, as in a CID range) and of
/// `text`. A map that breaks off gives its closed sections. More than [`MAX_RECORDS`] entries is
/// an error.
pub fn load_tounicode(data: &[u8]) -> Result<ToUnicode, String> {
    let mut bodies = Bodies::default();
    bodies.read(data, None)?;
    Ok(bodies.merged())
}

/// The bodies of a ToUnicode map and of its bases, the map's own first.
#[derive(Default)]
struct Bodies {
    subst: Vec<Runs<Subst>>,
    text: Vec<Runs<Dest>>,
    /// The codes of `subst` and the entries of `text`: [`MAX_RECORDS`] holds each over the chain.
    codes: usize,
    entries: usize,
    warnings: Vec<Warning>,
}

impl Bodies {
    /// Parse `data` of the stream `object` by itself: a section it leaves open ends with it.
    /// Whether it has an entry.
    fn read(&mut self, data: &[u8], object: Option<ObjId>) -> Result<bool, String> {
        let subst = subst_entries(data, &mut self.codes)?;
        let (text, warnings) = text_entries(data, MAX_RECORDS.saturating_sub(self.entries))?;
        self.entries += text.len();
        let some = !subst.is_empty() || !text.is_empty();
        self.subst.push(subst);
        self.text.push(text);
        self.warnings
            .extend(warnings.into_iter().map(|w| Warning { object, ..w }));
        Ok(some)
    }

    /// A `/UseCMap` that is not followed: what it is, by the standard and as taken.
    fn unused(&mut self, code: &'static str, object: ObjId, what: &str) {
        self.warnings.push(Warning {
            code,
            text: format!(
                "ToUnicode: {what}; standard (ISO 32000-2 §9.10.3, Table 118): the name of a \
                 predefined CMap or a stream with the CMap it is based on; taken: the entries read \
                 before"
            ),
            object: Some(object),
            offset: None,
        });
    }

    /// One map: the deepest base first, so that the entries of the map itself win (ISO 32000-2
    /// Table 118: it has 'only the character mappings that differ').
    fn merged(self) -> ToUnicode {
        ToUnicode {
            subst: Spans::new(self.subst.into_iter().rev().flatten().collect()),
            text: Spans::new(self.text.into_iter().rev().flatten().collect()),
            warnings: self.warnings,
        }
    }
}

/// A stream of a `/UseCMap` chain as the caller of [`tounicode_chain`] reads it.
pub struct Link<B> {
    /// The decoded body.
    pub body: Result<B, Error>,
    /// The value of `/UseCMap`, resolved; `None`: absent or a missing object.
    pub base: Result<Option<Value>, Error>,
}

/// The `/ToUnicode` map `stream` with the bases of its `/UseCMap` (ISO 32000-2 §9.10.3): an entry
/// of the map wins over its base at every level, where gs 10.08 lets the base win. `None`: the map
/// itself cannot be decoded, or the chain passes a limit. An error is one of `read` itself.
///
pub fn tounicode_chain<B: AsRef<[u8]>, E>(
    stream: &Value,
    mut read: impl FnMut(&Value) -> Result<Link<B>, E>,
) -> Result<Option<ToUnicode>, E> {
    const READING: &str = "pdf.gs_reading";
    const CONTENT: &str = "pdf.content";
    let mut bodies = Bodies::default();
    let mut met: Vec<ObjId> = Vec::new();
    let mut at = stream.clone();
    loop {
        let id = stream_id(&at);
        let own = met.is_empty();
        met.push(id);
        let link = read(&at)?;
        let data = match link.body {
            Ok(data) => data,
            Err(e) if own || e.kind == ErrorKind::Limit => return Ok(None),
            Err(_) => {
                bodies.unused(READING, id, "the base CMap cannot be decoded");
                break;
            }
        };
        let before = bodies.warnings.len();
        let Ok(some) = bodies.read(data.as_ref(), Some(id)) else {
            return Ok(None);
        };
        let base = match &link.base {
            Ok(None) => None,
            Ok(Some(value)) if matches!(value.object(), Some(Object::Null)) => None,
            Ok(Some(value)) => Some(Ok(value)),
            Err(e) => Some(Err(e)),
        };
        let Some(base) = base else {
            if !some && !own {
                // One warning for a base that gives nothing, not one more per fault of its body.
                bodies.warnings.truncate(before);
                let what = "the base CMap has no bfchar or bfrange entry";
                bodies.unused(READING, id, what);
            }
            break;
        };
        match base {
            Ok(value) if value.stream().is_some() => {
                let next = stream_id(value);
                if next == id {
                    bodies.unused(READING, id, "/UseCMap is the stream that holds it");
                } else if met.contains(&next) {
                    bodies.unused(CONTENT, id, "/UseCMap is circular");
                } else if met.len() >= MAX_STREAM_DEPTH {
                    let what = format!("a /UseCMap chain of more than {MAX_STREAM_DEPTH} streams");
                    bodies.unused(CONTENT, id, &what);
                } else {
                    at = value.clone();
                    continue;
                }
            }
            Ok(value) => match value.object() {
                // A map to CIDs has no text, and `Adobe-<ordering>-UCS2` is what §9.10.2 gives a
                // code without an entry next: the entries read before are the whole answer.
                Some(Object::Name(name)) if known_base(name.as_bytes()) => {}
                Some(Object::Name(name)) => {
                    let what = format!("/UseCMap /{} is unknown", quoted(name.as_bytes()));
                    bodies.unused(READING, id, &what);
                }
                _ => bodies.unused(READING, id, "/UseCMap is neither a name nor a stream"),
            },
            Err(_) => bodies.unused(READING, id, "/UseCMap cannot be read"),
        }
        break;
    }
    Ok(Some(bodies.merged()))
}

/// The object of a stream.
fn stream_id(stream: &Value) -> ObjId {
    stream.id().unwrap_or_else(|| stream.holder())
}

/// A predefined CMap of the engine, or `Adobe-<ordering>-UCS2` of a collection whose texts
/// `ifpdf-font` has (ISO 32000-2 §9.10.2).
fn known_base(name: &[u8]) -> bool {
    const UCS2: [&str; 5] = [
        "Adobe-GB1-UCS2",
        "Adobe-CNS1-UCS2",
        "Adobe-Japan1-UCS2",
        "Adobe-Korea1-UCS2",
        "Adobe-KR-UCS2",
    ];
    identity(name).is_some()
        || UCS2.iter().any(|n| n.as_bytes() == name)
        || index().any(|(n, ..)| n.as_bytes() == name)
}

/// The `get` entries of a ToUnicode stream; `count`: the codes of the bodies of the chain so far.
fn subst_entries(data: &[u8], count: &mut usize) -> Result<Runs<Subst>, String> {
    let mut lex = Lexer { data, at: 0 };
    let mut runs: Runs<Subst> = Vec::new();
    let mut put = |runs: &mut Runs<Subst>, len: usize, a: u64, b: u64, entry| {
        *count = count
            .saturating_add(usize::try_from(b - a).unwrap_or(usize::MAX))
            .saturating_add(1);
        if *count > MAX_RECORDS {
            return Err(too_many_entries());
        }
        runs.push((key(len, a), key(len, b), entry));
        Ok(())
    };
    while let Ok(Some(tok)) = lex.next() {
        let (end, range): (&[u8], bool) = match tok {
            Tok::Word(b"beginbfchar") => (b"endbfchar", false),
            Tok::Word(b"beginbfrange") => (b"endbfrange", true),
            _ => continue,
        };
        let closed = runs.len();
        let mut items: Vec<Tok<'_>> = Vec::with_capacity(3);
        loop {
            let Ok(Some(t)) = lex.next() else {
                // A section without its end word gives nothing.
                runs.truncate(closed);
                break;
            };
            match t {
                Tok::Word(w) if w == end => break,
                Tok::Word(b"[") if range && items.len() == 2 => {
                    let Some((list, whole)) = array(&mut lex, end, MAX_RECORDS)? else {
                        runs.truncate(closed);
                        break;
                    };
                    if !whole {
                        break;
                    }
                    if let [Tok::Hex(lo), Tok::Hex(hi)] = items.as_slice()
                        && lo.len() == hi.len()
                        && (1..=MAX_CODE).contains(&lo.len())
                    {
                        let (a, b) = (value(lo), value(hi));
                        for (k, dest) in list.iter().enumerate() {
                            let code = a.saturating_add(k as u64);
                            if code > b {
                                break;
                            }
                            let Ok(dest) = dest else {
                                continue;
                            };
                            let entry = Subst {
                                base: unit(dest),
                                grows: false,
                            };
                            put(&mut runs, lo.len(), code, code, entry)?;
                        }
                    }
                    items.clear();
                }
                Tok::Hex(_) => {
                    items.push(t);
                    let need = if range { 3 } else { 2 };
                    if items.len() == need {
                        match items.as_slice() {
                            [Tok::Hex(code), Tok::Hex(dest)]
                                if (1..=MAX_CODE).contains(&code.len()) =>
                            {
                                let c = value(code);
                                let entry = Subst {
                                    base: unit(dest),
                                    grows: false,
                                };
                                put(&mut runs, code.len(), c, c, entry)?;
                            }
                            [Tok::Hex(lo), Tok::Hex(hi), Tok::Hex(dest)]
                                if lo.len() == hi.len() && (1..=MAX_CODE).contains(&lo.len()) =>
                            {
                                let (a, b) = (value(lo), value(hi));
                                if b >= a && b - a >= MAX_RECORDS as u64 {
                                    return Err(too_many_entries());
                                }
                                if b >= a {
                                    let entry = Subst {
                                        base: unit(dest),
                                        grows: true,
                                    };
                                    put(&mut runs, lo.len(), a, b, entry)?;
                                }
                            }
                            _ => {}
                        }
                        items.clear();
                    }
                }
                _ => items.clear(),
            }
        }
    }
    Ok(runs)
}

/// A token of the CMap parse.
#[derive(Clone, Debug, PartialEq)]
enum Tok<'a> {
    Name(&'a [u8]),
    Hex(Vec<u8>),
    Str,
    Int(i64),
    Word(&'a [u8]),
    Open,
}

fn is_white(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0)
}

fn is_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// The tokens of the PostScript subset of a CMap; an error is an unclosed string or invalid hex.
struct Lexer<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Lexer<'a> {
    fn next(&mut self) -> Result<Option<Tok<'a>>, String> {
        let d = self.data;
        let at = |i: usize| d.get(i).copied();
        let word = |b: u8| !is_white(b) && !is_delim(b);
        loop {
            while at(self.at).is_some_and(is_white) {
                self.at += 1;
            }
            if at(self.at) == Some(b'%') {
                while at(self.at).is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
                continue;
            }
            break;
        }
        let Some(c) = at(self.at) else {
            return Ok(None);
        };
        match c {
            b'(' => {
                let mut depth = 0usize;
                while let Some(b) = at(self.at) {
                    match b {
                        b'\\' => self.at += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                self.at += 1;
                                return Ok(Some(Tok::Str));
                            }
                        }
                        _ => {}
                    }
                    self.at += 1;
                }
                Err("unclosed string".into())
            }
            b'<' if at(self.at + 1) == Some(b'<') => {
                self.at += 2;
                Ok(Some(Tok::Open))
            }
            b'>' if at(self.at + 1) == Some(b'>') => {
                self.at += 2;
                Ok(Some(Tok::Word(b">>")))
            }
            b'<' => {
                let start = self.at + 1;
                let rest = d.get(start..).unwrap_or_default();
                let Some(end) = rest.iter().position(|&b| b == b'>') else {
                    return Err("unclosed hexadecimal string".into());
                };
                let mut digits = Vec::with_capacity(end);
                for &b in rest.iter().take(end) {
                    if is_white(b) {
                        continue;
                    }
                    match (b as char).to_digit(16) {
                        Some(v) => digits.push(v as u8),
                        None => return Err("invalid hexadecimal string".into()),
                    }
                }
                if digits.len() % 2 == 1 {
                    digits.push(0);
                }
                self.at = start + end + 1;
                Ok(Some(Tok::Hex(
                    digits
                        .chunks(2)
                        .map(|p| p.iter().fold(0u8, |acc, &v| acc << 4 | v))
                        .collect(),
                )))
            }
            b'[' | b']' | b'{' | b'}' | b')' | b'>' => {
                let start = self.at;
                self.at += 1;
                Ok(Some(Tok::Word(d.get(start..self.at).unwrap_or_default())))
            }
            b'/' => {
                let start = self.at + 1;
                self.at = start;
                while at(self.at).is_some_and(word) {
                    self.at += 1;
                }
                Ok(Some(Tok::Name(d.get(start..self.at).unwrap_or_default())))
            }
            _ => {
                let start = self.at;
                while at(self.at).is_some_and(word) {
                    self.at += 1;
                }
                let text = d.get(start..self.at).unwrap_or_default();
                Ok(Some(
                    match std::str::from_utf8(text).ok().and_then(|s| s.parse().ok()) {
                        Some(v) => Tok::Int(v),
                        None => Tok::Word(text),
                    },
                ))
            }
        }
    }
}

/// The parsed body of a CMap before the indexes are built.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    wmode: u8,
    usecmap: Option<Vec<u8>>,
    spaces: Vec<Space>,
    cids: Vec<Record>,
    notdefs: Vec<Record>,
    count: Counts,
    /// The data ends inside a section or is no longer tokens.
    broken: bool,
    /// Why the dictionary's `/UseCMap` was not taken.
    ignored: Option<String>,
    /// That `/UseCMap` named or was a base, so without any mapping the stream is unreadable.
    baseless: bool,
}

/// What the closed sections of a body held beside their entries.
#[derive(Clone, Debug, Default)]
struct Counts {
    dropped: BTreeMap<&'static str, usize>,
    /// Records dropped for a name in them.
    named: usize,
    /// `bfchar` and `bfrange` entries read as CID entries.
    bf: usize,
    long: bool,
}

impl Counts {
    fn drop(&mut self, why: &'static str) {
        *self.dropped.entry(why).or_default() += 1;
    }
}

impl Parsed {
    /// The name of the `usecmap` base of the body.
    pub(crate) fn usecmap(&self) -> Option<&[u8]> {
        self.usecmap.as_deref()
    }

    /// The bytes of the entries for `Spent::held`: they stay while the base is read.
    pub(crate) fn weight(&self) -> usize {
        std::mem::size_of::<Record>() * (self.cids.len() + self.notdefs.len())
            + std::mem::size_of::<Space>() * self.spaces.len()
    }

    /// The dictionary's `/UseCMap` is not taken for the reason `why`. When it is a name or a
    /// stream (`base`), a CMap without any mapping is then [`CMapFaultKind::NoMapping`]; any other
    /// object is as no key.
    pub(crate) fn ignore_base(&mut self, why: String, base: bool) {
        self.ignored = Some(why);
        self.baseless = base;
    }
}

/// A section of entries of a CMap body.
#[derive(Clone, Copy, Debug)]
struct Section {
    end: &'static [u8],
    entry: Entry,
    /// The number of tokens of an entry.
    arity: usize,
}

/// What an entry of a section is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Entry {
    Space,
    Cid,
    Notdef,
    /// `bfchar` or `bfrange`: a CID entry when its destination is 2 bytes.
    Bf,
}

fn section(word: &[u8]) -> Option<Section> {
    let (end, entry, arity): (&[u8], Entry, usize) = match word {
        b"begincodespacerange" => (b"endcodespacerange", Entry::Space, 2),
        b"begincidrange" => (b"endcidrange", Entry::Cid, 3),
        b"begincidchar" => (b"endcidchar", Entry::Cid, 2),
        b"beginnotdefrange" => (b"endnotdefrange", Entry::Notdef, 3),
        b"beginnotdefchar" => (b"endnotdefchar", Entry::Notdef, 2),
        b"beginbfrange" => (b"endbfrange", Entry::Bf, 3),
        b"beginbfchar" => (b"endbfchar", Entry::Bf, 2),
        _ => return None,
    };
    Some(Section { end, entry, arity })
}

/// The entries of the section `lex` stands in, up to its end word; `false`: it has none. An error
/// is a limit or a token whose reading by gs is not measured.
fn entries(
    lex: &mut Lexer<'_>,
    out: &mut Parsed,
    section: Section,
    seq: &mut u32,
) -> Result<bool, CMapFault> {
    let mut buf: Vec<Tok<'_>> = Vec::with_capacity(3);
    // The depth in an array of a `bf*` section: one token, its opening bracket.
    let mut depth = 0usize;
    loop {
        let Ok(Some(t)) = lex.next() else {
            return Ok(false);
        };
        if t == Tok::Word(section.end) {
            break;
        }
        match t {
            Tok::Hex(_) | Tok::Int(_) | Tok::Name(_) if depth == 0 => buf.push(t),
            _ if section.entry == Entry::Bf => {
                let inside = depth > 0;
                match t {
                    Tok::Word(b"[") => depth += 1,
                    Tok::Word(b"]") => depth = depth.saturating_sub(1),
                    _ => {}
                }
                if !inside {
                    buf.push(t);
                }
            }
            _ => {
                return Err(CMapFault::new(
                    CMapFaultKind::Broken,
                    "a record section holds something that is neither a code nor a number",
                ));
            }
        }
        if buf.len() == section.arity {
            let items = std::mem::take(&mut buf);
            *seq = seq.saturating_add(1);
            record(out, section.entry, items, *seq)?;
        }
    }
    if !buf.is_empty() {
        out.count.drop("incomplete entry");
    }
    Ok(true)
}

/// Parse the body of a CMap stream; the base (`usecmap` of the body or `/UseCMap` of the
/// dictionary) is looked up by the caller, then [`assemble`]. The data that stops being tokens, or
/// ends inside a section, ends the parse: the sections closed before stay.
///
pub(crate) fn parse_body(data: &[u8]) -> Result<Parsed, CMapFault> {
    let mut lex = Lexer { data, at: 0 };
    let mut out = Parsed::default();
    let mut prev: Vec<Tok<'_>> = Vec::new();
    let mut seq = 0u32;
    loop {
        let tok = match lex.next() {
            Ok(Some(tok)) => tok,
            Ok(None) => break,
            Err(_) => {
                out.broken = true;
                break;
            }
        };
        if let Tok::Word(word) = tok {
            if let Some(section) = section(word) {
                let before = (out.spaces.len(), out.cids.len(), out.notdefs.len());
                let count = out.count.clone();
                if !entries(&mut lex, &mut out, section, &mut seq)? {
                    out.spaces.truncate(before.0);
                    out.cids.truncate(before.1);
                    out.notdefs.truncate(before.2);
                    out.count = count;
                    out.broken = true;
                    break;
                }
                prev.clear();
                continue;
            }
            match word {
                b"usecmap" => {
                    if let Some(Tok::Name(name)) = prev.last() {
                        out.usecmap = Some(name.to_vec());
                    }
                }
                b"def" => {
                    if let [.., Tok::Name(key), value] = prev.as_slice()
                        && *key == b"WMode"
                        && let Tok::Int(v) = value
                    {
                        out.wmode = u8::from(*v == 1);
                    }
                }
                _ => {}
            }
        }
        prev.push(tok);
        if prev.len() > 2 {
            prev.remove(0);
        }
    }
    Ok(out)
}

/// An entry of a section: a codespace range or a range; an invalid one is dropped with a count.
fn record(out: &mut Parsed, entry: Entry, items: Vec<Tok<'_>>, seq: u32) -> Result<(), CMapFault> {
    let hex = |t: &Tok<'_>| match t {
        Tok::Hex(h) => Some(h.clone()),
        _ => None,
    };
    if entry != Entry::Bf && items.iter().any(|t| matches!(t, Tok::Name(_))) {
        out.count.named += 1;
        return Ok(());
    }
    if let (Entry::Bf, Some(to)) = (entry, items.last())
        && !matches!(to, Tok::Hex(h) if h.len() == 2)
    {
        out.count
            .drop("bfchar or bfrange destination other than 2 bytes");
        return Ok(());
    }
    let (lo, hi, cid) = match (entry, items.as_slice()) {
        (Entry::Space, [a, b]) => (hex(a), hex(b), Some(0)),
        (Entry::Bf, [a, Tok::Hex(to)]) => (hex(a), hex(a), Some(value(to) as i64)),
        (Entry::Bf, [a, b, Tok::Hex(to)]) => (hex(a), hex(b), Some(value(to) as i64)),
        (_, [a, b, Tok::Int(c)]) => (hex(a), hex(b), Some(*c)),
        (_, [a, Tok::Int(c)]) => (hex(a), hex(a), Some(*c)),
        _ => (None, None, None),
    };
    let (Some(lo), Some(hi), Some(cid)) = (lo, hi, cid) else {
        out.count.drop("not a code and a number");
        return Ok(());
    };
    if lo.len() != hi.len() || lo.is_empty() {
        out.count.drop("lo and hi of different lengths");
        return Ok(());
    }
    if lo.len() > MAX_CODE {
        out.count.drop("code longer than 8 bytes");
        return Ok(());
    }
    if lo.iter().zip(&hi).any(|(a, b)| a > b) {
        out.count.drop("lo > hi");
        return Ok(());
    }
    if !(0..=i64::from(u32::MAX)).contains(&cid) {
        out.count.drop("CID outside 0…2³² − 1");
        return Ok(());
    }
    if lo.len() > 4 {
        out.count.long = true;
    }
    let n = lo.len();
    let mut a = [0u8; MAX_CODE];
    let mut b = [0u8; MAX_CODE];
    for (x, &y) in a.iter_mut().zip(&lo) {
        *x = y;
    }
    for (x, &y) in b.iter_mut().zip(&hi) {
        *x = y;
    }
    match entry {
        Entry::Space => {
            if out.spaces.len() >= MAX_SPACES {
                return Err(too_many_spaces());
            }
            out.spaces.push(Space {
                len: n,
                lo: a,
                hi: b,
            });
        }
        _ => {
            if out.cids.len() + out.notdefs.len() >= MAX_RECORDS {
                return Err(CMapFault::limit(format!(
                    "more than {MAX_RECORDS} CMap entries"
                )));
            }
            let r = Record {
                seq,
                len: n,
                lo: a,
                hi: b,
                cid: cid as u64,
            };
            match entry {
                Entry::Notdef => out.notdefs.push(r),
                _ => out.cids.push(r),
            }
            out.count.bf += usize::from(entry == Entry::Bf);
        }
    }
    Ok(())
}

fn too_many_spaces() -> CMapFault {
    CMapFault::limit(format!("more than {MAX_SPACES} code spaces"))
}

/// The codespace ranges of a CMap that has none, from its entries: with one code length all codes
/// of it; with several, for each length the first bytes of its entries, touching ones together,
/// before any bytes.
fn spaces_of<'r>(records: impl Iterator<Item = &'r Record>) -> Vec<Space> {
    // Per length, how many entries more begin than have ended at a first byte.
    let mut firsts: BTreeMap<usize, [i64; 257]> = BTreeMap::new();
    for r in records {
        let steps = firsts.entry(r.len).or_insert([0; 257]);
        for (at, step) in [(usize::from(r.lo[0]), 1), (usize::from(r.hi[0]) + 1, -1)] {
            if let Some(count) = steps.get_mut(at) {
                *count += step;
            }
        }
    }
    let one = firsts.len() == 1;
    let mut out = Vec::new();
    for (len, steps) in firsts {
        let mut push = |lo: u8, hi: u8| {
            let mut space = Space {
                len,
                lo: [0; MAX_CODE],
                hi: [0; MAX_CODE],
            };
            space.hi.iter_mut().take(len).for_each(|b| *b = 0xFF);
            (space.lo[0], space.hi[0]) = (lo, hi);
            out.push(space);
        };
        if one {
            push(0, 0xFF);
            continue;
        }
        let (mut open, mut from) = (0i64, None);
        for (byte, step) in (0u8..=0xFF).zip(&steps) {
            open += step;
            match from {
                None if open > 0 => from = Some(byte),
                Some(lo) if open == 0 => {
                    push(lo, byte - 1);
                    from = None;
                }
                _ => {}
            }
        }
        if let Some(lo) = from {
            push(lo, 0xFF);
        }
    }
    out
}

/// A CMap from the parsed body and the base.
pub(crate) fn assemble(parsed: Parsed, base: Option<Arc<CMap>>) -> Result<CMap, CMapFault> {
    let own = !(parsed.cids.is_empty() && parsed.notdefs.is_empty());
    let mapped = own || base.as_ref().is_some_and(|b| b.mapped);
    let mut all: Vec<Space> = base.as_ref().map(|b| b.spaces.clone()).unwrap_or_default();
    all.extend(parsed.spaces.iter().copied());
    // A chain of bases with the same ranges must not add up to the limit; the last of equal ranges
    // stays, since the order of the ranges decides `Decoded::gs_differs`.
    let mut spaces: Vec<Space> = Vec::with_capacity(all.len());
    for space in all.iter().rev() {
        if !spaces.contains(space) {
            spaces.push(*space);
        }
    }
    spaces.reverse();
    let mut repairs = Vec::new();
    if let Some(why) = &parsed.ignored {
        repairs.push(why.clone());
    }
    if parsed.broken {
        repairs.push(
            "CMap stream breaks off (ISO 32000-2 9.7.5.4): the sections closed before are read"
                .into(),
        );
    }
    if parsed.count.named > 0 {
        repairs.push(format!(
            "CMap entries that hold a name (ISO 32000-2 9.7.5.4) dropped: {}",
            parsed.count.named
        ));
    }
    if parsed.count.bf > 0 {
        repairs.push(format!(
            "CMap bfchar and bfrange entries (ISO 32000-2 9.7.5.4: for ToUnicode only) read as \
             CID entries: {}",
            parsed.count.bf
        ));
    }
    if spaces.is_empty() && own {
        repairs.push(
            "CMap stream without a codespace range (ISO 32000-2 9.7.5.4): the code lengths are \
             those of its entries"
                .into(),
        );
        spaces = spaces_of(parsed.cids.iter().chain(&parsed.notdefs));
    }
    if spaces.len() > MAX_SPACES {
        return Err(too_many_spaces());
    }
    let unreadable = parsed.broken || parsed.count.named > 0 || parsed.baseless;
    if spaces.is_empty() || !mapped && unreadable {
        return Err(CMapFault::new(
            CMapFaultKind::NoMapping,
            "no code space or no entry",
        ));
    }
    let mut lens: Vec<usize> = spaces.iter().map(|s| s.len).collect();
    lens.sort_unstable();
    lens.dedup();
    let mut notes = Vec::new();
    for (why, count) in &parsed.count.dropped {
        notes.push(format!("CMap entries dropped ({why}): {count}"));
    }
    if parsed.count.long {
        notes.push(
            "CMap codes longer than 4 bytes (a violation of ISO 32000-1 §9.7.6.2): read".into(),
        );
    }
    let cids = Table::new(parsed.cids, false).map_err(CMapFault::limit)?;
    let notdefs = Table::new(parsed.notdefs, true).map_err(CMapFault::limit)?;
    let below = base.as_ref().map_or([0, 0], |b| b.wide);
    let wide = [below[0] + cids.wide.len(), below[1] + notdefs.wide.len()];
    if wide.iter().any(|&n| n > MAX_WIDE) {
        return Err(CMapFault::limit(format!(
            "more than {MAX_WIDE} CMap ranges that change more than the last byte, together with the base"
        )));
    }
    let hops = base.as_ref().map_or(0, |b| b.hops + 1);
    Ok(CMap {
        wmode: parsed.wmode,
        spaces,
        lens,
        cids,
        notdefs,
        base,
        hops,
        wide,
        notes,
        repairs,
        mapped,
        by_four: false,
    })
}

/// Unpack the blob `compressed` into exactly `expected` bytes; otherwise an error, not a panic.
#[doc(hidden)]
pub fn unpack(compressed: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected);
    let reader = brotli_decompressor::Decompressor::new(compressed, 4096);
    reader
        .take(expected as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("CMap blob did not decompress: {e}"))?;
    if out.len() != expected {
        return Err(format!(
            "CMap blob: {} bytes instead of {expected}",
            out.len()
        ));
    }
    Ok(out)
}

/// The lines of the index: name, offset, length, SHA-256.
#[doc(hidden)]
pub fn index() -> impl Iterator<Item = (&'static str, usize, usize, &'static str)> {
    INDEX.lines().filter_map(|line| {
        let mut parts = line.split(' ');
        let name = parts.next()?;
        let at = parts.next()?.parse().ok()?;
        let len = parts.next()?.parse().ok()?;
        let sum = parts.next()?;
        Some((name, at, len, sum))
    })
}

/// The compressed blob (the tests check the size threshold and corrupt a copy).
#[doc(hidden)]
pub fn compressed() -> &'static [u8] {
    BLOB
}

/// The unpacked blob: once per process.
#[doc(hidden)]
pub fn blob() -> Result<&'static [u8], String> {
    static UNPACKED: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    UNPACKED
        .get_or_init(|| {
            let total = index().map(|(_, at, len, _)| at + len).max().unwrap_or(0);
            unpack(BLOB, total)
        })
        .as_deref()
        .map_err(Clone::clone)
}

/// The bytes of a CMap file by name.
fn file(name: &[u8]) -> Option<Result<&'static [u8], String>> {
    let (_, at, len, _) = index().find(|(n, ..)| n.as_bytes() == name)?;
    Some(blob().and_then(|b| {
        b.get(at..at + len)
            .ok_or_else(|| "CMap index beyond the blob".to_string())
    }))
}

/// `Identity-H`, `Identity-V` as built-in text: the base of `usecmap` and `/UseCMap` (ISO 32000-2,
/// Table 116: predefined; Table 118: 'the name of a predefined CMap'), 2 bytes, CID = code; `-V` is
/// `/WMode 1`. The path of the font's `/Encoding /Identity-H|V` does not take them: there the CID
/// is two bytes of the string.
fn identity(name: &[u8]) -> Option<&'static [u8]> {
    match name {
        b"Identity-H" => Some(
            b"1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              1 begincidrange <0000> <FFFF> 0 endcidrange\n",
        ),
        b"Identity-V" => Some(
            b"/WMode 1 def\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              1 begincidrange <0000> <FFFF> 0 endcidrange\n",
        ),
        _ => None,
    }
}

/// The Type 0 `/Encoding` names outside ISO 32000-2 Table 116 that gs 10.08 reads exactly as
/// `Identity-H`, silently, at 72 and 300 ppi, on codes below 0x0100, at or above it and `<FFFF>`.
/// Every other unknown name keeps its refusal: gs draws `Adobe-CNS1-8`, `Adobe-Identity-0`,
/// `Identity` and the `-UCS2` names otherwise, with the font that stands in for a font name the
/// resources lack ([`CMapFaultKind::UnknownName`]).
///
const READ_AS_IDENTITY_H: [&str; 24] = [
    "Adobe-CNS1-0",
    "Adobe-CNS1-1",
    "Adobe-CNS1-2",
    "Adobe-CNS1-3",
    "Adobe-CNS1-4",
    "Adobe-CNS1-5",
    "Adobe-CNS1-6",
    "Adobe-CNS1-7",
    "Adobe-GB1-0",
    "Adobe-GB1-1",
    "Adobe-GB1-2",
    "Adobe-GB1-3",
    "Adobe-GB1-4",
    "Adobe-GB1-5",
    "Adobe-Japan1-0",
    "Adobe-Japan1-1",
    "Adobe-Japan1-2",
    "Adobe-Japan1-3",
    "Adobe-Japan1-4",
    "Adobe-Japan1-5",
    "Adobe-Japan1-6",
    "Adobe-Korea1-0",
    "Adobe-Korea1-1",
    "Adobe-Korea1-2",
];

/// An unknown Type 0 `/Encoding` name that is read as `Identity-H`, as gs does.
///
pub(crate) fn read_as_identity_h(name: &[u8]) -> bool {
    READ_AS_IDENTITY_H.iter().any(|n| n.as_bytes() == name)
}

/// A predefined CMap by name: once per process. `None` means the name is not among the 141 and not
/// `Identity-H`/`-V`.
pub(crate) fn predefined(name: &[u8]) -> Option<Result<Arc<CMap>, String>> {
    predefined_at(name, 0)
}

fn predefined_at(name: &[u8], depth: usize) -> Option<Result<Arc<CMap>, String>> {
    type Cache = Mutex<BTreeMap<Vec<u8>, Result<Arc<CMap>, String>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(found) = cache.lock().ok()?.get(name) {
        return Some(found.clone());
    }
    let data = match identity(name) {
        Some(data) => data,
        None => match file(name)? {
            Ok(data) => data,
            Err(e) => return Some(Err(e)),
        },
    };
    let built = (|| {
        let parsed = parse_body(data).map_err(|e| e.text)?;
        let base = match &parsed.usecmap {
            Some(base) if depth < MAX_DEPTH => match predefined_at(base, depth + 1) {
                Some(found) => Some(found?),
                None => return Err(format!("usecmap /{}: no such CMap", quoted(base))),
            },
            Some(_) => return Err(format!("usecmap deeper than {MAX_DEPTH}")),
            None => None,
        };
        assemble(parsed, base).map(Arc::new).map_err(|e| e.text)
    })();
    // The parse ran without a lock: another thread may have been first, so its `Arc` is taken.
    match cache.lock() {
        Ok(mut cache) => Some(cache.entry(name.to_vec()).or_insert(built).clone()),
        Err(_) => Some(built),
    }
}

/// A parsed predefined CMap (tests).
#[doc(hidden)]
pub fn load_predefined(name: &str) -> Option<Result<Arc<CMap>, String>> {
    predefined(name.as_bytes())
}

/// Parse the CMap stream `data` with a base by name (tests, R13 bombs).
#[doc(hidden)]
pub fn load_stream(data: &[u8]) -> Result<CMap, CMapFault> {
    let parsed = parse_body(data)?;
    let base = parsed.usecmap().map(body_base).transpose()?;
    assemble(parsed, base)
}

/// The base by the name in the body of a stream (`usecmap`).
pub(crate) fn body_base(name: &[u8]) -> Result<Arc<CMap>, CMapFault> {
    match predefined(name) {
        Some(found) => found.map_err(|why| CMapFault::new(CMapFaultKind::Broken, why)),
        None => Err(CMapFault::new(
            CMapFaultKind::UnknownBase,
            format!("CMap stream: usecmap /{} is unknown", quoted(name)),
        )),
    }
}

/// The division of a string into codes (tests, R13 bombs): CIDs and code lengths.
#[doc(hidden)]
pub fn split(cmap: &CMap, bytes: &[u8]) -> Vec<(u32, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(rest) = bytes.get(at..).filter(|r| !r.is_empty()) {
        let d = cmap.decode(rest);
        out.push((d.cid, d.len));
        at += d.len.max(1);
    }
    out
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bounds {
    use super::*;

    /// A section holds as many items of destination arrays as a map has codes, in one array or in
    /// several.
    #[test]
    fn the_items_of_destination_arrays_have_a_count() {
        let section = |arrays: &[usize]| {
            let ranges: String = (arrays.iter())
                .map(|&items| format!("<00> <01> [{}]\n", "/a".repeat(items)))
                .collect();
            format!("1 beginbfrange\n{ranges}endbfrange").into_bytes()
        };
        let text = |arrays: &[usize]| text_entries(&section(arrays), MAX_RECORDS).map(|_| ());
        let past = Err(too_many_entries());
        assert_eq!(text(&[MAX_RECORDS + 1]), past);
        assert_eq!(text(&[MAX_RECORDS / 2, MAX_RECORDS / 2 + 1]), past);
        assert_eq!(text(&[MAX_RECORDS]), Ok(()));
        let subst = |items: usize| subst_entries(&section(&[items]), &mut 0).map(|_| ());
        assert_eq!(subst(MAX_RECORDS + 1), past);
        assert_eq!(subst(MAX_RECORDS), Ok(()));
    }
}
