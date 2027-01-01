use std::io::Cursor;
use std::io::Write;

use ifpdf_host::Resources;
use serde_json::{Value, json};

use super::{FileOptions, Format, PreviewOptions, preview, preview_file};

const BASIC: &[u8] = include_bytes!("../tests/fixtures/basic.pdf");

/// The result of a call: an error, warnings or clean.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Status {
    Ok,
    Warning,
    Error,
}

/// The message of the result: an API warning or the (last) error.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Message {
    code: String,
    text: String,
}

/// The result of an API call: status, warnings (on an error — it too, last), the data in JSON (on
/// an error — none).
#[derive(Clone, Debug, PartialEq)]
struct Outcome {
    status: Status,
    messages: Vec<Message>,
    data: Option<Value>,
}

/// The preview file.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Output {
    bytes: Vec<u8>,
}

struct Run {
    outcome: Outcome,
    outputs: Vec<Output>,
}

/// `preview_file` on the page `ops` (a form of 16384 no-paint operators drawn 4096 times), the
/// flag set 50 ms after the start, not before: the flag reaches the render, so the call returns
/// `render.cancelled` within 5 s, not at the end of the page.
#[test]
fn preview_file_cancelled() {
    use std::time::{Duration, Instant};
    let form = "q Q\n".repeat(8192);
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>".to_string(),
    ];
    let content = "/F Do\n".repeat(4096);
    objects.push(format!(
        "<< /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    ));
    objects.push(format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 612 792] /Length {} >>\nstream\n{form}\nendstream",
        form.len()
    ));
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", k + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    let cancel = ifpdf_host::Cancel::new();
    let resources = Resources {
        cancel: cancel.clone(),
        ..Resources::default()
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let done = preview_file(&pdf, &FileOptions::default(), resources);
        let code = done.result.err().map(|e| e.code.to_string());
        let _ = sender.send((code, Instant::now()));
    });
    std::thread::sleep(Duration::from_millis(50));
    let set = Instant::now();
    cancel.cancel();
    let (code, done) = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("watchdog: preview_file did not return within 60 s of the cancel");
    assert_eq!(code.as_deref(), Some("render.cancelled"));
    let took = done.saturating_duration_since(set);
    assert!(
        took <= Duration::from_secs(5),
        "returned {took:?} after the cancel"
    );
}

/// A run of the `preview_file` API with default resources.
fn run(pdf: Vec<u8>, options: FileOptions) -> Run {
    run_with(pdf, options, Resources::default())
}

/// [`run`] with the resources `resources`.
fn run_with(pdf: Vec<u8>, options: FileOptions, resources: Resources) -> Run {
    let done = preview_file(&pdf, &options, resources);
    let mut messages: Vec<Message> = done
        .warnings
        .into_iter()
        .map(|(code, text)| Message {
            code: code.to_string(),
            text,
        })
        .collect();
    match done.result {
        Ok(encoded) => Run {
            outcome: Outcome {
                status: if messages.is_empty() {
                    Status::Ok
                } else {
                    Status::Warning
                },
                messages,
                data: Some(serde_json::to_value(&encoded.data).unwrap()),
            },
            outputs: vec![Output {
                bytes: encoded.bytes,
            }],
        },
        Err(error) => {
            messages.push(Message {
                code: error.code.to_string(),
                text: error.text,
            });
            Run {
                outcome: Outcome {
                    status: Status::Error,
                    messages,
                    data: None,
                },
                outputs: Vec::new(),
            }
        }
    }
}

/// The resolution from the scale: round(72 · scale) — 72 ppi per unit of scale (the default user
/// space unit is 1/72 inch, ISO 32000-1, 7.7.3.3, Table 30).
fn ppi_of(scale: f32) -> u32 {
    (72.0 * f64::from(scale)).round() as u32
}

fn assert_error(run: &Run, code: &str) {
    assert_eq!(run.outcome.status, Status::Error, "{:?}", run.outcome);
    assert_eq!(
        run.outcome.messages.last().unwrap().code,
        code,
        "{:?}",
        run.outcome
    );
    assert!(run.outputs.is_empty());
}

/// The success of a call: without warnings or with them.
fn assert_done(run: &Run) {
    assert!(
        matches!(run.outcome.status, Status::Ok | Status::Warning),
        "{:?}",
        run.outcome
    );
}

fn codes(run: &Run) -> Vec<String> {
    run.outcome
        .messages
        .iter()
        .map(|m| m.code.to_string())
        .collect()
}

/// The result messages: code and text.
fn messages(run: &Run) -> Vec<(String, String)> {
    run.outcome
        .messages
        .iter()
        .map(|m| (m.code.to_string(), m.text.clone()))
        .collect()
}

struct Image {
    width: u32,
    height: u32,
    rgba: bool,
    pixels: Vec<u8>,
}

impl Image {
    fn decode(run: &Run) -> Self {
        assert_done(run);
        assert_eq!(run.outputs.len(), 1);
        let output = &run.outputs[0];
        assert!(output.bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG");
        let decoder = png::Decoder::new(Cursor::new(&output.bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        assert!(matches!(
            info.color_type,
            png::ColorType::Rgb | png::ColorType::Rgba
        ));
        Self {
            width: info.width,
            height: info.height,
            rgba: info.color_type == png::ColorType::Rgba,
            pixels,
        }
    }

    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(x < self.width && y < self.height);
        let channels = if self.rgba { 4 } else { 3 };
        let offset = (y * self.width + x) as usize * channels;
        let mut pixel = [255; 4];
        pixel[..channels].copy_from_slice(&self.pixels[offset..offset + channels]);
        pixel
    }

    /// The library preview samples in the same form: RGB or RGBA.
    fn of(p: &crate::Preview) -> Vec<u8> {
        match &p.alpha {
            None => p.rgb.clone(),
            Some(alpha) => p
                .rgb
                .chunks(3)
                .zip(alpha)
                .flat_map(|(rgb, &a)| [rgb[0], rgb[1], rgb[2], a])
                .collect(),
        }
    }
}

/// The library preview with default operation parameters (72 ppi, CropBox, print annotations,
/// antialiasing, the resource memory limit without a host — 4 GiB): the second path to the same
/// answer.
fn library(pdf: &[u8], ppi: u32, annotations: bool, transparent: bool) -> crate::Preview {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let mut render = ifpdf_render::Options::new(ppi);
    render.page_box = ifpdf_model::BoxKind::Crop;
    render.annotations = if annotations {
        ifpdf_model::AnnotationChoice::Print
    } else {
        ifpdf_model::AnnotationChoice::None
    };
    render.limits.memory = ifpdf_host::LIBRARY_MEMORY;
    preview(
        &doc,
        &page,
        &PreviewOptions {
            render,
            antialias: true,
            transparent,
            keep_faint: false,
            target: None,
        },
    )
    .unwrap()
}

fn write_pdf(bodies: &[&[u8]], trailer_extra: &str) -> Vec<u8> {
    let mut pdf = b"%PDF-1.7\n%\xf0\xf1\xf2\xf3\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in bodies.iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj", index + 1).unwrap();
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    let size = bodies.len() + 1;
    write!(pdf, "xref\n0 {size}\n0000000000 65535 f \n").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    write!(
        pdf,
        "trailer\n<< /Size {size} /Root 1 0 R {trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n"
    )
    .unwrap();
    pdf
}

const CATALOG: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";
const PAGES: &[u8] = b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>";

fn stream(dictionary: &str, paint: &str) -> Vec<u8> {
    format!(
        "<< /Length {} {dictionary} >>\nstream\n{paint}\nendstream",
        paint.len()
    )
    .into_bytes()
}

/// A page `w × h` pt with content `paint` and annotations `annots` (dictionaries).
fn page_with(w: f64, h: f64, paint: &str, annots: &[&str]) -> Vec<u8> {
    let list = annots
        .iter()
        .map(|annot| format!("<< /Type /Annot {annot} >>"))
        .collect::<Vec<_>>()
        .join(" ");
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents 4 0 R /Annots [{list}] >>"
    );
    let content = stream("", paint);
    write_pdf(&[CATALOG, PAGES, page.as_bytes(), &content], "")
}

