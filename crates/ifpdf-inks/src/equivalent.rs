//! Equivalent of an ink definition for `ifpdf_info`: CMYK at tint 1 — only for the alternates
//! DeviceCMYK (values of the tint transform clamped to [0, 1]) and DeviceGray (C = M = Y = 0, K = 1
//! − g, ISO 32000-1 §10.3.3); for other alternates the answer depends on the profile — `None`. The
//! function — by the evaluator `ifpdf_color::function` with the gs reading (as the equivalent of
//! `separate`).
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::function::{Budget, Function, Node, Reader};
use ifpdf_color::{
    Converter, Intent, Limits, Options, Painted, Planes, Profiles, Reading, builtin_cmyk_profile,
    builtin_gray_profile, builtin_rgb_profile,
};
use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, ObjId, Object, Value};

/// The hook `ifpdf_info::Equivalent`: the space of the first registration (Separation or DeviceN)
/// and the component number; for DeviceN, the function with the unit vector of the component. The
/// decompression comes from the shared `work` budget of the `info` call.
pub fn equivalent(
    doc: &Document,
    space: &ColorSpace,
    component: usize,
    work: &mut ifpdf_model::filter::Work,
) -> Option<[f64; 4]> {
    let (alternate, tint, inputs) = match space {
        ColorSpace::Separation {
            alternate, tint, ..
        } => (alternate, tint, 1),
        ColorSpace::DeviceN {
            names,
            alternate,
            tint,
            ..
        } => (alternate, tint, names.len()),
        _ => return None,
    };
    if component >= inputs
        || !matches!(**alternate, ColorSpace::DeviceCMYK | ColorSpace::DeviceGray)
    {
        return None;
    }
    let limits = Limits::default();
    let mut reader = Reader {
        doc,
        limits: &limits,
        work,
        reading: Reading::Gs,
    };
    let node = match tint {
        Src::Value(value) => Node::Value(value.clone()),
        Src::Inline(object) => Node::Object(object.clone()),
    };
    let function = Function::parse(&mut reader, node).ok()?.ok()?;
    if function.inputs() != inputs {
        return None;
    }
    let mut tones = vec![0f32; inputs];
    *tones.get_mut(component)? = 1.0;
    let mut outputs = vec![0f32; function.outputs().max(4)];
    function.eval(&tones, &mut outputs, Reading::Gs).ok()?;
    let clamp = |value: f32| f64::from(value).clamp(0.0, 1.0);
    match **alternate {
        ColorSpace::DeviceCMYK if function.outputs() >= 4 => Some([
            clamp(*outputs.first()?),
            clamp(*outputs.get(1)?),
            clamp(*outputs.get(2)?),
            clamp(*outputs.get(3)?),
        ]),
        ColorSpace::DeviceGray if function.outputs() >= 1 => {
            Some([0.0, 0.0, 0.0, 1.0 - clamp(*outputs.first()?)])
        }
        _ => None,
    }
}

/// The hook `ifpdf_info::Sample`: the 256 values of a 1-in, 1-out function at i/255, i = 0…255, as
/// the evaluator gives them (not clamped), for the `/DotGain` entries of the mixing hints. The
/// evaluation follows ISO 32000-2 §7.10 ([`Reading::Standard`]): the information pass draws
/// nothing. `None`: not a function, not 1 → 1, a parse or evaluation error, or the shared `work`
/// budget of the `info` call ran out.
pub fn sample(
    doc: &Document,
    function: &ifpdf_model::Value,
    work: &mut ifpdf_model::filter::Work,
) -> Option<Vec<f32>> {
    let limits = Limits::default();
    let mut reader = Reader {
        doc,
        limits: &limits,
        work,
        reading: Reading::Standard,
    };
    let function = Function::parse(&mut reader, Node::Value(function.clone()))
        .ok()?
        .ok()?;
    if function.inputs() != 1 || function.outputs() != 1 {
        return None;
    }
    let mut output = [0f32; 1];
    let mut samples = Vec::with_capacity(256);
    for step in 0..=255u8 {
        let input = f32::from(step) / 255.0;
        function
            .eval(&[input], &mut output, Reading::Standard)
            .ok()?;
        samples.push(*output.first()?);
    }
    Some(samples)
}

/// The steps of [`extent`] for one function: a table with more samples, or a tree of stitched
/// functions with more parts, has no answer.
const EXTENT_STEPS: u64 = 1 << 24;

/// The functions of an array that [`extent`] reads, at most: one for each component of a space the
/// plates take as it is, of which DeviceN has the most (`ifpdf_info` asks for none beyond 31).
const EXTENT_ARRAY: usize = 32;

/// What converting a white takes from the work: a colour link, in decoded bytes.
pub(crate) const LINK: usize = 1 << 22;

