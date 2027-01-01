//! The edit by the plan: one `Document::edit_pages` transaction: the resource entries and the
//! conversion objects go through `PageEdit::batch().edit` (copy on write, the stream data byte for
//! byte), `/LastModified` through `PageEdit::touch_contents`. An error or a panic inside rolls
//! back and the document stays as it was. [`update`] edits a value by a path of the walk over the
//! name places (`walk`).
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ifpdf_content::edit::Rewrite;
use ifpdf_model::{
    Bytes, Dict, Document, EditOptions, Name, ObjId, Object, PageEdit, Put, StreamData,
};

use crate::convert::{ImageEdit, ImageSpace, ShadingEdit, process_function};

use crate::plan::Plan;
use crate::walk::Step;
use crate::{Applied, Error, Touched, Warning};

/// Applies the edits of the plan in one transaction.
pub fn apply(doc: &mut Document, plan: &Plan, options: &EditOptions) -> Result<Applied, Error> {
    run(doc, plan, options, true)
}

/// As [`apply`], but without `/LastModified`: the pages and forms of the rewritten conversion
/// streams are in [`Applied::touched`]; the caller sets the date in one call.
///
pub fn apply_untouched(
    doc: &mut Document,
    plan: &Plan,
    options: &EditOptions,
) -> Result<Applied, Error> {
    run(doc, plan, options, false)
}

fn run(
    doc: &mut Document,
    plan: &Plan,
    options: &EditOptions,
    touch: bool,
) -> Result<Applied, Error> {
    let mut warnings = plan.warnings.clone();
    if plan.is_empty() {
        return Ok(Applied {
            warnings,
            objects: Vec::new(),
            touched: Touched::default(),
        });
    }
    let options = EditOptions {
        modified: options.modified.clone(),
    };
    let mut objects = Vec::new();
    // Pages and forms of rewritten conversion streams without `/LastModified` (`touch` = false).
    let mut rewritten = (Vec::new(), Vec::new());
    // Edits of conversion streams — before the transaction (read), the write — inside (R12).
    let prepared = match &plan.convert {
        Some(_) => {
            let mut rewrite = Rewrite::new();
            for (scope, span, bytes) in plan.stream_edits() {
                rewrite.replace(scope, span, bytes.to_vec());
            }
            Some(rewrite.prepare(doc)?)
        }
        None => None,
    };
    let edited = doc.edit_pages(|edit| {
        // Without `/LastModified` (`touch` = false): the pages and forms of rewritten conversion
        // streams go into `Applied::touched`, the date is set by the caller with one
        // `touch_contents`.
        let Some(prepared) = prepared else {
            return Ok(Vec::new());
        };
        objects.extend(write(edit, plan)?);
        let written = match touch {
            true => prepared.commit(edit, &options, &[], &[])?,
            false => prepared.commit_untouched(edit)?,
        };
        objects.extend(written.streams.iter().map(|(_, new)| *new));
        rewritten = (written.pages, written.forms);
        Ok(written.warnings)
    })?;
    for edited in edited {
        warnings.push(Warning {
            object: None,
            code: edited.code,
            text: edited.text,
        });
    }
    objects.sort_unstable();
    objects.dedup();
    let touched = match touch {
        true => Touched::default(),
        false => Touched {
            pages: union(&[], rewritten.0),
            forms: union(&[], rewritten.1),
        },
    };
    Ok(Applied {
        warnings,
        objects,
        touched,
    })
}

