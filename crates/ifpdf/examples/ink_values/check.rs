//! What `Data::ink_values` tells of a page beside the plates that `Separate` draws of it.

use std::collections::BTreeMap;

use ifpdf_host::{MemorySink, Resources};
use ifpdf_info::{Data, InkKind, Pages};
use ifpdf_model::Document;
use ifpdf_render::Profiles;
use ifpdf_separate::{Compression, Options, PlateKind, Separate};

/// The most ink on the plate of each ink of a page, 0 to 255; true: a spot ink.
pub type Plates = BTreeMap<(bool, String), u8>;

/// The plates drawn in `output`, which is also the source of DeviceCMYK; `None`: the built-in ones.
pub fn profiles(output: Option<&[u8]>) -> Profiles {
    let built_in = Profiles::default();
    match output {
        None => built_in,
        Some(output) => {
            let bytes = built_in.bytes();
            Profiles::new(
                bytes.gray.into(),
                bytes.rgb.into(),
                output.into(),
                output.into(),
            )
        }
    }
}

/// Page `page` (from 1) by `Separate` at `ppi`.
pub fn plates(
    doc: &Document,
    page: u32,
    ppi: u32,
    profiles: &Profiles,
    threads: usize,
) -> Result<Plates, String> {
    let options = Options {
        pages: Some(vec![page]),
        ppi,
        composite: false,
        compression: Compression::None,
        profiles: profiles.clone(),
        ..Options::default()
    };
    let sink = MemorySink::new();
    let resources = Resources {
        threads,
        ..Resources::default()
    };
    let done = Separate::default()
        .run(doc, &options, &sink, resources)
        .map_err(|error| error.to_string())?;
    let mut plates = Plates::new();
    for plate in done.data.pages.iter().flat_map(|page| &page.plates) {
        let tiff = sink.take(&plate.file).ok_or("no plate file")?;
        let ink = most_ink(&tiff).ok_or("a plate file that cannot be read")?;
        plates.insert((plate.kind == PlateKind::Spot, plate.ink.clone()), ink);
    }
    Ok(plates)
}

/// The most ink of an uncompressed 8-bit plate (TIFF 6.0, section 4: 259 the compression, 262 the
/// sense of the samples, 273 and 279 the strips).
fn most_ink(tiff: &[u8]) -> Option<u8> {
    let little = tiff.get(..2)? == b"II";
    let number = |at: usize, size: usize| -> Option<usize> {
        let bytes = tiff.get(at..at.checked_add(size)?)?;
        let join = |sum: usize, byte: &u8| (sum << 8) | usize::from(*byte);
        Some(match little {
            true => bytes.iter().rev().fold(0, join),
            false => bytes.iter().fold(0, join),
        })
    };
    let directory = number(4, 4)?;
    let mut tags: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..number(directory, 2)? {
        let at = directory + 2 + 12 * index;
        let size = match number(at + 2, 2)? {
            3 => 2,
            4 => 4,
            _ => continue,
        };
        let count = number(at + 4, 4)?;
        let from = match count * size <= 4 {
            true => at + 8,
            false => number(at + 8, 4)?,
        };
        let values = (0..count).map(|value| number(from + value * size, size));
        tags.insert(number(at, 2)?, values.collect::<Option<_>>()?);
    }
    let one = |tag: usize| tags.get(&tag).and_then(|values| values.first()).copied();
    if one(259).unwrap_or(1) != 1 || one(258) != Some(8) {
        return None;
    }
    let mut most = 0;
    for (&from, &length) in tags.get(&273)?.iter().zip(tags.get(&279)?) {
        let strip = tiff.get(from..from.checked_add(length)?)?;
        let ink = match one(262)? {
            0 => strip.iter().max().copied(),
            1 => strip.iter().min().map(|least| 255 - least),
            _ => return None,
        };
        most = most.max(ink.unwrap_or(0));
    }
    Some(most)
}

pub fn on(pages: &Pages, page: u32) -> bool {
    pages.iter().any(|&[from, to]| from <= page && page <= to)
}

/// An ink of a page: its plate, and what is told of it.
#[derive(Debug)]
pub struct Told {
    pub ink: String,
    pub process: bool,
    pub most: u8,
    pub above: bool,
    pub unknown: bool,
    /// In `painted` of its record.
    pub painted: bool,
    /// Told empty: neither it nor `All` is above or not known.
    pub empty: bool,
}

/// The inks that have a plate; `None`: the page is in `missing`, or it has an error.
pub fn told(data: &Data, page: u32, plates: &Plates) -> Option<Vec<Told>> {
    let values = data.ink_values.as_ref()?;
    if on(&values.missing, page) {
        return None;
    }
    let fact = |kind: InkKind, name: &str| {
        (values.inks.iter())
            .find(|ink| ink.kind == kind && ink.name == name)
            .map_or((false, false), |ink| {
                (on(&ink.above, page), on(&ink.unknown, page))
            })
    };
    let all = fact(InkKind::All, "All");
    let inks = plates.iter().map(|((spot, name), &most)| {
        let kind = match spot {
            true => InkKind::Spot,
            false => InkKind::Process,
        };
        let (above, unknown) = fact(kind, name);
        let record = (data.inks.iter()).find(|ink| ink.kind == kind && ink.name == *name);
        let painted = record.and_then(|ink| ink.painted.as_ref());
        Told {
            ink: name.clone(),
            process: !spot,
            most,
            above,
            unknown,
            painted: painted.is_some_and(|pages| on(pages, page)),
            empty: !(above || unknown || all.0 || all.1),
        }
    });
    Some(inks.collect())
}