//
//
//
const SYNTH: &str = "/Subtype /Link /Rect [2 2 8 8] /F 4 /Border [0 0 1 [3] 0 0]";

#[test]
fn defaults_draw_own_preview() {
    let result = run(BASIC.to_vec(), FileOptions::default());
    let image = Image::decode(&result);
    assert_eq!(
        result.outcome.data,
        Some(json!({"page":1,"width":20,"height":10,"scale":1.0,"ppi":72,
                    "antialias":true,"k":4,"format":"png"}))
    );
    assert!(!image.rgba);
    // The second path: the library preview with the same parameters.
    let own = library(BASIC, 72, true, false);
    assert_eq!((own.width, own.height), (image.width, image.height));
    assert_eq!(image.pixels, Image::of(&own));
    // Paper: (0, 0, 0, 0) → (255, 255, 255) by the lcms fixture.
    assert_eq!(image.pixel(0, 0), [255; 4]);
    assert_ne!(image.pixel(4, 6), [255; 4], "the fill is visible");
    // Repeatability: the same bytes.
    assert_eq!(
        result.outputs,
        run(BASIC.to_vec(), FileOptions::default()).outputs
    );
}

/// The API checks the options itself (principle 7): the resolution — `preview.scale`, a
/// transparent background with JPEG and the JPEG quality — `preview.ticket`; valid options
/// pass.
#[test]
fn api_checks_options() {
    for ppi in [0, 65_536] {
        let options = FileOptions {
            ppi,
            ..Default::default()
        };
        assert_error(&run(BASIC.to_vec(), options), "preview.scale");
    }
    for options in [
        FileOptions {
            format: Format::Jpeg,
            transparent: true,
            ..Default::default()
        },
        FileOptions {
            format: Format::Jpeg,
            quality: 0,
            ..Default::default()
        },
        FileOptions {
            format: Format::Jpeg,
            quality: 101,
            ..Default::default()
        },
    ] {
        assert_error(&run(BASIC.to_vec(), options), "preview.ticket");
    }
    for options in [
        FileOptions::default(),
        FileOptions {
            format: Format::Jpeg,
            quality: 1,
            ..Default::default()
        },
        FileOptions {
            transparent: true,
            quality: 0,
            ..Default::default()
        },
    ] {
        assert_done(&run(BASIC.to_vec(), options));
    }
}

/// The bytes entry opens for drawing, with the gs reading: a page tree whose last `/Kids` item
/// refers to a free entry (`kids_m_last`) gives its page.
#[test]
fn bytes_entry_reads_a_null_kids_item_as_gs() {
    let root = b"<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] >>";
    let page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>";
    let content = stream("", "0 0 0 1 k 0 0 5 5 re f");
    let mut pdf = write_pdf(&[CATALOG, root, page, &content], "");
    // One more row in the table, for object 5: a free entry. The edits stand after the `xref`
    // keyword, so `startxref` holds.
    let at = |pdf: &[u8], what: &[u8]| {
        pdf.windows(what.len())
            .rposition(|window| window == what)
            .unwrap()
    };
    let size = at(&pdf, b"/Size 5 ") + 6;
    pdf[size] = b'6';
    let trailer = at(&pdf, b"trailer\n");
    pdf.splice(trailer..trailer, *b"0000000000 00001 f \n");
    let rows = at(&pdf, b"xref\n0 5\n") + 7;
    pdf[rows] = b'6';
    let run = run(
        pdf,
        FileOptions {
            page: 1,
            ..Default::default()
        },
    );
    assert_done(&run);
    assert_eq!(run.outputs.len(), 1);
}

#[test]
fn rejects_pages_outside_the_document() {
    for page in [0, 2] {
        assert_error(
            &run(
                BASIC.to_vec(),
                FileOptions {
                    page,
                    ..Default::default()
                },
            ),
            "preview.page",
        );
    }
}

#[test]
fn output_size_is_checked_before_render() {
    // A8: A2 at 600 ppi — 9,925 × 14,033 > 2²⁷ — `preview.limit` before the render: the page
    // draws at 72 ppi, and the refusal is by size.
    let a2 = page_with(1191.0, 1684.0, "", &[SYNTH]);
    assert_done(&run(
        a2.clone(),
        FileOptions {
            ppi: 72,
            ..Default::default()
        },
    ));
    assert_error(
        &run(
            a2,
            FileOptions {
                ppi: 600,
                ..Default::default()
            },
        ),
        "preview.limit",
    );
    // A JPEG side larger than 65,500 — before the render; PNG has no such side.
    let long = page_with(65_501.0, 2.0, "", &[SYNTH]);
    assert_error(
        &run(
            long.clone(),
            FileOptions {
                format: Format::Jpeg,
                ..Default::default()
            },
        ),
        "preview.limit",
    );
    assert_done(&run(long, FileOptions::default()));
    // Boundaries: 2²⁷ pixels pass, one pixel more — not.
    use super::file::check_size;
    let code = |r: Result<(), super::Error>| r.err().map(|e| e.code.to_string());
    assert_eq!(code(check_size(Format::Png, 72, 8192, 16_384)), None);
    // 2²⁷ + 1 = 3 · 44 739 243.
    assert_eq!(
        code(check_size(Format::Png, 72, 3, 44_739_243)).as_deref(),
        Some("preview.limit")
    );
    assert_eq!(
        code(check_size(Format::Png, 72, 0, 5)).as_deref(),
        Some("preview.scale")
    );
    assert_eq!(code(check_size(Format::Jpeg, 72, 65_500, 1)), None);
    assert_eq!(
        code(check_size(Format::Jpeg, 72, 1, 65_501)).as_deref(),
        Some("preview.limit")
    );
    assert_eq!(code(check_size(Format::Png, 72, 65_501, 1)), None);
    assert_error(
        &run(vec![0; super::MAX_INPUT_BYTES + 1], FileOptions::default()),
        "preview.limit",
    );
}

