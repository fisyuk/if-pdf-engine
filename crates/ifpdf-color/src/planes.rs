//! The page planes: C, M, Y, K, spot colourants in the order of registration and a shared buffer
//! of free places.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::{First, Inks, process};
use ifpdf_model::Name;

use crate::{Error, Limits};

/// gs sets not more than 60 spot colourants (`-dMaxSpots`, §1.1).
pub const MAX_SPOTS: usize = 60;

/// The planes of a page: the named ones (4 process ones and spot colourants), the capacity S and
/// the free places. The free places are always equal (D6): they have one common buffer only if
/// `All` was set, otherwise they are zeros without a buffer.
#[derive(Clone, Debug, Default)]
pub struct Planes {
    spots: Vec<Name>,
    /// The first registration of each spot colourant (`Inks::first`, R10 item 11) for the
    /// equivalent.
    first: Vec<Option<First>>,
    index: BTreeMap<Name, usize>,
    dropped: BTreeSet<Name>,
    capacity: usize,
    free: usize,
    shared: bool,
    /// The colourants that are not on the device: there is no plate, they are drawn by
    /// §8.6.6.4–§8.6.6.5 (Separation and DeviceN by the alternate, NChannel by components).
    ///
    unavailable: BTreeSet<Name>,
}

/// The planes by the colourants of the census (registration is deterministic, R3). If the spot
/// colourant planes with their own buffer (the named ones and the common buffer) exceed
/// `limits.spots`, `Limit` before allocation.
pub fn planes(inks: &Inks, limits: &Limits) -> Result<Planes, Error> {
    plain(inks, limits)
}

/// The device planes with colourants that are not on the device: a colourant from `unavailable` has
/// no plate and is not 'beyond the capacity': it is drawn through the alternate (NChannel by
/// components, [`Planes::unavailable`]). The process names are always there. An empty list is
/// [`planes`] byte for byte.
pub fn planes_device(
    inks: &Inks,
    limits: &Limits,
    unavailable: &[Vec<u8>],
) -> Result<Planes, Error> {
    planes_status(inks, limits, unavailable)
}

/// The planes by the status of the colourants: the colourants that are not on the device
/// (`unavailable`). An empty list is [`planes`] byte for byte.
pub fn planes_status(
    inks: &Inks,
    limits: &Limits,
    unavailable: &[Vec<u8>],
) -> Result<Planes, Error> {
    if unavailable.is_empty() {
        return plain(inks, limits);
    }
    let unavailable: BTreeSet<Name> = unavailable
        .iter()
        .map(|name| Name::new(name.clone()))
        .filter(|name| !process(name.as_bytes()))
        .collect();
    let mut spots = Vec::new();
    let mut first = Vec::new();
    let mut index: BTreeMap<Name, usize> = BTreeMap::new();
    for (position, name) in inks.spots.iter().enumerate() {
        if process(name.as_bytes()) || index.contains_key(name) || unavailable.contains(name) {
            continue;
        }
        index.insert(name.clone(), 4 + spots.len());
        spots.push(name.clone());
        first.push(inks.first.get(position).cloned().flatten());
    }
    let merged = inks.spots.len() - spots.len();
    let capacity = inks
        .capacity
        .unwrap_or(0)
        .max(inks.spots.len())
        .saturating_sub(merged);
    let free = capacity.min(MAX_SPOTS).saturating_sub(spots.len());
    let shared = inks.all && free > 0;
    let own = spots.len() + usize::from(shared);
    if own > limits.spots {
        return Err(Error::Limit {
            what: "spots",
            need: own as u64,
            limit: limits.spots as u64,
        });
    }
    Ok(Planes {
        spots,
        first,
        index,
        dropped: inks
            .dropped
            .iter()
            .filter(|name| !unavailable.contains(*name))
            .cloned()
            .collect(),
        capacity,
        free,
        shared,
        unavailable,
    })
}

fn plain(inks: &Inks, limits: &Limits) -> Result<Planes, Error> {
    let capacity = inks.capacity.unwrap_or(0).max(inks.spots.len());
    let free = capacity.min(MAX_SPOTS).saturating_sub(inks.spots.len());
    let shared = inks.all && free > 0;
    let own = inks.spots.len() + usize::from(shared);
    if own > limits.spots {
        return Err(Error::Limit {
            what: "spots",
            need: own as u64,
            limit: limits.spots as u64,
        });
    }
    let index = inks
        .spots
        .iter()
        .enumerate()
        .map(|(i, name)| (name.clone(), 4 + i))
        .collect();
    Ok(Planes {
        spots: inks.spots.clone(),
        first: inks.first.clone(),
        index,
        dropped: inks.dropped.iter().cloned().collect(),
        capacity,
        free,
        shared,
        unavailable: BTreeSet::new(),
    })
}

