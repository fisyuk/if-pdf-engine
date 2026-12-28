//! The program of an embedded Symbol or ZapfDingbats: a Type 1 program (Adobe Type 1 Font Format;
//! ISO 32000-2 §9.9.1, `FontFile`) made of the glyphs of the two files of `Substitute::Symbolic`:
//! their clear text with the licence, a new `/Encoding`, the glyphs that the codes draw with the
//! widths of the codes in `hsbw`. It reads only those two files, so its grammar is theirs: anything
//! else is an error.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_freetype::{Face, Library, LoadFlags};

use super::sfnt::{EMPTY_NAME, Facts, Slot};
use crate::bytes::{byte, find, slice};
use crate::type1::{CHARSTRING_KEY, EEXEC_KEY, decrypt, decrypt_with, encrypt, find_key};
use crate::type1::{font_name, split, token};

/// The charstring command `hsbw` (Adobe Type 1 Font Format, 6.4).
const HSBW: u8 = 13;
/// An empty glyph after its `hsbw`: `endchar`.
const ENDCHAR: u8 = 14;
/// The operators of the two files after a charstring and before its bytes.
const RD: &[u8] = b" RD ";
const ND: &[u8] = b" ND\n";
/// The end of the encrypted part, which the clear text follows.
const CLOSE: &[u8] = b"mark currentfile closefile\n";
const NOTDEF: &[u8] = b".notdef";

/// One glyph of the file: its name, its charstring without the lead bytes.
struct Glyph {
    name: Vec<u8>,
    charstring: Vec<u8>,
}

/// A parsed file.
pub(crate) struct Source {
    /// The clear text before and after the value of `/Encoding`; the second ends with `eexec` and a
    /// line feed.
    clear: [Vec<u8>; 2],
    /// The decrypted part up to the count of `/CharStrings`, and what follows the glyphs.
    head: Vec<u8>,
    tail: Vec<u8>,
    glyphs: Vec<Glyph>,
    pub facts: Facts,
}

/// The assembled program.
pub(crate) struct Built {
    pub bytes: Vec<u8>,
    pub glyphs: usize,
    /// `/Length1`–`/Length3` (ISO 32000-2, Table 125).
    pub lengths: [usize; 3],
    /// `/CharSet`: every glyph name but `.notdef`.
    pub charset: Vec<u8>,
}

/// The number `v` of a charstring (Adobe Type 1 Font Format, 6.2). A number over 32,000 needs a
/// `div` after it: there is no such width.
fn number(v: i32) -> Result<Vec<u8>, String> {
    Ok(match v {
        -107..=107 => vec![(v + 139) as u8],
        108..=1131 => vec![((v - 108) >> 8) as u8 + 247, (v - 108) as u8],
        -1131..=-108 => vec![((-v - 108) >> 8) as u8 + 251, (-v - 108) as u8],
        -32000..=32000 => {
            let mut out = vec![255];
            out.extend(v.to_be_bytes());
            out
        }
        _ => return Err(format!("the width {v} is over 32000")),
    })
}

/// The number at `at` of a charstring and the offset after it.
fn read_number(cs: &[u8], at: usize) -> Option<(i32, usize)> {
    let first = i32::from(byte(cs, at)?);
    let next = || byte(cs, at + 1).map(i32::from);
    Some(match first {
        32..=246 => (first - 139, at + 1),
        247..=250 => ((first - 247) * 256 + next()? + 108, at + 2),
        251..=254 => (-(first - 251) * 256 - next()? - 108, at + 2),
        255 => (
            i32::from_be_bytes(slice(cs, at + 1, at + 5)?.try_into().ok()?),
            at + 5,
        ),
        _ => return None,
    })
}

/// The width of a charstring that begins with a side bearing, a width and `hsbw`; the offsets of the
/// width and of what follows the command.
fn width(cs: &[u8]) -> Option<(i32, usize, usize)> {
    let (_, at) = read_number(cs, 0)?;
    let (width, end) = read_number(cs, at)?;
    (byte(cs, end)? == HSBW).then_some((width, at, end + 1))
}

/// The charstring with another width: the side bearing and the outline stay.
fn with_width(cs: &[u8], aw: u16) -> Result<Vec<u8>, String> {
    let bad = || "a charstring without hsbw".to_string();
    let (_, at, end) = width(cs).ok_or_else(bad)?;
    let mut out = slice(cs, 0, at).ok_or_else(bad)?.to_vec();
    out.extend(number(i32::from(aw))?);
    out.push(HSBW);
    out.extend(cs.get(end..).ok_or_else(bad)?);
    Ok(out)
}

