//! Report rules without a PDF: the not-ready list (R11) and the warnings (R15).

use ifpdf_content::Feature;

use super::*;

fn warning(code: &'static str, text: &str) -> Warning {
    Warning {
        code,
        text: text.to_string(),
        object: None,
        offset: None,
    }
}

/// R11: pages in ascending order, tasks through ';', at most 100 pages, then 'and N more'.
#[test]
fn not_ready_list_is_by_pages_and_capped() {
    let r8 = [Missing {
        task: "R8",
        features: vec![Feature::TextTrueType],
        kinds: vec![],
    }];
    let two = [
        Missing {
            task: "R8",
            features: vec![Feature::TextTrueType],
            kinds: vec![],
        },
        Missing {
            task: "R10",
            features: vec![Feature::FormGroup, Feature::BlendMode],
            kinds: vec![],
        },
    ];
    assert_eq!(
        not_ready_list(&[(3, &two), (7, &r8)]),
        "page 3: not supported yet: text_truetype, form_group, blend_mode; \
         page 7: not supported yet: text_truetype; \
         draft mode draws the page (-difPDFDraft on the command line)"
    );
    let many: Vec<(u32, &[Missing])> = (1..=105).map(|n| (n, &r8[..])).collect();
    let text = not_ready_list(&many);
    // The draft words at the end name "the page" once more; the page entries are before them.
    let entries = text.strip_suffix(ifpdf_render::DRAFT_HINT).unwrap_or(&text);
    assert_eq!(entries.matches("page ").count(), NOT_READY_PAGES_MAX);
    assert!(
        text.ends_with(
            "page 100: not supported yet: text_truetype; and 5 more; \
             draft mode draws the page (-difPDFDraft on the command line)"
        ),
        "{text}"
    );
    let exact: Vec<(u32, &[Missing])> = (1..=100).map(|n| (n, &r8[..])).collect();
    assert!(!not_ready_list(&exact).contains(" more"));
}

/// R15: 'page N:', a repeat of the code and text on a page — once, on another page — again; beyond
/// 100 — one `separate.messages` with the count.
#[test]
fn notes_dedup_by_page_and_cap() {
    let mut notes = Notes::default();
    notes.add(None, &warning("pdf.repair", "открытие"));
    notes.add(None, &warning("pdf.repair", "открытие"));
    notes.add(Some(1), &warning("pdf.content", "a"));
    notes.add(Some(1), &warning("pdf.content", "a"));
    notes.add(Some(1), &warning("pdf.gs_limit", "a"));
    notes.next_page();
    notes.add(Some(2), &warning("pdf.content", "a"));
    assert_eq!(
        notes.kept,
        vec![
            ("pdf.repair", "открытие".to_string()),
            ("pdf.content", "page 1: a".to_string()),
            ("pdf.gs_limit", "page 1: a".to_string()),
            ("pdf.content", "page 2: a".to_string()),
        ]
    );
    for k in 0..200 {
        notes.add(Some(3), &warning("pdf.content", &k.to_string()));
    }
    assert_eq!(notes.kept.len(), MESSAGES_MAX);
    assert_eq!(notes.more, 204 - MESSAGES_MAX);
}

/// A sink into memory with file names in the order of creation.
#[derive(Default)]
struct Recorder {
    sink: ifpdf_host::MemorySink,
    names: std::sync::Mutex<Vec<String>>,
}

impl OutputSink for Recorder {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, ifpdf_host::Error> {
        self.names.lock().unwrap().push(name.to_string());
        self.sink.create(name)
    }

    fn free_space(&self) -> Option<u64> {
        self.sink.free_space()
    }

    fn kind(&self) -> SinkKind {
        self.sink.kind()
    }
}

/// The separation files of a page 72 × 36 pt (fills, a stroke at fractional places) by `options`.
fn files(options: &Options) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let content = b"0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 0 30 6 6 re f \
                    0 1 0 0 K 1.7 w 5.13 2 m 5.13 34 l 2 3.21 m 70 3.21 l S";
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(content);
    stream.extend_from_slice(b"\nendstream");
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << >> >>"
            .to_vec(),
        stream,
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        pdf.extend_from_slice(object);
        pdf.extend_from_slice(b"\nendobj\n");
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
    let doc = Document::open(
        ifpdf_model::Bytes::from(pdf),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let sink = Recorder::default();
    Separate::default().run(&doc, options, &sink, Resources::default())?;
    let names = sink.names.lock().unwrap().clone();
    Ok(names
        .into_iter()
        .map(|name| {
            let bytes = sink.sink.take(&name).unwrap_or_default();
            (name, bytes)
        })
        .collect())
}

/// `resolution: Some([300, 300])` and `ppi = 300` — the same bytes (`tiffsep`, `psdcmyk16`,
/// `tiff32nc`).
#[test]
fn integer_pair_equals_ppi() {
    let tiffsep = Options::default();
    let psd16 = Options {
        format: Format::Psd,
        bits: Bits::Sixteen,
        composite: false,
        compression: Compression::None,
        ..Options::default()
    };
    let tiff32nc = Options {
        plates: false,
        compression: Compression::None,
        ..Options::default()
    };
    for options in [tiffsep, psd16, tiff32nc] {
        let pair = Options {
            resolution: Some([300.0, 300.0]),
            ..options.clone()
        };
        let old = files(&options).unwrap();
        assert!(!old.is_empty());
        assert!(old == files(&pair).unwrap(), "{options:?}");
    }
}

/// Axes outside 1…65,535 — `separate.ticket`.
#[test]
fn axes_out_of_range_are_ticket() {
    for pair in [
        [70_000.0, 72.0],
        [72.0, 0.5],
        [f64::NAN, 72.0],
        [72.0, f64::INFINITY],
    ] {
        let options = Options {
            resolution: Some(pair),
            ..Options::default()
        };
        assert_eq!(
            options.check().unwrap_err().code,
            "separate.ticket",
            "{pair:?}"
        );
    }
    let options = Options {
        resolution: Some([100.5, 65_535.0]),
        ..Options::default()
    };
    assert!(options.check().is_ok());
}
