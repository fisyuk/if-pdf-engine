//! Unicode lists of a CID for choosing the substitution glyph of a non-embedded CID font: for a
//! CID, a list of Unicode values; the glyph is that of the first Unicode value of the list that is
//! in the font cmap; if the list exists but none of its values is in the font, GID 0; if there is
//! no list, GID = CID.
//!
//!
//! The base is the inversion of the Adobe Uni-CMap of the same ROS from the `ifpdf-content` blob
//! (release 20171205): the CMaps in the order [`ORDER`], in each the two-byte codes 0000…FFFF in
//! ascending order; a code with a CID entry (not notdef) appends the Unicode value = the code to
//! the list of its CID, if it is not there. Where gs differs, there are the exceptions
//! `fonts/cjk/gs-cid2unicode.txt` (gs measured as an external program). The ROS lists are built
//! once per process.
//!
//! The text of a CID ([`text`]) is another table: the lists follow the code points, so a
//! radical stands before the usual character, and they must stay so for the glyph.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

/// The ROS (`/Ordering` with `/Registry (Adobe)`) and the base Uni-CMap by ordering.
const ORDER: [(&[u8], &[&str]); 4] = [
    (
        b"Japan1",
        &[
            "UniJIS-UCS2-H",
            "UniJIS-UCS2-V",
            "UniJIS-UCS2-HW-H",
            "UniJIS-UCS2-HW-V",
        ],
    ),
    (b"GB1", &["UniGB-UCS2-H", "UniGB-UCS2-V"]),
    (b"CNS1", &["UniCNS-UCS2-H", "UniCNS-UCS2-V"]),
    (b"Korea1", &["UniKS-UCS2-H", "UniKS-UCS2-V"]),
];

/// Exceptions to the base: 'ROS CID[-CID] u1[,u2…]|-'.
static EXCEPTIONS: &str = include_str!("../fonts/cjk/gs-cid2unicode.txt");

/// The texts of the CIDs of the collections of [`TEXT_INDEX`], one after another, compressed: per
/// CID from 0 its text and a line feed (`fonts/cid2text/make.py`).
static TEXT_BLOB: &[u8] = include_bytes!("../fonts/cid2text/cid2text.br");

/// The lines of the index: ordering, offset, length, CIDs, SHA-256.
static TEXT_INDEX: &str = include_str!("../fonts/cid2text/index.txt");

/// The Unicode lists of CIDs of one ROS.
#[derive(Debug, Default)]
pub struct Lists {
    map: HashMap<u32, Box<[u32]>>,
}

impl Lists {
    /// A Unicode list of a CID; `None` means there is no list (GID = CID).
    pub fn get(&self, cid: u32) -> Option<&[u32]> {
        self.map.get(&cid).map(|l| &l[..])
    }

    /// CIDs with a list.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// There are no lists.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// The lists of the ROS `ordering` (once per process); `None` if the ROS is not one of the four or
/// the CMap blob did not decompress.
pub fn lists(ordering: &[u8]) -> Option<Arc<Lists>> {
    static BUILT: [OnceLock<Option<Arc<Lists>>>; 4] = [const { OnceLock::new() }; 4];
    let i = ORDER.iter().position(|(o, _)| *o == ordering)?;
    BUILT.get(i)?.get_or_init(|| build(i).map(Arc::new)).clone()
}

/// The text of a CID of the Adobe collection `ordering` (ISO 32000-2 §9.10.2): the character, or
/// several, of the CMap `Adobe-<ordering>-UCS2`, corrected by the rule of `fonts/cid2text/make.py`.
/// `None`: another ordering, a CID past the table or without a character. KR has texts and no
/// [`lists`].
pub fn text(ordering: &[u8], cid: u32) -> Option<&'static str> {
    static TEXTS: OnceLock<Option<Texts>> = OnceLock::new();
    let texts = TEXTS.get_or_init(Texts::unpack).as_ref()?;
    let (_, lines) = texts.parts.iter().find(|(o, _)| o.as_bytes() == ordering)?;
    let line = lines.get(usize::try_from(cid).ok()?)?.clone();
    let found = texts.data.get(line.start as usize..line.end as usize)?;
    (!found.is_empty()).then_some(found)
}

/// The unpacked texts.
struct Texts {
    data: String,
    /// The ordering and the place of the text of each CID in `data`.
    parts: Vec<(&'static str, Vec<Range<u32>>)>,
}

impl Texts {
    fn unpack() -> Option<Texts> {
        let index = TEXT_INDEX.lines().map(|line| {
            let mut words = line.split(' ');
            let ordering = words.next()?;
            let at: usize = words.next()?.parse().ok()?;
            let len: usize = words.next()?.parse().ok()?;
            Some((ordering, at, at.checked_add(len)?))
        });
        let index = index.collect::<Option<Vec<_>>>()?;
        let total = index.iter().map(|&(_, _, end)| end).max()?;
        let bytes = ifpdf_content::cmap::unpack(TEXT_BLOB, total).ok()?;
        let data = String::from_utf8(bytes).ok()?;
        let mut parts = Vec::with_capacity(index.len());
        for (ordering, at, end) in index {
            let mut from = u32::try_from(at).ok()?;
            let mut lines = Vec::new();
            for line in data.get(at..end)?.split_terminator('\n') {
                let to = from + u32::try_from(line.len()).ok()?;
                lines.push(from..to);
                from = to + 1;
            }
            parts.push((ordering, lines));
        }
        Some(Texts { data, parts })
    }
}

fn build(i: usize) -> Option<Lists> {
    let (ordering, names) = ORDER.get(i)?;
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    for name in *names {
        let cmap = ifpdf_content::cmap::load_predefined(name)?.ok()?;
        for code in 0u16..=u16::MAX {
            if let Some(cid) = cmap.mapped(&code.to_be_bytes()) {
                let list = map.entry(cid).or_default();
                let u = u32::from(code);
                if !list.contains(&u) {
                    list.push(u);
                }
            }
        }
    }
    for line in EXCEPTIONS.lines() {
        let mut parts = line.split_whitespace();
        let (Some(ros), Some(span), Some(value)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if line.starts_with('#') || ros.as_bytes() != *ordering {
            continue;
        }
        let (lo, hi) = match span.split_once('-') {
            Some((a, b)) => (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?),
            None => {
                let a = span.parse::<u32>().ok()?;
                (a, a)
            }
        };
        let us: Vec<u32> = if value == "-" {
            Vec::new()
        } else {
            value
                .split(',')
                .map(|h| u32::from_str_radix(h, 16).ok())
                .collect::<Option<_>>()?
        };
        for (k, cid) in (lo..=hi).enumerate() {
            let list = match us.as_slice() {
                [u] if lo != hi => vec![u + k as u32],
                _ => us.clone(),
            };
            map.insert(cid, list);
        }
    }
    Some(Lists {
        map: map
            .into_iter()
            .filter(|(_, l)| !l.is_empty())
            .map(|(cid, l)| (cid, l.into_boxed_slice()))
            .collect(),
    })
}
