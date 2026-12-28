//! The render draws the border of a print `Link` without `/AP` as the page content `q <colour> <w>
//! w <dash> d x y a b re S Q` in the initial graphics state with the resources of the page.
//!
//!

mod common;

use common::{Pdf, gs_options, open};
use ifpdf_render::{Plates, Samples, render};

const BACK: &str = "0.2 0 0 0 k 0 0 200 200 re f ";
/// `/DefaultGray` of `ln_dg_plain`: a Separation with the tint function of object 6.
const DEFAULT_GRAY: &str = "/ColorSpace << /DefaultGray [/Separation /Foo /DeviceCMYK 6 0 R] >>";
const TINT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";

/// A page 200 × 200 with the content `content`; `link`: a print `Link` without `/AP` (object 5).
fn page(content: &str, resources: &str, link: bool) -> Pdf {
    let mut pdf = Pdf::new("0 0 200 200", content);
    pdf.resources = resources.into();
    if link {
        pdf.page.push_str(" /Annots [5 0 R]");
    }
    pdf.objects = vec![
        b"<< /Type /Annot /Subtype /Link /Rect [40 40 160 160] /F 4 >>".to_vec(),
        TINT.as_bytes().to_vec(),
    ];
    pdf
}

fn plates(pdf: &Pdf) -> Plates {
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let mut options = gs_options(72);
    options.annotations = ifpdf_model::AnnotationChoice::Print;
    render(&doc, &page, &options)
        .expect("the page is drawn")
        .plates
}

/// Every plate at (x, y), rows from the top: the name and the 8-bit sample.
fn pixel(plates: &Plates, x: u32, y: u32) -> Vec<(Vec<u8>, u8)> {
    let at = (y * plates.width + x) as usize;
    plates
        .planes
        .iter()
        .map(|plane| {
            let sample = match &plane.samples {
                Samples::U8(v) => v[at],
                Samples::U16(v) => (v[at] >> 8) as u8,
            };
            (plane.name.as_bytes().to_vec(), sample)
        })
        .collect()
}

/// The C, M, Y, K samples at (x, y).
fn cmyk(plates: &Plates, x: u32, y: u32) -> [u8; 4] {
    let all = pixel(plates, x, y);
    [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black"].map(|name| {
        all.iter()
            .find(|(plane, _)| plane == name)
            .map_or(0, |(_, sample)| *sample)
    })
}

/// T3. `ln_dirty`: the frame is the 1 pt line centred on x = 40.5 (pixel column 40), black by `0
/// G`; inside and outside it the 0.2 cyan background (51 of 255) stays. The page content leaves a
/// scaled matrix and a wide dashed cyan stroke state: the border starts from the initial graphics
/// state. `ln_dg_plain`: the page `/DefaultGray` remaps `0 G`, so the frame pixel is not black
/// and equals the twin page, where the border is written as content. Catches the border not
/// executed, executed in the state the page content left, or without the resources of the page.
///
#[test]
fn link_border_is_drawn_as_the_twin_content() {
    const BACKGROUND: [u8; 4] = [51, 0, 0, 0];
    const FRAME: (u32, u32) = (40, 100);
    let dirty = format!("{BACK}0.5 0 0 0.5 30 30 cm 5 w [2] 0 d 1 J 1 j 1 0 0 0 K");
    let plates_dirty = plates(&page(&dirty, "", true));
    assert_eq!(cmyk(&plates_dirty, FRAME.0, FRAME.1), [0, 0, 0, 255]);
    assert_eq!(cmyk(&plates_dirty, 100, 100), BACKGROUND, "inside");
    assert_eq!(cmyk(&plates_dirty, 20, 100), BACKGROUND, "outside");
    let link = plates(&page(BACK, DEFAULT_GRAY, true));
    let twin = plates(&page(
        &format!("{BACK}q 0 G 1 w [] 0 d 40.5 40.5 119 119 re S Q"),
        DEFAULT_GRAY,
        false,
    ));
    let frame = pixel(&link, FRAME.0, FRAME.1);
    assert_ne!(cmyk(&link, FRAME.0, FRAME.1), [0, 0, 0, 255], "ln_dg_plain");
    assert_ne!(cmyk(&link, FRAME.0, FRAME.1), BACKGROUND, "ln_dg_plain");
    assert_eq!(frame, pixel(&twin, FRAME.0, FRAME.1), "ln_dg_plain");
}

