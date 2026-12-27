//! A stoppable check: a flag set by the time the call returns gives `conform.cancelled`, whatever
//! way the call would leave by, and the call returns soon after it.
#![allow(clippy::print_stdout)]

mod common;

use std::fmt::Write as _;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::content::{form, page, stream};
use common::fonts::SANS;
use common::{HEADER, ID, claim_elements, metadata, minimal, packet, pdf};
use ifpdf_conform::{Limits, Options, Part};
use ifpdf_cos::testing::zlib;
use ifpdf_host::Cancel;
use ifpdf_model::{Bytes, Document};
use ifpdf_pdfa::{A2B, check, check_bytes, check_bytes_cancellable, check_cancellable};

fn options(part: Option<&'static Part>) -> Options {
    Options {
        part,
        limits: Limits::default(),
    }
}

/// C2: a file without a claim, a file with one, an encrypted input with a part given and a file
/// that only a repair opens: a report with an unset flag, the same as without one, and a refusal
/// with a set flag.
#[test]
fn a_set_flag_refuses_every_way_out() {
    let set = Cancel::new();
    set.cancel();
    let encrypted = pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec(),
        ],
        &format!("{ID} /Encrypt << /Filter /Standard /V 1 /R 2 /P -4 >>"),
    );
    for (name, bytes, part) in [
        ("no claim", minimal(None), None),
        (
            "a claim",
            minimal(Some(&packet(&claim_elements("2", "B")))),
            None,
        ),
        ("encrypted", encrypted, Some(&A2B)),
        ("opened with a repair", bodies(1, true), Some(&A2B)),
    ] {
        let options = options(part);
        let bytes = || Bytes::from(bytes.clone());
        let report = check_bytes(bytes(), &options).expect("a report");
        assert_eq!(report.claims.is_empty(), name != "a claim", "{name}");
        let text = |report| format!("{report:?}");
        let same = check_bytes_cancellable(bytes(), &options, &Cancel::new()).expect("a report");
        assert_eq!(text(report), text(same), "{name}");
        let error = check_bytes_cancellable(bytes(), &options, &set).expect_err("cancelled");
        assert_eq!(error.code, "conform.cancelled", "{name}");
        if part.is_none() {
            let doc = Document::open(bytes(), &ifpdf_model::Limits::default()).expect("open");
            let same = check_cancellable(&doc, &options, &Cancel::new()).expect("a report");
            let report = check(&doc, &options).expect("a report");
            assert_eq!(text(report), text(same), "{name}");
            let error = check_cancellable(&doc, &options, &set).expect_err("cancelled");
            assert_eq!(error.code, "conform.cancelled", "{name}");
        }
    }
}

/// The sets M1 runs.
#[derive(Clone, Copy, Debug)]
enum Set {
    X,
    A,
}

impl Set {
    fn check(self, doc: &Document, cancel: &Cancel) -> Result<usize, String> {
        let report = match self {
            Set::X => ifpdf_pdfx::check_cancellable(doc, &options(Some(&ifpdf_pdfx::X4)), cancel),
            Set::A => check_cancellable(doc, &options(Some(&A2B)), cancel),
        };
        report
            .map(|report| report.findings.len())
            .map_err(|error| error.code.to_string())
    }
}

/// The limits of the made files: more objects than the default opens.
fn wide() -> ifpdf_model::Limits {
    ifpdf_model::Limits {
        entries: 4_000_000,
        chain_entries: 4_000_000,
        ..ifpdf_model::Limits::default()
    }
}

/// One run: the document is opened before the clock starts, the flag is set `flag` after it. The
/// time from the flag to the return (none if the call was over before it), the whole time and the
/// outcome.
fn run(bytes: &Bytes, set: Set, flag: Option<Duration>) -> (Duration, Duration, String) {
    let cancel = Cancel::new();
    let shared = cancel.clone();
    let bytes = bytes.clone();
    let (opened, ready) = mpsc::channel();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let doc = Document::open(bytes, &wide()).expect("open");
        let started = Instant::now();
        opened.send(started).ok();
        let result = set.check(&doc, &shared);
        let returned = Instant::now();
        sender.send((returned, result)).ok();
    });
    let started = ready.recv().expect("the document opens");
    let mut at = None;
    if let Some(flag) = flag {
        std::thread::sleep((started + flag).saturating_duration_since(Instant::now()));
        cancel.cancel();
        at = Some(Instant::now());
    }
    let (returned, result) = receiver
        .recv_timeout(Duration::from_secs(600))
        .expect("the call returns");
    let delay = at.map_or(Duration::ZERO, |at| returned.saturating_duration_since(at));
    let outcome = match result {
        Ok(count) => format!("{count} findings"),
        Err(code) => code,
    };
    (delay, returned - started, outcome)
}