/// The resource memory limit of the operation (R11; step 12): the k × ppi raster is drawn by passes
/// and combined as it goes, only the preview is in memory whole (CMYK composite, RGB, alpha and ink
/// composite — (4 + 3 + 1 + 4)·W·H bytes), the render gets the remainder. An empty page 1100 × 1600
/// pt at 600 ppi on a transparent background, the memory one byte below the preview and the
/// smallest render memory at k = 4 — two rows of the k × ppi raster, a row twice the four plates
/// (below two rows above phase A the plan leaves phase A's ceilings out) — `render.limit` before
/// the render, and k is not reduced by memory. (At the 4 GiB without a host)
///
///
///
#[test]
fn transparent_page_at_600_ppi_exceeds_operation_memory() {
    let source = page_with(1100.0, 1600.0, "", &[]);
    // W × H — the render geometry at 600 and 2400 ppi, the second path to the size.
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(source.clone()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let mut options = ifpdf_render::Options::new(2400);
    options.page_box = ifpdf_model::BoxKind::Crop;
    options.output_pixel = 4;
    let big = ifpdf_render::geometry(&page, &options).unwrap().value;
    options.ppi = 600;
    options.output_pixel = 1;
    let size = ifpdf_render::geometry(&page, &options).unwrap().value;
    let area = u64::from(size.width) * u64::from(size.height);
    let own = (4 + 3 + 1 + 4) * area;
    let need = own + 2 * (2 * 4 * u64::from(big.width));
    let memory = need - 1;
    let refused = run_with(
        source,
        FileOptions {
            ppi: 600,
            transparent: true,
            ..Default::default()
        },
        Resources {
            memory,
            ..Resources::default()
        },
    );
    assert_error(&refused, "render.limit");
    assert_eq!(
        refused.outcome.messages.last().unwrap().text,
        format!("page 1: memory: need {need}, limit {memory}")
    );
}

/// The preview by render passes (the k × ppi raster rows are combined as they go, the tail — until
/// the next pass) — the same bytes as with one pass: with antialiasing and without, on a
/// transparent background and not; passes of 1, 3, 5 and 64 raster rows.
#[test]
fn passes_give_same_preview() {
    let pdf = page_with(
        40.0,
        30.0,
        "0.2 0.5 0 0.1 k 3 3 30 20 re f 1 0 0 0 k 10 5 m 35 28 l 5 25 l h f",
        &[],
    );
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let at = |transparent: bool, antialias: bool, pass_rows: u32| {
        let mut render = ifpdf_render::Options::new(72);
        render.page_box = ifpdf_model::BoxKind::Crop;
        render.limits.memory = ifpdf_host::LIBRARY_MEMORY;
        render.pass_rows = pass_rows;
        let p = preview(
            &doc,
            &page,
            &PreviewOptions {
                render,
                antialias,
                transparent,
                keep_faint: false,
                target: None,
            },
        )
        .unwrap();
        format!(
            "{} {} {} {:?} {:?} {:?} {:?}",
            p.width, p.height, p.k, p.cmyk, p.rgb, p.alpha, p.warnings
        )
    };
    for transparent in [false, true] {
        for antialias in [true, false] {
            let one = at(transparent, antialias, 0);
            for rows in [1u32, 3, 5, 64] {
                assert!(
                    at(transparent, antialias, rows) == one,
                    "transparent {transparent}, antialiasing {antialias}, passes of {rows}"
                );
            }
        }
    }
}

//
//
//
//
#[test]
fn unmodelled_annotation_is_left_out_with_its_note() {
    let source = page_with(20.0, 10.0, "0 0 1 rg 10 2 4 4 re f", &[SYNTH]);
    let drawn = run(source.clone(), FileOptions::default());
    let image = Image::decode(&drawn);
    let mut kept = messages(&drawn);
    let (code, text) = kept.pop().unwrap();
    assert_eq!(code, "render.unmodelled", "{:?}", drawn.outcome);
    assert!(text.contains("not drawn yet"), "{text}");
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(source.clone()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let model: Vec<_> = doc
        .warnings()
        .iter()
        .map(|w| (w.code.to_string(), w.text.clone()))
        .chain(
            page.warnings()
                .iter()
                .map(|w| (w.code.to_string(), format!("page 1: {}", w.text))),
        )
        .collect();
    assert!(!model.is_empty());
    assert!(kept.starts_with(&model), "{kept:?}");
    let none = run(
        source,
        FileOptions {
            annotations: ifpdf_model::AnnotationChoice::None,
            ..Default::default()
        },
    );
    assert_eq!(image.pixels, Image::decode(&none).pixels);
    assert!(!codes(&drawn).iter().any(|c| c == "render.draft"));
}

#[test]
fn reports_unreadable_and_encrypted_pdf_separately() {
    assert_error(
        &run(b"not a pdf".to_vec(), FileOptions::default()),
        "preview.open",
    );
    // Standard security handler, revision 2 (ISO 32000-1 §7.6.3.3, algorithms 2–4): the user
    // password is empty or locked, the owner's — owner.
    let encrypted = |o: &str, u: &str| {
        write_pdf(
            &[
                CATALOG,
                PAGES,
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 10] >>",
                format!("<< /Filter /Standard /V 1 /R 2 /P -4 /O <{o}> /U <{u}> >>").as_bytes(),
            ],
            "/Encrypt 4 0 R /ID [<0102030405060708090a0b0c0d0e0f10><0102030405060708090a0b0c0d0e0f10>]",
        )
    };
    let locked = encrypted(
        "8df40f5d54bd4c9644693f33c07cb54f587dce1e2682fe9ecea6107a1ef630dd",
        "f374f8eaa08e82bfdebc7751f2bf8f104e65bae10181fb8f39c09671bcacebcd",
    );
    let open = encrypted(
        "c92422687facee686e373f10b5c7d04738053152f7e2ee30e11c69ec442576ab",
        "4f5c61371be19952d0b185493cdd4888a6b7932c9ea5c46fbf0d99fb8390637d",
    );
    // Fixture guard: the first opens with the password locked, the second — with an empty one (as
    // the former Hayro preview opened it).
    assert!(hayro::hayro_syntax::Pdf::new_with_password(locked.clone(), "locked").is_ok());
    assert!(hayro::hayro_syntax::Pdf::new(locked.clone()).is_err());
    assert!(hayro::hayro_syntax::Pdf::new(open.clone()).is_ok());
    // A behaviour change: an encrypted file is a refusal, also with an empty password.
    assert_error(&run(locked, FileOptions::default()), "preview.encrypted");
    assert_error(&run(open, FileOptions::default()), "preview.encrypted");
}

/// The input of the former transparent-background test: `/Rotate 90`, CropBox, `/UserUnit 2`; a
/// white fill, a blue one under `/ca 0.45`, a `Square` with an appearance.
fn transparent_source() -> Vec<u8> {
    let paint = stream(
        "",
        "1 1 1 rg 30 38 12 14 re f\nq /Half gs 0 0 1 rg 54 49 18 15 re f Q",
    );
    let appearance = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 15 11] /Resources << >>",
        "0 1 0 rg 0 0 15 11 re f",
    );
    write_pdf(
        &[
            CATALOG,
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /Rotate 90 /MediaBox [10 15 110 95] >>",
            b"<< /Type /Page /Parent 2 0 R /CropBox [20 25 100 85] /UserUnit 2
                 /Resources << /ExtGState << /Half << /ca 0.45 >> >> >>
                 /Contents 4 0 R /Annots [5 0 R] >>",
            &paint,
            b"<< /Type /Annot /Subtype /Square /Rect [80 27 95 38] /F 4 /AP << /N 6 0 R >> >>",
            &appearance,
        ],
        "",
    )
}

