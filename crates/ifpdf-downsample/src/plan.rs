//! Plan check (`transform.image_plan`): before the pass, the document is not touched.
use crate::{ClassEncode, ClassRule, Error, ImagePlan, Place, codes};

/// The DCT table scale, percent (`QFactor` 0.01…50).
const SCALE: std::ops::RangeInclusive<u16> = 1..=5000;

fn bad(field: &'static str, text: String) -> Error {
    Error::at(codes::IMAGE_PLAN, text, Place::Plan(field))
}

/// The downsampling target and threshold: the target — a finite number > 0, the threshold — a
/// finite number.
fn check_downsample(target: f64, threshold: f64, fields: [&'static str; 2]) -> Result<(), Error> {
    if !(target.is_finite() && target > 0.0) {
        return Err(bad(
            fields[0],
            format!("target {target} ppi: must be a number > 0"),
        ));
    }
    if !threshold.is_finite() {
        return Err(bad(
            fields[1],
            format!("threshold {threshold}: must be a number"),
        ));
    }
    Ok(())
}

fn check_class(rule: &ClassRule, fields: [&'static str; 4]) -> Result<(), Error> {
    if let Some(d) = &rule.downsample {
        check_downsample(d.target, d.threshold, [fields[0], fields[1]])?;
    }
    if let Some(depth) = rule.depth
        && ![1, 2, 4, 8].contains(&depth)
    {
        return Err(bad(
            fields[2],
            format!("bit depth {depth}: must be 1, 2, 4 or 8"),
        ));
    }
    if let ClassEncode::Auto(dct) | ClassEncode::Dct(dct) = &rule.encode
        && !SCALE.contains(&dct.scale)
    {
        return Err(bad(
            fields[3],
            format!("DCT scale {}: must be 1…5000", dct.scale),
        ));
    }
    Ok(())
}

impl ImagePlan {
    /// Checks the plan: `target` > 0 (and finite), the threshold is finite, `depth` is 1, 2, 4, 8,
    /// `scale` is 1…5000. An error is `transform.image_plan` with a plan field.
    pub fn validate(&self) -> Result<(), Error> {
        check_class(
            &self.color,
            [
                "color.downsample.target",
                "color.downsample.threshold",
                "color.depth",
                "color.encode.scale",
            ],
        )?;
        check_class(
            &self.gray,
            [
                "gray.downsample.target",
                "gray.downsample.threshold",
                "gray.depth",
                "gray.encode.scale",
            ],
        )?;
        if let Some(d) = &self.mono.downsample {
            check_downsample(
                d.target,
                d.threshold,
                ["mono.downsample.target", "mono.downsample.threshold"],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::*;

    fn dct(scale: u16) -> Dct {
        Dct {
            scale,
            sampling: Subsampling::S420,
            transform: None,
        }
    }

    fn class(encode: ClassEncode) -> ClassRule {
        ClassRule {
            downsample: Some(Downsample {
                target: 150.0,
                threshold: 1.5,
                kind: Kind::Average,
            }),
            encode,
            depth: None,
            recompress: Recompress::Off,
        }
    }

    fn plan() -> ImagePlan {
        ImagePlan {
            color: class(ClassEncode::Auto(dct(90))),
            gray: class(ClassEncode::Dct(dct(90))),
            mono: MonoRule {
                downsample: Some(MonoDownsample {
                    target: 300.0,
                    threshold: 1.5,
                }),
                encode: MonoEncode::Ccitt,
            },
            reencode_dct: Reencode::Off,
            reencode_jpx: false,
            skip: BTreeSet::new(),
            keep_unconverted: false,
        }
    }

    fn field(plan: &ImagePlan) -> Option<&'static str> {
        plan.validate().err().map(|e| {
            assert_eq!(e.code, codes::IMAGE_PLAN, "{e}");
            match e.places.as_slice() {
                [Place::Plan(field)] => *field,
                other => panic!("places {other:?}"),
            }
        })
    }

    #[test]
    fn valid_plan_passes() {
        assert_eq!(field(&plan()), None);
        // Bounds: scale 1 and 5000, bit depths 1, 2, 4, 8, threshold < 1 (as 1 — a matter for the
        // CLI).
        for (scale, depth) in [(1, 1), (5000, 2), (90, 4), (90, 8)] {
            let mut p = plan();
            p.color.encode = ClassEncode::Dct(dct(scale));
            p.gray.depth = Some(depth);
            p.color.downsample.as_mut().unwrap().threshold = 0.5;
            assert_eq!(field(&p), None, "scale {scale}, depth {depth}");
        }
    }

    #[test]
    fn bad_target_refused() {
        for target in [0.0, -72.0, f64::NAN, f64::INFINITY] {
            let mut p = plan();
            p.color.downsample.as_mut().unwrap().target = target;
            assert_eq!(field(&p), Some("color.downsample.target"), "{target}");
            let mut p = plan();
            p.gray.downsample.as_mut().unwrap().target = target;
            assert_eq!(field(&p), Some("gray.downsample.target"), "{target}");
            let mut p = plan();
            p.mono.downsample.as_mut().unwrap().target = target;
            assert_eq!(field(&p), Some("mono.downsample.target"), "{target}");
        }
        let mut p = plan();
        p.mono.downsample.as_mut().unwrap().threshold = f64::NAN;
        assert_eq!(field(&p), Some("mono.downsample.threshold"));
    }

    #[test]
    fn bad_depth_refused() {
        for depth in [0, 3, 5, 16] {
            let mut p = plan();
            p.color.depth = Some(depth);
            assert_eq!(field(&p), Some("color.depth"), "{depth}");
            let mut p = plan();
            p.gray.depth = Some(depth);
            assert_eq!(field(&p), Some("gray.depth"), "{depth}");
        }
    }

    #[test]
    fn bad_scale_refused() {
        for scale in [0, 5001, u16::MAX] {
            let mut p = plan();
            p.color.encode = ClassEncode::Auto(dct(scale));
            assert_eq!(field(&p), Some("color.encode.scale"), "{scale}");
            let mut p = plan();
            p.gray.encode = ClassEncode::Dct(dct(scale));
            assert_eq!(field(&p), Some("gray.encode.scale"), "{scale}");
        }
        // The plan is checked without downsampling too: the scale applies to `recompress`.
        let mut p = plan();
        p.color.downsample = None;
        p.color.encode = ClassEncode::Dct(dct(0));
        assert_eq!(field(&p), Some("color.encode.scale"));
    }
}
