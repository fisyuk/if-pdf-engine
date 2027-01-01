//! Two paths to one proof image. `proof_image_max_k` gives the image built from `preview_max_k`
//! with the same arguments (`Preview::rgb`, `Preview::image()` with alpha, `gray_from_composite` of
//! `Preview::cmyk`), with the same k, warnings and skips. `preview_plates_max_k` composes to the
//! preview, gives the averaged render plates, and reserves its result at its bound.
//!

use ifpdf_model::{Bytes, Document, Limits, Page};
use ifpdf_preview::{
    BlockRow, ImageRows, NO_AA, NO_EQUIVALENT, PngRows, PreviewOptions, Samples, SrgbLink,
    block_average, compose, device_max_k, device_rows_max_k, gray_from_composite, preview_max_k,
    preview_plates_beside, preview_plates_max_k, proof_image_max_k, proof_rows_max_k,
};
use ifpdf_render::{
    Bits, Error, Options, Plane, Plates, Process, Profiles, Window, geometry, render,
    render_rows_measured,
};

/// The program of the tint function of `/S2`: a division by zero at every tint.
const DIVIDE_BY_ZERO: &str = "{ pop 1 0 div 0 0 0 }";

/// A one-page PDF: `media`, the colour spaces `/S0`, `/S1`, `/S2`, `/SA` (`All`), `/S3` (`Spare`,
/// never painted) and `content`.
fn pdf(media: &str, content: &str) -> Vec<u8> {
    pdf_with(media, content, "", &[])
}

/// [`pdf`] with more resources and the objects 6 and on.
fn pdf_with(media: &str, content: &str, resources: &str, more: &[String]) -> Vec<u8> {
    let sep = |name: &str, c0: &str, c1: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [{c0}] \
             /C1 [{c1}] /N 1 >>]"
        )
    };
    let spaces = format!(
        "/ColorSpace << /S0 {} /S1 {} /S2 {} /SA {} /S3 {} >>",
        sep("Spot0", "0 0 0 0", "0 0.6 1 0"),
        sep("Spot1", "0 0 0 0", "0.7 0 0.2 0"),
        // A tint function that fails at every tint (object 5): the plate is painted, the composite
        // has no CMYK equivalent of it.
        //
        "[/Separation /Bad /DeviceCMYK 5 0 R]",
        sep("All", "0 0 0 0", "1 1 1 1"),
        sep("Spare", "0 0 0 0", "0.3 0 0.5 0"),
    );
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] /Resources << {spaces} {resources} >> \
             /Contents 4 0 R >>"
        ),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
        format!(
            "<< /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Length {} >>\nstream\n\
             {DIVIDE_BY_ZERO}\nendstream",
            DIVIDE_BY_ZERO.len()
        ),
    ];
    objects.extend_from_slice(more);
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// Process and spot fills, a stroke, paper left around them (the alpha); the page sides in points
/// are fractional, so the raster of k = 4 is not that of the page at 4 × ppi.
const CONTENT: &str = "0.2 0.5 0 0.1 k 3 3 30 20 re f \
    /S0 cs 0.8 scn 20 10 30 25 re f /S1 cs 0.5 scn 35 20 20 20 re f \
    1 0 0 0 k 10 30 m 40 45 l 5 40 l h f 0 0 0 1 K 1.3 w 2 2 m 58 44 l S";
const MEDIA: &str = "0 0 61.3 47.6";

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &Limits::default()).unwrap()
}

fn options(transparent: bool, pass_rows: u32) -> PreviewOptions {
    let mut render = Options::new(72);
    render.limits.memory = ifpdf_host::LIBRARY_MEMORY;
    render.pass_rows = pass_rows;
    PreviewOptions {
        render,
        antialias: true,
        transparent,
        keep_faint: false,
        target: None,
    }
}