#[test]
fn transparent_background_alpha_is_ink_coverage() {
    let source = transparent_source();
    let result = run(
        source.clone(),
        FileOptions {
            transparent: true,
            ..Default::default()
        },
    );
    let image = Image::decode(&result);
    assert!(image.rgba);
    assert_eq!((image.width, image.height), (120, 160));
    assert_eq!(
        result.outcome.data,
        Some(
            json!({"page":1,"width":120,"height":160,"scale":1.0,"ppi":72,
                    "antialias":true,"k":4,"format":"png"})
        )
    );
    assert_eq!(image.pixels, Image::of(&library(&source, 72, true, true)));
    // Alpha is the share of subpixels with ink (R5 item 6): paper and a white fill are transparent
    // (a behaviour change: in Hayro a white fill is opaque), ink under `/ca` — 255.
    assert_eq!(image.pixel(0, 0)[3], 0);
    assert_eq!(image.pixel(38, 32)[3], 0, "white fill");
    assert_eq!(image.pixel(62, 85)[3], 255, "blue under /ca 0.45");
    // A print annotation is in the preview by default; `annotations: none` — not.
    assert_eq!(image.pixel(14, 135)[3], 255, "annotation");
    let none = run(
        source,
        FileOptions {
            transparent: true,
            annotations: ifpdf_model::AnnotationChoice::None,
            ..Default::default()
        },
    );
    let none = Image::decode(&none);
    assert_eq!(none.pixel(14, 135)[3], 0);
    assert_eq!(none.pixel(62, 85), image.pixel(62, 85));
}

#[test]
fn jpeg_is_the_library_preview_encoded() {
    let source = transparent_source();
    let result = run(
        source.clone(),
        FileOptions {
            format: Format::Jpeg,
            ..Default::default()
        },
    );
    assert_done(&result);
    assert_eq!(result.outcome.data.as_ref().unwrap()["format"], "jpeg");
    let own = library(&source, 72, true, false);
    assert_eq!(result.outputs[0].bytes, own.jpeg(72, 90).unwrap());
    let q50 = run(
        source,
        FileOptions {
            format: Format::Jpeg,
            quality: 50,
            ..Default::default()
        },
    );
    assert_eq!(q50.outputs[0].bytes, own.jpeg(72, 50).unwrap());
    assert_ne!(q50.outputs[0].bytes, result.outputs[0].bytes);
}

#[test]
fn box_and_antialias_reach_the_renderer() {
    let source = transparent_source();
    let crop = Image::decode(&run(source.clone(), FileOptions::default()));
    let media = run(
        source.clone(),
        FileOptions {
            page_box: ifpdf_model::BoxKind::Media,
            ..Default::default()
        },
    );
    let data = media.outcome.data.clone().unwrap();
    // MediaBox 100 × 80 pt, `/UserUnit 2`, `/Rotate 90`.
    assert_eq!(
        (data["width"].clone(), data["height"].clone()),
        (json!(160), json!(200))
    );
    assert_ne!((crop.width, crop.height), (160, 200));
    // Edges at fractions of a pixel: antialiasing changes them.
    let fractional = page_with(20.0, 10.0, "0 0 1 rg 2.3 2.3 4.4 4.4 re f", &[]);
    let smooth = Image::decode(&run(fractional.clone(), FileOptions::default()));
    let plain = run(
        fractional,
        FileOptions {
            antialias: false,
            ..Default::default()
        },
    );
    assert_eq!(plain.outcome.data.as_ref().unwrap()["k"], 1);
    assert_eq!(plain.outcome.data.as_ref().unwrap()["antialias"], false);
    assert_ne!(Image::decode(&plain).pixels, smooth.pixels);
    assert!(!codes(&plain).iter().any(|c| c == crate::NO_AA));
}

#[test]
fn same_page_in_four_threads_gives_same_bytes() {
    // A9: one page in four threads — the same bytes of PNG and JPEG.
    let source = transparent_source();
    for ticket in [
        FileOptions::default(),
        FileOptions {
            format: Format::Jpeg,
            ..Default::default()
        },
    ] {
        let first = run(source.clone(), ticket.clone()).outputs;
        let outputs: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| run(source.clone(), ticket.clone()).outputs))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for out in outputs {
            assert_eq!(out, first, "{ticket:?}");
        }
    }
}

// Layers on a sheet: the oracle is the preview of the input by our own render, not our own
// visibility function: the sheet is drawn the same way as its inputs.
//

fn png(pdf: Vec<u8>) -> Vec<u8> {
    let result = run(
        pdf,
        FileOptions {
            ppi: 144,
            ..Default::default()
        },
    );
    assert_done(&result);
    result.outputs[0].bytes.clone()
}

/// A sheet as the `layout` operation built it: page 1 of each input placed as a form with a group
/// by the render's decision about the compositor. The transfer of a page as a form moved to Edit,
/// so the sheets are fixtures written at the base by that code (`tests/fixtures/sheets/README.md`);
/// `name` is the test's name, `_<n>` for its n-th sheet.
struct Sheet {
    pdf: Vec<u8>,
}

fn layout(name: &str) -> Sheet {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sheets")
        .join(format!("{name}.pdf"));
    let pdf = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Sheet { pdf }
}

fn sheet(name: &str) -> Vec<u8> {
    layout(name).pdf
}

/// Inputs of the sheets: three cases of `/OCProperties` (`/BaseState /OFF /ON [L1]`;
/// `/OFF [L2] /Locked [L2]`; `/BaseState /Unchanged /OFF [L2]`, where L3 is named nowhere in `/D`
/// and a wrong expansion of `/Unchanged` would hide it) and a plain input with the three layer
/// squares, placed at x 0, 50, 100, 150 of a 200 × 40 sheet. Sheet 1 takes the layered inputs,
/// sheet 2 the same inputs without `/OCProperties`, sheet 3 the visible squares without layers.
#[test]
fn merged_layers_hide_what_each_source_hides() {
    let build = |n: usize| {
        png(sheet(&format!(
            "merged_layers_hide_what_each_source_hides_{n}"
        )))
    };
    let merged = build(1);
    assert_ne!(merged, build(2));
    assert_eq!(merged, build(3));
}

// Annotations on a sheet: the input is drawn by the preview with print annotations, the output —
// the sheet preview, where the page stands at (0, 0) and the sheet equals the visible area, and
// the annotations are imprinted into the content.

/// The page content leaves the graphics state dirty: a colour and a width without `Q`, an extra `q`
/// and `cm`. A stamp appended to the content would inherit this state.
const DIRTY: &str =
    "q 0.9 0.9 0.9 rg 0 0 200 200 re f Q 0 0 1 RG 3 w 0 0 1 rg 2 0 0 2 5 5 cm q 0 0 20 20 re f";

/// Appearances — objects 5–9, `/OC` — object 10. None sets the line width and the stroke colour,
/// two have no fill colour set.
fn appearances() -> Vec<Vec<u8>> {
    vec![
        stream(
            "/Type /XObject /Subtype /Form /BBox [10 10 60 40] /Matrix [0 1 -1 0 0 0] /Resources << >>",
            "10 10 m 60 40 l S 30 15 5 5 re f 0 1 0 rg 20 20 20 10 re f",
        ),
        stream(
            "/BBox [0 0 40 40] /Resources << >>",
            "1 0 0 rg 0 0 40 40 re f 0 0 m 40 40 l S",
        ),
        stream(
            "/BBox [0 0 40 40] /Resources << >>",
            "0 0 1 rg 0 0 40 40 re f",
        ),
        stream(
            "/Subtype /Form /BBox [0 0 10 10] /Resources << >>",
            "0 0 10 10 re f",
        ),
        stream(
            "/Subtype /Form /BBox [0 0 20 5] /Resources << >>",
            "0 0 0 1 k 0 0 20 5 re f",
        ),
        b"<< /Type /OCG /Name (Marks) >>".to_vec(),
    ]
}