/// A page 200 × 200 with the content `content` and the resources `resources` (`DEFAULT_GRAY` and
/// `/Ga` with `/CA 0.5 /ca 0.5`), with the print annotation `annot` (object 5) or none.
fn own_page(content: &str, resources: &str, annot: Option<&str>) -> Plates {
    let mut pdf = Pdf::new("0 0 200 200", content);
    pdf.resources = format!("{resources} /ExtGState << /Ga << /CA 0.5 /ca 0.5 >> >>");
    if annot.is_some() {
        pdf.page.push_str(" /Annots [5 0 R]");
    }
    let annot = annot.unwrap_or("/Subtype /Link");
    pdf.objects = vec![
        format!("<< /Type /Annot {annot} /Rect [40 40 160 160] /F 4 >>").into_bytes(),
        TINT.as_bytes().to_vec(),
    ];
    plates(&pdf)
}

/// Every plate, its name and samples.
fn samples(plates: &Plates) -> Vec<(Vec<u8>, Vec<u8>)> {
    plates
        .planes
        .iter()
        .map(|plane| {
            let samples = match &plane.samples {
                Samples::U8(v) => v.clone(),
                Samples::U16(v) => v.iter().map(|s| (s >> 8) as u8).collect(),
            };
            (plane.name.as_bytes().to_vec(), samples)
        })
        .collect()
}

/// The own appearance of an annotation without `/AP` draws equal to its twin content at 72 ppi,
/// tolerance 0, one row per run path. `ci_ca`: two pieces, `/ca` on the first only; `sq_ca`: one
/// piece, the stroke at the opacity too; a gray `Square /C` on a page whose content leaves `cm`,
/// `w`, `d`, a colour and a clip unrestored and whose `/DefaultGray` remaps the gray (the twin
/// keeps that state inside `q … Q`); `ft_da_bad_c` and `lk_dash_num`, whose drawn `pdf.gs_repair`
/// notes, from the `FreeText` and the `Link` arm of the builder, both go through the drawing
/// branch of the run. Catches the opacity leaking to the next piece or set on the fill only, the
/// pieces run in the page's leftover state or without its resources, and a note branch that drops
/// the drawing or fails the page.
///
#[test]
fn own_appearance_is_drawn_as_the_twin_content() {
    const CI_CA: &str = "q /Ga gs 1 1 0 0 k 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c f Q 0 1 1 0 K 4 w 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c S";
    let dirty = "0.5 0 0 0.5 30 30 cm 5 w [2] 0 d 1 0 0 0 K 0 0 100 100 re W n";
    for (case, annot, content, twin, resources) in [
        (
            "ci_ca",
            "/Subtype /Circle /IC [1 1 0 0] /C [0 1 1 0] /ca 0.5 /BS << /W 4 >>",
            BACK.to_string(),
            CI_CA.to_string(),
            "",
        ),
        (
            "sq_ca",
            "/Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /CA 0.5 /BS << /W 4 >>",
            BACK.to_string(),
            "/Ga gs 1 1 0 0 k 40 40 120 120 re f 0 1 1 0 K 4 w 42 42 116 116 re S".to_string(),
            "",
        ),
        (
            "sq_c_gray, the page state left",
            "/Subtype /Square /C [0.5] /BS << /W 4 >>",
            format!("{BACK}{dirty}"),
            format!("q {dirty} Q 0.5 G 4 w 40 40 120 120 re S"),
            DEFAULT_GRAY,
        ),
        (
            "ft_da_bad_c",
            "/Subtype /FreeText /DA (Some Text) /Border [0 0 0] /C [1 0 0 0]",
            BACK.to_string(),
            "1 0 0 0 k 40 40 120 120 re f".to_string(),
            "",
        ),
        (
            "lk_dash_num",
            "/Subtype /Link /Border [0 0 2 5]",
            BACK.to_string(),
            "2 w 41 41 118 118 re S".to_string(),
            "",
        ),
    ] {
        let drawn = own_page(&content, resources, Some(annot));
        let twin = own_page(&format!("{BACK}q {twin} Q"), resources, None);
        assert!(samples(&drawn) == samples(&twin), "{case}");
    }
}

