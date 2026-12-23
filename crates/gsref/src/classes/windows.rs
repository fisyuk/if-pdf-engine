//! Phase 3: windows around the largest real regions.
//!
//! As `report::windows`: a `WINDOW` × `WINDOW` window around the frame centre, shifted
//! inward at the edges. Reference samples are reread from the source, only the windows'
//! rows; side samples are reference samples corrected by the spool records inside the
//! window. A unit takes the planes of the first unit with its name, as `report::windows`
//! takes the first plate with that name.
use super::{Chan, Comparator, Hashed, RowSource, StreamError, spool_error};
use crate::Bits;
use crate::report::{WINDOW, Window};

impl<S: RowSource> Comparator<S> {
    pub(super) fn windows(&mut self) -> Result<Vec<Window>, StreamError> {
        let (cw, ch) = (self.results.width, self.results.height);
        let (w, h) = (WINDOW.min(cw), WINDOW.min(ch));
        let mut out = Vec::new();
        // Window index, its source unit, left and top.
        let mut cuts: Vec<(usize, usize, u32, u32)> = Vec::new();
        for (u, unit) in self.results.units.iter().enumerate() {
            if unit.regions.is_empty() {
                continue;
            }
            let cmyk = self
                .units
                .get(u)
                .is_some_and(|s| matches!(s.hashed, Hashed::Composite));
            let f = if cmyk {
                u
            } else {
                self.results
                    .units
                    .iter()
                    .position(|x| x.name == unit.name)
                    .unwrap_or(u)
            };
            let channels = self.units.get(f).map_or(1, |s| s.a.len());
            for (k, region) in unit.regions.iter().enumerate() {
                let [x0, y0, x1, y1] = region.bbox;
                let (cx, cy) = ((x0 + x1) / 2, (y0 + y1) / 2);
                let left = cx.saturating_sub(w / 2).min(cw - w);
                let top = cy.saturating_sub(h / 2).min(ch - h);
                cuts.push((out.len(), f, left, top));
                out.push(Window {
                    unit: u,
                    k,
                    width: w,
                    height: h,
                    bits: if cmyk { Bits::Eight } else { self.head.bits },
                    rgb: false,
                    cmyk,
                    side: vec![Vec::new(); channels],
                    reference: vec![Vec::new(); channels],
                });
            }
        }
        // Reference samples: the window's rows reread from the source.
        let rw = self.ref_head.width as usize;
        let planes = self.ref_head.names.len();
        for &(i, f, left, top) in &cuts {
            self.source
                .read(top, h, &mut self.band)
                .map_err(StreamError::Read)?;
            let (Some(unit), Some(window)) = (self.units.get(f), out.get_mut(i)) else {
                continue;
            };
            for (&chan, values) in unit.b.iter().zip(window.reference.iter_mut()) {
                values.clear();
                for row in 0..h as usize {
                    for x in left as usize..(left + w) as usize {
                        let v = match chan {
                            Chan::Held(j) if j < planes => {
                                self.band.planes.get(j).map_or(0, |p| match p {
                                    crate::Samples::U8(v) => {
                                        v.get(row * rw + x).map_or(0, |&s| u16::from(s))
                                    }
                                    crate::Samples::U16(v) => {
                                        v.get(row * rw + x).copied().unwrap_or(0)
                                    }
                                })
                            }
                            Chan::Held(j) => self.band.composite.as_ref().map_or(0, |c| {
                                c.get((row * rw + x) * 4 + (j - planes))
                                    .map_or(0, |&s| u16::from(s))
                            }),
                            Chan::Blank => 0,
                        };
                        values.push(v);
                    }
                }
            }
            window.side.clone_from(&window.reference);
        }
        // Side samples: reference corrected by the spool records of the source unit.
        let limit = u64::from(cw) * u64::from(ch);
        for f in 0..self.units.len() {
            let mine: Vec<(usize, u32, u32)> = cuts
                .iter()
                .filter(|c| c.1 == f)
                .map(|&(i, _, left, top)| (i, left, top))
                .collect();
            let Some(spool) = self.units.get_mut(f).and_then(|u| u.spool.as_mut()) else {
                continue;
            };
            if mine.is_empty() {
                continue;
            }
            let mut reader = spool.reader(limit).map_err(spool_error)?;
            while let Some(record) = reader.next_record().map_err(spool_error)? {
                let (x, y) = (
                    (record.index % u64::from(cw)) as u32,
                    (record.index / u64::from(cw)) as u32,
                );
                for &(i, left, top) in &mine {
                    if !(left..left + w).contains(&x) || !(top..top + h).contains(&y) {
                        continue;
                    }
                    let at = ((y - top) * w + (x - left)) as usize;
                    let Some(window) = out.get_mut(i) else {
                        continue;
                    };
                    for (values, &d) in window.side.iter_mut().zip(&record.delta) {
                        if let Some(v) = values.get_mut(at) {
                            *v = (i64::from(*v) + i64::from(d)).clamp(0, 65535) as u16;
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}
