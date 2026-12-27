//! The object at the end of a chain of references: a reference stands for the object it leads to,
//! however many steps away (ISO 32000-1, 7.3.10). An object whose value is no reference costs one
//! read, as a plain [`Document::get`].
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_cos::{Body, Error, ObjId, Object, Parsed, Store};
use ifpdf_model::{Chain, Document, Value};

/// An object read, with the number it has in the file.
pub(crate) type Held = (ObjId, Arc<Parsed>);

fn next(parsed: &Parsed) -> Option<ObjId> {
    match &parsed.body {
        Body::Object(Object::Ref(next)) => Some(*next),
        _ => None,
    }
}

/// The object the reference `id` leads to: `None` — no such object or a chain that loops. An error
/// comes with the number of the object that cannot be read.
pub(crate) fn get(doc: &Document, id: ObjId) -> Result<Option<Held>, (ObjId, Error)> {
    let read = |id| doc.get(id).map_err(|error| (id, error));
    match read(id)? {
        Some(parsed) if next(&parsed).is_some() => match doc.follow(id) {
            Ok(Chain::End(end)) => Ok(read(end)?.map(|parsed| (end, parsed))),
            Ok(Chain::Loop(_)) => Ok(None),
            Err(error) => Err((id, error)),
        },
        parsed => Ok(parsed.map(|parsed| (id, parsed))),
    }
}

/// The number of the object `object` stands for: `None` — a direct value or a chain that loops.
pub(crate) fn id(doc: &Document, object: &Object) -> Option<ObjId> {
    let id = object.as_ref_id()?;
    match get(doc, id) {
        Ok(Some((end, _))) => Some(end),
        // No object at the end: the number still tells this value from others.
        Ok(None) => match doc.follow(id) {
            Ok(Chain::End(end)) => Some(end),
            _ => None,
        },
        Err((end, _)) => Some(end),
    }
}

/// The value the reference `id` leads to; a read error is no value.
pub(crate) fn value(doc: &Document, id: ObjId) -> Option<Value> {
    let found = doc.value(id).ok()??;
    let Some(Object::Ref(_)) = found.object() else {
        return Some(found);
    };
    match doc.follow(id) {
        Ok(Chain::End(end)) => doc.value(end).ok()?,
        _ => None,
    }
}

/// `object` at the end of its references; a stream — `None`.
pub(crate) fn object(doc: &Document, object: &Object) -> Option<Object> {
    let Object::Ref(id) = object else {
        return Some(object.clone());
    };
    match &get(doc, *id).ok()??.1.body {
        Body::Object(object) => Some(object.clone()),
        Body::Stream(_) => None,
    }
}

/// The ends found so far, each object read once and each chain walked once while this value lives: a
/// file can name one long chain from each of many objects. The check holds one for a document; a
/// conversion step, which reads the store it edits ([`ifpdf_model::Batch`] follows no chain), one for
/// the whole step and never one per object.
///
/// An end stays true while no object seen here turns from a link into a value or back. The check edits
/// nothing. A step puts its edits under the numbers given here or named by a finding of the check, the
/// ends of chains, writes dictionaries, arrays and streams there, never a reference, and adds objects
/// only under new numbers. The value is not kept for the next step.
#[derive(Default)]
pub(crate) struct Ends(RefCell<BTreeMap<ObjId, Option<ObjId>>>);

impl Ends {
    /// [`get`] through `store`.
    pub(crate) fn get(&self, store: &Store, id: ObjId) -> Result<Option<Held>, Error> {
        match self.end(store, id) {
            Some(end) => Ok(store.get(end)?.map(|parsed| (end, parsed))),
            None => Ok(None),
        }
    }

    /// The number of the object `object` stands for: at the end of the references, whether or not
    /// there is an object; `None` — a direct value or a chain that loops.
    pub(crate) fn id(&self, store: &Store, object: &Object) -> Option<ObjId> {
        self.end(store, object.as_ref_id()?)
    }

    /// [`object`] through `store`.
    pub(crate) fn object(&self, store: &Store, object: &Object) -> Option<Object> {
        let Object::Ref(id) = object else {
            return Some(object.clone());
        };
        match &self.get(store, *id).ok()??.1.body {
            Body::Object(object) => Some(object.clone()),
            Body::Stream(_) => None,
        }
    }

    fn end(&self, store: &Store, id: ObjId) -> Option<ObjId> {
        let mut known = self.0.borrow_mut();
        let mut path = Vec::new();
        let mut at = id;
        let end = loop {
            if let Some(end) = known.get(&at) {
                break *end;
            }
            #[cfg(test)]
            READS.with(|reads| reads.set(reads.get() + 1));
            // A link of this walk counts as a loop until the end is known.
            known.insert(at, None);
            path.push(at);
            // A read that fails ends the chain here; the read of that end fails again.
            match store.get(at).ok().flatten().and_then(|held| next(&held)) {
                Some(link) => at = link,
                None => break Some(at),
            }
        };
        if end.is_some() {
            known.extend(path.into_iter().map(|link| (link, end)));
        }
        end
    }
}

