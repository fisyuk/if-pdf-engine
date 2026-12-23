//! The cancel of `Separate::run`: the run returns `render.cancelled` and commits no file. A
//! watchdog of 60 s turns a hang into a failure of the test.

use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use ifpdf_host::{Cancel, Error, HostFile, MemorySink, OutputSink, Resources, SinkKind};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_separate::{Options, Separate};

/// A one-page file: `content` with the resources `resources` and the objects 5, 6, …
fn pdf(content: &[u8], resources: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let stream = |dict: &str, data: &[u8]| {
        let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    };
    let mut bodies = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << {resources} >> \
             /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream("", content),
    ];
    bodies.extend(
        objects
            .iter()
            .map(|o| stream("/Type /XObject /Subtype /Form /BBox [0 0 612 792]", o)),
    );
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            bodies.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// The page `ops`: a form of 16384 no-paint operators (`q Q` pairs) drawn 4096 times.
fn ops() -> Vec<u8> {
    pdf(
        "/F Do\n".repeat(4096).as_bytes(),
        "/XObject << /F 5 0 R >>",
        &["q Q\n".repeat(8192).into_bytes()],
    )
}

/// The page `fills`: 2,000 full-page fills of changing colour (a census of 2,000 operators).
fn fills() -> Vec<u8> {
    let content: String = (0..2000)
        .map(|i| {
            let c = (i % 100) as f64 / 100.0;
            format!("{c:.2} {:.2} 0.3 0.1 k 0 0 612 792 re f\n", 1.0 - c)
        })
        .collect();
    pdf(content.as_bytes(), "", &[])
}

/// A memory sink that records the names it creates and, with `cancel`, sets that flag in its
/// first `create`.
#[derive(Default)]
struct Recording {
    inner: MemorySink,
    names: Mutex<Vec<String>>,
    cancel: Option<Cancel>,
}

impl Recording {
    /// The names of the created files that were committed.
    fn committed(&self) -> Vec<String> {
        let names = self.names.lock().unwrap().clone();
        names
            .into_iter()
            .filter(|name| self.inner.take(name).is_some())
            .collect()
    }
}

impl OutputSink for Recording {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, Error> {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
        self.names.lock().unwrap().push(name.to_string());
        self.inner.create(name)
    }

    fn kind(&self) -> SinkKind {
        SinkKind::Memory
    }
}

/// `Separate::run` of `bytes` on another thread with the flag set at 50 ms: the error code, the
/// committed files and the time from the flag to the return.
fn cancel_at_50ms(bytes: Vec<u8>) -> (Result<(), String>, Vec<String>, Duration) {
    let cancel = Cancel::new();
    let resources = Resources {
        cancel: cancel.clone(),
        ..Resources::default()
    };
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
        let sink = Recording::default();
        let result = Separate::default()
            .run(&doc, &Options::default(), &sink, resources)
            .map(|_| ())
            .map_err(|e| e.code.to_string());
        let _ = sender.send((result, sink.committed(), Instant::now()));
    });
    std::thread::sleep(Duration::from_millis(50));
    let set = Instant::now();
    cancel.cancel();
    let (result, committed, done) = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("watchdog: the run did not return within 60 s of the cancel");
    (result, committed, done.saturating_duration_since(set))
}

/// T1: the flag reaches the render (`fills`, its census is short) and the census (`ops`).
#[test]
fn cancel_mid_run() {
    for (name, bytes) in [("fills", fills()), ("ops", ops())] {
        let (result, committed, took) = cancel_at_50ms(bytes);
        assert_eq!(result, Err("render.cancelled".to_string()), "{name}");
        assert_eq!(committed, Vec::<String>::new(), "{name}");
        assert!(
            took <= Duration::from_secs(5),
            "{name}: returned {took:?} after the cancel"
        );
    }
}

/// T2: a cancel seen while the plates are written commits none of them.
#[test]
fn cancel_seen_in_the_write() {
    let cancel = Cancel::new();
    let sink = Recording {
        cancel: Some(cancel.clone()),
        ..Recording::default()
    };
    let bytes = pdf(b"0.1 0.2 0.3 0.4 k 10 10 100 100 re f\n", "", &[]);
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
    let resources = Resources {
        cancel,
        ..Resources::default()
    };
    let result = Separate::default().run(&doc, &Options::default(), &sink, resources);
    assert_eq!(
        result.err().map(|e| e.code.to_string()).as_deref(),
        Some("render.cancelled")
    );
    assert!(
        !sink.names.lock().unwrap().is_empty(),
        "the run created no file"
    );
    assert_eq!(sink.committed(), Vec::<String>::new());
}
