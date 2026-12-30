//! Removal of device settings from the graphics states: the entries of a kind go from every
//! graphics state parameter dictionary, whatever their value.
use ifpdf_content::edit::states::states;
use ifpdf_model::{Dict, Document, ObjId, Object, Put};

use crate::error::Error;
use crate::plan::Settings;

/// Each kind with its entries (ISO 32000-2, 8.4.5, Table 57).
fn entries(settings: &Settings) -> impl Iterator<Item = &'static [u8]> {
    let kinds: [(bool, &[&[u8]]); 4] = [
        (settings.overprint, &[b"OP", b"op"]),
        (settings.black_generation, &[b"BG", b"BG2", b"UCR", b"UCR2"]),
        (settings.transfer, &[b"TR", b"TR2"]),
        (settings.halftone, &[b"HT"]),
    ];
    kinds
        .into_iter()
        .filter(|(asked, _)| *asked)
        .flat_map(|(_, entries)| entries.iter().copied())
}

/// The objects without the removed entries, and how many graphics states lost one.
#[derive(Default)]
pub(crate) struct Removal {
    objects: Vec<(ObjId, Object)>,
    pub(crate) states: usize,
}

impl Removal {
    pub(crate) fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// Writes the objects in one transaction; a stream keeps its data.
    pub(crate) fn commit(self, doc: &mut Document) -> Result<(), Error> {
        doc.batch(|batch| {
            for (id, object) in self.objects {
                batch.edit(id, move |put| {
                    match (put, object) {
                        (Put::Object(slot), object) => *slot = object,
                        (Put::Stream { dict, .. }, Object::Dict(new)) => *dict = new,
                        _ => {}
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        Ok(())
    }
}

/// The removal on `doc` as it is; no kind asked for reads nothing.
pub(crate) fn prepare(doc: &Document, settings: &Settings) -> Removal {
    let keys: Vec<&[u8]> = entries(settings).collect();
    if keys.is_empty() {
        return Removal::default();
    }
    let mut count = 0;
    let objects = states(doc, |state: &mut Dict| {
        let before = state.len();
        for key in &keys {
            state.remove(key);
        }
        let changed = state.len() != before;
        count += usize::from(changed);
        changed
    });
    Removal {
        objects,
        states: count,
    }
}
