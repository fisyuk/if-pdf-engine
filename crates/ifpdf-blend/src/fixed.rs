//! Channel values of a pixel and the planes of a buffer row without a heap allocation per call
//! (brief S1-286 P1, D2): inline storage up to [`MAX_PLANES`] planes, the heap above it. A wider
//! [`crate::Layout`] costs only speed: nothing is truncated and no error is returned.

use std::ops::{Deref, DerefMut};

/// The most colour channels held inline: four process colourants and nine spot colourants. The
/// set is kept short because every call fills and moves the whole array (S1-286 P1, V1). Wider
/// layouts, up to the engine's `ifpdf_color::MAX_SPOTS` (60) spots, take the heap.
pub(crate) const MAX_CHANNELS: usize = 4 + 9;

/// The most planes of a buffer row held inline: [`MAX_CHANNELS`] colour planes and the alpha,
/// shape and group-alpha planes, so 16.
pub(crate) const MAX_PLANES: usize = MAX_CHANNELS + 3;

/// The values of the colour channels of one pixel (`len` of them).
#[derive(Clone, Debug)]
pub(crate) enum Chan<S> {
    Fixed { data: [S; MAX_CHANNELS], len: usize },
    Spill(Vec<S>),
}

impl<S: Copy + Default> Chan<S> {
    /// `len` zero values.
    pub(crate) fn new(len: usize) -> Chan<S> {
        if len <= MAX_CHANNELS {
            Chan::Fixed {
                data: [S::default(); MAX_CHANNELS],
                len,
            }
        } else {
            Chan::Spill(vec![S::default(); len])
        }
    }
}

impl<S> Deref for Chan<S> {
    type Target = [S];

    fn deref(&self) -> &[S] {
        match self {
            Chan::Fixed { data, len } => data.get(..*len).unwrap_or(&[]),
            Chan::Spill(v) => v,
        }
    }
}

impl<S> DerefMut for Chan<S> {
    fn deref_mut(&mut self) -> &mut [S] {
        match self {
            Chan::Fixed { data, len } => data.get_mut(..*len).unwrap_or(&mut []),
            Chan::Spill(v) => v,
        }
    }
}

impl<'a, S> IntoIterator for &'a Chan<S> {
    type Item = &'a S;
    type IntoIter = std::slice::Iter<'a, S>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, S> IntoIterator for &'a mut Chan<S> {
    type Item = &'a mut S;
    type IntoIter = std::slice::IterMut<'a, S>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

/// The planes of one buffer row for writing, in plane order. The inline set is the point: it
/// lives on the stack of one call instead of the heap.
#[allow(clippy::large_enum_variant)]
pub(crate) enum PlaneSet<'a, S> {
    Fixed([&'a mut [S]; MAX_PLANES], usize),
    Spill(Vec<&'a mut [S]>),
}

impl<'a, S> PlaneSet<'a, S> {
    /// The `count` planes of `planes`; `None` if one of them is missing.
    pub(crate) fn collect(
        count: usize,
        mut planes: impl Iterator<Item = Option<&'a mut [S]>>,
    ) -> Option<PlaneSet<'a, S>> {
        if count > MAX_PLANES {
            return planes.collect::<Option<Vec<_>>>().map(PlaneSet::Spill);
        }
        let (mut len, mut missing) = (0, false);
        let set = std::array::from_fn(|_| match planes.next() {
            Some(Some(plane)) => {
                len += 1;
                plane
            }
            Some(None) => {
                missing = true;
                <&mut [S]>::default()
            }
            None => <&mut [S]>::default(),
        });
        (!missing).then_some(PlaneSet::Fixed(set, len))
    }
}

impl<'a, S> Deref for PlaneSet<'a, S> {
    type Target = [&'a mut [S]];

    fn deref(&self) -> &[&'a mut [S]] {
        match self {
            PlaneSet::Fixed(set, len) => set.get(..*len).unwrap_or(&[]),
            PlaneSet::Spill(v) => v,
        }
    }
}

impl<'a, S> DerefMut for PlaneSet<'a, S> {
    fn deref_mut(&mut self) -> &mut [&'a mut [S]] {
        match self {
            PlaneSet::Fixed(set, len) => set.get_mut(..*len).unwrap_or(&mut []),
            PlaneSet::Spill(v) => v,
        }
    }
}
