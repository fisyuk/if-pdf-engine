//! The faces that show a character of an own appearance text the font of its `/DA` has no code for:
//! the Liberation face the engine gives for that font, then Symbol and ZapfDingbats, then PDFE CJK
//! Sans. Which face has which character is `data/own_faces.txt`, written by a test of `ifpdf-font`
//! from the programs, which this crate does not read.
use std::fmt::Write as _;
use std::sync::OnceLock;

use ifpdf_model::{Error, Object, Value};

use crate::font::{Font, FontKind};
use crate::memo::Memo;
use crate::own_codes::get;
use crate::substitute::{choose, map_entries};

/// The `pdf.by_standard` note of a text with such a character (measure `s381_shapes`, `ms_*`): gs
/// shows the bytes of the string as codes and never takes another face.
pub(crate) const OWN_FACE: &str = "annotation without /AP: a character its font has no code for is \
     shown in another face (ISO 32000-2 §7.9.2.2, §12.7.4.3)";

/// The names of the two faces of signs, the glyph names of which are in the table.
const SIGNS: [&str; 2] = ["Symbol", "ZapfDingbats"];

/// The CMaps of PDFE CJK Sans in their order, and the character collection of each.
const CJK: [(&str, &str); 4] = [
    ("UniJIS-UTF16-H", "Japan1"),
    ("UniGB-UTF16-H", "GB1"),
    ("UniCNS-UTF16-H", "CNS1"),
    ("UniKS-UTF16-H", "Korea1"),
];

/// The lowest code of a stand-in simple font: none is 32, so `Tw` applies to none (ISO 32000-2
/// 9.3.3).
const FIRST: u8 = 128;

/// The codes of a stand-in simple font.
const BLOCK: u32 = 128;

/// "Hy" in the block 0 of a Liberation face ([`Face::Text`]).
pub(crate) const HY: [u8; 2] = [FIRST + b'H', FIRST + b'y'];

/// A stand-in font.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Face {
    /// The 128 characters of a block in the Liberation face of the name in the engine map.
    Text(&'static str, u32),
    /// 128 of the signs of one of [`SIGNS`].
    Signs(usize, usize),
    /// PDFE CJK Sans by one of [`CJK`].
    Cjk(usize),
}

/// The set that shows a range of characters.
#[derive(Clone, Copy)]
enum Set {
    Text,
    Signs(usize),
    Cjk(usize),
}

/// `own_faces.txt`: each character in one set.
struct Table {
    /// In ascending order.
    ranges: Vec<(u32, u32, Set)>,
    /// The characters and glyph names of [`SIGNS`], in ascending order.
    signs: [Vec<(u32, &'static str)>; 2],
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Table {
            ranges: Vec::new(),
            signs: Default::default(),
        };
        for line in include_str!("../data/own_faces.txt").lines() {
            let Some((head, items)) = line.split_once(' ') else {
                continue;
            };
            let set = match head {
                "L" => Set::Text,
                "S" => Set::Signs(0),
                "D" => Set::Signs(1),
                "J" => Set::Cjk(0),
                "G" => Set::Cjk(1),
                "C" => Set::Cjk(2),
                "K" => Set::Cjk(3),
                _ => continue,
            };
            for item in items.split(' ') {
                let (codes, name) = item.split_once('=').unwrap_or((item, ""));
                let (first, last) = codes.split_once('-').unwrap_or((codes, codes));
                let number = |text| u32::from_str_radix(text, 16).ok();
                let Some((first, last)) = number(first).zip(number(last)) else {
                    continue;
                };
                table.ranges.push((first, last, set));
                if let Set::Signs(index) = set
                    && let Some(signs) = table.signs.get_mut(index)
                {
                    signs.push((first, name));
                }
            }
        }
        table.ranges.sort_unstable_by_key(|(first, ..)| *first);
        table
    })
}

/// The set of the character `code`.
fn set(code: u32) -> Option<Set> {
    let ranges = &table().ranges;
    let after = ranges.partition_point(|(first, ..)| *first <= code);
    let (_, last, set) = ranges.get(after.checked_sub(1)?)?;
    (code <= *last).then_some(*set)
}

/// The code of a stand-in simple font at `index` of its 128.
fn code(index: u32) -> Option<Vec<u8>> {
    Some(vec![FIRST.checked_add(u8::try_from(index).ok()?)?])
}