/// The numbers of the value of `key` in the clear text: one, or those in braces.
fn numbers(clear: &[u8], key: &[u8]) -> Option<Vec<f64>> {
    let at = find_key(clear, key, 0)? + key.len();
    let rest = clear.get(at..)?;
    let end = rest.iter().position(|&b| b == b'\n')?;
    let text = std::str::from_utf8(rest.get(..end)?).ok()?;
    let value = match text.split_once('{') {
        Some((_, inner)) => inner.split_once('}')?.0,
        None => text.split_ascii_whitespace().next()?,
    };
    value
        .split_ascii_whitespace()
        .map(|n| n.parse().ok())
        .collect()
}

/// `text` split after the first `mark` at or after `from`.
fn after(text: &[u8], mark: &[u8], from: usize) -> Option<usize> {
    Some(find(text, mark, from)? + mark.len())
}

impl Source {
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        Self::read(data).ok_or_else(|| "a substitute of an unknown form".to_string())
    }

    fn read(data: &[u8]) -> Option<Self> {
        let (eexec, start) = split(data).ok()?;
        let clear = slice(data, 0, eexec)?;
        let encoding = find_key(clear, b"/Encoding", 0)? + b"/Encoding".len();
        let rest = after(clear, b"readonly def\n", encoding)?;
        let mut second = clear.get(rest..)?.to_vec();
        second.extend(b"eexec\n");
        let plain = decrypt(data.get(start..)?);
        let plain = plain.get(..after(&plain, CLOSE, 0)?)?;
        find(plain, b"/lenIV 4 def\n", 0)?;
        let head = after(plain, b"/CharStrings ", 0)?;
        let (count, _) = token(plain, head);
        let count: usize = std::str::from_utf8(count).ok()?.parse().ok()?;
        let mut at = after(plain, b" dict dup begin\n", head)?;
        let mut glyphs = Vec::new();
        while byte(plain, at) == Some(b'/') {
            let (name, end) = token(plain, at + 1);
            let (len, end) = token(plain, end);
            let len: usize = std::str::from_utf8(len).ok()?.parse().ok()?;
            let from = end + RD.len();
            let to = from.checked_add(len)?;
            if slice(plain, end, from)? != RD || slice(plain, to, to + ND.len())? != ND {
                return None;
            }
            let charstring = decrypt_with(slice(plain, from, to)?, CHARSTRING_KEY);
            let charstring = charstring.get(4..)?.to_vec();
            width(&charstring)?;
            glyphs.push(Glyph {
                name: name.to_vec(),
                charstring,
            });
            at = to + ND.len();
        }
        if glyphs.len() != count || glyphs.first()?.name != NOTDEF {
            return None;
        }
        let bbox: Vec<i16> = numbers(clear, b"/FontBBox")?
            .iter()
            .map(|v| *v as i16)
            .collect();
        let bbox: [i16; 4] = bbox.try_into().ok()?;
        // Table 120: `StemV` 0 is unknown.
        let stem = numbers(plain, b"/StdVW").and_then(|v| v.first().copied());
        Some(Self {
            clear: [slice(clear, 0, encoding)?.to_vec(), second],
            head: slice(plain, 0, head)?.to_vec(),
            tail: plain.get(at..)?.to_vec(),
            facts: Facts {
                upem: 1000,
                bbox,
                ascent: bbox[3],
                descent: bbox[1],
                cap: None,
                weight: None,
                stem: Some(stem.unwrap_or(0.0)),
                italic: *numbers(clear, b"/ItalicAngle")?.first()?,
                fixed: false,
                postscript: Some(font_name(data)?),
            },
            glyphs,
        })
    }

    /// The widths of the glyphs.
    pub fn widths(&self) -> Vec<u16> {
        let own = |g: &Glyph| width(&g.charstring).and_then(|(w, ..)| u16::try_from(w).ok());
        self.glyphs.iter().map(|g| own(g).unwrap_or(0)).collect()
    }

    /// The name of the glyph of a slot, if it is one of the file.
    pub fn name(&self, slot: &Slot) -> Option<&[u8]> {
        match slot {
            Slot::Glyph { gid, .. } => self
                .glyphs
                .get(usize::from(*gid))
                .map(|g| g.name.as_slice()),
            _ => None,
        }
    }

    /// The program of a font whose codes draw `slots`. The glyphs of the codes in the order of the
    /// file; with `whole` all of them, each with its own width. The first width of a glyph keeps its
    /// name, another one makes a copy `<glyph>.w<width>`: the part before the period gives the same
    /// character (AGL specification, 2). A code without drawing gets an empty glyph, a code that
    /// draws `.notdef` has no entry (T2).
    pub fn build(
        &self,
        slots: &[Slot; 256],
        whole: bool,
        library: &Library,
    ) -> Result<Built, String> {
        let bad = || "a glyph outside the substitute".to_string();
        let mut widths: BTreeMap<usize, Vec<u16>> = BTreeMap::from([(0, Vec::new())]);
        if whole {
            widths.extend(self.widths().into_iter().map(|own| vec![own]).enumerate());
        }
        let mut empties: Vec<u16> = Vec::new();
        for slot in slots {
            let (list, aw) = match slot {
                Slot::Glyph { gid, aw } => (widths.entry(usize::from(*gid)).or_default(), aw),
                Slot::Empty { aw } => (&mut empties, aw),
                Slot::Notdef => continue,
            };
            if !list.contains(aw) {
                list.push(*aw);
            }
        }
        let named = |name: &[u8], list: &[u16], aw: u16| -> Vec<u8> {
            let mut out = name.to_vec();
            if list.first() != Some(&aw) {
                out.extend(format!(".w{aw}").bytes());
            }
            out
        };
        // The glyphs of the output.
        let mut out: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for (gid, list) in &widths {
            let glyph = self.glyphs.get(*gid).ok_or_else(bad)?;
            if *gid == 0 {
                out.push((glyph.name.clone(), glyph.charstring.clone()));
                continue;
            }
            for aw in list {
                let name = named(&glyph.name, list, *aw);
                out.push((name, with_width(&glyph.charstring, *aw)?));
            }
        }
        for aw in &empties {
            let mut cs = number(0)?;
            cs.extend(number(i32::from(*aw))?);
            cs.extend([HSBW, ENDCHAR]);
            out.push((named(EMPTY_NAME, &empties, *aw), cs));
        }
        // The encoding.
        let mut codes: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
        for (code, slot) in (0u32..).zip(slots) {
            let name = match slot {
                Slot::Glyph { gid, aw } => {
                    let gid = usize::from(*gid);
                    let glyph = self.glyphs.get(gid).ok_or_else(bad)?;
                    named(&glyph.name, widths.get(&gid).ok_or_else(bad)?, *aw)
                }
                Slot::Empty { aw } => named(EMPTY_NAME, &empties, *aw),
                Slot::Notdef => continue,
            };
            codes.insert(code, name);
        }
        let [first, second] = &self.clear;
        let mut bytes = first.clone();
        bytes.extend(b" 256 array\n0 1 255 {1 index exch /.notdef put} for\n");
        for (code, name) in &codes {
            bytes.extend(format!("dup {code} /").bytes());
            bytes.extend(name);
            bytes.extend(b" put\n");
        }
        bytes.extend(b"readonly def\n");
        bytes.extend(second);
        let length1 = bytes.len();
        // The four lead bytes are zeros, in the charstrings too: the cipher of zeros begins with a
        // byte that is neither white space nor a hexadecimal digit, which marks the binary form
        // (7.2).
        let mut plain = vec![0u8; 4];
        plain.extend(&self.head);
        plain.extend(format!("{} dict dup begin\n", out.len()).bytes());
        for (name, cs) in &out {
            let mut lead = vec![0u8; 4];
            lead.extend(cs);
            plain.push(b'/');
            plain.extend(name);
            plain.extend(format!(" {}", lead.len()).bytes());
            plain.extend(RD);
            plain.extend(encrypt(&lead, CHARSTRING_KEY));
            plain.extend(ND);
        }
        plain.extend(&self.tail);
        bytes.extend(encrypt(&plain, EEXEC_KEY));
        let length2 = bytes.len() - length1;
        for _ in 0..8 {
            bytes.extend([b'0'; 64]);
            bytes.push(b'\n');
        }
        bytes.extend(b"cleartomark\n");
        let lengths = [length1, length2, bytes.len() - length1 - length2];
        check(&bytes, out.len(), &codes, library)?;
        let charset = out
            .iter()
            .filter(|(name, _)| name != NOTDEF)
            .flat_map(|(name, _)| [b"/", name.as_slice()].concat())
            .collect();
        Ok(Built {
            bytes,
            glyphs: out.len(),
            lengths,
            charset,
        })
    }
}