/// `count` ExtGStates with `/TR` and an unknown `/RI`, set in forms of 1,000 each.
fn states(count: usize) -> Vec<u8> {
    spread(
        count,
        1_000,
        &mut |index, dict, content, (number, objects)| {
            let _ = write!(dict, "/G{index} {number} 0 R ");
            let _ = write!(content, "/G{index} gs ");
            objects.push(b"<< /Type /ExtGState /TR /Identity /RI /Nothing >>".to_vec());
        },
    )
    .page("ExtGState", "")
}

/// One item of [`spread`]: its index, the dictionary and the content of its form, and the number
/// and the bodies of the objects it adds.
type Item<'a> = dyn FnMut(usize, &mut String, &mut String, (usize, &mut Vec<Vec<u8>>)) + 'a;

/// Forms that share out `count` items: the dictionary of their resources, the content, the objects.
struct Spread {
    forms: Vec<(String, String)>,
    objects: Vec<Vec<u8>>,
}

fn spread(count: usize, each: usize, item: &mut Item<'_>) -> Spread {
    let first = 5 + count.div_ceil(each);
    let mut out = Spread {
        forms: Vec::new(),
        objects: Vec::new(),
    };
    for index in 0..count {
        if index % each == 0 {
            out.forms.push((String::new(), String::new()));
        }
        let number = first + out.objects.len();
        if let Some((dict, content)) = out.forms.last_mut() {
            item(index, dict, content, (number, &mut out.objects));
        }
    }
    out
}

impl Spread {
    /// A page that draws the forms; `category` holds what they name, `more` is added to their
    /// resources.
    fn page(self, category: &str, more: &str) -> Vec<u8> {
        self.catalogued("", category, more)
    }

    fn catalogued(self, catalog: &str, category: &str, more: &str) -> Vec<u8> {
        let mut names = String::new();
        let mut content = String::new();
        for index in 0..self.forms.len() {
            let _ = write!(names, "/F{index} {} 0 R ", 5 + index);
            let _ = write!(content, "/F{index} Do ");
        }
        let mut extras: Vec<Vec<u8>> = self
            .forms
            .iter()
            .map(|(dict, content)| {
                form(
                    &format!("/Resources << /{category} << {dict} >> {more} >>"),
                    content.as_bytes(),
                )
            })
            .collect();
        extras.extend(self.objects);
        common::content::catalogued(
            catalog,
            "",
            &format!("/Resources << /XObject << {names} >> >>"),
            content.as_bytes(),
            extras,
        )
    }
}

/// A page of `count` rectangles.
fn rectangles(count: usize) -> Vec<u8> {
    page("", "0 0 1 1 re f\n".repeat(count).as_bytes(), Vec::new())
}

/// `count` pages with a content stream each, 1,000 to a node.
fn pages(count: usize) -> Vec<u8> {
    let nodes = count.div_ceil(1_000);
    let mut objects = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()];
    let kids: Vec<String> = (0..nodes).map(|node| format!("{} 0 R", 3 + node)).collect();
    objects.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {count} >>",
            kids.join(" ")
        )
        .into_bytes(),
    );
    for node in 0..nodes {
        let own = (node * 1_000..count.min((node + 1) * 1_000)).collect::<Vec<_>>();
        let kids: Vec<String> = own
            .iter()
            .map(|index| format!("{} 0 R", 3 + nodes + 2 * index))
            .collect();
        objects.push(
            format!(
                "<< /Type /Pages /Parent 2 0 R /Kids [{}] /Count {} >>",
                kids.join(" "),
                own.len()
            )
            .into_bytes(),
        );
    }
    for index in 0..count {
        let number = 3 + nodes + 2 * index;
        objects.push(
            format!(
                "<< /Type /Page /Parent {} 0 R /MediaBox [0 0 200 200] /TrimBox [1 1 9 9] \
                 /Contents {} 0 R >>",
                3 + index / 1_000,
                number + 1
            )
            .into_bytes(),
        );
        objects.push(stream("", b"0 0 1 1 re f"));
    }
    pdf(&objects, ID)
}

