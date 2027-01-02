//! The rows of an image on several threads: the calling thread decodes and collects rows into a
//! batch, workers convert equal pieces of it, each into its place of the written data. A pixel
//! depends on nothing but its samples, so neither does the output on the threads.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ifpdf_color::{ImageFork, Ink};
use ifpdf_content::ColorSpace;
use ifpdf_image::Decode;

use crate::pass::{Colors, Way};
use crate::plan::Model;
use crate::workers::pieces;

/// Source bytes of a batch.
const BATCH: usize = 1 << 20;

/// Written bytes of a batch: at one bit a pixel they are up to 32 times the source bytes.
const WRITTEN: usize = 8 << 20;

/// Pieces of a batch for a thread: the pieces do not take equal time.
const SHARE: usize = 4;

/// The samples of a pixel, as bits of their numbers.
type Key = [u32; 4];

/// The written bytes of the pixels already converted, up to `most` of them.
struct Cache {
    written: HashMap<Key, [u8; 8]>,
    last: Option<(Key, [u8; 8])>,
    most: usize,
}

impl Cache {
    fn new(most: usize) -> Cache {
        Cache {
            written: HashMap::new(),
            last: None,
            most: most.max(1),
        }
    }

    fn get(&mut self, key: Key) -> Option<[u8; 8]> {
        if let Some((last, bytes)) = self.last
            && last == key
        {
            return Some(bytes);
        }
        let bytes = self.written.get(&key).copied()?;
        self.last = Some((key, bytes));
        Some(bytes)
    }

    fn put(&mut self, key: Key, bytes: [u8; 8]) {
        if self.written.len() >= self.most {
            self.written.clear();
        }
        self.written.insert(key, bytes);
        self.last = Some((key, bytes));
    }
}

/// What a thread keeps from batch to batch.
struct Worker {
    fork: ImageFork,
    ink: Ink,
    cache: Cache,
}

/// How a pixel is read and written.
#[derive(Clone)]
pub(crate) struct Pixels {
    pub decode: Decode,
    pub model: Model,
    /// Bits of a written component: 8 or 16.
    pub bits: u8,
    /// Written bytes of a pixel.
    pub bytes: usize,
    /// Components of the source.
    pub components: usize,
    pub width: u32,
}

impl Pixels {
    fn read(&self, row: &[u8], x: u32, values: &mut [f32]) -> Key {
        self.decode.numbers(row, x, values);
        let mut key = [0u32; 4];
        for (key, value) in key.iter_mut().zip(values.iter()) {
            *key = value.to_bits();
        }
        key
    }

    /// Written bytes of a row.
    fn line(&self) -> usize {
        self.width as usize * self.bytes
    }

    fn written(&self, plates: &[u16; 4]) -> [u8; 8] {
        crate::images::sample_bytes(self.model, self.bits, plates)
    }
}

/// The rows of one image.
pub(crate) struct Rows {
    pixels: Pixels,
    space: Arc<ColorSpace>,
    way: Way,
    workers: Vec<Worker>,
    /// The calling thread's, for the pixels that a fork gives back.
    own: Cache,
    batch: Vec<u8>,
    /// Bytes of a row in the batch, and the rows.
    row: usize,
    rows: usize,
}

impl Rows {
    /// The most that a batch holds beside the written data: source bytes of rows of `row` bytes,
    /// `height` of them in the image.
    pub(crate) fn held(row: usize, height: u32) -> usize {
        let before = row.saturating_mul(height.saturating_sub(1) as usize);
        row.saturating_add(before.min(BATCH))
    }

    /// `cache`: the pixels that all threads together keep; `held`: [`Rows::held`] of the image.
    /// `None`: the space has no fork.
    pub(crate) fn new(
        colors: &mut Colors<'_>,
        pixels: Pixels,
        space: &Arc<ColorSpace>,
        way: Way,
        cache: usize,
        held: usize,
    ) -> Option<Rows> {
        let fork = colors.fork(space, way, true)?;
        let threads = colors.threads.max(1);
        let workers = (0..threads).map(|_| Worker {
            fork: fork.clone(),
            ink: Ink::default(),
            cache: Cache::new(cache / threads),
        });
        Some(Rows {
            pixels,
            space: space.clone(),
            way,
            workers: workers.collect(),
            own: Cache::new(cache),
            batch: Vec::with_capacity(held),
            row: 0,
            rows: 0,
        })
    }

    /// One more row; the converted pixels of a full batch go to `data`.
    pub(crate) fn push(
        &mut self,
        colors: &mut Colors<'_>,
        row: &[u8],
        data: &mut Vec<u8>,
    ) -> Result<(), String> {
        if row.len() != self.row {
            self.flush(colors, data)?;
            self.row = row.len();
        }
        self.batch.extend_from_slice(row);
        self.rows += 1;
        let written = self.rows * self.pixels.line();
        match self.batch.len() >= BATCH || written >= WRITTEN {
            true => self.flush(colors, data),
            false => Ok(()),
        }
    }

