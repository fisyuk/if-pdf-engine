//! The memory of one open. A binary of its own: the counting allocator is global. The counters
//! are of the calling thread, so the tests do not disturb each other.
use std::alloc::{GlobalAlloc, Layout as Shape, System};
use std::cell::Cell;
use std::io::Write;
use std::time::Duration;

mod cpu_time;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use ifpdf_cos::testing::{Builder, RED, Row, object_stream, stream_object};
use ifpdf_cos::{
    Bytes, Dict, ErrorKind, File, Limits, ObjId, Put, Repair, SaveOptions, Spool, Spools, Store,
    StreamData,
};

struct Counting;

thread_local! {
    static NOW: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn count(bytes: isize) {
    let _ = NOW.try_with(|now| {
        now.set(now.get() + bytes);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(now.get())));
    });
}

// SAFETY: every call goes to the system allocator unchanged; the counters allocate nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, shape: Shape) -> *mut u8 {
        count(shape.size() as isize);
        // SAFETY: the contract of the caller.
        unsafe { System.alloc(shape) }
    }

    // `realloc` is the default one, an allocation, a copy and a release: the old and the new block
    // live together, as they do when the block cannot grow in place.
    unsafe fn dealloc(&self, at: *mut u8, shape: Shape) {
        count(-(shape.size() as isize));
        // SAFETY: the contract of the caller.
        unsafe { System.dealloc(at, shape) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The result of `run` and the peak of the memory it took.
fn peak<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let before = NOW.get();
    PEAK.set(before);
    let result = run();
    (result, (PEAK.get() - before) as usize)
}

/// Just above 2^14: the lists that double as they grow, by numbers and by half as many containers,
/// have just done so, the worst moment for the reckoned sum.
const MANY: u32 = 16_500;

fn value(number: u32) -> Vec<u8> {
    format!("[{number} true]").into_bytes()
}

/// Bodies of `numbers` and their rows.
fn bodies(file: &mut Builder, numbers: std::ops::Range<u32>) -> Vec<(u32, Row)> {
    numbers
        .map(|number| (number, Row::At(file.obj(number, 0, &value(number)), 0)))
        .collect()
}

fn classic(sections: usize) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    rows.extend(bodies(&mut file, 5..MANY));
    let mut previous = String::new();
    let mut xref = 0;
    for _ in 0..sections {
        xref = file.table(&rows, &format!("/Size {MANY} /Root 1 0 R {previous}"));
        previous = format!("/Prev {xref}");
    }
    file.startxref(xref);
    file.0
}

/// Small streams; the `startxref` points nowhere, so the whole file is rebuilt.
fn streams() -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    rows.extend((5..MANY).map(|number| {
        let at = file.obj(number, 0, &stream_object(b"q Q", ""));
        (number, Row::At(at, 0))
    }));
    file.table(&rows, &format!("/Size {MANY} /Root 1 0 R"));
    file.startxref(3);
    file.0
}

/// Compressed objects, `each` of them in one `/ObjStm`; `MANY` numbers with the containers.
fn packed(each: usize) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    let last = MANY - (MANY - 5) / (each as u32 + 1);
    let members: Vec<(u32, Vec<u8>)> = (5..last).map(|number| (number, value(number))).collect();
    let containers: Vec<_> = (last..).zip(members.chunks(each)).collect();
    for (container, members) in &containers {
        let members: Vec<(u32, &[u8])> = members.iter().map(|(n, v)| (*n, v.as_slice())).collect();
        rows.extend(
            (0u16..)
                .zip(&members)
                .map(|(i, (n, _))| (*n, Row::Packed(*container, i))),
        );
        let at = file.obj(*container, 0, &object_stream(&members));
        rows.push((*container, Row::At(at, 0)));
    }
    rows.sort_by_key(|(number, _)| *number);
    let own = last + containers.len() as u32;
    let xref = file.stream(own, &rows, &format!("/Size {} /Root 1 0 R", own + 1), true);
    file.startxref(xref);
    file.0
}

fn outside() -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let rows = file.base(RED);
    bodies(&mut file, 5..MANY);
    let xref = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(xref);
    file.0
}

/// Half of the numbers in the section, the other half where only the scan finds it.
fn broken() -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    rows.extend(bodies(&mut file, 5..MANY / 2));
    bodies(&mut file, MANY / 2..MANY);
    let xref = file.table(&rows, &format!("/Size {MANY} /Root 1 0 R /Prev 3"));
    file.startxref(xref);
    file.0
}

