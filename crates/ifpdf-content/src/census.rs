//! Census of the page capabilities: a feature is the task that handles it. A page is ready to
//! render when all its features are ready.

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
    // selected: a replacement by ISO 32000-2 §8.6.5.6 (an ICCBased space that is not the output
    // profile converts, and so does pure K; the note is `render.default_applied`). `/DefaultRGB`
    // is the feature `default_rgb`.
    //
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
    // The own `/SMask` of a drawn image has `/Interpolate true`.
    ImageSmaskInterpolate = "image_smask_interpolate", "R10";
    TextType1 = "text_type1", "R8";
    //
    //
    //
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
    // New ones at the end of the R8 block. A visible glyph that is not Type 3 in mode `Tr` 1, 2,
    // 5, 6: the stroke of the glyph path.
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
    //
    //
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
    // The annotation appearance is ready with part 2, layers with part 1; `ifpdf-render` does not
    // keep the labels 'R11' and 'R11 layers'. An annotation without `/AP` is 'empty', a repair or
    // `annotation_synth` (R3).
    Annotation = "annotation", "R11";
    OptionalContent = "optional_content", "R11 layers";
    XObjectOc = "xobject_oc", "R11 layers";
    // The own drawing of gs (a `Link` border with an appearance without `/BS`, a `Popup` window,
    // an appearance without `/AP`), `/FixedPrint`, PDF 2.0 `/CA`, `/ca`, `/BM` and `NoRotate` on a
    // rotated page are 'R11+', outside the task.
    //
    //
    AnnotationSynth = "annotation_synth", "R11+";
    AnnotationFixedPrint = "annotation_fixed_print", "R11+";
    AnnotationOpacity = "annotation_opacity", "R11+";
    AnnotationNoRotate = "annotation_no_rotate", "R11+";
    // The task is 'R10+' (kinds without a model; the label 'R10+' in `ifpdf-render`, step 4).
    // `image_smask_in_mask` is 'R10' since step 5a: it is drawn by the standard (ISO 32000-1, Table
    // 89, `SMask`), where gs differs: `pdf.by_standard`. It is drawn by ISO 32000-1 §11.3.5 (16
    // bit: with the O13 count). Every group `/CS` is drawn by ISO 32000-2 §11.6.6 (D6): CalGray and
    // CalRGB by their own profiles, CalCMYK as DeviceCMYK, a forbidden one ignored or its form not
    // drawn, with a `pdf.content` note; the feature remains: it shows where the space is neither a
    // device nor an ICCBased one.
    //
    //
    //
    //
    //
    SoftLight = "soft_light", "R10";
    ImageSmaskInMask = "image_smask_in_mask", "R10";
    GroupSubtype = "group_subtype", "R10+";
    GroupSpace = "group_space", "R10";
    // The gs compositor is enabled by the page resources. It is set by `ifpdf-render` (module
    // `gs_compositor`), never by the interpreter.
    GsCompositor = "gs_compositor", "R10";
    // What is not ready in the render, in groups, visible to the census.
    //
    //
    //
    //
    //
    //
    //
    //
    SoftMaskCie = "soft_mask_cie", "R10";
    CalInSoftMask = "cal_in_soft_mask", "R10";
    // `/DefaultRGB` of the current resources when DeviceRGB is selected: a replacement by ISO
    // 32000-2 §8.6.5.6. Not at the end of the enumeration: the last four are held by
    // `tests/s114.rs`, new ones go before `Transfer` (`tests/s129.rs`).
    DefaultRgb = "default_rgb", "R5";
    // A Type0 font refused because of its CMap (a name not among the 141 and not `Identity-*`, a
    // broken stream) is visible to the census without rendering (principle 2). The class is the font
    // key 'font not drawn', like the `GsOnly` refusal: we do not replace Type0 with a simple font, and
    // there is no 'later' task.
    //
    //
    TextType0CMapRefused = "text_type0_cmap_refused", "font not drawn";
    // What composes the page beside `blend_mode`, where gs finds no sign: the transparency an
    // appearance paints, and an alpha, a soft mask, an image with `/SMask` or an isolated or
    // knockout group anywhere else in the content. Before `Transfer`, as `tests/s129.rs` holds.
    //
    AnnotationComposes = "annotation_composes", "R10";
    ContentComposes = "content_composes", "R10";
    // `/TR`, `/TR2` as a function or an array change the gs plates; the transfer model is not
    // measured.
    //
    Transfer = "transfer", "R5+";
    GsRepair = "gs_repair", "gs-repair";
    InkDrop = "ink_drop", "gs-repair";
    // A stroke with a pattern, under a text clip, in a group or in a colour is not R4: it stays
    // not ready through its own features.
    //
    //
    //
    Stroke = "stroke", "R4";
    // `ri` or `/RI`, including one with an unknown name: R4 draws all four rendering intents.
    Intent = "intent", "R4";
    //
    //
    StrokePattern = "stroke_pattern", "stroke-pattern";
}