    /// Converts the rows collected since the last batch, in place: a piece that meets a pixel its
    /// fork gives back stops there, and the calling thread converts the rest of the piece, so
    /// nothing is kept for such a pixel.
    pub(crate) fn flush(
        &mut self,
        colors: &mut Colors<'_>,
        data: &mut Vec<u8>,
    ) -> Result<(), String> {
        let (pixels, batch, row) = (&self.pixels, &self.batch, self.row);
        let width = pixels.width as usize;
        let read = |at: usize, values: &mut [f32]| {
            let y = at / width.max(1);
            let line = batch.get(y * row..(y + 1) * row).unwrap_or(&[]);
            pixels.read(line, (at % width.max(1)) as u32, values)
        };
        let threads = self.workers.len();
        let piece = self.rows.div_ceil(threads * SHARE).max(1);
        let start = data.len();
        data.resize(start + self.rows * pixels.line(), 0);
        let mut places: Vec<Mutex<&mut [u8]>> = data
            .get_mut(start..)
            .unwrap_or(&mut [])
            .chunks_mut((piece * pixels.line()).max(1))
            .map(Mutex::new)
            .collect();
        let mut free = self.workers.iter_mut();
        // The first pixel of each piece that is left to the calling thread.
        let left: Vec<Option<usize>> = pieces(
            threads,
            self.rows,
            piece,
            || free.next(),
            |worker, range| {
                let mut values = vec![0f32; pixels.components];
                let place = places.get(range.start / piece);
                let Some(mut place) = place.and_then(|place| place.lock().ok()) else {
                    return Some(range.start * width);
                };
                let slots = place.chunks_exact_mut(pixels.bytes.max(1));
                for (at, slot) in (range.start * width..range.end * width).zip(slots) {
                    let Some(worker) = worker.as_mut() else {
                        return Some(at);
                    };
                    let key = read(at, &mut values);
                    let bytes = match worker.cache.get(key) {
                        Some(bytes) => bytes,
                        None => {
                            if worker.fork.image(&values, &mut worker.ink).is_err() {
                                return Some(at);
                            }
                            let mut plates = [0u16; 4];
                            for (plate, value) in plates.iter_mut().zip(&worker.ink.values) {
                                *plate = *value;
                            }
                            let bytes = pixels.written(&plates);
                            worker.cache.put(key, bytes);
                            bytes
                        }
                    };
                    slot.copy_from_slice(bytes.get(..slot.len()).unwrap_or(&[]));
                }
                None
            },
        );
        let mut values = vec![0f32; pixels.components];
        for (index, (first, place)) in left.into_iter().zip(&mut places).enumerate() {
            let Some(first) = first else { continue };
            let place = place.get_mut().map_err(|e| e.to_string())?;
            let slots = place.chunks_exact_mut(pixels.bytes.max(1));
            for (at, slot) in (index * piece * width..).zip(slots) {
                if at < first {
                    continue;
                }
                let key = read(at, &mut values);
                let bytes = match self.own.get(key) {
                    Some(bytes) => bytes,
                    None => {
                        let components: Vec<f64> = values.iter().map(|v| f64::from(*v)).collect();
                        let plates = colors.plates_sample(&self.space, &components, self.way)?;
                        let bytes = pixels.written(&plates);
                        self.own.put(key, bytes);
                        bytes
                    }
                };
                slot.copy_from_slice(bytes.get(..slot.len()).unwrap_or(&[]));
            }
        }
        self.batch.clear();
        self.rows = 0;
        Ok(())
    }
}