/// The stand-in font of `c`, with `name` for the Liberation face, and its code there; `None`: no
/// face has it.
pub(crate) fn face(c: char, name: &'static str) -> Option<(Face, Vec<u8>)> {
    let value = u32::from(c);
    Some(match set(value)? {
        Set::Text => (Face::Text(name, value / BLOCK), code(value % BLOCK)?),
        Set::Signs(of) => {
            let signs = table().signs.get(of)?;
            let at = signs.binary_search_by_key(&value, |(c, _)| *c).ok()?;
            let block = BLOCK as usize;
            (
                Face::Signs(of, at / block),
                code(u32::try_from(at % block).ok()?)?,
            )
        }
        Set::Cjk(of) => {
            let mut pair = [0; 2];
            let units = c.encode_utf16(&mut pair);
            let bytes = units.iter().flat_map(|unit| unit.to_be_bytes()).collect();
            (Face::Cjk(of), bytes)
        }
    })
}

/// The space of the Liberation face `name`.
pub(crate) fn space(name: &'static str) -> (Face, Vec<u8>) {
    (Face::Text(name, 0), vec![FIRST + b' '])
}

/// The name in the engine map of the Liberation face for `font`, embedded or not, by its `/BaseFont`
/// and `/Flags`; Helvetica where the engine gives another face or none.
pub(crate) fn text_face(memo: &mut Memo<'_>, font: &Font) -> Result<&'static str, Error> {
    let base = get(memo, &font.value, b"BaseFont")?;
    let base = match base.as_ref().and_then(Value::object) {
        Some(Object::Name(name)) => name.as_bytes(),
        _ => &[],
    };
    let holder = if font.kind == FontKind::Type0 {
        match get(memo, &font.value, b"DescendantFonts")?.and_then(|fonts| fonts.item(0)) {
            Some(first) => crate::ops::unless_broken(crate::read::resolve(memo, first))?,
            None => None,
        }
    } else {
        Some(font.value.clone())
    };
    let descriptor = match holder {
        Some(holder) => get(memo, &holder, b"FontDescriptor")?,
        None => None,
    };
    let flags = match descriptor {
        Some(descriptor) => get(memo, &descriptor, b"Flags")?,
        None => None,
    };
    let flags = (flags.as_ref().and_then(Value::object)).and_then(crate::read::number);
    let file = choose(base, flags.map_or(0, |flags| flags as i64)).file();
    Ok(map_entries()
        .find(|(_, mapped)| Some(*mapped) == file)
        .map_or("Helvetica", |(name, _)| name))
}

impl Face {
    /// The name of the font in the memory of the run: a blank is in no name of the engine map.
    pub(crate) fn key(self) -> String {
        match self {
            Face::Text(name, block) => format!("{name} {block}"),
            Face::Signs(of, part) => format!("signs {of} {part}"),
            Face::Cjk(of) => format!("cjk {of}"),
        }
    }

    /// The font dictionary: values that lie in it, as in the one of a name.
    pub(crate) fn dictionary(self) -> String {
        let simple = |name: &str, glyphs: String| {
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding << /Type /Encoding \
                 /Differences [{glyphs}] >> >>"
            )
        };
        let mut glyphs = String::new();
        match self {
            Face::Text(name, block) => {
                for index in 0..BLOCK {
                    let value = block * BLOCK + index;
                    if value == 0x20 || matches!(set(value), Some(Set::Text)) {
                        // A `String` takes every write.
                        let _ = write!(glyphs, "{} /uni{value:04X} ", u32::from(FIRST) + index);
                    }
                }
                simple(name, glyphs)
            }
            Face::Signs(of, part) => {
                let signs = table().signs.get(of).map_or(&[][..], Vec::as_slice);
                glyphs.push_str(&FIRST.to_string());
                for (_, name) in signs.chunks(BLOCK as usize).nth(part).unwrap_or_default() {
                    glyphs.push_str(" /");
                    glyphs.push_str(name);
                }
                simple(SIGNS.get(of).copied().unwrap_or_default(), glyphs)
            }
            Face::Cjk(of) => {
                let (cmap, ordering) = CJK.get(of).copied().unwrap_or_default();
                format!(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /PDFECJKSans-Regular /Encoding \
                     /{cmap} /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont \
                     /PDFECJKSans-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering \
                     ({ordering}) /Supplement 0 >> /DW 1000 >>] >>"
                )
            }
        }
    }
}