/// The program through FreeType before the write: every glyph loads, the codes have their names.
fn check(
    bytes: &[u8],
    glyphs: usize,
    codes: &BTreeMap<u32, Vec<u8>>,
    library: &Library,
) -> Result<(), String> {
    let failed = |e: String| format!("font rasteriser: {e}");
    let mut face = Face::new(library, Arc::from(bytes)).map_err(|e| failed(e.to_string()))?;
    if face.num_glyphs() as usize != glyphs {
        let seen = face.num_glyphs();
        return Err(failed(format!("{seen} glyphs of {glyphs}")));
    }
    for gid in 0..face.num_glyphs() {
        face.load(gid, LoadFlags::NO_SCALE)
            .map_err(|e| failed(format!("glyph {gid}: {e}")))?;
    }
    let own = face
        .charmaps()
        .iter()
        .position(|c| (c.platform_id, c.encoding_id) == CUSTOM)
        .ok_or_else(|| failed("no encoding".into()))?;
    face.select_charmap(own)
        .map_err(|e| failed(e.to_string()))?;
    let notdef: BTreeSet<u32> = (0..256).filter(|c| !codes.contains_key(c)).collect();
    for code in 0..256 {
        let gid = face.char_index(code).unwrap_or(0);
        let name = face.glyph_name(gid).ok().flatten().unwrap_or_default();
        let expected = codes.get(&code).map_or(NOTDEF, Vec::as_slice);
        if name.as_bytes() != expected || (gid == 0) != notdef.contains(&code) {
            return Err(failed(format!("the code {code} is /{name}")));
        }
    }
    Ok(())
}