/// Steps of a loop that copies nothing: the tests read how they grow. Empty outside the tests.
pub(crate) fn steps(count: usize) {
    #[cfg(test)]
    tests::steps::add(count);
    #[cfg(not(test))]
    let _ = count;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ifpdf_color::{Converter, Options, Target};
    use ifpdf_content::{Inks, Src};
    use ifpdf_model::Object;

    /// The steps of the own thread ([`super::steps`]), beside the counter of the heap.
    pub(crate) mod steps {
        use std::cell::Cell;

        thread_local! {
            static ALL: Cell<usize> = const { Cell::new(0) };
        }

        pub fn add(count: usize) {
            ALL.set(ALL.get().saturating_add(count));
        }

        /// What the loops of the thread tell during `f`.
        pub fn taken(f: impl FnOnce()) -> usize {
            ALL.set(0);
            f();
            ALL.get()
        }
    }

    /// The heap counter of the own thread: the tests of the binary do not disturb each other.
    #[allow(unsafe_code)]
    pub(crate) mod heap {
        use std::alloc::{GlobalAlloc, Layout, System};
        use std::cell::Cell;

        thread_local! {
            static ON: Cell<bool> = const { Cell::new(false) };
            static NOW: Cell<i64> = const { Cell::new(0) };
            static PEAK: Cell<i64> = const { Cell::new(0) };
            static ALL: Cell<i64> = const { Cell::new(0) };
        }

        struct Count;

        #[global_allocator]
        static COUNT: Count = Count;

        fn add(delta: i64) {
            if ON.try_with(Cell::get).unwrap_or(false) {
                let now = NOW.try_with(Cell::get).unwrap_or(0) + delta;
                let _ = NOW.try_with(|n| n.set(now));
                let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
                let _ = ALL.try_with(|a| a.set(a.get() + delta.max(0)));
            }
        }

        // SAFETY: each call goes to `System` as is; the counter allocates nothing.
        unsafe impl GlobalAlloc for Count {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                add(layout.size() as i64);
                unsafe { System.alloc(layout) }
            }
            unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
                add(-(layout.size() as i64));
                unsafe { System.dealloc(p, layout) }
            }
            unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
                add(size as i64 - layout.size() as i64);
                unsafe { System.realloc(p, layout, size) }
            }
        }

        /// The heap peak of the thread during `f` above the heap before it, bytes.
        pub fn peak(f: impl FnOnce()) -> usize {
            NOW.set(0);
            PEAK.set(0);
            ON.set(true);
            f();
            ON.set(false);
            PEAK.get().max(0) as usize
        }

        /// What the thread takes from the heap during `f`, given back or not, bytes.
        pub fn taken(f: impl FnOnce()) -> usize {
            ALL.set(0);
            peak(f);
            ALL.get().max(0) as usize
        }
    }

    /// Two very wide rows of one bit a pixel in a space whose fork gives every pixel back (an index
    /// the standard and gs round apart leaves a note). The batch takes no more memory than the
    /// written bytes, and these are the ones the calling thread converts, with one thread and with
    /// four.
    #[test]
    fn refused_pixels_of_wide_rows_take_no_memory() {
        const WIDTH: u32 = 1 << 20;
        let doc = crate::calls::tests::document(&[
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>".to_string(),
        ]);
        let none: Arc<[u8]> = Vec::new().into();
        let sources = crate::Sources::new(none.clone(), none.clone(), none.clone());
        let mut target = crate::ColorTarget::new(none, sources);
        target.model = Model::Gray;
        let options = Options::default();
        let planes = ifpdf_color::planes(&Inks::default(), &options.limits).expect("planes");
        let space = Arc::new(ColorSpace::Indexed {
            base: Box::new(ColorSpace::DeviceRGB),
            hival: 2,
            lookup: Src::Inline(Object::Str(b"\x20\x40\x60\xc0\xa0\x80\0\0\0".to_vec())),
        });
        let way = Way {
            intent: ifpdf_color::Intent::RelativeColorimetric,
            bpc: false,
        };
        let (near, far) = (0.499_995f32, 1.499_995f32);
        // No two equal neighbours: a fork answers a repeat of its last sample from its record.
        let row = vec![0b0101_0101u8; WIDTH as usize / 8];
        for threads in [1, 4] {
            let mut converter = Converter::new(&doc, &planes, &options).expect("converter");
            let group = converter.group_space(&ColorSpace::DeviceGray);
            converter.set_target(Target::Process(group.expect("limits").expect("group")));
            let mut colors = Colors::new(&doc, &target, converter);
            colors.threads = threads;
            let mut fork = colors.fork(&space, way, true).expect("a fork");
            let own = [near, far].map(|v| {
                assert!(fork.image(&[v], &mut Ink::default()).is_err(), "{v}");
                let plates = colors.plates_sample(&space, &[f64::from(v)], way);
                crate::images::sample_bytes(Model::Gray, 8, &plates.expect("plates"))[0]
            });
            assert_ne!(own[0], own[1]);
            let pixels = Pixels {
                decode: Decode::new(&[(near, far)], 1, ifpdf_image::Rules::standard()),
                model: Model::Gray,
                bits: 8,
                bytes: 1,
                components: 1,
                width: WIDTH,
            };
            let held = Rows::held(row.len(), 2);
            let mut rows =
                Rows::new(&mut colors, pixels, &space, way, 1 << 20, held).expect("rows");
            let written = 2 * WIDTH as usize;
            let mut data = Vec::with_capacity(written);
            let peak = heap::peak(|| {
                for _ in 0..2 {
                    rows.push(&mut colors, &row, &mut data).expect("push");
                }
                rows.flush(&mut colors, &mut data).expect("flush");
            });
            assert!(peak <= written, "{threads} threads: {peak} over {written}");
            assert_eq!(data.len(), written);
            for (at, pixels) in data.chunks(8).enumerate() {
                let want = [0, 1, 0, 1, 0, 1, 0, 1].map(|bit: usize| own[bit]);
                assert_eq!(pixels, want, "{threads} threads, byte {at}");
            }
        }
    }
}
