//! The memory of one open. A binary of its own: the counting allocator is global. The counters
//! are of the calling thread, so the two tests do not disturb each other.
use std::alloc::{GlobalAlloc, Layout as Shape, System};
use std::cell::Cell;
use std::io::Write;
use std::time::Duration;

mod cpu_time;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use ifpdf_cos::testing::{Builder, RED, Row, object_stream, stream_object};
use ifpdf_cos::{Bytes, ErrorKind, File, Limits, Repair};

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