/// The conversion entries other than streams: the DeviceN functions, the `/ColorSpace` entries by
/// paths, the images and masks, the shadings: in the caller's transaction, by its current state (a
/// holder already edited in it is edited further). The result is the new and edited objects in the
/// order of writing. The stream edits ([`Plan::stream_edits`]) are put in by the caller.
///
pub fn write(edit: &mut PageEdit<'_>, plan: &Plan) -> Result<Vec<ObjId>, ifpdf_model::Error> {
    let mut objects = Vec::new();
    let Some(convert) = plan.convert.as_ref() else {
        return Ok(objects);
    };
    let list = convert.entries.as_slice();
    let images_list = convert.images.as_slice();
    let shadings = convert.shadings.as_slice();
    let functions = functions(edit.batch(), list, images_list, shadings, &mut objects)?;
    let mut shared = Shared::default();
    let mut entries: BTreeMap<ObjId, Vec<(&[Step], Object)>> = BTreeMap::new();
    for (holder, path, new) in list {
        if let Some(new) = shared.space(edit.batch(), new, None, &functions, &mut objects)? {
            entries.entry(*holder).or_default().push((path, new));
        }
    }
    for (&id, list) in &entries {
        edit.batch().edit(id, |put| {
            for (path, new) in list {
                update(Target::of(put), path, &mut |object| {
                    *object = new.clone();
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        objects.push(id);
    }
    images(
        edit.batch(),
        images_list,
        shadings,
        &functions,
        &mut shared,
        &mut objects,
    )?;
    Ok(objects)
}

/// Union of `list` and `more` ascending, without repeats.
fn union<T: Ord + Copy>(list: &[T], more: Vec<T>) -> Vec<T> {
    let all: BTreeSet<T> = list.iter().copied().chain(more).collect();
    all.into_iter().collect()
}

/// DeviceN functions from process inks (resource records item 10, images R13, shadings R14) — new
/// objects, one per mask, in mask order.
fn functions(
    batch: &mut ifpdf_model::Batch<'_>,
    entries: &[Entry],
    list: &[ImageEdit],
    shadings: &[ShadingEdit],
    objects: &mut Vec<ObjId>,
) -> Result<BTreeMap<u8, ObjId>, ifpdf_model::Error> {
    let masks: BTreeSet<u8> = entries
        .iter()
        .filter_map(|entry| entry.2.mask())
        .chain(
            list.iter()
                .filter_map(|image| image.space.as_ref().and_then(|(s, _)| s.mask())),
        )
        .chain(shadings.iter().filter_map(|shading| shading.space.mask()))
        .collect();
    let mut functions = BTreeMap::new();
    for mask in masks {
        let (dict, program) = process_function(mask);
        let id = batch.add(Put::Stream {
            dict,
            data: StreamData::Plain(Bytes::from(program)),
        })?;
        functions.insert(mask, id);
        objects.push(id);
    }
    Ok(functions)
}

/// Converted spaces — one new object per value: one source key and conversion variant give one
/// value, holders and images refer to the object; the source object is not edited. A device name
/// (`/DeviceCMYK`) stays a name. New objects — in write order.
///
#[derive(Default)]
struct Shared<'p> {
    written: BTreeMap<Vec<u8>, ObjId>,
    /// What a shared space of the plan is written as: a repeat is found by its address, before its
    /// value is copied. The plan holds the space, so the address stays.
    known: BTreeMap<SpaceKey<'p>, Object>,
}

/// The address of a shared space, the mask of its base and the table of an image.
type SpaceKey<'p> = (*const Object, Option<u8>, Option<(i64, &'p [u8])>);

impl<'p> Shared<'p> {
    /// The space `space`, or an Indexed over it with the table `table`; `None`: its function is
    /// absent.
    fn space(
        &mut self,
        batch: &mut ifpdf_model::Batch<'_>,
        space: &'p ImageSpace,
        table: Option<(i64, &'p [u8])>,
        functions: &BTreeMap<u8, ObjId>,
        objects: &mut Vec<ObjId>,
    ) -> Result<Option<Object>, ifpdf_model::Error> {
        let key = match space {
            ImageSpace::Object(space) => Some((Rc::as_ptr(space), None, table)),
            ImageSpace::Wrapped(mask, space) => Some((Rc::as_ptr(space), Some(*mask), table)),
            ImageSpace::Process(_) => None,
        };
        if let Some(known) = key.as_ref().and_then(|key| self.known.get(key)) {
            return Ok(Some(known.clone()));
        }
        let Some(base) = space.resolve(functions) else {
            return Ok(None);
        };
        let value = match table {
            Some((hival, table)) => Object::Array(vec![
                Object::Name(Name::new("Indexed")),
                base,
                Object::Int(hival),
                Object::Str(table.to_vec()),
            ]),
            None => base,
        };
        let value = self.get(batch, value, objects)?;
        if let Some(key) = key {
            self.known.insert(key, value.clone());
        }
        Ok(Some(value))
    }

    fn get(
        &mut self,
        batch: &mut ifpdf_model::Batch<'_>,
        value: Object,
        objects: &mut Vec<ObjId>,
    ) -> Result<Object, ifpdf_model::Error> {
        if !matches!(value, Object::Array(_)) {
            return Ok(value);
        }
        let mut key = Vec::new();
        ifpdf_cos::write::object(&mut key, &value)?;
        if let Some(id) = self.written.get(&key) {
            return Ok(Object::Ref(*id));
        }
        let id = batch.add(Put::Object(value))?;
        objects.push(id);
        self.written.insert(key, id);
        Ok(Object::Ref(id))
    }
}

/// Images and shadings of the conversion (R13, R14): dictionaries (and data) of images and masks.
fn images<'p>(
    batch: &mut ifpdf_model::Batch<'_>,
    list: &'p [ImageEdit],
    shadings: &'p [ShadingEdit],
    functions: &BTreeMap<u8, ObjId>,
    shared: &mut Shared<'p>,
    objects: &mut Vec<ObjId>,
) -> Result<(), ifpdf_model::Error> {
    for image in list {
        let mut value = None;
        if let Some((space, table)) = &image.space {
            let table = table
                .as_ref()
                .map(|(hival, table)| (*hival, table.as_slice()));
            // No function — the image is not edited (as before).
            let Some(space) = shared.space(batch, space, table, functions, objects)? else {
                batch.edit(image.id, |_| Ok(()))?;
                objects.push(image.id);
                continue;
            };
            value = Some(space);
        }
        batch.edit(image.id, |put| {
            let Put::Stream { dict, data } = put else {
                return Ok(());
            };
            if let Some(value) = &value {
                dict.insert(Name::new("ColorSpace"), value.clone());
            }
            for (key, value) in &image.keys {
                match value {
                    Some(value) => {
                        dict.insert(key.clone(), value.clone());
                    }
                    None => {
                        dict.remove(key.as_bytes());
                    }
                }
            }
            if let Some(bytes) = &image.data {
                *data = StreamData::Plain(Bytes::from(bytes.clone()));
            }
            Ok(())
        })?;
        objects.push(image.id);
    }
    // Shadings (R14): new functions — streams, then `/ColorSpace`, `/Function`, `/Background` of
    // the dictionary along the path. A new function with the same number — one object for all
    // shadings (B-S1, principle 3). First all the new objects, then each holder in one edit: a
    // dictionary of resources may hold many shadings.
    let mut edits: BTreeMap<ObjId, Vec<ShadingValue<'_>>> = BTreeMap::new();
    let mut written: BTreeMap<usize, Option<Object>> = BTreeMap::new();
    for shading in shadings {
        let slot = shading.function.slot();
        let function = match slot.and_then(|slot| written.get(&slot)) {
            Some(function) => function.clone(),
            None => {
                let mut added = Vec::new();
                let function = shading.function.write(&mut |dict, data| {
                    let id = batch.add(Put::Stream {
                        dict,
                        data: StreamData::Plain(Bytes::from(data)),
                    })?;
                    added.push(id);
                    Ok(id)
                })?;
                objects.extend(added);
                if let Some(slot) = slot {
                    written.insert(slot, function.clone());
                }
                function
            }
        };
        if let Some(space) = shared.space(batch, &shading.space, None, functions, objects)? {
            let list = edits.entry(shading.holder).or_default();
            list.push((shading, space, function));
        }
    }
    for (holder, list) in edits {
        batch.edit(holder, |put| {
            for (shading, space, function) in &list {
                update(Target::of(put), &shading.path, &mut |object| {
                    if let Object::Dict(dict) = object {
                        dict.insert(Name::new("ColorSpace"), space.clone());
                        if let Some(function) = function {
                            dict.insert(Name::new("Function"), function.clone());
                        }
                        if let Some(background) = &shading.background {
                            dict.insert(Name::new("Background"), background.clone());
                        }
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        objects.push(holder);
    }
    Ok(())
}

/// A shading, its new space and function (`None`: the former one).
type ShadingValue<'p> = (&'p ShadingEdit, Object, Option<Object>);

/// Record of a conversion resource: holder, path, new value.
type Entry = (ObjId, Vec<Step>, ImageSpace);

/// The root of an edit: an object value or a stream dictionary.
pub enum Target<'a> {
    Object(&'a mut Object),
    Dict(&'a mut Dict),
}

impl<'a> Target<'a> {
    /// The root of the edit of the value `put`.
    pub fn of(put: &'a mut Put) -> Target<'a> {
        match put {
            Put::Object(object) => Target::Object(object),
            Put::Stream { dict, .. } => Target::Dict(dict),
        }
    }
}

/// Edits a value in place.
pub type Change<'f> = dyn FnMut(&mut Object) -> Result<(), ifpdf_model::Error> + 'f;

/// The value by a path: the edit `f` in place; if the path is not found, nothing happens.
pub fn update(
    target: Target<'_>,
    path: &[Step],
    f: &mut Change<'_>,
) -> Result<(), ifpdf_model::Error> {
    match target {
        Target::Object(object) => update_object(object, path, f),
        Target::Dict(dict) => match path.split_first() {
            None => {
                let mut object = Object::Dict(std::mem::take(dict));
                let result = f(&mut object);
                if let Object::Dict(new) = object {
                    *dict = new;
                }
                result
            }
            Some((Step::Key(key), rest)) => update_key(dict, key, rest, f),
            Some((Step::Index(_), _)) => Ok(()),
        },
    }
}

fn update_object(
    object: &mut Object,
    path: &[Step],
    f: &mut Change<'_>,
) -> Result<(), ifpdf_model::Error> {
    match path.split_first() {
        None => f(object),
        Some((Step::Index(index), rest)) => match object {
            Object::Array(items) => match items.get_mut(*index) {
                Some(item) => update_object(item, rest, f),
                None => Ok(()),
            },
            _ => Ok(()),
        },
        Some((Step::Key(key), rest)) => match object {
            Object::Dict(dict) => update_key(dict, key, rest, f),
            _ => Ok(()),
        },
    }
}

/// The value of a key is edited in place: it is taken from the dictionary without a copy of the
/// subtree (`null` takes its place) and returned (for a holder with N places a copy of the
/// subtree for every place is N² work).
fn update_key(
    dict: &mut Dict,
    key: &Name,
    rest: &[Step],
    f: &mut Change<'_>,
) -> Result<(), ifpdf_model::Error> {
    if !dict.contains_key(key.as_bytes()) {
        return Ok(());
    }
    let Some(mut child) = dict.insert(key.clone(), Object::Null) else {
        return Ok(());
    };
    let result = update_object(&mut child, rest, f);
    dict.insert(key.clone(), child);
    result
}