/// `count` spaces with colorant names outside ASCII, Separation and DeviceN in turn, and a layer
/// marked for every second one.
fn spaces(count: usize) -> Vec<u8> {
    let layers = count / 2;
    let first = 5 + count.div_ceil(500);
    let mut listed = String::new();
    let function = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";
    let spread = spread(
        count,
        500,
        &mut |index, dict, content, (number, objects)| {
            let space = if index % 2 == 0 {
                format!("[/Separation /N#e9{index} /DeviceCMYK {function}]")
            } else {
                format!("[/DeviceN [/N#e9{index}] /DeviceCMYK {function}]")
            };
            let _ = write!(dict, "/C{index} {space} ");
            let _ = write!(content, "/C{index} cs 1 scn 0 0 1 1 re f ");
            if index % 2 == 0 {
                let _ = write!(listed, "{number} 0 R ");
                let _ = write!(content, "/OC /L{} BDC EMC ", index / 2);
                objects.push(format!("<< /Type /OCG /Name (L{index}) >>").into_bytes());
            }
        },
    );
    let mut properties = Vec::new();
    for form in 0..spread.forms.len() {
        let mut dict = String::new();
        for layer in form * 250..layers.min((form + 1) * 250) {
            let _ = write!(dict, "/L{layer} {} 0 R ", first + layer);
        }
        properties.push(dict);
    }
    let Spread { forms, objects } = spread;
    let forms = forms
        .into_iter()
        .zip(properties)
        .map(|((dict, content), layers)| (format!("{dict} >> /Properties << {layers}"), content))
        .collect();
    Spread { forms, objects }.catalogued(
        &format!("/OCProperties << /OCGs [{listed}] /D << /Name (D) /Order [{listed}] >> >>"),
        "ColorSpace",
        "",
    )
}

/// `count` fonts, each with a program of its own, and the codes A to Z shown in each.
fn fonts(count: usize) -> Vec<u8> {
    let mut dict = String::new();
    let mut content = String::from("BT ");
    let mut extras = Vec::new();
    let widths = "600 ".repeat(26);
    let program = zlib(SANS);
    for index in 0..count {
        let number = 5 + 3 * index;
        let _ = write!(dict, "/F{index} {number} 0 R ");
        let _ = write!(content, "/F{index} 9 Tf (ABCDEFGHIJKLMNOPQRSTUVWXYZ) Tj ");
        extras.push(
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
                 /LastChar 90 /Widths [{widths}] /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >>",
                number + 1
            )
            .into_bytes(),
        );
        extras.push(
            format!(
                "<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
                 /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                 /CapHeight 700 /StemV 80 /FontFile2 {} 0 R >>",
                number + 2
            )
            .into_bytes(),
        );
        extras.push(stream(
            &format!("/Filter /FlateDecode /Length1 {}", SANS.len()),
            &program,
        ));
    }
    content.push_str("ET");
    page(&format!("/Font << {dict} >>"), content.as_bytes(), extras)
}

/// A packet of `count` properties of a schema that no extension schema describes; the parser takes
/// at most 1,048,576 `<`, two to a property.
fn properties(count: usize) -> Vec<u8> {
    let mut description = claim_elements("2", "B");
    description.push_str("<rdf:Description rdf:about=\"\" xmlns:q=\"http://example.com/ns/\">");
    for index in 0..count {
        let _ = write!(description, "<q:p{index}>v</q:p{index}>");
    }
    description.push_str("</rdf:Description>");
    minimal(Some(&packet(&description)))
}