/// Both paths with the same arguments; their image, k, warnings and skips are equal. Returns the
/// warning codes.
fn same(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
    samples: Samples,
) -> Vec<&'static str> {
    let new = proof_image_max_k(doc, page, o, max_k, samples).unwrap();
    let old = preview_max_k(doc, page, o, max_k).unwrap();
    let data = match samples {
        Samples::Rgb => old.rgb.clone(),
        Samples::Rgba => old.image().data,
        Samples::Gray => gray_from_composite(&old.cmyk, &o.render.profiles).unwrap(),
    };
    let what = format!("{samples:?} k ≤ {max_k}, pass_rows {}", o.render.pass_rows);
    assert_eq!(
        (new.image.width, new.image.height, new.image.samples, new.k),
        (old.width, old.height, samples, old.k),
        "{what}"
    );
    assert!(new.image.data == data, "{what}: the pixels differ");
    assert_eq!(
        format!("{:?}", new.warnings),
        format!("{:?}", old.warnings),
        "{what}"
    );
    assert_eq!(
        format!("{:?}", new.skipped),
        format!("{:?}", old.skipped),
        "{what}"
    );
    new.warnings.iter().map(|w| w.code).collect()
}

#[test]
fn rgb_one_pass_and_several() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    for max_k in [1u8, 4] {
        // One pass, then passes of 7 raster rows: across the k-blocks and the shift d.
        for pass_rows in [0u32, 7] {
            same(&doc, &page, &options(false, pass_rows), max_k, Samples::Rgb);
        }
    }
}

#[test]
fn rgba_several_passes() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    same(&doc, &page, &options(true, 7), 4, Samples::Rgba);
}

#[test]
fn gray_several_passes() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    same(&doc, &page, &options(false, 7), 4, Samples::Gray);
}

#[test]
fn rgb_window() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    let mut o = options(false, 0);
    o.render.window = Some(Window {
        x: 5,
        y: 7,
        width: 30,
        height: 20,
    });
    same(&doc, &page, &o, 4, Samples::Rgb);
}

#[test]
fn plate_without_equivalent_in_draft() {
    let doc = open(pdf(
        MEDIA,
        &format!("{CONTENT} /S2 cs 1 scn 8 8 20 12 re f"),
    ));
    let page = doc.page(1).unwrap().unwrap();
    let mut o = options(false, 0);
    o.render.draft = true;
    let codes = same(&doc, &page, &o, 4, Samples::Rgb);
    assert!(codes.contains(&ifpdf_preview::NO_EQUIVALENT), "{codes:?}");
}

#[test]
fn samples_must_agree_with_transparent() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    for (transparent, samples) in [
        (true, Samples::Rgb),
        (true, Samples::Gray),
        (false, Samples::Rgba),
    ] {
        let got = proof_image_max_k(&doc, &page, &options(transparent, 0), 4, samples);
        assert!(
            matches!(got, Err(Error::Options(_))),
            "{transparent} {samples:?}"
        );
    }
}

/// A recording consumer: the k of each `begin`, the rows before the last `begin` and after it.
#[derive(Default)]
struct Record {
    begins: Vec<u8>,
    void: usize,
    rows: Vec<u8>,
}

impl ImageRows for Record {
    fn begin(&mut self, k: u8, _: u32, _: u32, _: Samples) -> Result<(), Error> {
        self.begins.push(k);
        self.void += self.rows.len();
        self.rows.clear();
        Ok(())
    }

    fn row(&mut self, row: &[u8]) -> Result<(), Error> {
        self.rows.extend_from_slice(row);
        Ok(())
    }
}

/// The limit under which the passes of k = 4 of `render` on `page` may take five and a half times
/// the work of one: the render at 4 × ppi in the same passes, its work over its passes (the limits
/// do not scale up to 600 ppi), and a quarter of it, since the passes of a page may take four times
/// `Limits::work` together.
fn work_limit(doc: &Document, page: &Page<'_>, render: &Options) -> u64 {
    let mut k4 = render.clone();
    k4.ppi *= 4;
    let mut passes = 0u64;
    let (rendered, spent, _) = render_rows_measured(doc, page, &k4, &mut |_, _| {
        passes += 1;
        Ok(())
    });
    rendered.unwrap();
    assert!(passes > 6, "passes of k = 4: {passes}");
    spent.work * 11 / (2 * passes * 4)
}