impl Planes {
    /// The colourant is not on the device.
    pub fn unavailable(&self, name: &Name) -> bool {
        !self.unavailable.is_empty() && self.unavailable.contains(name)
    }

    /// There are colourants that are not on the device.
    pub fn any_unavailable(&self) -> bool {
        !self.unavailable.is_empty()
    }

    /// The spot colourants in the order of registration; the plane of spot colourant i is 4 + i.
    pub fn spots(&self) -> &[Name] {
        &self.spots
    }

    /// The capacity S (§1.1): always given.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Free places: min(S, 60) − the number of spot colourants, not less than 0.
    pub fn free(&self) -> usize {
        self.free
    }

    /// There is a common buffer of the free places (`All` was set).
    pub fn shared(&self) -> bool {
        self.shared
    }

    /// Named planes: 4 + the spot colourants.
    pub fn named(&self) -> usize {
        4 + self.spots.len()
    }

    /// Planes with a buffer: the named ones and the common buffer.
    pub fn count(&self) -> usize {
        self.named() + usize::from(self.shared)
    }

    /// The plane of a spot colourant by name (case-sensitive).
    pub fn spot(&self, name: &Name) -> Option<usize> {
        self.index.get(name).copied()
    }

    /// The first registration of the spot colourant of the plane `plane` (R10 item 11); `None`
    /// means it is not a spot colourant or a `/Colorants` entry that did not parse as Separation.
    pub fn first(&self, plane: usize) -> Option<&First> {
        let spot = plane.checked_sub(4)?;
        self.first.get(spot)?.as_ref()
    }

    /// A spot colourant beyond the capacity (`Inks.dropped`): without a plane.
    pub fn dropped(&self, name: &Name) -> bool {
        self.dropped.contains(name)
    }
}

/// The plane values and the mask of the drawn ones are the caller's buffer, one per page (R2): the
/// named planes, then the common buffer.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Ink {
    /// cv (16 bits); the 8 bits of a plate are `cv >> 8` (§5.5).
    pub values: Vec<u16>,
    /// Bit i: plane i is drawn (gets a value), otherwise it is kept.
    pub drawn: Vec<u64>,
}

/// `clone_from` into the former buffers, without allocations (the cache of the last result).
///
impl Clone for Ink {
    fn clone(&self) -> Ink {
        Ink {
            values: self.values.clone(),
            drawn: self.drawn.clone(),
        }
    }

    fn clone_from(&mut self, source: &Ink) {
        self.values.clone_from(&source.values);
        self.drawn.clone_from(&source.drawn);
    }
}

impl Ink {
    pub fn new(planes: &Planes) -> Ink {
        let count = planes.count();
        Ink {
            values: vec![0; count],
            drawn: vec![0; count.div_ceil(64).max(1)],
        }
    }

    /// Whether plane i is drawn.
    pub fn is_drawn(&self, plane: usize) -> bool {
        self.drawn
            .get(plane / 64)
            .is_some_and(|word| word >> (plane % 64) & 1 == 1)
    }

    pub(crate) fn reset(&mut self, count: usize) {
        self.values.clear();
        self.values.resize(count, 0);
        self.drawn.clear();
        self.drawn.resize(count.div_ceil(64).max(1), 0);
    }

    pub(crate) fn set(&mut self, plane: usize, value: u16) {
        if let Some(slot) = self.values.get_mut(plane) {
            *slot = value;
        }
    }

    pub(crate) fn draw(&mut self, plane: usize) {
        if plane < self.values.len()
            && let Some(word) = self.drawn.get_mut(plane / 64)
        {
            *word |= 1 << (plane % 64);
        }
    }

    pub(crate) fn draw_all(&mut self) {
        for plane in 0..self.values.len() {
            self.draw(plane);
        }
    }

    pub(crate) fn draw_process(&mut self) {
        for plane in 0..4 {
            self.draw(plane);
        }
    }
}