/// `count` bodies of about 4 KB that nothing refers to; `startxref` is the offset of the table, or
/// a wrong one.
fn bodies(count: usize, broken: bool) -> Vec<u8> {
    let filler = "/Key (a string) [1 2 3 <0a0b0c>] ".repeat(124);
    let mut bytes = HEADER.to_vec();
    let mut offsets = Vec::new();
    for body in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain((0..count).map(|index| format!("[{index} {filler}]")))
    {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", offsets.len()).as_bytes());
    }
    let xref = if broken { 7 } else { bytes.len() };
    let size = offsets.len() + 1;
    bytes.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
    for offset in offsets {
        bytes.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    bytes.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R {ID} >>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
    bytes
}

/// 64 embedded PDFs with a claim, each with a page of `count` rectangles.
fn nested(count: usize) -> Vec<u8> {
    let content = "0 0 1 1 re f\n".repeat(count);
    let inner = common::content::catalogued(
        "/Metadata 5 0 R",
        "",
        "/Resources << >>",
        content.as_bytes(),
        vec![metadata(&packet(&claim_elements("2", "B")))],
    );
    let mut names = String::new();
    let mut extras = Vec::new();
    for index in 0..64 {
        let spec = 5 + 2 * index;
        let _ = write!(names, "(a{index:03}) {spec} 0 R ");
        extras.push(
            format!(
                "<< /Type /Filespec /F (a.pdf) /UF (a.pdf) /EF << /F {} 0 R >> >>",
                spec + 1
            )
            .into_bytes(),
        );
        extras.push(stream(
            "/Type /EmbeddedFile /Subtype /application#2Fpdf",
            &inner,
        ));
    }
    common::content::catalogued(
        &format!("/Names << /EmbeddedFiles << /Names [{names}] >> >>"),
        "",
        "/Resources << >>",
        b"",
        extras,
    )
}

/// The longest a call may take from the flag to its return here: the made files are smaller than
/// the largest ones, where the bound is [`WHOLE`].
const BOUND: Duration = Duration::from_millis(100);

//
//
const WHOLE: Duration = Duration::from_millis(500);

/// The packet of the made file `bytes`, parsed alone: a step of B6.
fn packet_alone(bytes: &Bytes) -> Duration {
    let from = bytes
        .windows(9)
        .position(|at| at == b"<?xpacket")
        .expect("the packet starts");
    let to = bytes
        .windows(9)
        .skip(from)
        .position(|at| at == b"endstream")
        .map(|at| from + at)
        .expect("the packet ends");
    let started = Instant::now();
    let parsed = ifpdf_xmp::parse(&bytes[from..to]);
    let whole = started.elapsed();
    parsed.expect("the packet parses");
    whole
}

/// A kind of work: its name, the maker of its file, the sets that do it, and its step that cannot
/// be interrupted, timed alone.
type Case = (
    &'static str,
    fn() -> Vec<u8>,
    &'static [Set],
    Option<fn(&Bytes) -> Duration>,
);

/// The time from the flag to the return, the flag at every twentieth of a check.
///
#[test]
#[ignore = "a release measurement"]
fn latency() {
    let only = std::env::var("PDFE_CASE").ok();
    let mut over = Vec::new();
    println!("| File | Set | T, ms | Longest delay, ms | At | Outcome without a flag |");
    println!("|---|---|---|---|---|---|");
    let both: &[Set] = &[Set::X, Set::A];
    let a: &[Set] = &[Set::A];
    let cases: [Case; 8] = [
        ("ExtGStates", || states(220_000), both, None),
        ("rectangles", || rectangles(1_300_000), both, None),
        ("pages", || pages(45_000), both, None),
        ("spaces and layers", || spaces(80_000), both, None),
        ("fonts", || fonts(4_000), both, None),
        ("XMP", || properties(520_000), both, Some(packet_alone)),
        ("bodies", || bodies(25_000, false), a, None),
        ("embedded PDFs", || nested(20_000), a, None),
    ];
    for (name, make, sets, alone) in cases {
        if only.as_deref().is_some_and(|only| only != name) {
            continue;
        }
        let bytes = Bytes::from(make());
        // Load only adds: the shortest of three.
        let alone = alone.map(|alone| (0..3).map(|_| alone(&bytes)).min().unwrap_or_default());
        let bound = alone.map_or(BOUND, |alone| WHOLE.min(alone + BOUND));
        if let Some(alone) = alone {
            println!(
                "| {name}, the step of B6 alone | - | {} | - | - | - |",
                alone.as_millis()
            );
        }
        for &set in sets {
            let (_, whole, outcome) = run(&bytes, set, None);
            let mut longest = (Duration::ZERO, 0);
            for step in 1..20u32 {
                let flag = whole * step / 20;
                let mut delay = run(&bytes, set, Some(flag)).0;
                for _ in 0..2 {
                    if delay > bound {
                        delay = delay.min(run(&bytes, set, Some(flag)).0);
                    }
                }
                longest = longest.max((delay, step));
            }
            let (delay, step) = longest;
            println!(
                "| {name} | {set:?} | {} | {:.1} | {}/20 | {outcome} |",
                whole.as_millis(),
                delay.as_secs_f64() * 1e3,
                step
            );
            if delay > bound {
                over.push(format!("{name} {set:?}: {delay:?}"));
            }
        }
    }
    let bytes = Bytes::from(bodies(25_000, true));
    let set = Cancel::new();
    set.cancel();
    for (name, x) in [("X", true), ("A", false)] {
        let started = Instant::now();
        let error = if x {
            let options = options(Some(&ifpdf_pdfx::X4));
            ifpdf_pdfx::check_bytes_cancellable(bytes.clone(), &options, &set)
        } else {
            check_bytes_cancellable(bytes.clone(), &options(Some(&A2B)), &set)
        }
        .expect_err("cancelled");
        let delay = started.elapsed();
        println!(
            "| broken startxref, flag before the call | {name} | - | {:.1} | - | {} |",
            delay.as_secs_f64() * 1e3,
            error.code
        );
        if delay > BOUND {
            over.push(format!("flag before the call, {name}: {delay:?}"));
        }
    }
    assert!(over.is_empty(), "over the bound: {over:?}");
}