/// The profiles of the colour conversion with `output` for DeviceCMYK and the output, and the
/// built-in ones for Gray and RGB.
pub(crate) fn profiles(output: Arc<[u8]>) -> Profiles {
    Profiles::new(
        builtin_gray_profile().into(),
        builtin_rgb_profile().into(),
        output.clone(),
        output,
    )
}

/// The options a colour of the document is converted with: the default ones, with `profiles` where
/// they are not the built-in ones, within the decoded bytes left in `work`.
pub(crate) fn options(profiles: Option<Arc<Profiles>>, work: &Work) -> Options {
    let mut options = Options::default();
    if let Some(profiles) = profiles {
        options.profiles = profiles;
    }
    options.limits.decoded = options.limits.decoded.min(work.left());
    options
}

/// Takes `amount` of the work left; `None`, and nothing left: it is not there.
pub(crate) fn charge(work: &mut Work, amount: usize) -> Option<()> {
    let left = work.left().checked_sub(amount);
    *work = Work::new(left.unwrap_or(0));
    left.map(|_| ())
}

/// The hook `ifpdf_info::Extent`: for each output of `function` the least and the greatest value it
/// takes while its inputs stay in `interval`, read as the drawing of shadings reads it
/// ([`Reading::Gs`]); an array of functions gives one output each. `None` for an output means that
/// it is not known ([`Function::extent`]); `None` for all: not a function, an array of more than
/// 32, a fault, or the shared `work` budget of the `info` call ran out. What is read, each object
/// of an array once ([`Budget`]), and the samples looked at are taken from `work` too, also where
/// the function turns out broken.
pub fn extent(
    doc: &Document,
    function: &Value,
    interval: &[[f64; 2]],
    work: &mut Work,
) -> Option<Vec<Option<[f32; 2]>>> {
    let interval: Vec<[f32; 2]> = interval
        .iter()
        .map(|ends| ends.map(|end| end as f32))
        .collect();
    let mut one = |function: Value| {
        let limits = Limits::default();
        let mut reader = Reader {
            doc,
            limits: &limits,
            work: &mut Budget(work),
            reading: Reading::Gs,
        };
        let function = Function::parse(&mut reader, Node::Value(function))
            .ok()?
            .ok()?;
        let before = EXTENT_STEPS.min(work.left() as u64);
        let mut steps = before;
        let found = function.extent(&interval, &mut steps);
        let left = (work.left() as u64).saturating_sub(before - steps);
        *work = Work::new(usize::try_from(left).unwrap_or(usize::MAX));
        (left > 0).then_some(found)
    };
    let Some(Object::Array(items)) = function.object() else {
        return one(function.clone());
    };
    if items.len() > EXTENT_ARRAY {
        return None;
    }
    let mut known: BTreeMap<ObjId, Option<[f32; 2]>> = BTreeMap::new();
    let mut out = Vec::new();
    for index in 0..items.len() {
        let item = function.item(index)?;
        let id = match item.object() {
            Some(Object::Ref(id)) => Some(*id),
            _ => None,
        };
        if let Some(found) = id.and_then(|id| known.get(&id)) {
            out.push(*found);
            continue;
        }
        let found = match one(item)?.as_slice() {
            [found] => *found,
            _ => None,
        };
        known.extend(id.map(|id| (id, found)));
        out.push(found);
    }
    Some(out)
}