/// The charmap of FreeType by the program's own encoding: Adobe, custom.
const CUSTOM: (u16, u16) = (7, 2);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fontmap;

    /// The names and widths of the program's codes, as FreeType reads them.
    fn read(bytes: &[u8]) -> Vec<(String, i64)> {
        let library = Library::new(&ifpdf_freetype::Limits::default()).unwrap();
        let mut face = Face::new(&library, Arc::from(bytes)).unwrap();
        let own = |c: &ifpdf_freetype::CharMap| (c.platform_id, c.encoding_id) == CUSTOM;
        let index = face.charmaps().iter().position(own).unwrap();
        face.select_charmap(index).unwrap();
        (0..256)
            .map(|code| {
                let gid = face.char_index(code).unwrap();
                let name = face.glyph_name(gid).unwrap().unwrap();
                let loaded = face.load(gid, LoadFlags::NO_SCALE).unwrap();
                (name, loaded.metrics.hori_advance)
            })
            .collect()
    }

    /// Both files with their own 256 codes, then a font whose codes ask for a second width of a
    /// glyph and an empty glyph: the program read again gives each code its glyph and width.
    #[test]
    fn codes_keep_their_glyphs_and_widths() {
        let library = Library::new(&ifpdf_freetype::Limits::default()).unwrap();
        for (file, data) in fontmap::SYMBOLIC_FILES {
            let source = Source::parse(data).unwrap();
            let own = read(data);
            let gid_of = |name: &str| {
                let found = |g: &Glyph| g.name == name.as_bytes();
                source.glyphs.iter().position(found).unwrap() as u16
            };
            let mut slots: [Slot; 256] = std::array::from_fn(|code| match own[code].0.as_str() {
                ".notdef" => Slot::Notdef,
                name => Slot::Glyph {
                    gid: gid_of(name),
                    aw: own[code].1 as u16,
                },
            });
            let built = source.build(&slots, false, &library).unwrap();
            assert_eq!(read(&built.bytes), own, "{file}");
            assert_eq!(built.glyphs, source.glyphs.len(), "{file}: every glyph");
            // Table 125: the clear text, the encrypted part, the zeros.
            let [one, two, three] = built.lengths;
            assert!(built.bytes[..one].ends_with(b"currentfile eexec\n"));
            assert!(built.bytes[one + two..].starts_with(&[b'0'; 64]));
            assert_eq!(one + two + three, built.bytes.len());

            let gid = gid_of(&own[65].0);
            slots[66] = Slot::Glyph { gid, aw: 1200 };
            slots[67] = Slot::Empty { aw: 300 };
            for whole in [false, true] {
                let built = source.build(&slots, whole, &library).unwrap();
                let mut expected = own.clone();
                expected[66] = (format!("{}.w1200", own[65].0), 1200);
                expected[67] = ("pdfe.empty".into(), 300);
                assert_eq!(read(&built.bytes), expected, "{file}, whole {whole}");
                // The glyphs of 66 and 67 are out of the subset.
                let kept = source.glyphs.len() + 2 - if whole { 0 } else { 2 };
                assert_eq!(built.glyphs, kept, "{file}, whole {whole}");
            }
        }
    }

    /// The numbers of 6.2 in each form, and a width put behind a negative side bearing.
    #[test]
    fn charstring_numbers() {
        for v in [
            0, 107, 108, 1131, 1132, 32000, -107, -108, -1131, -1132, -32000,
        ] {
            let bytes = number(v).unwrap();
            assert_eq!(read_number(&bytes, 0), Some((v, bytes.len())));
        }
        assert!(number(32001).is_err());
        let mut cs = number(-200).unwrap();
        cs.extend(number(500).unwrap());
        cs.extend([HSBW, ENDCHAR]);
        let out = with_width(&cs, 1200).unwrap();
        assert_eq!(read_number(&out, 0), Some((-200, 2)));
        assert_eq!(width(&out), Some((1200, 2, 8)));
        assert_eq!(out.last(), Some(&ENDCHAR));
    }
}