const STAMP: &str = "/Subtype /Stamp /Rect [120 20 180 60] /F 4 /AP << /N 5 0 R >>";
const WIDGET: &str = "/Subtype /Widget /FT /Btn /T (w) /Rect [20 120 60 160] /F 4 /AS /On /AP << /N << /On 6 0 R /Off 7 0 R >> >>";
const TRANSLUCENT: &str = "/Subtype /Stamp /Rect [120 120 180 180] /F 4 /CA 0.5 /AP << /N 8 0 R >>";
const MARK: &str = "/Subtype /PrinterMark /Rect [150 5 190 15] /F 4 /AP << /N 9 0 R >>";

/// An input 200×200 with annotations `annots`; `page` and `catalog` are appended to the
/// dictionaries.
fn annotated_source(catalog: &str, page: &str, annots: &[&str]) -> Vec<u8> {
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let list = annots
        .iter()
        .map(|annot| format!("<< /Type /Annot {annot} >>"))
        .collect::<Vec<_>>()
        .join(" ");
    let page = format!("<< /Type /Page /Parent 2 0 R {page} /Contents 4 0 R /Annots [{list}] >>");
    let content = stream("", DIRTY);
    let extra = appearances();
    let mut bodies: Vec<&[u8]> = vec![
        catalog.as_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>",
        page.as_bytes(),
        &content,
    ];
    bodies.extend(extra.iter().map(Vec::as_slice));
    write_pdf(&bodies, "")
}

/// The input preview PNG with print annotations (`annotations`) or without them.
fn input_png(pdf: &[u8], scale: f32, annotations: bool) -> Vec<u8> {
    let result = run(
        pdf.to_vec(),
        FileOptions {
            ppi: ppi_of(scale),
            annotations: if annotations {
                ifpdf_model::AnnotationChoice::Print
            } else {
                ifpdf_model::AnnotationChoice::None
            },
            ..Default::default()
        },
    );
    assert_done(&result);
    result.outputs[0].bytes.clone()
}

/// A sheet from the input page at (0, 0) of the size of its visible area.
fn sheet_of(name: &str) -> Sheet {
    layout(name)
}

/// The preview PNG of a sheet: `layout` wraps the page content in a form, and the extra `q` of the
/// dirty content ([`DIRTY`]) stays without `Q` already at the end of the form stream: a gs repair,
/// not class A as at the end of the page content. Only this was repaired: other messages fail the
/// test.
///
///
fn sheet_png(name: &str, scale: f32) -> Vec<u8> {
    let sheet = sheet_of(name).pdf;
    let result = run(
        sheet,
        FileOptions {
            ppi: ppi_of(scale),
            ..Default::default()
        },
    );
    assert_done(&result);
    let expected = [(
        "pdf.gs_repair",
        "page 1: q without Q at the end of the region stream",
    )]
    .map(|(code, text)| (code.to_string(), text.to_string()));
    assert_eq!(messages(&result), expected);
    result.outputs[0].bytes.clone()
}

#[test]
fn printable_annotations_print_as_readers_draw_them() {
    for (n, page) in ["", "/Rotate 90 /CropBox [10 5 190 195]"]
        .into_iter()
        .enumerate()
    {
        let name = format!("printable_annotations_print_as_readers_draw_them_{}", n + 1);
        let source = annotated_source("", page, &[STAMP, WIDGET, TRANSLUCENT, MARK]);
        for scale in [1.0, 2.0] {
            let expected = input_png(&source, scale, true);
            assert_ne!(
                input_png(&source, scale, false),
                expected,
                "guard: the annotations are visible"
            );
            assert_eq!(sheet_png(&name, scale), expected, "{page} × {scale}");
        }
    }
}

#[test]
fn printer_mark_is_printed() {
    let source = annotated_source("", "", &[MARK]);
    let expected = input_png(&source, 2.0, true);
    assert_ne!(input_png(&source, 2.0, false), expected);
    assert_eq!(sheet_png("printer_mark_is_printed", 2.0), expected);
}

#[test]
fn unprinted_annotations_are_left_out() {
    let hidden_state = WIDGET.replace("/AS /On", "/AS /Missing");
    let unprinted = "/Subtype /Stamp /Rect [20 20 80 60] /AP << /N 5 0 R >>";
    let source = annotated_source("", "", &[STAMP, unprinted, &hidden_state]);
    let reference = annotated_source("", "", &[STAMP]);
    let expected = input_png(&reference, 1.0, true);
    let printed_stamp = format!("{unprinted} /F 4");
    let printed = annotated_source("", "", &[STAMP, &printed_stamp, &hidden_state]);
    assert_ne!(
        input_png(&printed, 1.0, true),
        expected,
        "guard: the same stamp with the Print flag is visible"
    );
    assert_eq!(input_png(&source, 1.0, true), expected);
    assert_eq!(
        sheet_png("unprinted_annotations_are_left_out", 1.0),
        expected
    );
}

#[test]
fn annotation_layer_decides_visibility_on_the_sheet() {
    let annot = format!("{STAMP} /OC 10 0 R");
    let hidden = "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>";
    let shown = "/OCProperties << /OCGs [10 0 R] /D << >> >>";
    let without = input_png(&annotated_source(hidden, "", &[]), 1.0, true);
    assert_eq!(
        sheet_png("annotation_layer_decides_visibility_on_the_sheet_1", 1.0),
        without
    );
    let visible = annotated_source(shown, "", &[&annot]);
    let with = input_png(&visible, 1.0, true);
    assert_ne!(with, without);
    assert_eq!(
        sheet_png("annotation_layer_decides_visibility_on_the_sheet_2", 1.0),
        with
    );
}

// ---------- A8 of the operation: limits (release, one at a time, `--ignored`) ----------

/// A page `w × h` pt: K over the whole page and a cyan square with edges at fractions of a pixel.
fn filled(w: f64, h: f64) -> Vec<u8> {
    let paint = format!("0 0 0 1 k 0 0 {w} {h} re f 1 0 0 0 k 10.3 10.3 100.4 100.4 re f");
    page_with(w, h, &paint, &[])
}

/// A8: an A4 preview at 300 ppi with antialiasing — k = 4 within the preview limit of 1 GiB,
/// without `render.aa`; the file is the library preview with the same parameters.
#[test]
#[ignore]
fn a8_operation_a4_300_keeps_k4() {
    let a4 = filled(595.0, 842.0);
    let started = std::time::Instant::now();
    let result = run(
        a4.clone(),
        FileOptions {
            ppi: 300,
            ..Default::default()
        },
    );
    let elapsed = started.elapsed();
    let image = Image::decode(&result);
    assert_eq!(result.outcome.data.as_ref().unwrap()["k"], 4);
    assert!(!codes(&result).iter().any(|c| c == crate::NO_AA));
    let own = library(&a4, 300, true, false);
    assert_eq!(own.k, 4);
    assert_eq!(image.pixels, Image::of(&own));
    eprintln!(
        "A8 of the operation: A4 300 ppi — {} × {}, k = 4, {} ms",
        image.width,
        image.height,
        elapsed.as_millis()
    );
}

/// One 40 × 40 pt page with page dictionary entries `page` and content `paint`.
fn group_source(page: &str, paint: &str) -> Vec<u8> {
    let page =
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R {page} >>");
    let content = stream("", paint);
    write_pdf(&[CATALOG, PAGES, page.as_bytes(), &content], "")
}

/// CMYK plates (`ifpdf_render::render`, 72 ppi) of page 1 of `pdf`.
fn cmyk_plates(pdf: &[u8], bpc: bool) -> ifpdf_render::Plates {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let mut options = ifpdf_render::Options::new(72);
    options.bpc = bpc;
    ifpdf_render::render(&doc, &page, &options).unwrap().plates
}