/// The k fall-back of the rows path. The page of `aa.rs` `k_after_limit_in_run` (a fill of the
/// whole page) in passes of 40 rows. The `work` limit is set from the page's own work of one k =
/// 4 pass: every pass repeats phase A and sums its work, so five and a half passes' work lets the
/// rows of five passes of k = 4 reach the consumer before the refusal; k = 2 then starts again
/// and fits. The rows after the last `begin` are `preview_max_k`'s `rgb`, and `PngRows`' file
/// decodes to them. The device path (`device_rows_max_k`, the `Averager`) falls back the same way
/// on its own render options; its rows after the last `begin` are `device_max_k`'s image.
///
#[test]
fn rows_fall_back_by_k() {
    let doc = open(pdf("0 0 100 100", "0 0 0 1 k 0 0 100 100 re f\n"));
    let page = doc.page(1).unwrap().unwrap();
    let mut o = options(false, 40);
    o.render.limits.work = work_limit(&doc, &page, &o.render);
    let preview = preview_max_k(&doc, &page, &o, 4).unwrap();
    assert_eq!(preview.k, 2);
    let mut record = Record::default();
    let rows = proof_rows_max_k(&doc, &page, &o, 4, Samples::Rgb, &mut record).unwrap();
    assert_eq!((rows.k, record.begins.as_slice()), (2, [4u8, 2].as_slice()));
    assert!(record.void > 0, "no row of k = 4 reached the consumer");
    assert!(record.rows == preview.rgb, "rows after the last begin");
    let mut png = PngRows::new(72, None);
    proof_rows_max_k(&doc, &page, &o, 4, Samples::Rgb, &mut png).unwrap();
    let file = png.finish().unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(file))
        .read_info()
        .unwrap();
    let mut pixels = vec![0u8; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!((info.width, info.height), (preview.width, preview.height));
    assert!(pixels == preview.rgb, "the PNG's pixels");

    // The device path: process `Rgb` with the sRGB output profile; the limit from the render
    // options `device_rows_max_k` passes (8 bits, no smooth mask, alpha as `transparent`).
    let mut d = options(false, 40);
    d.render.process = Process::Rgb;
    let profile = |bytes: &[u8]| std::sync::Arc::<[u8]>::from(bytes);
    let srgb = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
    d.render.profiles = Profiles::new(
        profile(include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")),
        profile(srgb),
        profile(include_bytes!(
            "../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
        )),
        profile(srgb),
    );
    let mut render = d.render.clone();
    render.bits = Bits::Eight;
    render.smooth_mask = false;
    render.alpha = d.transparent;
    d.render.limits.work = work_limit(&doc, &page, &render);
    let device = device_max_k(&doc, &page, &d, 4).unwrap();
    assert_eq!(device.k, 2);
    let mut record = Record::default();
    let rows = device_rows_max_k(&doc, &page, &d, 4, &mut record).unwrap();
    assert_eq!((rows.k, record.begins.as_slice()), (2, [4u8, 2].as_slice()));
    assert!(
        record.void > 0,
        "device: no row of k = 4 reached the consumer"
    );
    assert!(
        record.rows == device.image.data,
        "device: rows after the last begin"
    );
}

/// The base render options of the preview (8 bits, no 'smooth colour' mask) at `ppi`.
fn base_at(o: &PreviewOptions, ppi: u32) -> Options {
    let mut render = o.render.clone();
    render.ppi = ppi;
    render.bits = Bits::Eight;
    render.smooth_mask = false;
    render
}

/// `preview_max_k` and `preview_plates_max_k` with the same arguments: the plates composed at k = 1
/// are the preview's composite, converted by `link` its sRGB, with the same k, size, skips and
/// warnings (`preview.equivalent` from the composition). Returns k and the preview's warning codes.
fn plates_compose(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
    link: &SrgbLink,
) -> (u8, Vec<&'static str>) {
    let preview = preview_max_k(doc, page, o, max_k).unwrap();
    let p = preview_plates_max_k(doc, page, o, max_k).unwrap();
    let what = format!("k ≤ {max_k}, window {:?}", o.render.window);
    let (w, h) = (p.plates.width, p.plates.height);
    assert_eq!(
        (p.k, w, h),
        (preview.k, preview.width, preview.height),
        "{what}"
    );
    assert_eq!(
        format!("{:?}", p.skipped),
        format!("{:?}", preview.skipped),
        "{what}"
    );
    let composed = compose(&p.plates, 1, w, h, false);
    assert!(composed.cmyk == preview.cmyk, "{what}: the composite");
    assert!(
        link.convert(&composed.cmyk).unwrap() == preview.rgb,
        "{what}: sRGB"
    );
    let (equivalent, rest): (Vec<_>, Vec<_>) = preview
        .warnings
        .iter()
        .partition(|warning| warning.code == NO_EQUIVALENT);
    assert_eq!(format!("{rest:?}"), format!("{:?}", p.warnings), "{what}");
    assert_eq!(
        format!("{equivalent:?}"),
        format!("{:?}", composed.warnings),
        "{what}"
    );
    (p.k, preview.warnings.iter().map(|w| w.code).collect())
}

/// View's rule at each code path, one pass. The averaged plates composed at k = 1 are
/// `preview_max_k`'s composite, and one `SrgbLink` of the options' profiles, built once, converts
/// every case's composite to its sRGB: (a) k = 4 with a plate without an equivalent in 'draft';
/// (b) the fall-back to k = 1 by the samples limit of the page at 72 ppi; (c) a window.
#[test]
fn preview_plates_compose_to_preview() {
    let o = options(false, 0);
    let link = SrgbLink::new(&o.render.profiles).unwrap();

    // (a) The k × k averaging with d ≠ 0; `preview.equivalent` comes from the composition.
    let doc = open(pdf(
        MEDIA,
        &format!("{CONTENT} /S2 cs 1 scn 8 8 20 12 re f"),
    ));
    let page = doc.page(1).unwrap().unwrap();
    let mut draft = options(false, 0);
    draft.render.draft = true;
    let (k, codes) = plates_compose(&doc, &page, &draft, 4, &link);
    assert_eq!(k, 4, "(a)");
    assert!(codes.contains(&NO_EQUIVALENT), "(a) {codes:?}");

    // (b) The samples of the k = 1 render: k = 2 and 4 write more and stop.
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    let spent = render(&doc, &page, &base_at(&o, 72)).unwrap().spent;
    let mut limited = options(false, 0);
    limited.render.limits.pixels = spent.pixels;
    let (k, codes) = plates_compose(&doc, &page, &limited, 4, &link);
    assert_eq!(k, 1, "(b)");
    assert!(codes.contains(&NO_AA), "(b) {codes:?}");

    // (c) The k-raster window with the page's shift.
    let mut window = options(false, 0);
    window.render.window = Some(Window {
        x: 5,
        y: 7,
        width: 30,
        height: 20,
    });
    plates_compose(&doc, &page, &window, 4, &link);
}

/// The per-plane relation. The averaged plates are the planes and the shared buffer of the render
/// at 4 × 72 ppi, each through `block_average` onto the 72 ppi grid, with the render's names,
/// equivalents, capacity and free places; in one pass and in passes of 7 rows.
///
/// With two functions beside, the greatest sample and the mean through a curve that is 9 at 0,
/// `plates`, k and the warnings are the same, and each set of `beside` is a direct computation
/// over the planes of that render, with the same names and places.
#[test]
fn preview_plates_are_averaged_render_plates() {
    let doc = open(pdf(
        MEDIA,
        &format!("{CONTENT} /S2 cs 1 scn 8 8 20 12 re f /SA cs 0.5 scn 40 5 10 10 re f"),
    ));
    let page = doc.page(1).unwrap().unwrap();
    let mut o = options(false, 0);
    o.render.draft = true;
    let size = geometry(&page, &base_at(&o, 72)).unwrap().value;
    let (w, h) = (size.width, size.height);
    let k4 = render(&doc, &page, &base_at(&o, 288)).unwrap().plates;
    // Four spot names (`All` is not one), three painted; `All` painted on a free place.
    assert_eq!(k4.free, 1);
    assert!(k4.shared.is_some());
    type Reduce<'a> = &'a dyn Fn(&[u8]) -> Vec<u8>;
    let made = |reduce: Reduce<'_>, samples: &ifpdf_render::Samples| match samples {
        ifpdf_render::Samples::U8(v) => ifpdf_render::Samples::U8(reduce(v)),
        ifpdf_render::Samples::U16(_) => panic!("8-bit plates expected"),
    };
    let set = |reduce: Reduce<'_>| Plates {
        width: w,
        height: h,
        bits: k4.bits,
        planes: k4
            .planes
            .iter()
            .map(|plane| Plane {
                name: plane.name.clone(),
                samples: made(reduce, &plane.samples),
                equivalent: plane.equivalent,
            })
            .collect(),
        capacity: k4.capacity,
        free: k4.free,
        shared: k4.shared.as_ref().map(|shared| made(reduce, shared)),
    };
    let expected = set(&|v| block_average(v, k4.width, k4.height, 4, w, h));
    for pass_rows in [0u32, 7] {
        o.render.pass_rows = pass_rows;
        let p = preview_plates_max_k(&doc, &page, &o, 4).unwrap();
        assert_eq!(p.k, 4, "pass_rows {pass_rows}");
        assert_eq!(p.plates, expected, "pass_rows {pass_rows}");
        assert!(p.beside.is_empty(), "pass_rows {pass_rows}");
    }

    // The 16 samples of every pixel by index, 0 outside the raster: rows 4·y + d and on.
    let d = i64::from(k4.height) - 4 * i64::from(h);
    let blocks = |v: &[u8], of: &dyn Fn(&[u8; 16]) -> u8| -> Vec<u8> {
        let sample = |x: u32, y: i64| match u32::try_from(y) {
            Ok(y) if y < k4.height && x < k4.width => v[(y * k4.width + x) as usize],
            _ => 0,
        };
        (0..w * h)
            .map(|at| {
                let (x, y) = (4 * (at % w), i64::from(4 * (at / w)) + d);
                of(&std::array::from_fn(|c| {
                    let c = c as u32;
                    sample(x + c % 4, y + i64::from(c / 4))
                }))
            })
            .collect()
    };
    let curve = |s: u8| 9 + u32::from(s) / 2;
    let greatest = set(&|v| blocks(v, &|block| *block.iter().max().unwrap()));
    let curved = set(&|v| {
        blocks(v, &|block| {
            ((block.iter().map(|&s| curve(s)).sum::<u32>() + 8) / 16) as u8
        })
    });

    let block = |b: &BlockRow<'_>, x: usize| -> Vec<u8> {
        let rows = b.rows.iter().flat_map(|row| &row[4 * x..4 * x + 4]);
        rows.copied().collect()
    };
    let lent_greatest = |b: &BlockRow<'_>, out: &mut [u8]| {
        for (x, out) in out.iter_mut().enumerate() {
            *out = block(b, x).into_iter().max().unwrap();
        }
    };
    let lent_curved = |b: &BlockRow<'_>, out: &mut [u8]| {
        for (x, out) in out.iter_mut().enumerate() {
            *out = ((block(b, x).into_iter().map(curve).sum::<u32>() + 8) / 16) as u8;
        }
    };
    o.render.pass_rows = 0;
    let alone = preview_plates_max_k(&doc, &page, &o, 4).unwrap();
    let p = preview_plates_beside(&doc, &page, &o, 4, &[&lent_greatest, &lent_curved]).unwrap();
    assert_eq!((p.k, &p.plates), (alone.k, &alone.plates));
    assert_eq!(format!("{:?}", p.warnings), format!("{:?}", alone.warnings));
    assert_eq!(p.beside, [greatest, curved]);
}