//
//
const P2_RES: &str = "/ExtGState << /Ga << /CA 0.5 /ca 0.5 >> /Gm << /BM /Multiply >> >>";
/// The `/Helv` font of the generator (`HELV`).
const P2_HELV: &str =
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";

//
//
//
//
fn p2_case(annot: &str, catalog: &str, twin: &str, xobjects: &[String]) -> (Plates, Plates) {
    let mut drawn = Pdf::new("0 0 200 200", BACK);
    // The coloured cell of `wd_pattern`, the same object of both files.
    let cell = common::stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 7 5] /XStep 7 /YStep 5 /Resources << >>",
        b"1 0 0 rg 0 0 3 5 re f 0 0 1 rg 3 0 4 2 re f",
    );
    drawn.resources = format!("{P2_RES} /Pattern << /P1 6 0 R >>");
    drawn.catalog = catalog.into();
    drawn.page.push_str(" /Annots [5 0 R]");
    drawn.objects = vec![
        format!("<< /Type /Annot {annot} /F 4 >>").into_bytes(),
        cell.clone(),
    ];
    let mut model = Pdf::new("0 0 200 200", &format!("{BACK}q {twin} Q"));
    let forms: String = (0..xobjects.len())
        .map(|k| format!("/X{k} {} 0 R ", k + 5))
        .collect();
    model.resources = format!(
        "{P2_RES} /Font << /Helvetica << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
         /TB << /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >> /Helv {P2_HELV} \
         /FL << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding << /Differences [ 1 \
         /afii10024 ] >> >> /FD << /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats >> \
         /FJ << /Type /Font /Subtype /Type0 /BaseFont /Sans /Encoding /UniJIS-UTF16-H \
         /DescendantFonts [<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Sans /CIDSystemInfo << \
         /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> >>] >> >> \
         /XObject << {forms}>> /Pattern << /P1 {} 0 R >>",
        xobjects.len() + 5
    );
    model.objects = xobjects.iter().map(|x| x.as_bytes().to_vec()).collect();
    model.objects.push(cell);
    (plates(&drawn), plates(&model))
}