/// The hook `ifpdf_info::White`: the plates of Cyan, Magenta, Yellow and Black that get exactly 0,
/// in 16 bits, of the colour `components` in `space`, as a paint converts it under the initial
/// graphics state with the default options, the built-in gray and RGB profiles, and `output` as the
/// profile of DeviceCMYK and of the output. `None`: a fault, or the shared `work` budget of the
/// `info` call ran out, from which each call takes the price of a colour link.
pub fn white(
    doc: &Document,
    output: &[u8],
    space: &ColorSpace,
    components: &[f64],
    work: &mut Work,
) -> Option<[bool; 4]> {
    charge(work, LINK)?;
    let own = (output != builtin_cmyk_profile()).then(|| Arc::new(profiles(output.into())));
    let options = options(own, work);
    let planes = Planes::default();
    let mut converter = Converter::new(doc, &planes, &options).ok()?;
    let mut values = vec![u16::MAX; planes.count()];
    let components: Vec<f32> = components.iter().map(|&value| value as f32).collect();
    let painted = converter.convert_paint(
        &Arc::new(space.clone()),
        &components,
        Intent::RelativeColorimetric,
        &mut values,
    );
    let spent = usize::try_from(converter.spent().decoded).unwrap_or(usize::MAX);
    *work = Work::new(work.left().saturating_sub(spent));
    match (painted, values.as_slice()) {
        (Ok(Painted::Ink), &[cyan, magenta, yellow, black, ..]) => {
            Some([cyan, magenta, yellow, black].map(|value| value == 0))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_color::function::{READ_ITEM, READ_OBJECT};
    use ifpdf_model::{Bytes, ObjId};

    /// Object 4: a type 2 function 1 → 1 with `N 2`; object 5: 1 → 2.
    fn doc() -> Document {
        let bytes = ifpdf_cos::testing::document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page("[]", ""),
            b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>".to_vec(),
            b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0] /C1 [1 1] /N 1 >>".to_vec(),
        ]);
        Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("document")
    }

    /// U2: the samples lie at i/255 (the square of the input, ISO 32000-2 §7.10.3), and a 1-in,
    /// 2-out function gives none.
    #[test]
    fn sample_at_i_over_255() {
        let doc = doc();
        let mut work = ifpdf_model::filter::Work::new(1 << 20);
        let square = doc
            .value(ObjId { num: 4, r#gen: 0 })
            .expect("read")
            .expect("object");
        let samples = sample(&doc, &square, &mut work).expect("samples");
        assert_eq!(samples.len(), 256);
        for (step, value) in samples.iter().enumerate() {
            let input = step as f64 / 255.0;
            assert!(
                (f64::from(*value) - input * input).abs() < 1e-6,
                "sample {step}: {value}"
            );
        }
        let pair = doc
            .value(ObjId { num: 5, r#gen: 0 })
            .expect("read")
            .expect("object");
        assert_eq!(sample(&doc, &pair, &mut work), None);
    }

    /// What [`extent`] reads is charged to the work the calls share, by the functions in the tree;
    /// an object is read once in a call; an array longer than any space has components is refused
    /// before the first function.
    #[test]
    fn extent_charges_what_it_reads() {
        const PARTS: usize = 50;
        let array = |count: usize| format!("[{}]", "5 0 R ".repeat(count)).into_bytes();
        let parts: String = (1..PARTS).map(|at| format!("{} 0 R ", 9 + at)).collect();
        let bounds: String = (1..PARTS)
            .map(|at| format!("{} ", at as f32 / 50.0))
            .collect();
        let stitched = |last: &str| {
            format!(
                "<</FunctionType 3 /Domain [0 1] /Functions [{parts}{last}] /Bounds [{bounds}] /Encode [{}]>>",
                "0 1 ".repeat(PARTS)
            )
            .into_bytes()
        };
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page("[]", ""),
            array(1),
            stitched("9 0 R"),
            array(32),
            array(33),
            // The last part is a page: a function that does not parse.
            stitched("3 0 R"),
        ];
        let part = b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>".to_vec();
        objects.extend(vec![part; PARTS]);
        let bytes = ifpdf_cos::testing::document(&objects);
        let limits = ifpdf_model::Limits::default();
        let doc = Document::open(Bytes::from(bytes), &limits).expect("document");
        let mut work = Work::new(1 << 24);
        let mut spent = |num: u32| {
            let value = doc
                .value(ObjId { num, r#gen: 0 })
                .expect("read")
                .expect("object");
            let before = work.left();
            let found = extent(&doc, &value, &[[0.0, 1.0]], &mut work);
            (found.map(|found| found.len()), before - work.left())
        };
        let (found, once) = spent(4);
        assert_eq!(found, Some(1));
        assert!(once > PARTS * READ_OBJECT, "{once}");
        assert_eq!(spent(6), (Some(32), once), "one object, 32 times");
        assert_eq!(spent(4), (Some(1), once), "read again by the next call");
        assert_eq!(spent(7), (None, 0), "too long");
        let (found, broken) = spent(8);
        assert_eq!(found, None);
        assert!(broken > (PARTS - 1) * READ_OBJECT, "{broken}");
    }

    /// What [`extent`] took of the work for one function, and what the file parsed for it.
    struct Took {
        known: bool,
        work: usize,
        parses: usize,
        items: usize,
    }

    /// [`extent`] with `room` to spend of the function `at` finds in object 4; the objects given
    /// are those from 4 on, and the file keeps `cache` items of those it has read.
    fn took(objects: &[String], cache: usize, room: usize, at: fn(Value) -> Value) -> Took {
        let mut file = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page("[]", ""),
        ];
        file.extend(objects.iter().map(|object| object.clone().into_bytes()));
        let limits = ifpdf_model::Limits {
            cache_items: cache,
            ..Default::default()
        };
        let bytes = Bytes::from(ifpdf_cos::testing::document(&file));
        let doc = Document::open(bytes, &limits).expect("document");
        let root = doc.value(ObjId { num: 4, r#gen: 0 }).expect("read");
        let function = at(root.expect("object"));
        let parsed = || {
            let file = doc.store().file().expect("a file");
            (file.parse_count(), file.parsed_items())
        };
        let (parses, items) = parsed();
        let mut work = Work::new(room);
        // At one place, so that the evaluation goes into one part of a stitched function.
        let known = extent(&doc, &function, &[[0.0, 0.0]], &mut work).is_some();
        let (parses, items) = (parsed().0 - parses, parsed().1 - items);
        let work = room - work.left();
        assert!(
            work == room || work >= parses * READ_OBJECT + items * READ_ITEM,
            "{work} for {parses} objects of {items} items"
        );
        Took {
            known,
            work,
            parses,
            items,
        }
    }

    const ROOM: usize = 1 << 28;
    const LINE: &str = "/FunctionType 2 /Domain [0 1] /N 1";

    /// A dictionary of 1,000 keys that no function has, with `more`.
    fn large(more: &str) -> String {
        let keys: String = (0..1000).map(|at| format!("/K{at} 0 ")).collect();
        format!("<<{more} {keys}>>")
    }

    fn stitched(functions: &str, count: usize) -> String {
        let bounds: String = (1..count)
            .map(|at| format!("{} ", at as f32 / count as f32))
            .collect();
        let encode = "0 1 ".repeat(count);
        format!(
            "<</FunctionType 3 /Domain [0 1] /Functions {functions} /Bounds [{bounds}] /Encode [{encode}]>>"
        )
    }

    /// Every object the parse reads is paid for by its items, whatever its kind, a function named
    /// again is not read again, and what the parse does not read costs nothing and refuses
    /// nothing. The file keeps no object, so that each read parses.
    #[test]
    fn extent_pays_for_the_reading() {
        let whole = |value: Value| value;
        // Large dictionaries where arrays belong: the first one ends the parse.
        let part = format!(
            "<<{LINE} /Domain 5 0 R /Range 6 0 R /Size 7 0 R /Encode 8 0 R /Decode 9 0 R>>"
        )
        .replace("/Domain [0 1] ", "");
        let mut objects = vec![stitched(&format!("[{}]", part.repeat(10)), 10)];
        objects.extend(vec![large(""); 5]);
        let found = took(&objects, 0, ROOM, whole);
        assert_eq!((found.known, found.parses), (false, 1));
        assert!(found.items >= 1000, "{}", found.items);

        // 40 references to five functions, each with keys of no use.
        let parts = "5 0 R 6 0 R 7 0 R 8 0 R 9 0 R ".repeat(8);
        let mut objects = vec![stitched(&format!("[{parts}]"), 40)];
        objects.extend(vec![large(LINE); 5]);
        let found = took(&objects, 0, ROOM, whole);
        assert_eq!((found.known, found.parses), (true, 5));
        // With less room it ends, and nothing is left.
        let half = took(&objects, 0, found.work / 2, whole);
        assert_eq!((half.known, half.work), (false, found.work / 2));
        assert!(half.parses < 5, "{}", half.parses);

        // Numbers written in the function itself.
        let direct = format!("[<<{LINE} /C0 [{}]>>]", "0 ".repeat(1000));
        let found = took(&[direct], 0, ROOM, |value| value.item(0).expect("an item"));
        assert!(!found.known && found.work >= 1000 * READ_ITEM);

        // The filter chain, which is read by the decoding; the second read finds it in the cache.
        let coded = "<</FunctionType 4 /Domain [0 1] /Range [0 1] /Filter 5 0 R /Length 2>>\nstream\n{}\nendstream";
        let limits = ifpdf_model::Limits::default();
        let found = took(&[coded.into(), large("")], limits.cache_items, ROOM, whole);
        assert_eq!((found.known, found.parses), (false, 1));

        // A type 2 function has no `/Functions`.
        let named = format!("<<{LINE} /Functions [4 0 R 5 0 R]>>");
        let found = took(&[named, large("")], 0, ROOM, whole);
        assert_eq!((found.known, found.parses), (true, 0));
    }

    /// Its item 2: two functions of each level name the array of the next one; each is read once,
    /// so the work grows by the same for every level.
    #[test]
    fn extent_pays_by_level() {
        let work = |levels: usize| {
            let mut objects = vec![stitched("5 0 R", 2)];
            for level in 0..levels {
                let array = 5 + 3 * level;
                objects.push(format!("[{} 0 R {} 0 R]", array + 1, array + 2));
                let next = match level + 1 < levels {
                    true => stitched(&format!("{} 0 R", array + 3), 2),
                    false => format!("<<{LINE}>>"),
                };
                objects.extend([next.clone(), next]);
            }
            let found = took(&objects, 0, ROOM, |value| value);
            assert!(found.known, "{levels} levels");
            found.work
        };
        let [few, more, most] = [8, 16, 24].map(work);
        assert_eq!(most - more, more - few);
    }
}
