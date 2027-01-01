//! OpenType font programs below PDF 1.6: each is written in the form its tables allow (ISO
//! 32000-2, Table 124): `glyf` as `/FontFile2`, the bare `CFF ` table as `/FontFile3` of
//! `/Type1C` or `/CIDFontType0C`.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

use ifpdf_font::{OpenType, open_type};
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Bytes, Dict, Document, ErrorKind, Name, ObjId, Object, PageEdit, StreamData,
};

use crate::census::live;
use crate::error::Error;
use crate::held::held;
use crate::inflated::Inflated;
use crate::pool::{Room, each};
use crate::{Limits, dict_of};

/// The form a program takes.
#[derive(Debug)]
enum Form {
    /// The same bytes under `/FontFile2`; the decoded length for `/Length1`.
    TrueType(usize),
    /// The bare `CFF ` table under this `/Subtype`.
    Cff(&'static str, Vec<u8>),
}

/// A program to write.
#[derive(Debug)]
struct Converted {
    id: ObjId,
    form: Form,
    /// The objects that hold its font descriptors.
    holders: BTreeSet<ObjId>,
}

/// A program that is not converted: the object to name and the reason.
#[derive(Debug)]
pub(crate) struct Refused {
    pub(crate) object: ObjId,
    pub(crate) why: String,
}

/// The programs to write and the refused ones, in the order of the objects.
#[derive(Default)]
pub(crate) struct Plan {
    programs: Vec<Converted>,
    pub(crate) refused: Vec<Refused>,
}

/// What names a program.
#[derive(Default)]
struct Named {
    /// The `/Subtype` of the font dictionaries.
    fonts: BTreeSet<Vec<u8>>,
    holders: BTreeSet<ObjId>,
    /// A descriptor that has a second program: its holder.
    second: Option<ObjId>,
}

/// Reads the OpenType programs `ids`. The document does not change.
pub(crate) fn plan(
    doc: &Document,
    ids: &[ObjId],
    limits: &Limits,
    threads: usize,
    inflated: &Inflated,
) -> Result<Plan, Error> {
    let mut plan = Plan::default();
    if ids.is_empty() {
        return Ok(plan);
    }
    let mut named: BTreeMap<ObjId, Named> = ids.iter().map(|id| (*id, Named::default())).collect();
    for id in live(doc) {
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        match &parsed.body {
            Body::Object(object) => names(doc, object, id, &mut named)?,
            Body::Stream(stream) => dict_names(doc, &stream.dict, id, &mut named)?,
        }
    }
    let items: Vec<(ObjId, Named)> = named.into_iter().collect();
    let reader = Reader {
        doc,
        limits,
        inflated,
        room: Room::default(),
        tables: AtomicU64::new(0),
    };
    let forms = each(
        &items,
        threads,
        || (),
        |(), (id, named)| reader.form(*id, named),
    )?;
    for ((id, named), form) in items.into_iter().zip(forms) {
        match form {
            Ok(form) => plan.programs.push(Converted {
                id,
                form,
                holders: named.holders,
            }),
            Err(why) => plan.refused.push(Refused {
                object: named.holders.first().copied().unwrap_or(id),
                why,
            }),
        }
    }
    Ok(plan)
}

/// The font dictionaries and the descriptors of the programs in a value of the object `at`.
fn names(
    doc: &Document,
    object: &Object,
    at: ObjId,
    named: &mut BTreeMap<ObjId, Named>,
) -> Result<(), Error> {
    match object {
        Object::Dict(dict) => dict_names(doc, dict, at, named),
        Object::Array(items) => {
            for item in items {
                names(doc, item, at, named)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn dict_names(
    doc: &Document,
    dict: &Dict,
    at: ObjId,
    named: &mut BTreeMap<ObjId, Named>,
) -> Result<(), Error> {
    if let Some(Object::Ref(program)) = dict.get(b"FontFile3")
        && let Some(found) = named.get_mut(program)
    {
        found.holders.insert(at);
        if dict.contains_key(b"FontFile") || dict.contains_key(b"FontFile2") {
            found.second.get_or_insert(at);
        }
    }
    if let Some(value) = dict.get(b"FontDescriptor")
        && let Some(descriptor) = held(doc, Some(value))?
        && let Some(descriptor) = descriptor.dict()
        && let Some(Object::Ref(program)) = descriptor.get(b"FontFile3")
        && let Some(found) = named.get_mut(program)
        && let Some(subtype) = held(doc, dict.get(b"Subtype"))?
        && let Some(subtype) = subtype.name()
    {
        found.fonts.insert(subtype.to_vec());
    }
    for (_, value) in dict.iter() {
        names(doc, value, at, named)?;
    }
    Ok(())
}

/// What the threads need to read the programs.
struct Reader<'a> {
    doc: &'a Document,
    limits: &'a Limits,
    inflated: &'a Inflated,
    room: Room,
    /// The bytes of the `CFF ` tables, which are held to the commit.
    tables: AtomicU64,
}

impl Reader<'_> {
    /// The form of the program `id` for every font that names it; `Err(why)`: it is not converted.
    fn form(&self, id: ObjId, named: &Named) -> Result<Result<Form, String>, Error> {
        if named.second.is_some() {
            return Ok(Err("its font descriptor has a second font program".into()));
        }
        let Some(parsed) = self.doc.get(id)? else {
            return Ok(Err("the object is missing".into()));
        };
        let Body::Stream(stream) = &parsed.body else {
            return Ok(Err("it is no stream".into()));
        };
        if stream.dict.contains_key(b"F") {
            return Ok(Err("its data are in an external file".into()));
        }
        let full = self.limits.content.decoded;
        let read = |budget: u64| {
            let budget = usize::try_from(budget).unwrap_or(full);
            let mut data = Vec::new();
            let mut work = Work::new(budget);
            let decoded = self.doc.decode(stream, budget, &mut work, |chunk| {
                data.extend_from_slice(chunk);
            });
            (decoded.map(|_| data), budget - work.left())
        };
        let stored = stream.data.len() as u64;
        // The room, where it was taken, is held as long as the data.
        let ((data, given), _, _taken) = self.room.read(stored, full as u64, read, |(data, _)| {
            data.as_ref()
                .is_err_and(|error| error.kind == ErrorKind::Limit)
        });
        self.inflated
            .read(self.doc, stream, given as u64)
            .map_err(|over| over.error("the OpenType programs cannot be read"))?;
        let data = match data {
            Ok(data) => data,
            Err(error) => return Ok(Err(error.to_string())),
        };
        let program = match open_type(&data) {
            Ok(program) => program,
            Err(why) => return Ok(Err(why.into())),
        };
        let form = match program {
            OpenType::Cff2 => return Ok(Err("it has a CFF2 table".into())),
            OpenType::Glyf => {
                let pair = |font: &[u8]| matches!(font, b"TrueType" | b"CIDFontType2");
                if let Some(font) = named.fonts.iter().find(|font| !pair(font)) {
                    return Ok(Err(other(font, "glyf")));
                }
                Form::TrueType(data.len())
            }
            OpenType::Cff { table, cid } => {
                let mut subtypes = BTreeSet::new();
                for font in &named.fonts {
                    subtypes.insert(match font.as_slice() {
                        b"Type1" | b"MMType1" if !cid => "Type1C",
                        b"CIDFontType0" => "CIDFontType0C",
                        _ if cid => return Ok(Err(other(font, "CFF with ROS"))),
                        _ => return Ok(Err(other(font, "CFF"))),
                    });
                }
                if subtypes.len() > 1 {
                    return Ok(Err(
                        "a simple font and a CIDFont share it and need different forms".into(),
                    ));
                }
                // A program that no font uses is written by its tables alone.
                let own = if cid { "CIDFontType0C" } else { "Type1C" };
                let bytes = table.len() as u64;
                let sum = self.tables.fetch_add(bytes, Ordering::Relaxed);
                if sum.saturating_add(bytes) > self.limits.bytes {
                    return Err(Error::unconvertible(
                        "the OpenType programs",
                        &format!(
                            "their CFF tables have more than {} bytes (Limits::bytes)",
                            self.limits.bytes
                        ),
                    ));
                }
                Form::Cff(subtypes.first().copied().unwrap_or(own), table)
            }
        };
        Ok(Ok(form))
    }
}

fn other(font: &[u8], table: &str) -> String {
    format!(
        "a /{} font with a {table} table (ISO 32000-2, Table 124)",
        String::from_utf8_lossy(font)
    )
}

impl Plan {
    pub(crate) fn is_empty(&self) -> bool {
        self.programs.is_empty()
    }

    /// The programs to write.
    pub(crate) fn ids(&self) -> impl Iterator<Item = ObjId> {
        self.programs.iter().map(|program| program.id)
    }

    /// Writes the programs and the key of their descriptors.
    pub(crate) fn commit(self, edit: &mut PageEdit<'_>) -> Result<(), ifpdf_model::Error> {
        for program in self.programs {
            let truetype = matches!(program.form, Form::TrueType(_));
            edit.batch().edit(program.id, |put| {
                if let Some(dict) = dict_of(put) {
                    match &program.form {
                        Form::TrueType(length) => {
                            dict.remove(b"Subtype");
                            let length = i64::try_from(*length).unwrap_or(i64::MAX);
                            dict.insert(Name::new("Length1"), Object::Int(length));
                        }
                        Form::Cff(subtype, _) => {
                            dict.insert(Name::new("Subtype"), Object::Name(Name::new(*subtype)));
                            for key in [&b"Filter"[..], b"DecodeParms", b"DL"] {
                                dict.remove(key);
                            }
                        }
                    }
                }
                if let (ifpdf_model::Put::Stream { data, .. }, Form::Cff(_, table)) =
                    (put, program.form)
                {
                    *data = StreamData::Plain(Bytes::from(table));
                }
                Ok(())
            })?;
            if !truetype {
                continue;
            }
            for holder in &program.holders {
                edit.batch().edit(*holder, |put| {
                    match put {
                        ifpdf_model::Put::Object(object) => rename(object, program.id),
                        ifpdf_model::Put::Stream { dict, .. } => rename_in(dict, program.id),
                    }
                    Ok(())
                })?;
            }
        }
        Ok(())
    }
}

/// `/FontFile3` of the program `id` becomes `/FontFile2`, in every descriptor of the value.
fn rename(object: &mut Object, id: ObjId) {
    match object {
        Object::Dict(dict) => rename_in(dict, id),
        Object::Array(items) => items.iter_mut().for_each(|item| rename(item, id)),
        _ => {}
    }
}

fn rename_in(dict: &mut Dict, id: ObjId) {
    let nested: Vec<Name> = dict
        .iter()
        .filter(|(_, value)| matches!(value, Object::Dict(_) | Object::Array(_)))
        .map(|(key, _)| key.clone())
        .collect();
    for key in nested {
        if let Some(mut value) = dict.get(key.as_bytes()).cloned() {
            rename(&mut value, id);
            dict.insert(key, value);
        }
    }
    if matches!(dict.get(b"FontFile3"), Some(Object::Ref(program)) if *program == id) {
        dict.remove(b"FontFile3");
        dict.insert(Name::new("FontFile2"), Object::Ref(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inflated::tests::{OTF, padded, streams};

    /// A program past the small budget gives the form of the full one; the `CFF ` tables of all
    /// programs have one bound. Catches: the small budget taken for the limit of the program.
    #[test]
    fn programs_past_the_small_budget() {
        let long = padded(OTF, 1 << 20);
        let program = "/Subtype /OpenType";
        let doc = streams(&[(program, &long, 1), (program, OTF, 0)]);
        let table = |id: u32, small: u64, bytes: u64| {
            let limits = Limits {
                bytes,
                ..Limits::for_ppi(72)
            };
            let mut room = Room::default();
            room.small = small;
            let reader = Reader {
                doc: &doc,
                limits: &limits,
                inflated: &Inflated::default(),
                room,
                tables: AtomicU64::new(0),
            };
            match reader.form(ObjId::new(id, 0), &Named::default()) {
                Ok(Ok(Form::Cff(_, table))) => Ok(table),
                Ok(other) => panic!("{other:?}"),
                Err(error) => Err(error),
            }
        };
        let own = table(5, 1, 1 << 30).unwrap();
        assert_eq!(table(4, 1, 1 << 30), Ok(own.clone()));
        assert_eq!(table(4, 64 << 20, 1 << 30), Ok(own.clone()));

        let ids = [ObjId::new(4, 0), ObjId::new(5, 0)];
        let both = |bytes: u64| {
            let limits = Limits {
                bytes,
                ..Limits::for_ppi(72)
            };
            plan(&doc, &ids, &limits, 1, &Inflated::default()).map(|plan| plan.programs.len())
        };
        let sum = 2 * own.len() as u64;
        assert_eq!(both(sum), Ok(2));
        assert_eq!(both(sum - 1).unwrap_err().code, crate::LOWER);
    }
}