/// The peak of an open is not above what the open charged and twice the decoded structural
/// streams: a collection nobody charges makes the bound of the memory a lie.
#[test]
fn reckoned_memory_covers_the_open() {
    let shapes = [
        ("rows and bodies", classic(1), Repair::off()),
        ("rows of a stream and members", packed(100), Repair::off()),
        ("one member per /ObjStm", packed(1), Repair::off()),
        (
            "four sections of the same numbers",
            classic(4),
            Repair::off(),
        ),
        ("bodies outside the sections", outside(), Repair::off()),
        ("a broken /Prev", broken(), Repair::gs()),
        ("streams, startxref broken", streams(), Repair::gs()),
    ];
    let mut failures = Vec::new();
    for (name, bytes, repair) in shapes {
        let bytes = Bytes::from(bytes);
        let (file, peak) = peak(|| File::open_with(bytes, &Limits::default(), repair).unwrap());
        let found = file.index().entries.len() + file.index().orphans.len();
        assert!(found >= MANY as usize - 1, "{name}: {found} objects");
        let charged = file.index_charged() + 2 * file.structural_used();
        println!(
            "{name}: peak {}, reckoned {} per object, structural {}",
            peak / MANY as usize,
            charged / MANY as usize,
            file.structural_used() / MANY as usize
        );
        if peak > charged {
            failures.push(format!("{name}: the peak {peak} is above {charged}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A file whose xref stream claims `size` rows of `row`, of the widths `widths`.
fn claims(size: usize, widths: &str, row: &[u8]) -> Bytes {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    for _ in 0..size {
        encoder.write_all(row).unwrap();
    }
    let data = encoder.finish().unwrap();
    let mut file = Builder::new("1.7");
    let dict = format!("/Type /XRef /Size {size} /W {widths} /Root 1 0 R /Filter /FlateDecode");
    let at = file.obj(1, 0, &stream_object(&data, &dict));
    file.startxref(at);
    Bytes::from(file.0)
}

/// Rows deflate a thousand to one: a file of a few kilobytes that claims 8,000,000 is refused at
/// the claim; one that claims rows for half of what it may take, each with a warning, while the
/// warnings grow.
#[test]
fn small_file_with_millions_of_claims() {
    let free = [0u8, 0, 0, 0, 0];
    let limits = Limits::default();
    // What a row takes: the file has no other entries, so it is refused after they are read.
    let rows = |size: usize, row: &[u8], index_bytes: usize| {
        let limits = Limits {
            index_bytes,
            ..limits
        };
        File::open(claims(size, "[1 1 3]", row), &limits).unwrap_err()
    };
    let half = (1..)
        .map(|step| step * 40_000)
        .find(|&size| rows(size, &free, 64 << 20).kind == ErrorKind::Limit)
        .unwrap();
    let cases = [
        ("the claim", claims(8_000_000, "[1 1 0]", &[0, 0])),
        ("the warnings", claims(half, "[1 1 3]", &[0, 0, 1, 0, 0])),
    ];
    for (name, bytes) in cases {
        assert!(bytes.len() < 20_000, "{name}: {} bytes", bytes.len());
        let start = cpu_time::now();
        let (result, peak) = peak(|| File::open(bytes, &limits));
        let spent = cpu_time::now() - start;
        let error = result.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{name}: {error}");
        assert!(error.message.contains("index_bytes"), "{name}: {error}");
        println!("{name}: peak {} MiB, {spent:?}", peak >> 20);
        assert!(peak < 160 << 20, "{name}: the peak is {peak}");
        assert!(spent < Duration::from_secs(5), "{name}: {spent:?}");
    }
}

/// As [`claims`], with the pages of [`Builder::base`] and the stream itself in the first rows:
/// the file has its `/Root`, so it opens where the index is allowed.
fn claims_of_pages(size: usize) -> Bytes {
    let mut file = Builder::new("1.7");
    let base = file.base(RED);
    let mut offsets: Vec<usize> = base
        .iter()
        .filter_map(|(_, row)| match row {
            Row::At(at, _) => Some(*at),
            _ => None,
        })
        .collect();
    let own = offsets.len() + 1;
    offsets.push(file.0.len());
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(&[0, 0, 0]).unwrap();
    for at in offsets {
        let [high, low] = u16::try_from(at).unwrap().to_be_bytes();
        encoder.write_all(&[1, high, low]).unwrap();
    }
    for _ in own + 1..size {
        encoder.write_all(&[0, 0, 0]).unwrap();
    }
    let data = encoder.finish().unwrap();
    let dict = format!("/Type /XRef /Size {size} /W [1 2 0] /Root 1 0 R /Filter /FlateDecode");
    let at = file.obj(own as u32, 0, &stream_object(&data, &dict));
    file.startxref(at);
    Bytes::from(file.0)
}

/// `by_length: false` lifts the share of the length for the index: the file the default refuses
/// opens, and `index_bytes` alone still bounds it, with a text that does not name the length.
///
#[test]
fn claims_open_without_the_share_of_the_length() {
    let bytes = claims_of_pages(1_000_000);
    assert!(bytes.len() < 20_000, "{} bytes", bytes.len());
    let limits = Limits::default();
    let refused = File::open(bytes.clone(), &limits).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Limit, "{refused}");
    assert!(refused.message.contains("file length"), "{refused}");
    let trusted = Limits {
        by_length: false,
        ..limits
    };
    let file = File::open(bytes.clone(), &trusted).unwrap();
    assert_eq!(file.index().size, 1_000_000);
    let small = Limits {
        index_bytes: 64 << 20,
        ..trusted
    };
    let refused = File::open(bytes, &small).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Limit, "{refused}");
    assert!(refused.message.contains("index_bytes"), "{refused}");
    assert!(!refused.message.contains("file length"), "{refused}");
}

/// A file with one `/ObjStm` of the object 6, which unpacks to `space` blanks and a few bytes.
fn padded(space: usize) -> Bytes {
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    let directory = b"6 0 ";
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(directory).unwrap();
    let blanks = vec![b' '; space];
    encoder.write_all(&blanks).unwrap();
    encoder.write_all(b"true").unwrap();
    let data = encoder.finish().unwrap();
    let first = directory.len() + space;
    let dict = format!("/Type /ObjStm /N 1 /First {first} /Filter /FlateDecode");
    let at = file.obj(5, 0, &stream_object(&data, &dict));
    rows.extend([(5, Row::At(at, 0)), (6, Row::Packed(5, 0))]);
    let xref = file.stream(7, &rows, "/Size 8 /Root 1 0 R", true);
    file.startxref(xref);
    Bytes::from(file.0)
}

/// The same for the decompression: 66 MiB from a file of some 70 kB are above 64 MiB and 16 bytes
/// per byte of it.
#[test]
fn object_stream_opens_without_the_share_of_the_length() {
    const SPACE: usize = 66 << 20;
    let bytes = padded(SPACE);
    assert!(bytes.len() < 100_000, "{} bytes", bytes.len());
    let limits = Limits::default();
    let refused = File::open(bytes.clone(), &limits).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Limit, "{refused}");
    let trusted = Limits {
        by_length: false,
        ..limits
    };
    let file = File::open(bytes.clone(), &trusted).unwrap();
    assert!(file.structural_used() > SPACE);
    assert!(file.get(ObjId::new(6, 0)).unwrap().is_some());
    drop(file);
    let small = Limits {
        structural: 32 << 20,
        ..trusted
    };
    let refused = File::open(bytes, &small).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Limit, "{refused}");
}

/// Takes the pieces and keeps none.
struct Dropping;

impl Spool for Dropping {
    fn append(&mut self, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }

    fn finish(&mut self) -> std::io::Result<Bytes> {
        Ok(Bytes::from(Vec::new()))
    }
}

impl Spools for Dropping {
    fn create(&self) -> std::io::Result<Box<dyn Spool>> {
        Ok(Box::new(Dropping))
    }
}

/// A save through a spool gathers no stream: neither one of the source nor a new one.
///
#[test]
fn a_streamed_save_holds_no_stream() {
    let data = vec![b' '; 32 << 20];
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    rows.push((5, Row::At(file.obj(5, 0, &stream_object(&data, "")), 0)));
    let xref = file.table(&rows, "/Size 6 /Root 1 0 R");
    file.startxref(xref);
    let file = File::open(Bytes::from(file.0), &Limits::default()).unwrap();
    let mut store = Store::from_file(file);
    let dict = Dict::from_pairs(Vec::new()).unwrap();
    let data = StreamData::Plain(Bytes::from(data));
    store.add(Put::Stream { dict, data }).unwrap();
    let options = SaveOptions {
        verify: false,
        compress: false,
        ..SaveOptions::default()
    };
    let (saved, peak) = peak(|| store.save_to(&options, &Dropping).unwrap());
    assert_eq!((saved.summary.raw, saved.summary.added), (5, 1));
    println!("a streamed save of 64 MiB: peak {} KiB", peak >> 10);
    assert!(peak < 4 << 20, "the peak is {peak}");
}
