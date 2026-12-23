//! Equivalent of an ink definition for `ifpdf_info`: CMYK at tint 1 — only for the alternates
//! DeviceCMYK (values of the tint transform clamped to [0, 1]) and DeviceGray (C = M = Y = 0, K = 1
//! − g, ISO 32000-1 §10.3.3); for other alternates the answer depends on the profile — `None`. The
//! function — by the evaluator `ifpdf_color::function` with the gs reading (as the equivalent of
//! `separate`).
use ifpdf_color::function::{Function, Node, Reader};
use ifpdf_color::{Limits, Reading};
use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::Document;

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

#[cfg(test)]
mod tests {
    use super::*;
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
}
