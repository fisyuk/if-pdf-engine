//! Census of the page capabilities (`research/20` §7, 'Task accounting'): a feature is the task
//! that handles it. A page is ready to render when all its features are ready.

macro_rules! features {
    ($($variant:ident = $name:literal, $task:literal;)*) => {
        /// A census feature. The name is stable, for CSV.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
        pub enum Feature {
            $($variant,)*
        }

        impl Feature {
            pub const ALL: &'static [Feature] = &[$(Feature::$variant,)*];

            /// The stable name.
            pub fn name(self) -> &'static str {
                match self {
                    $(Feature::$variant => $name,)*
                }
            }

            /// The task that handles the feature.
            pub fn task(self) -> &'static str {
                match self {
                    $(Feature::$variant => $task,)*
                }
            }
        }
    };
}

features! {
    Path = "path", "R4";
    ClipPath = "clip_path", "R4";
    DeviceGray = "device_gray", "R4";
    DeviceCmyk = "device_cmyk", "R4";
    DeviceRgb = "device_rgb", "R5";
    CalGray = "cal_gray", "R5";
    CalRgb = "cal_rgb", "R5";
    CalCmyk = "cal_cmyk", "R5";
    Lab = "lab", "R5";
    IccBased = "icc", "R5";
    Indexed = "indexed", "R5";
    Separation = "separation", "R5";
    DeviceN = "device_n", "R5";
    NChannel = "nchannel", "R5";
    SeparationAll = "all", "R5";
    SeparationNone = "none", "R5";
    Overprint = "overprint", "R5";
    // `/DefaultGray`, `/DefaultCMYK` of the current resources when DeviceGray, DeviceCMYK is
    // selected: a replacement by ISO 32000-2 §8.6.5.6 (brief S1-49, part 2; Ilya's decision
    // 2026-12-03: an ICCBased space that is not the output profile converts, and so does pure K;
    // the note is `render.default_applied`).
    // `/DefaultRGB` is the feature `default_rgb`.
    DefaultSpace = "default_space", "R5";
    DeviceParams = "device_params", "R5";
    Image = "image", "R7";
    InlineImage = "inline_image", "R7";
    ImageRaw = "image_raw", "R7";
    ImageFlate = "image_flate", "R7";
    ImageLzw = "image_lzw", "R7";
    ImageDct = "image_dct", "R7";
    ImageJpx = "image_jpx", "R7";
    ImageJbig2 = "image_jbig2", "R7";
    ImageCcitt = "image_ccitt", "R7";
    ImageRunLength = "image_run_length", "R7";
    ImageAscii = "image_ascii", "R7";
    ImageBits1 = "image_bits_1", "R7";
    ImageBits2 = "image_bits_2", "R7";
    ImageBits4 = "image_bits_4", "R7";
    ImageBits8 = "image_bits_8", "R7";
    ImageBits16 = "image_bits_16", "R7";
    ImageStencil = "image_stencil", "R7";
    ImageColorKey = "image_color_key", "R7";
    ImageExplicitMask = "image_explicit_mask", "R7";
    ImageSoftMask = "image_soft_mask", "R10";
    ImageDecode = "image_decode", "R7";
    ImageInterpolate = "image_interpolate", "R7";
    // S1-305: the own `/SMask` of a drawn image has `/Interpolate true`.
    ImageSmaskInterpolate = "image_smask_interpolate", "R10";
    TextType1 = "text_type1", "R8";
    // Brief S1-18, R11: `MMType1` was the task 'R8+'; since S1-168 D9 no reading produces it (an
    // embedded program with masters is drawn as Type 1, D2 substitutes a non-embedded one);
    // predefined CMaps and CMap streams are S1-41, part 2.
    TextMMType1 = "text_mmtype1", "R8+";
    TextTrueType = "text_truetype", "R8";
    TextType0Identity = "text_type0_identity", "R8";
    TextType0Vertical = "text_type0_vertical", "R8";
    TextType0Predefined = "text_type0_predefined", "R8";
    TextType0Stream = "text_type0_stream", "R8";
    TextType3 = "text_type3", "R8";
    FontProgramMetrics = "font_program_metrics", "R8";
    TextClip = "text_clip", "R8";
    TextClipEmpty = "text_clip_empty", "R8";
    // Brief S1-18, R11: new ones at the end of the R8 block. A visible glyph that is not Type 3 in
    // mode `Tr` 1, 2, 5, 6: the stroke of the glyph path (step 5, after S1-24).
    TextStroke = "text_stroke", "R8";
    // No program for a simple font (except Type 3) or for a Type0 descendant (ISO 32000-1 §9.5):
    // substitution by its own map (R5).
    TextUnembedded = "text_unembedded", "R8";
    ShadingFunction = "shading_1", "R9";
    ShadingAxial = "shading_2", "R9";
    ShadingRadial = "shading_3", "R9";
    ShadingFreeForm = "shading_4", "R9";
    ShadingLattice = "shading_5", "R9";
    ShadingCoons = "shading_6", "R9";
    ShadingTensor = "shading_7", "R9";
    ShadingPattern = "shading_pattern", "R9";
    // Brief S1-19, R9: tiling patterns are not part of S1-19; they are S1-49, part 3 (the render is
    // ready; in the compositor it is 'R10 (S1-20, step 5)' until that exists).
    TilingColored = "tiling_colored", "R9";
    TilingUncolored = "tiling_uncolored", "R9";
    FormGroup = "form_group", "R10";
    PageGroup = "page_group", "R10";
    GroupIsolated = "group_isolated", "R10";
    GroupKnockout = "group_knockout", "R10";
    SoftMaskLuminosity = "soft_mask_luminosity", "R10";
    SoftMaskAlpha = "soft_mask_alpha", "R10";
    BlendMode = "blend_mode", "R10";
    ConstantAlpha = "constant_alpha", "R10";
    AlphaIsShape = "alpha_is_shape", "R10";
    TextKnockout = "text_knockout", "R10";
    // Brief S1-21, R9: the annotation appearance is ready with part 2, layers with part 1;
    // `ifpdf-render` does not keep the labels 'R11' and 'R11 layers'. An annotation without `/AP`
    // is 'empty', a repair or `annotation_synth` (R3).
    Annotation = "annotation", "R11";
    OptionalContent = "optional_content", "R11 layers";
    XObjectOc = "xobject_oc", "R11 layers";
    // Brief S1-21, R2, R3, R9: the own drawing of gs (a `Link` border with an appearance without
    // `/BS`, a `Popup` window, an appearance without `/AP`), `/FixedPrint`, PDF 2.0 `/CA`, `/ca`,
    // `/BM` and `NoRotate` on a rotated page are 'R11+', outside the task.
    AnnotationSynth = "annotation_synth", "R11+";
    AnnotationFixedPrint = "annotation_fixed_print", "R11+";
    AnnotationOpacity = "annotation_opacity", "R11+";
    AnnotationNoRotate = "annotation_no_rotate", "R11+";
    // Brief S1-20, R3 item 8 and R13. Not at the end of the enumeration: the last three are held by
    // the test of S1-14 (`tests/s114.rs`, `new_features_come_last`); the order of the earlier ones
    // does not change.
    // The task is 'R10+' (kinds without a model; the label 'R10+ (S1-20)' in `ifpdf-render`, step
    // 4).
    // `image_smask_in_mask` is 'R10' since step 5a: it is drawn by the standard (ISO 32000-1, Table
    // 89, `SMask`), where gs differs: `pdf.by_standard`. `soft_light` is 'R10' since part 1 of
    // S1-49: it is drawn by ISO 32000-1 §11.3.5 (16 bit: with the O13 count). `group_space` is
    // 'R10' since P3f of S1-252: every group `/CS` is drawn by ISO 32000-2 §11.6.6 (D6): CalGray
    // and CalRGB by their own profiles, CalCMYK as DeviceCMYK, a forbidden one ignored or its form
    // not drawn, with a `pdf.content` note; the feature remains: it shows where the space is
    // neither a device nor an ICCBased one.
    SoftLight = "soft_light", "R10";
    ImageSmaskInMask = "image_smask_in_mask", "R10";
    GroupSubtype = "group_subtype", "R10+";
    GroupSpace = "group_space", "R10";
    // Brief S1-20, R2: the gs compositor is enabled by the page resources (`research/27` §1).
    // It is set by `ifpdf-render` (module `gs_compositor`), never by the interpreter.
    GsCompositor = "gs_compositor", "R10";
    // Brief S1-29, R5: what is not ready in the render, in groups, visible to the census. A soft
    // mask group with `/CS` (or `/ColorSpace`) ICCBased, CalGray, CalRGB, Lab: the same condition
    // as in `open_mask` of the render; ready since S1-40 (brief R4, R6: a mask without colour
    // management, as gs does, Ilya's decision 2026-12-01: 'R10'), the feature remains: it shows
    // where the mask is CIE. CalRGB and CalGray in the tree of the soft mask's drawing space (the
    // space itself, the base of Indexed and of a pattern, the alternate of Separation and DeviceN)
    // are converted into the space of the mask group by colour management since P3g of S1-252
    // (ISO 32000-2 §11.6.5.1, §10.3; D4): 'R10', the feature remains: it shows where. Not at the
    // end of the enumeration: as in S1-20, the last four are held by `tests/s114.rs`.
    SoftMaskCie = "soft_mask_cie", "R10";
    CalInSoftMask = "cal_in_soft_mask", "R10";
    // Brief S1-34, R10: `/DefaultRGB` of the current resources when DeviceRGB is selected: a
    // replacement by ISO 32000-2 §8.6.5.6. Not at the end of the enumeration: the last four are
    // held by `tests/s114.rs`, new ones go before `Transfer` (`tests/s129.rs`).
    DefaultRgb = "default_rgb", "R5";
    // Brief S1-41, R5; diff review of part 2, M3: a Type0 font refused because of its CMap (a name
    // not among the 141 and not `Identity-*`, a broken stream) is visible to the census without
    // rendering (principle 2). The class is the font key 'font not drawn', like the `GsOnly` refusal: we do
    // not replace Type0 with a simple font, and there is no 'later' task (coordinator's decision,
    // `review.md`, diff review of part 2, item 6). Not at the end of the enumeration: as in S1-20,
    // the last four are held by `tests/s114.rs`.
    TextType0CMapRefused = "text_type0_cmap_refused", "font not drawn";
    // Brief S1-15, R10 item 10, measurement P1: `/TR`, `/TR2` as a function or an array change the
    // gs plates; the transfer model is not measured. Not at the end of the enumeration: the last
    // three are held by the test of S1-14 (`tests/s114.rs`, `new_features_come_last`), as in S1-20.
    Transfer = "transfer", "R5+";
    GsRepair = "gs_repair", "Ilya";
    InkDrop = "ink_drop", "Ilya";
    // Brief S1-14, R2: new ones go at the end, the order of the features in the CSV of S1-12 does
    // not shift.
    // A visible stroke `S`, `s`, `B`, `B*`, `b`, `b*` is R4: drawn by S1-24 (brief S1-24, R10 item
    // 7, R12). A stroke with a pattern, under a text clip, in a group or in a colour is not R4: it
    // stays not ready through its own features.
    Stroke = "stroke", "R4";
    // `ri` or `/RI`, including one with an unknown name: R4 draws all four rendering intents.
    Intent = "intent", "R4";
    // Brief S1-24, R10 item 8: a visible stroke with a pattern colour (tiling or shading) is held
    // until S1-19: it paints the area `stroke_area` with the pattern.
    StrokePattern = "stroke_pattern", "S1-19";
}
