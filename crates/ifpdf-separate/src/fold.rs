//! The spot inks of render rows added into the four process plates: the composite of a page where
//! the device link or the mean of the downscale stands between the render and the file, and no
//! plate files are written. The sum is that of the file writer ([`composite_row8`],
//! [`composite_row16`]), cut at 100 % at the resolution of the render.
//!
//! In place: a thread holds one composite row beside the rows.

use std::sync::{Mutex, PoisonError};

use ifpdf_host::Cancel;
use ifpdf_plates::{Equivalent, composite_row8, composite_row16};
use ifpdf_render::{Plane, Plates, Samples};

use crate::Error;

fn internal(text: String) -> Error {
    Error::new("internal.encode", text)
}

/// A render sample: 8 or 16 bits.
trait Sample: Copy + Default + PartialEq + Send + Sync {
    fn row(rows: &[(&[Self], Equivalent)], out: &mut [Self]);
    fn of(samples: &Samples) -> Option<&[Self]>;
    fn of_mut(samples: &mut Samples) -> Option<&mut [Self]>;
}

impl Sample for u8 {
    fn row(rows: &[(&[u8], Equivalent)], out: &mut [u8]) {
        composite_row8(rows, out);
    }
    fn of(samples: &Samples) -> Option<&[u8]> {
        match samples {
            Samples::U8(values) => Some(values),
            Samples::U16(_) => None,
        }
    }
    fn of_mut(samples: &mut Samples) -> Option<&mut [u8]> {
        match samples {
            Samples::U8(values) => Some(values),
            Samples::U16(_) => None,
        }
    }
}

impl Sample for u16 {
    fn row(rows: &[(&[u16], Equivalent)], out: &mut [u16]) {
        composite_row16(rows, out);
    }
    fn of(samples: &Samples) -> Option<&[u16]> {
        match samples {
            Samples::U16(values) => Some(values),
            Samples::U8(_) => None,
        }
    }
    fn of_mut(samples: &mut Samples) -> Option<&mut [u16]> {
        match samples {
            Samples::U16(values) => Some(values),
            Samples::U8(_) => None,
        }
    }
}

/// Adds the spot plates of `rows` into the four process plates on `threads` threads and drops them;
/// a plate without an equivalent adds nothing. A cancelled call leaves rows no one may use.
pub(crate) fn apply(rows: &mut Plates, threads: usize, cancel: &Cancel) -> Result<(), Error> {
    if rows.planes.len() > 4 {
        let width = rows.width as usize;
        match rows.planes.first().map(|plane| &plane.samples) {
            Some(Samples::U8(_)) => add::<u8>(&mut rows.planes, width, threads, cancel)?,
            _ => add::<u16>(&mut rows.planes, width, threads, cancel)?,
        }
        rows.planes.truncate(4);
    }
    Ok(())
}

fn add<T: Sample>(
    planes: &mut [Plane],
    width: usize,
    threads: usize,
    cancel: &Cancel,
) -> Result<(), Error> {
    let wrong = || internal("spot inks: plates of different depths or sizes".to_string());
    let (process, spots) = planes.split_at_mut(4);
    let mut inks = Vec::with_capacity(spots.len());
    for plane in spots.iter() {
        let values = T::of(&plane.samples).ok_or_else(wrong)?;
        if let Some(equivalent) = plane.equivalent
            && values.iter().any(|v| *v != T::default())
        {
            inks.push((values, Equivalent(equivalent)));
        }
    }
    if inks.is_empty() {
        return Ok(());
    }
    let mut channels = Vec::with_capacity(4);
    for plane in process {
        channels.push(T::of_mut(&mut plane.samples).ok_or_else(wrong)?);
    }
    let Ok([c, m, y, k]) = <[&mut [T]; 4]>::try_from(channels) else {
        return Err(wrong());
    };
    let len = c.len();
    let sizes = [m.len(), y.len(), k.len()];
    let mut sizes = sizes.into_iter().chain(inks.iter().map(|ink| ink.0.len()));
    if width == 0 || !len.is_multiple_of(width) || sizes.any(|size| size != len) {
        return Err(wrong());
    }
    let part = width * crate::WRITE_ROWS as usize;
    let parts = c
        .chunks_mut(part)
        .zip(m.chunks_mut(part))
        .zip(y.chunks_mut(part))
        .zip(k.chunks_mut(part))
        .enumerate();
    let count = parts.len();
    let parts = Mutex::new(parts);
    let worker = || {
        let mut composite = vec![T::default(); width * 4];
        while !cancel.is_cancelled() {
            let next = parts.lock().unwrap_or_else(PoisonError::into_inner).next();
            let Some((index, (((c, m), y), k))) = next else {
                return;
            };
            add_part([c, m, y, k], &inks, index * part, &mut composite);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads.min(count) {
            // A thread that is not created leaves its rows to the others.
            let made = std::thread::Builder::new().spawn_scoped(scope, worker);
            if made.is_err() {
                break;
            }
        }
        worker();
    });
    Ok(())
}

/// Whole rows of the process plates `process`, the first sample of which is sample `from` of the
/// spot plates `inks`; `composite`: the buffer of a row.
fn add_part<T: Sample>(
    process: [&mut [T]; 4],
    inks: &[(&[T], Equivalent)],
    from: usize,
    composite: &mut [T],
) {
    let width = composite.len() / 4;
    let mut rows = process.map(|plane| plane.chunks_exact_mut(width));
    let mut at = from;
    while let [Some(c), Some(m), Some(y), Some(k)] = rows.each_mut().map(Iterator::next) {
        let process = [&*c, &*m, &*y, &*k].into_iter().zip(Equivalent::PROCESS);
        let spots = inks
            .iter()
            .map(|(values, e)| (values.get(at..at + width).unwrap_or_default(), *e));
        T::row(&process.chain(spots).collect::<Vec<_>>(), composite);
        let pixels = composite.as_chunks::<4>().0;
        for ((((c, m), y), k), pixel) in c.iter_mut().zip(m).zip(y).zip(k).zip(pixels) {
            [*c, *m, *y, *k] = *pixel;
        }
        at += width;
    }
}