#[cfg(test)]
thread_local! {
    /// Objects read by [`Ends`] on this thread.
    static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use ifpdf_conform::Limits;
    use ifpdf_model::{Bytes, Document};

    use super::READS;
    use crate::{A2B, Converted, PdfaTarget, Policy};

    /// The file of `objects`, from number 1, converted to PDF/A-2b, and the objects [`super::Ends`] read.
    fn convert(objects: &[String], policy: Policy) -> (Converted, usize) {
        let mut bytes = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for (index, object) in objects.iter().enumerate() {
            table.push_str(&format!("{:010} 00000 n \n", bytes.len()));
            bytes.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
        }
        let start = bytes.len();
        bytes.extend_from_slice(table.as_bytes());
        bytes.extend_from_slice(
            format!(
                "trailer\n<< /Root 1 0 R /Size {} >>\nstartxref\n{start}\n%%EOF",
                objects.len() + 1
            )
            .as_bytes(),
        );
        let mut doc =
            Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("opens");
        let target = PdfaTarget {
            part: &A2B,
            policy,
            output_intent: None,
            device_defaults: None,
            date: None,
            flatten: None,
            fonts: None,
        };
        READS.with(|reads| reads.set(0));
        let converted = crate::convert(&mut doc, &target, &Limits::default()).expect("converts");
        (converted, READS.with(std::cell::Cell::get))
    }

    /// Many small streams whose `/Filter` names the head of one long chain: each link is read once in
    /// the check and once in each step, not once per stream. Catches a memory of the ends that lives
    /// for one stream, which takes the product of the two numbers.
    #[test]
    fn one_chain_named_by_many_objects_is_walked_once() {
        const LINKS: usize = 300;
        const STREAMS: usize = 300;
        let data = "\u{20}\u{10}\u{8}";
        let streams: String = (0..STREAMS)
            .map(|at| format!("{} 0 R ", 4 + LINKS + at))
            .collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Streams [{streams}] >>"),
        ];
        objects.extend((1..LINKS).map(|at| format!("{} 0 R", 4 + at)));
        objects.push("/LZWDecode".to_owned());
        objects.extend((0..STREAMS).map(|_| {
            format!(
                "<< /Filter 4 0 R /Length {} >>\nstream\n{data}\nendstream",
                data.len()
            )
        }));
        let (converted, reads) = convert(&objects, Policy::Keep);
        let found = converted.before.findings.iter();
        let streams = found
            .filter(|found| found.rule == "pdfa2:6.1.7.2-1")
            .count();
        assert_eq!(streams, STREAMS, "the check sees the filter of each stream");
        // The check runs twice, before and after; a step reads no more than the whole file.
        let file = LINKS + STREAMS;
        assert!(
            reads <= 8 * file,
            "{reads} reads of a file of {file} objects"
        );
    }

    /// Many `/Annots` arrays, each of two pages, with an annotation of their own (5.1-2 names an array
    /// by it) after the head of one long chain to a shared one. All annotations are removed, so the
    /// plan asks of each array whether it empties.
    /// Catches a memory of the ends that lives for one array.
    #[test]
    fn one_chain_named_by_many_shared_arrays_is_walked_once() {
        const LINKS: usize = 300;
        const ARRAYS: usize = 150;
        let own = 3 + 3 * ARRAYS;
        let head = own + ARRAYS;
        let kids: String = (0..2 * ARRAYS)
            .map(|at| format!("{} 0 R ", 3 + ARRAYS + at))
            .collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", 2 * ARRAYS),
        ];
        objects.extend((0..ARRAYS).map(|at| format!("[{head} 0 R {} 0 R]", own + at)));
        objects.extend((0..2 * ARRAYS).map(|at| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> /Annots {} 0 R >>",
                3 + at / 2
            )
        }));
        let movie = "<< /Type /Annot /Subtype /Movie /Rect [1 1 2 2] /F 4 >>".to_owned();
        objects.extend(vec![movie.clone(); ARRAYS]);
        objects.extend((1..LINKS).map(|at| format!("{} 0 R", head + at)));
        objects.push(movie);
        let (converted, reads) = convert(&objects, Policy::Remove);
        let found = converted.before.findings.iter();
        let shared = found.filter(|found| {
            let object = found.place.object.map_or(0, |object| object.num as usize);
            found.rule == "pdfa2:5.1-2" && (3..3 + ARRAYS).contains(&object)
        });
        assert_eq!(shared.count(), ARRAYS, "the check sees each shared array");
        // Two checks and a few steps, each reading no more than the whole file.
        let file = objects.len();
        assert!(
            reads <= 8 * file,
            "{reads} reads of a file of {file} objects"
        );
    }
}