/// With `keep_faint` a tint over 0 is at least 1 in the samples lent, also where two groups of
/// alpha 0.4 make it faint, and another is as without; the names and the places are the same, and
/// the free one that a page with transparency may have is empty. Catches a lift before the groups,
/// which their alphas take back to 0.
#[test]
fn faint_tints_stay_over_zero() {
    let tints = [0.0, 0.001, 0.0038, 0.004, 0.5];
    let row = |colour: &dyn Fn(f64) -> String, y: u32| -> String {
        (tints.iter().zip(0u32..))
            .map(|(&t, n)| format!("{} {} {y} 8 8 re f ", colour(t), 4 + 10 * n))
            .collect()
    };
    let content = format!(
        "{} /S0 cs {} /Faint gs /F Do",
        row(&|t| format!("0 0 0 {t} k"), 4),
        row(&|t| format!("{t} scn"), 16)
    );
    let form = |inside: &str, resources: &str| {
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 60 48] /Group << /S /Transparency >> \
             /Resources << {resources} >> /Length {} >>\nstream\n{inside}\nendstream",
            inside.len() + 1
        )
    };
    let gs = "/ExtGState << /Faint << /ca 0.4 >> >>";
    let doc = open(pdf_with(
        "0 0 60 48",
        &content,
        &format!("/XObject << /F 6 0 R >> {gs}"),
        &[
            form("/Faint gs /F Do", &format!("/XObject << /F 7 0 R >> {gs}")),
            form("0 0 0 0.01 k 4 28 8 8 re f", ""),
        ],
    ));
    let page = doc.page(1).unwrap().unwrap();
    let greatest = |b: &BlockRow<'_>, out: &mut [u8]| {
        for (x, out) in out.iter_mut().enumerate() {
            let samples = b.rows.iter().flat_map(|row| &row[4 * x..4 * x + 4]);
            *out = samples.copied().max().unwrap();
        }
    };
    let mut o = options(false, 0);
    let mut call = |keep_faint: bool| {
        o.keep_faint = keep_faint;
        preview_plates_beside(&doc, &page, &o, 4, &[&greatest]).unwrap()
    };
    let (usual, faint) = (call(false), call(true));
    // The middle of the rectangle `n` whose lower edge is at `y`.
    let at = |plates: &Plates, name: &[u8], n: usize, y: usize| {
        let plane = plates.planes.iter().find(|p| p.name.as_bytes() == name);
        match &plane.expect("the plane").samples {
            ifpdf_render::Samples::U8(v) => v[(48 - y - 4) * 60 + 8 + 10 * n],
            ifpdf_render::Samples::U16(_) => panic!("8-bit plates expected"),
        }
    };
    for (ink, y) in [(&b"Black"[..], 4), (b"Spot0", 16)] {
        let of = |p: &Plates| -> Vec<u8> { (0..5).map(|n| at(p, ink, n, y)).collect() };
        let known = of(&usual.beside[0])[4];
        assert!(known >= 127, "{known}");
        assert_eq!(of(&usual.beside[0]), [0, 0, 0, 1, known]);
        assert_eq!(of(&faint.beside[0]), [0, 1, 1, 1, known]);
    }
    assert_eq!(at(&usual.beside[0], b"Black", 0, 28), 0);
    assert_eq!(at(&faint.beside[0], b"Black", 0, 28), 1);
    let head = |p: &Plates| {
        let names = p.planes.iter().map(|plane| plane.name.clone());
        (names.collect::<Vec<_>>(), p.capacity, p.free, p.bits)
    };
    assert_eq!(head(&faint.plates), head(&usual.plates));
    match &faint.plates.shared {
        Some(ifpdf_render::Samples::U8(v)) => assert!(v.iter().all(|&v| v == 0)),
        other => panic!("no shared buffer of 8 bits: {other:?}"),
    }
}

/// The result is reserved at its bound, (4 + `color.spots`) · w · h bytes, so a memory limit one
/// byte below it is the `memory` refusal before the render. Two functions beside reserve as much
/// each.
#[test]
fn preview_plates_memory_bound() {
    let doc = open(pdf(MEDIA, CONTENT));
    let page = doc.page(1).unwrap().unwrap();
    let mut o = options(false, 0);
    let size = geometry(&page, &base_at(&o, 72)).unwrap().value;
    let bound = (4 + o.render.color.spots as u64) * u64::from(size.width) * u64::from(size.height);
    o.render.limits.memory = bound - 1;
    let got = preview_plates_max_k(&doc, &page, &o, 4);
    assert!(
        matches!(
            got,
            Err(Error::Limit { what: "memory", need, limit }) if need == bound && limit == bound - 1
        ),
        "{got:?}"
    );
    let nothing = |_: &BlockRow<'_>, _: &mut [u8]| ();
    let got = preview_plates_beside(&doc, &page, &o, 4, &[&nothing, &nothing]);
    assert!(
        matches!(got, Err(Error::Limit { what: "memory", need, .. }) if need == 3 * bound),
        "{got:?}"
    );
}