/// The engine draws the annotation page equal to the twin page, tolerance 0, one row per run path.
/// `ft_text_ca`: a `FreeText` text whose font is in its `/DR`, at `/CA 0.5`; `wd_q1_acro`: a
/// `Widget` `/Q 1` whose font is only in `/AcroForm /DR`; `pp_own`: an open `Popup`, fonts of a
/// name; `st_draft`: the `Stamp` caption centred by its marked box W, two text objects under the
/// stamp matrix; `ft_rot90`: the rotation before the text only; `hl_two`: two overlapping
/// `Highlight` quadrilaterals on the cyan background, the second group composited with Multiply
/// onto what the first left; `w_tf0_50`: a `0 Tf` widget of height 50, its text at 37.5 pt placed
/// by the bitmap gauge h 34.3, as the census page `a762cfbef95692c8`. Each text row is a page whose
/// only text is the own appearance: the font library is made for it. Catches the piece's font not
/// reached, h or W not applied, the opacity not on the text, the rotation on the border, the groups
/// nested or composited Normal, a size limit lifted in the model but not end to end. `wd_faces`: a
/// text in four fonts, the stand-ins of the engine beside fonts of the page that name the same
/// glyphs another way; `wd_pattern` (T6, D8; measure `s381_shapes`, `pat_*`): a text in a tiling
/// pattern of the page. Catches a stand-in dictionary the render reads otherwise than a page font,
/// and a cell with its phase at the annotation.
///
///
#[test]
fn own_appearance_text_and_groups_are_drawn_as_the_twin() {
    let hex = |text: &[u8]| -> String { text.iter().map(|b| format!("{b:02X}")).collect() };
    let frame = "6 0 m 184 0 l 187.313708 0 190 2.686292 190 6 c 190 41 l 190 44.313708 \
                 187.313708 47 184 47 c 6 47 l 2.686292 47 0 44.313708 0 41 c 0 6 l 0 2.686292 \
                 2.686292 0 6 0 c h 10 4 m 180 4 l 182.761424 4 185 6.238576 185 9 c 185 38 l \
                 185 40.761424 182.761424 43 180 43 c 10 43 l 7.238576 43 5 40.761424 5 38 c 5 9 \
                 l 5 6.238576 7.238576 4 10 4 c h f*";
    let red = "0.937255 0.25098 0.137255 rg";
    let group = |bbox: &str, body: &str| {
        common::stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{bbox}] /Group << /S /Transparency >> \
                 /Resources << /ExtGState << /Gm << /BM /Multiply >> >> >>"
            ),
            format!("/Gm gs 0 0 1 0 k {body} f").as_bytes(),
        )
    };
    let hl = [
        group(
            "44 78 156 121",
            "150 120 m 153.282817 113.844719 155 106.975985 155 100 c 155 93.024015 153.282817 \
             86.155281 150 80 c 50 80 l 46.717183 86.155281 45 93.024015 45 100 c 45 106.975985 \
             46.717183 113.844719 50 120 c h",
        ),
        group(
            "74 98 186 141",
            "180 140 m 183.282817 133.844719 185 126.975985 185 120 c 185 113.024015 183.282817 \
             106.155281 180 100 c 80 100 l 76.717183 106.155281 75 113.024015 75 120 c 75 \
             126.975985 76.717183 133.844719 80 140 c h",
        ),
    ];
    let hl = hl.map(|bytes| String::from_utf8(bytes).expect("ASCII"));
    let dr = format!("/DR << /Font << /Helv {P2_HELV} >> >>");
    for (case, annot, catalog, twin, xobjects) in [
        (
            "ft_text_ca",
            format!(
                "/Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 rg) /Contents (Hy\\rAB) /Border [0 0 0] \
                 /CA 0.5 {dr} /Rect [40 40 160 160]"
            ),
            String::new(),
            format!(
                "/Ga gs 0 0 1 rg BT /Helv 12 Tf 42 147.2 Td <{}> Tj 0 -10.8 Td <{}> Tj ET",
                hex(b"Hy"),
                hex(b"AB")
            ),
            &[][..],
        ),
        (
            "wd_q1_acro",
            "/Subtype /Widget /FT /Tx /T (f) /V (Hello Hy) /DA (/Helv 12 Tf 1 0 0 rg) /Q 1 \
             /Rect [40 40 160 160]"
                .to_string(),
            format!(" /AcroForm << /Fields [] /DR << /Font << /Helv {P2_HELV} >> >> >>"),
            format!(
                "1 0 0 rg BT /Helv 12 Tf 77.3271 96.28 Td <{}> Tj ET",
                hex(b"Hello Hy")
            ),
            &[][..],
        ),
        (
            "pp_own",
            "/Subtype /Popup /Open true /Contents (Own text) /T (Me) /C [1 0 0] \
             /Rect [40 40 160 160]"
                .to_string(),
            String::new(),
            format!(
                "0.05 w 1 g 40 40 120 120 re f 0 G 40 40 120 120 re S q 0 g BT /Helvetica 9 Tf 43 \
                 133.9 Td <{}> Tj ET Q 1 0 0 rg 40 145 120 15 re f 0 G 40 145 120 15 re S 0 g BT \
                 /Helvetica 9 Tf 93.7488 149 Td <{}> Tj ET",
                hex(b"Own text"),
                hex(b"Me")
            ),
            &[][..],
        ),
        (
            "st_draft",
            "/Subtype /Stamp /Name /Draft /Rect [5 75 195 125]".to_string(),
            String::new(),
            format!(
                "1 0 0 1 100 100 cm 1 0 0 1 0 0 cm 1 0 0 1 -95 -25 cm 0.999945 0.010526 -0.010526 \
                 0.999945 0 0 cm q 1 0 0 1 1 -1 cm 0.75 g {frame} Q {red} {frame} 0.75 g BT /TB 30 \
                 Tf 44.85 12 Td <{d}> Tj ET {red} BT /TB 30 Tf 43.85 13 Td <{d}> Tj ET",
                d = hex(b"DRAFT")
            ),
            &[][..],
        ),
        (
            "ft_rot90",
            format!(
                "/Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 rg) /Contents (Hy) /Border [0 0 2] \
                 /Rotate 90 {dr} /Rect [40 40 160 160]"
            ),
            String::new(),
            format!(
                "0 0 1 RG 2 w 41 41 118 118 re S 0 1 -1 0 0 0 cm 0 0 1 rg BT /Helv 12 Tf 40 -50.8 \
                 Td <{}> Tj ET",
                hex(b"Hy")
            ),
            &[][..],
        ),
        (
            "w_tf0_50",
            format!(
                "/Subtype /Widget /FT /Tx /T (f) /V (field) /DA (/Helv 0 Tf) {dr} \
                 /Rect [40 40 140 90]"
            ),
            String::new(),
            format!(
                "0 g BT /Helv 37.5 Tf 42 52.1602 Td <{}> Tj ET",
                hex(b"field")
            ),
            &[][..],
        ),
        // A multi-line widget in the `FreeText` layout of `/Rect` minus 2; `2 Tc` in the advance
        // of the break (13 + 7 of 20 "a" at 6.672 + 2 in 116); `5 Ts` kept, the baseline at the
        // h of "Hy" without the rise (96.28).
        //
        (
            "wd_ml",
            format!(
                "/Subtype /Widget /FT /Tx /T (f) /V (Hy field) /DA (/Helv 12 Tf 0 0 1 rg) \
                 /Ff 4096 {dr} /Rect [40 40 160 160]"
            ),
            String::new(),
            format!(
                "0 0 1 rg BT /Helv 12 Tf 42 147.2 Td <{}> Tj ET",
                hex(b"Hy field")
            ),
            &[][..],
        ),
        (
            "ft_da_tc_wrap",
            format!(
                "/Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 rg 2 Tc) /Contents ({}) \
                 /Border [0 0 0] {dr} /Rect [40 40 160 160]",
                "a".repeat(20)
            ),
            String::new(),
            format!(
                "2 Tc 0 0 1 rg BT /Helv 12 Tf 42 147.2 Td <{}> Tj 0 -10.8 Td <{}> Tj ET",
                hex(&[b'a'; 13]),
                hex(&[b'a'; 7])
            ),
            &[][..],
        ),
        (
            "wd_da_ts",
            format!(
                "/Subtype /Widget /FT /Tx /T (f) /V (Hy field) /DA (/Helv 12 Tf 0 0 1 rg 5 Ts) \
                 {dr} /Rect [40 40 160 160]"
            ),
            String::new(),
            format!(
                "5 Ts 0 0 1 rg BT /Helv 12 Tf 42 96.28 Td <{}> Tj ET",
                hex(b"Hy field")
            ),
            &[][..],
        ),
        (
            "wd_faces",
            format!(
                "/Subtype /Widget /FT /Tx /T (f) /DA (/Helv 12 Tf 0 0 1 rg) \
                 /V <FEFF0048002004160020007900202713 0020 6F22> {dr} /Rect [40 40 160 160]"
            ),
            String::new(),
            "0 0 1 rg BT /Helv 12 Tf 42 96.28 Td <4820> Tj /FL 12 Tf <01> Tj /Helv 12 Tf <207920> \
             Tj /FD 12 Tf <33> Tj /Helv 12 Tf <20> Tj /FJ 12 Tf <6F22> Tj ET"
                .to_string(),
            &[][..],
        ),
        (
            "wd_pattern",
            format!(
                "/Subtype /Widget /FT /Tx /T (f) /DA (/Helv 60 Tf /Pattern cs /P1 scn) /V (HH) {dr} \
                 /Rect [41 43 163 161]"
            ),
            String::new(),
            "/Pattern cs /P1 scn BT /Helv 60 Tf 43 80.7 Td <4848> Tj ET".to_string(),
            &[][..],
        ),
        (
            "hl_two",
            "/Subtype /Highlight /QuadPoints [50 120 150 120 50 80 150 80 80 140 180 140 80 100 \
             180 100] /C [0 0 1 0] /Rect [40 40 160 160]"
                .to_string(),
            String::new(),
            "/X0 Do /Gm gs /X1 Do".to_string(),
            &hl[..],
        ),
    ] {
        let (drawn, twin) = p2_case(&annot, &catalog, &twin, xobjects);
        assert!(samples(&drawn) == samples(&twin), "{case}");
    }
}