/// A page whose group `/CS /DeviceRGB` acts without transparency in its resources (ISO 32000-2
/// §11.4.7, Table 145) keeps its group on a sheet (`Composes`); on a two-page sheet each page
/// area equals that page rendered alone, plate by plate, in both BPC branches. The second page
/// has no group: its area stays K only.
#[test]
fn page_cs_group_kept_on_sheet() {
    let paint = "0 0 0 1 k 0 0 40 40 re f 0.2 0.7 0.4 rg 10 10 20 20 re f";
    let rgb = group_source("/Group << /S /Transparency /CS /DeviceRGB >>", paint);
    let plain = group_source("", paint);
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(rgb.clone()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert!(
        ifpdf_render::Composes::new(&doc, ifpdf_model::AnnotationChoice::Print)
            .unwrap()
            .page(&page)
            .unwrap(),
        "Composes keeps the page group"
    );
    let sheet = layout("page_cs_group_kept_on_sheet").pdf;
    for bpc in [false, true] {
        let whole = cmyk_plates(&sheet, bpc);
        assert_eq!((whole.width, whole.height), (80, 40));
        for (source, x0) in [(&rgb, 0usize), (&plain, 40)] {
            let alone = cmyk_plates(source, bpc);
            assert_eq!(alone.planes.len(), whole.planes.len());
            for (a, w) in alone.planes.iter().zip(&whole.planes) {
                let (ifpdf_render::Samples::U8(a), ifpdf_render::Samples::U8(w)) =
                    (&a.samples, &w.samples)
                else {
                    panic!("8-bit plates");
                };
                for y in 0..40 {
                    assert_eq!(
                        &a[y * 40..y * 40 + 40],
                        &w[y * 80 + x0..y * 80 + x0 + 40],
                        "page at x {x0}, row {y}, bpc {bpc}"
                    );
                }
            }
        }
        // The two pages differ: the group composes K in RGB (C9), the plain page keeps K.
        let k = |x: usize| match &whole.planes[0].samples {
            ifpdf_render::Samples::U8(v) => v[20 * 80 + x],
            ifpdf_render::Samples::U16(v) => (v[20 * 80 + x] >> 8) as u8,
        };
        assert!(k(2) > 0 && k(42) == 0, "C of K: {} and {}", k(2), k(42));
    }
}

/// A window of the preview at k = 4 (W2) is the crop of the whole-page preview of the same call,
/// through the composite averager (`preview_max_k`) and the device averager with alpha
/// (`device_max_k`, RGB, transparent). The sides of the page end inside a pixel, and the raster of
/// k = 4 is 4 pictures all the same, not the page at 4 × ppi; a pixel past the page is the pixel of
/// a blank page with the same options.
#[test]
fn window_preview_k4() {
    let paint = "0 0.7 0.3 0 k 3.3 2.6 40.45 30.35 re f 0.8 0 0.2 0.1 k 20.7 15.2 39.9 35.25 re f \
                 q 22.3 0 0 17.7 35.6 5.45 cm /Im Do Q";
    let image = "<< /Type /XObject /Subtype /Image /Width 3 /Height 2 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /Length 18 >>\nstream\n";
    let source = |paint: &str| -> Vec<u8> {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60.6 50.45] /Contents 4 0 R \
                    /Resources << /XObject << /Im 5 0 R >> >> >>";
        let mut pixels = image.as_bytes().to_vec();
        pixels.extend([
            250, 10, 30, 20, 200, 40, 10, 30, 220, 240, 240, 0, 0, 0, 0, 128, 128, 128,
        ]);
        pixels.extend_from_slice(b"\nendstream");
        write_pdf(
            &[CATALOG, PAGES, page.as_bytes(), &stream("", paint), &pixels],
            "",
        )
    };
    let open = |bytes: Vec<u8>| {
        ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap()
    };
    let (doc, blank) = (open(source(paint)), open(source("")));
    let (page, empty) = (
        doc.page(1).unwrap().unwrap(),
        blank.page(1).unwrap().unwrap(),
    );
    let base = ifpdf_render::Options::new(72);
    let size = |ppi: u32, k: u8| {
        let mut options = ifpdf_render::Options::new(ppi);
        options.output_pixel = k;
        ifpdf_render::geometry(&page, &options).unwrap().value
    };
    let (one, four, alone) = (size(72, 1), size(288, 4), size(288, 1));
    assert_eq!(
        (four.width, four.height),
        (4 * one.width, 4 * one.height),
        "the raster of k = 4"
    );
    assert!(alone.width < four.width && alone.height > four.height);
    let (w, h) = (one.width as i32, one.height as i32);
    let windows = [
        (0, 0, 30, 20),
        (30, 0, w - 30, 20),
        (0, 20, 30, h - 20),
        (30, 20, w - 30, h - 20),
        (50, 40, 20, 20),
    ];
    // The window of `data` (n bytes per pixel, W × H), `paper` past the page.
    let crop = |data: &[u8], n: usize, paper: &[u8], window: (i32, i32, i32, i32)| -> Vec<u8> {
        let (x0, y0, ww, wh) = window;
        let mut out = Vec::new();
        for y in y0..y0 + wh {
            for x in x0..x0 + ww {
                if x < w && y < h {
                    let at = (y * w + x) as usize * n;
                    out.extend_from_slice(&data[at..at + n]);
                } else {
                    out.extend_from_slice(paper);
                }
            }
        }
        out
    };
    let with = |window: Option<(i32, i32, i32, i32)>, rgb: bool| {
        let mut render = base.clone();
        render.window = window.map(|(x, y, width, height)| ifpdf_render::Window {
            x,
            y,
            width: width as u32,
            height: height as u32,
        });
        if rgb {
            let profile = |bytes: &[u8]| std::sync::Arc::<[u8]>::from(bytes);
            render.profiles = ifpdf_render::Profiles::new(
                profile(include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")),
                profile(include_bytes!("../../ifpdf-color/profiles/sRGB.icc")),
                profile(include_bytes!(
                    "../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
                )),
                profile(include_bytes!("../../ifpdf-color/profiles/sRGB.icc")),
            );
            render.process = ifpdf_render::Process::Rgb;
        }
        PreviewOptions {
            render,
            antialias: true,
            transparent: rgb,
            keep_faint: false,
            target: None,
        }
    };
    // The composite averager.
    let whole = crate::preview_max_k(&doc, &page, &with(None, false), 4).unwrap();
    let paper = crate::preview_max_k(&blank, &empty, &with(None, false), 4).unwrap();
    for window in windows {
        let got = crate::preview_max_k(&doc, &page, &with(Some(window), false), 4).unwrap();
        assert_eq!(got.k, whole.k, "{window:?}: k");
        assert_eq!((got.width, got.height), (window.2 as u32, window.3 as u32));
        assert_eq!(
            got.cmyk,
            crop(&whole.cmyk, 4, &paper.cmyk[..4], window),
            "{window:?}: cmyk"
        );
        assert_eq!(
            got.rgb,
            crop(&whole.rgb, 3, &paper.rgb[..3], window),
            "{window:?}: rgb"
        );
    }
    // The device averager with alpha.
    let whole = crate::device_max_k(&doc, &page, &with(None, true), 4).unwrap();
    let paper = crate::device_max_k(&blank, &empty, &with(None, true), 4).unwrap();
    for window in windows {
        let got = crate::device_max_k(&doc, &page, &with(Some(window), true), 4).unwrap();
        assert_eq!(got.k, whole.k, "{window:?}: k");
        assert_eq!(
            got.image.data,
            crop(&whole.image.data, 4, &paper.image.data[..4], window),
            "{window:?}: RGBA"
        );
    }
}

/// T-feed-chunks: one raster fed to a [`crate::composite::Composer`] in chunks of heights 1, k − 1,
/// k and k + 1 (in turn), and in one chunk, gives the same rows. `h` is not k × `out_h`, so the
/// first preview row's offset `d` is not 0; the planes, their alpha and the shared buffer are all
/// read.
#[test]
fn feed_chunks() {
    use ifpdf_render::{Bits, Plane, Plates, Samples};
    let raster = |w: u32, h: u32| -> Plates {
        let plane = |p: u32| -> Samples {
            Samples::U8(
                (0..w * h)
                    .map(|i| {
                        let v = (i * 37 + p * 101 + (i / w) * 53).wrapping_mul(2_654_435_761);
                        if (v >> 7).is_multiple_of(5) {
                            0
                        } else {
                            (v >> 24) as u8
                        }
                    })
                    .collect(),
            )
        };
        Plates {
            width: w,
            height: h,
            bits: Bits::Eight,
            planes: [("Cyan", [32760, 0, 0, 0]), ("Spot", [0, 9000, 30000, 2000])]
                .into_iter()
                .enumerate()
                .map(|(p, (name, equivalent))| Plane {
                    name: ifpdf_model::Name::new(name),
                    samples: plane(p as u32),
                    equivalent: Some(equivalent),
                })
                .collect(),
            capacity: 2,
            free: 1,
            shared: Some(plane(7)),
        }
    };
    let rows = |all: &Plates, from: u32, to: u32| -> Plates {
        let w = all.width as usize;
        let cut = |s: &Samples| match s {
            Samples::U8(v) => Samples::U8(v[from as usize * w..to as usize * w].to_vec()),
            Samples::U16(v) => Samples::U16(v[from as usize * w..to as usize * w].to_vec()),
        };
        Plates {
            height: to - from,
            planes: all
                .planes
                .iter()
                .map(|plane| Plane {
                    samples: cut(&plane.samples),
                    ..plane.clone()
                })
                .collect(),
            shared: all.shared.as_ref().map(cut),
            ..all.clone()
        }
    };
    for k in 2u8..=4 {
        let ku = u32::from(k);
        let (out_w, out_h) = (5u32, 9u32);
        let (w, h) = (out_w * ku - 1, out_h * ku - 1);
        assert_ne!(crate::composite::shift(h, k, out_h), 0);
        let all = raster(w, h);
        let feed = |heights: &[u32]| {
            let mut composer = crate::composite::Composer::new(&all, h, k, out_w, out_h, true);
            let mut y0 = 0;
            for n in heights.iter().cycle() {
                if y0 >= h {
                    break;
                }
                let to = (y0 + n).min(h);
                composer.feed(y0, rows(&all, y0, to));
                y0 = to;
            }
            let composed = composer.finish();
            (composed.cmyk, composed.ink, composed.alpha)
        };
        let whole = feed(&[h]);
        assert_eq!(
            feed(&[1, ku - 1, ku, ku + 1]),
            whole,
            "k {k}: chunks of 1, k - 1, k, k + 1"
        );
    }
}

/// The planes of a call that takes the raster in groups of bands on 4 threads, and band by band
/// on 1, are the block averages of the whole raster. The groups hold 5 bands of 7 rows, a height
/// that k does not divide: preview rows straddle two bands and two groups.
///
/// A function beside the mean gets the samples of every block in their order, 0 for one outside
/// the raster, which is a column and a row short here, and the ink of the plane. Its fold h =
/// 31·h + s from the first byte of the ink's name (1 without one) is the same fold over the whole
/// raster by index.
#[test]
fn groups_equal_one_thread() {
    use crate::composite::{BlockFn, BlockRow, Composer, block_average};
    use crate::plates::PlateStore;
    use ifpdf_render::{Bits, Plane, Plates, Samples};
    let raster = |w: u32, from: u32, to: u32| -> Plates {
        let plane = |p: u32| -> Samples {
            let noise = |at: u32| ((at + p * 7919).wrapping_mul(2_654_435_761) >> 24) as u8;
            Samples::U8((from * w..to * w).map(noise).collect())
        };
        Plates {
            width: w,
            height: to - from,
            bits: Bits::Eight,
            planes: ["Cyan", "Spot"]
                .into_iter()
                .zip(0..)
                .map(|(name, p)| Plane {
                    name: ifpdf_model::Name::new(name),
                    samples: plane(p),
                    equivalent: None,
                })
                .collect(),
            capacity: 2,
            free: 1,
            shared: Some(plane(2)),
        }
    };
    let bytes = |samples: &Samples| match samples {
        Samples::U8(v) => v.clone(),
        Samples::U16(_) => Vec::new(),
    };
    for k in [2u8, 3] {
        let ku = u32::from(k);
        let (out_w, out_h, band) = (11u32, 60u32, 7u32);
        // Short on the right at k 2 only: a full row is lent as it is, a short one filled up.
        let (w, h) = (out_w * ku - u32::from(k == 2), out_h * ku - 1);
        let whole = raster(w, 0, h);
        let planes = whole.planes.iter().map(|p| &p.samples);
        let expected: Vec<Vec<u8>> = planes
            .chain(&whole.shared)
            .map(|plane| block_average(&bytes(plane), w, h, k, out_w, out_h))
            .collect();
        let fold = |h: u8, s: u8| h.wrapping_mul(31).wrapping_add(s);
        let lent = |b: &BlockRow<'_>, out: &mut [u8]| {
            let k = b.rows.len();
            for (x, out) in out.iter_mut().enumerate() {
                let block = b.rows.iter().flat_map(|row| &row[k * x..k * (x + 1)]);
                let start = b.ink.map_or(1, |ink| ink.as_bytes()[0]);
                *out = block.fold(start, |h, &s| fold(h, s));
            }
        };
        let shift = crate::composite::shift(h, k, out_h);
        assert_eq!(shift, -1);
        let planes = whole
            .planes
            .iter()
            .map(|p| (p.name.as_bytes()[0], &p.samples));
        let folded: Vec<Vec<u8>> = planes
            .chain(whole.shared.iter().map(|shared| (1, shared)))
            .map(|(start, plane)| {
                let plane = bytes(plane);
                let sample = |x: u32, y: i64| match u32::try_from(y) {
                    Ok(y) if y < h && x < w => plane[(y * w + x) as usize],
                    _ => 0,
                };
                (0..out_h)
                    .flat_map(|i| (0..out_w).map(move |x| (i, x)))
                    .map(|(i, x)| {
                        (0..ku * ku).fold(start, |h, c| {
                            let y = i64::from(ku * i + c / ku) + shift;
                            fold(h, sample(ku * x + c % ku, y))
                        })
                    })
                    .collect()
            })
            .collect();
        let beside: [&BlockFn<'_>; 1] = [&lent];
        for threads in [1, 4] {
            let out = PlateStore::new(&whole, out_w, out_h, 1);
            let mut composer = Composer::with_out(&whole, h, k, out_w, out_h, false, out)
                .with_beside(&beside)
                .with_threads(threads, (5 * band * w * 3) as usize);
            for y0 in (0..h).step_by(band as usize) {
                composer.feed(y0, raster(w, y0, (y0 + band).min(h)));
            }
            let store = composer.into_out().0;
            let all = |plates: &Plates| -> Vec<Vec<u8>> {
                let planes = plates.planes.iter().map(|p| &p.samples);
                planes.chain(&plates.shared).map(bytes).collect()
            };
            assert_eq!(all(&store.plates), expected, "k {k}, {threads} threads");
            assert_eq!(
                all(&store.beside[0]),
                folded,
                "k {k}, {threads} threads: lent"
            );
        }
    }
}

/// The averaged rows of the block walk are those of the formula of R6 sample by sample, v = ⌊(Σ +
/// k²/2) / k²⌋ with 0 for a sample outside the raster and past the buffer's end: k 1 to 5 at 8 and
/// 16 bits, an output a column narrower and wider than ⌈w / k⌉, a shift d on both sides of 0, a
/// buffer from row 0 and from a later one that ends inside its last row.
#[test]
fn block_rows_equal_the_formula() {
    use crate::composite::Blocks;
    use ifpdf_render::Samples;
    let noise = |at: usize| (at as u32).wrapping_mul(2_654_435_761) >> 16;
    for k in 1usize..=5 {
        let (w, h) = (4 * k + k / 2, 5 * k);
        for (d, origin, missing) in [(0, 0, 0), (-1, 0, 2), (1, 0, w), (1, k + 1, 1)] {
            let len = (h - origin) * w - missing;
            let samples16: Vec<u16> = (0..len).map(|at| noise(at) as u16).collect();
            let samples8: Vec<u8> = (0..len).map(|at| noise(at) as u8).collect();
            let value = |sixteen: bool, r: i64, x: usize| -> u32 {
                if r < origin as i64 || r >= h as i64 || x >= w {
                    return 0;
                }
                let at = (r as usize - origin) * w + x;
                match sixteen {
                    true => samples16.get(at).map_or(0, |&v| u32::from(v >> 8)),
                    false => samples8.get(at).map_or(0, |&v| u32::from(v)),
                }
            };
            let blocks = Blocks {
                w: w as u32,
                h: h as u32,
                k,
                d,
            };
            for (sixteen, samples) in [
                (false, Samples::U8(samples8.clone())),
                (true, Samples::U16(samples16.clone())),
            ] {
                for out_w in [w.div_ceil(k) - 1, w.div_ceil(k) + 1] {
                    for i in 0..h / k + 1 {
                        let area = (k * k) as u32;
                        let want: Vec<u8> = (0..out_w)
                            .map(|x| {
                                let sum: u32 = (0..k * k)
                                    .map(|c| {
                                        let r = (k * i + c / k) as i64 + d;
                                        value(sixteen, r, k * x + c % k)
                                    })
                                    .sum();
                                ((sum + area / 2) / area) as u8
                            })
                            .collect();
                        let (mut sums, mut got) = (vec![7; out_w], vec![7; out_w]);
                        blocks.plane_average(&samples, origin, i, &mut sums, &mut got);
                        assert_eq!(
                            got, want,
                            "k {k}, 16 bits {sixteen}, d {d}, origin {origin}, width {out_w}, row {i}"
                        );
                    }
                }
            }
        }
    }
}

/// The kinds page of the records tests (`ifpdf-render` `tests/omitted.rs`).
#[path = "../../ifpdf-render/tests/common/omitted.rs"]
mod omitted_pages;

/// The k fall-back of the contract: under a pixel limit that refuses k = 4 and draws at k =
/// 2, the preview's set is the render's at 2 × the base resolution, never that of the
/// refused attempt nor a union.
#[test]
fn omitted_of_the_attempt_returned() {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(omitted_pages::kinds_pdf()),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let base = ifpdf_render::Options::new(72);
    let at = |ppi: u32| {
        let mut options = base.clone();
        options.ppi = ppi;
        options.bits = ifpdf_render::Bits::Eight;
        ifpdf_render::render(&doc, &page, &options).unwrap()
    };
    // The samples written grow with the area: about 4 × at k = 2 and 16 × at k = 4 (no limit
    // scales below 600 ppi).
    let written = at(72).spent.pixels;
    let mut o = PreviewOptions {
        render: base.clone(),
        ..Default::default()
    };
    o.render.limits.pixels = written * 8;
    let got = crate::preview_plates_max_k(&doc, &page, &o, 4).unwrap();
    assert_eq!(got.k, 2);
    let want = at(144);
    assert!(!want.omitted.list.is_empty());
    assert_eq!(got.omitted, want.omitted);
    assert!(!want.repaired.list.is_empty());
    assert_eq!(got.repaired, want.repaired);
    assert!(!want.noted.list.is_empty());
    assert_eq!(got.noted, want.noted);
}

/// `Options::rough_window` acts on a picture asked at k 1 of a window alone. The page strokes a
/// line above the window by a shading pattern with a note of its own: the exact window holds the
/// note, the rough one leaves the stroke out with it. Asked at k 2 or 4, at k 4 that falls back to
/// k 1 by a pixel limit, or without a window, the option changes nothing.
#[test]
fn rough_window_at_k1_alone() {
    let resources = "<< /Pattern << /P << /PatternType 2 /ExtGState << /TR /Default >> \
         /Shading << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 60 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >> >>";
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60 60] /Contents 4 0 R /Resources {resources} >>"
    );
    let paint = "/Pattern CS /P SCN 4 w 2 j 5 55 m 55 52 l S 0 0.7 0.3 0 k 10 5 30 15 re f";
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(write_pdf(
            &[CATALOG, PAGES, page.as_bytes(), &stream("", paint)],
            "",
        )),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    const WINDOW: ifpdf_render::Window = ifpdf_render::Window {
        x: 0,
        y: 30,
        width: 60,
        height: 30,
    };
    let picture = |rough: bool, window: bool, max_k: u8, pixels: Option<u64>| {
        let mut render = ifpdf_render::Options::new(72);
        render.rough_window = rough;
        render.window = window.then_some(WINDOW);
        render.limits.pixels = pixels.unwrap_or(render.limits.pixels);
        let o = PreviewOptions {
            render,
            ..Default::default()
        };
        let got = crate::preview_plates_max_k(&doc, &page, &o, max_k).unwrap();
        (got.k, format!("{got:?}"))
    };
    const NOTE: &str = "/TR /Default";
    let (exact, rough) = (picture(false, true, 1, None), picture(true, true, 1, None));
    assert!(exact.1.contains(NOTE) && !rough.1.contains(NOTE));
    // What the exact window takes at k 1: k 4 and k 2 take more of it and are refused.
    let window_pixels = {
        let mut options = ifpdf_render::Options::new(72);
        options.window = Some(WINDOW);
        options.bits = ifpdf_render::Bits::Eight;
        ifpdf_render::render(&doc, &page, &options)
            .unwrap()
            .spent
            .pixels
    };
    for (what, window, max_k, pixels, k) in [
        ("k 2", true, 2, None, 2),
        ("k 4", true, 4, None, 4),
        ("k 4 to 1", true, 4, Some(window_pixels), 1),
        ("no window", false, 1, None, 1),
    ] {
        let (exact, rough) = (
            picture(false, window, max_k, pixels),
            picture(true, window, max_k, pixels),
        );
        assert_eq!(exact.0, k, "{what}");
        assert_eq!(rough, exact, "{what}");
        assert!(exact.1.contains(NOTE), "{what}");
    }
}
