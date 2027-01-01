//! 1-bit output: the halftone sits between the 8-bit plates of the render and the 1-bit files of
//! `ifpdf_plates`.
//!
//! - [`OneBit::Plates`] (`tiffsep1`): every plate, process and spot, after every render key and
//!   the device link, through the default screen of its ink ([`Screens`]) into one bilevel TIFF;
//!   no composite file. The screen has no state, so its rows are taken in any order.
//! - [`OneBit::Composite`] (`tiffscaled4`): the 8-bit CMYK composite of the plates with an
//!   equivalent (the `tiff32nc` rule), the plain sums of its N × N blocks, then the error
//!   diffusion into one 1-bit CMYK TIFF. The diffusion takes the rows in order; the mean of the
//!   downscale never runs before it.
//!
//! The plates are 1-bit files of the page's row sink (`ifpdf_plates::PageWriter`): their rows are
//! screened and encoded strip by strip on every thread, as the 8-bit files are. The composite is
//! written by [`OnePage`] here: a diffused row goes straight into its file
//! (`ifpdf_plates::OneBitRows`), which holds one strip. No 1-bit plane of a page is held.

use std::sync::Arc;

use ifpdf_host::{CommitError, HostFile};
use ifpdf_model::Warning;
use ifpdf_plates::{
    Diffuse, Diffusion, Equivalent, OneBitCompression, OneBitRows, Screen, ScreenInk,
    composite_row8, downscale_add,
};
use ifpdf_render::{Plates, Samples};

use crate::{Error, Job, Named, PageData};

/// The default screens of a run at one resolution: cyan, magenta, yellow, black and spot. A
/// screen is a function of (rx, ry, ink): build it once per run and share it across pages. Two
/// values are equal when their resolutions are.
#[derive(Clone, Debug)]
pub struct Screens {
    axes: [f64; 2],
    set: [Arc<Screen>; 5],
}

impl Screens {
    /// The screens at the resolution per axis `axes` (rx, ry) in ppi, fractional values as they
    /// are. A resolution the screen cannot take is `separate.ticket`.
    pub fn new(axes: [f64; 2]) -> Result<Screens, Error> {
        let [rx, ry] = axes;
        let one = |ink| {
            Screen::new(rx, ry, ink).map(Arc::new).map_err(|e| {
                Error::new("separate.ticket", format!("screen at {rx} × {ry} ppi: {e}"))
            })
        };
        Ok(Screens {
            axes,
            set: [
                one(ScreenInk::Cyan)?,
                one(ScreenInk::Magenta)?,
                one(ScreenInk::Yellow)?,
                one(ScreenInk::Black)?,
                one(ScreenInk::Spot)?,
            ],
        })
    }

    /// The resolution the screens were built for.
    pub fn axes(&self) -> [f64; 2] {
        self.axes
    }

    /// The screen of a plate: a process ink by its index in C, M, Y, K, a spot ink otherwise.
    pub(crate) fn of(&self, process: Option<usize>) -> Arc<Screen> {
        let [c, m, y, k, spot] = &self.set;
        Arc::clone(match process {
            Some(0) => c,
            Some(1) => m,
            Some(2) => y,
            Some(3) => k,
            _ => spot,
        })
    }
}

impl PartialEq for Screens {
    fn eq(&self, other: &Screens) -> bool {
        self.axes == other.axes
    }
}

/// 1-bit output of a run; `None` in [`crate::Options::onebit`] leaves every file as before.
///
#[derive(Clone, Debug, PartialEq)]
pub enum OneBit {
    /// `tiffsep1`: screened plates, each a bilevel TIFF of compression `compression`, no ICC
    /// tag; requires `plates: true`, `composite: false`, `downscale` 1 and `screens` built at
    /// [`crate::Options::axes`].
    Plates {
        compression: OneBitCompression,
        screens: Screens,
    },
    /// `tiffscaled4`: the diffused composite, a 1-bit CMYK TIFF of compression `compression`
    /// (no CCITT); `feature` turns on `-dMinFeatureSize` 2…4 (R35 §2.3); `downscale` is N of the
    /// block sums. Requires `plates: false`, `composite: true`, a TIFF composite.
    Composite {
        compression: OneBitCompression,
        feature: bool,
    },
}

/// The 1-bit composite of one page being written.
pub(crate) struct OnePage {
    /// Output size.
    width: u32,
    height: u32,
    /// Render width.
    render_width: u32,
    /// The next render row expected.
    next: u32,
    diffusion: Diffusion,
    /// Equivalent per plate; `None`: left out ('draft').
    equivalents: Vec<Option<Equivalent>>,
    n: u32,
    /// Block sums of the output row being gathered; render rows in it.
    sums: Vec<u32>,
    gathered: u32,
    /// Output row.
    y: u32,
    /// The diffused row of each component.
    planes: [Vec<u8>; 4],
    /// One composite render row.
    row: Vec<u8>,
    /// The file and its name.
    file: OneBitRows<Named>,
    name: String,
    warnings: Vec<Warning>,
}

/// Bytes of a packed row of `w` pixels.
pub(crate) fn row_bytes(w: u32) -> usize {
    (w as usize).div_ceil(8)
}

/// The most memory, bytes, the 1-bit composite of a page holds beside the render rows: its file
/// ([`OneBitRows::reserve`]), the block sums, a composite render row, and the diffusion rows (per
/// component two `i64` and four `bool` per output column) with the packed row they give; `out` —
/// the output size, `render_width` — the render width.
pub(crate) fn reserve(compression: OneBitCompression, out: (u32, u32), render_width: u32) -> u64 {
    let width = u64::from(out.0);
    OneBitRows::<Named>::reserve(out.0, out.1, 4, compression)
        .saturating_add(width.saturating_mul(4 * 4))
        .saturating_add(u64::from(render_width).saturating_mul(4))
        .saturating_add(width.saturating_mul(4 * (2 * 8 + 4)))
        .saturating_add((row_bytes(out.0) as u64).saturating_mul(4))
}

impl Job<'_> {
    /// The 1-bit composite of a page of output size `out` and render size `render`, its file open:
    /// the equivalents are those of the first rows' planes.
    pub(crate) fn one_open(
        &self,
        number: u32,
        out: (u32, u32),
        render: (u32, u32),
        used: u64,
        first: &Plates,
    ) -> Result<OnePage, Error> {
        let s = self.settings;
        let Some(OneBit::Composite {
            compression,
            feature,
        }) = &s.onebit
        else {
            return Err(Error::new(
                "internal.encode",
                format!("page {number}: no 1-bit composite"),
            ));
        };
        let mut warnings = Vec::new();
        let mut equivalents = Vec::with_capacity(first.planes.len());
        for plane in &first.planes {
            equivalents.push(match plane.equivalent {
                Some(e) => Some(Equivalent(e)),
                // As in the 8-bit composite: without 'draft' the note of the render names it.
                None => {
                    if s.draft {
                        warnings.push(crate::left_out(plane));
                    }
                    None
                }
            });
        }
        let n = s.downscale.max(1);
        let [rx, ry] = s.axes();
        let axes = [rx / f64::from(n), ry / f64::from(n)];
        let name = self.names.composite(number, "tif");
        let icc = s.icc.then(|| s.profiles.bytes().output);
        let cap = self.output_limit.saturating_sub(used);
        let sink = self.create(&name)?;
        let file = OneBitRows::new(out.0, out.1, 4, axes, *compression, icc, cap, sink)
            .map_err(|error| self.plates_error(number, used, error))?;
        Ok(OnePage {
            width: out.0,
            height: out.1,
            render_width: render.0,
            next: 0,
            diffusion: Diffusion::new(Diffuse::Cmyk, out.0, n, *feature),
            equivalents,
            n,
            sums: vec![0; out.0 as usize * 4],
            gathered: 0,
            y: 0,
            planes: std::array::from_fn(|_| vec![0u8; row_bytes(out.0)]),
            row: vec![0; render.0 as usize * 4],
            file,
            name,
            warnings,
        })
    }

    /// Render rows `rows` from `y0` into the composite; the rows come in order.
    pub(crate) fn one_rows(
        &self,
        page: &mut OnePage,
        number: u32,
        used: u64,
        y0: u32,
        rows: &Plates,
    ) -> Result<(), Error> {
        let internal =
            |text: String| Error::new("internal.encode", format!("page {number}: {text}"));
        let w = page.render_width as usize;
        if y0 != page.next || rows.width != page.render_width {
            return Err(internal(format!(
                "1-bit rows from {y0} of width {}, expected from {} of width {w}",
                rows.width, page.next
            )));
        }
        let need = w * rows.height as usize;
        let mut samples = Vec::with_capacity(rows.planes.len());
        for plane in &rows.planes {
            match &plane.samples {
                Samples::U8(values) if values.len() >= need => samples.push(values.as_slice()),
                _ => return Err(internal("the 1-bit composite takes 8-bit plates".into())),
            }
        }
        if samples.len() != page.equivalents.len() {
            return Err(internal(format!(
                "{} plates in the rows, {} on the page",
                samples.len(),
                page.equivalents.len()
            )));
        }
        for r in 0..rows.height as usize {
            if page.y >= page.height {
                break;
            }
            // A poll per part of the rows, as the page writer: the diffusion and the encoding of a
            // page in one pass are one call.
            if r.is_multiple_of(crate::WRITE_ROWS as usize) {
                self.poll()?;
            }
            let lines: Vec<(&[u8], Equivalent)> = samples
                .iter()
                .zip(&page.equivalents)
                .filter_map(|(values, e)| Some((values.get(r * w..(r + 1) * w)?, (*e)?)))
                .collect();
            composite_row8(&lines, &mut page.row);
            downscale_add(&mut page.sums, &page.row, page.n, 4);
            page.gathered += 1;
            if page.gathered == page.n {
                page.diffusion.row(
                    &page.sums,
                    &mut page.planes.each_mut().map(Vec::as_mut_slice),
                );
                page.file
                    .row(&page.planes.each_ref().map(Vec::as_slice))
                    .map_err(|error| self.plates_error(number, used, error))?;
                page.sums.fill(0);
                page.gathered = 0;
                page.y += 1;
            }
        }
        page.next = y0 + rows.height;
        Ok(())
    }

    /// The end of the composite: its file is complete and committed.
    pub(crate) fn one_close(
        &self,
        page: OnePage,
        number: u32,
        used: &mut u64,
        notes: &mut crate::Notes,
    ) -> Result<PageData, Error> {
        for warning in &page.warnings {
            notes.add(Some(number), warning);
        }
        let (file, bytes) = page
            .file
            .finish()
            .map_err(|error| self.plates_error(number, *used, error))?;
        // The file without the name: `commit_all` gives the name itself.
        let commits: Vec<(String, Box<dyn HostFile>)> = vec![(page.name.clone(), file.file)];
        // Nothing is committed once the flag is seen.
        self.poll()?;
        ifpdf_host::commit_all(commits, self.threads).map_err(|error| match error {
            CommitError::Write(name, error) => Error::sink_write(&name, &error),
            CommitError::NotRun => Error::new("output.write", "file flush was not done"),
        })?;
        *used = used.saturating_add(bytes);
        Ok(PageData {
            page: number,
            width: page.width,
            height: page.height,
            plates: Vec::new(),
            composite: Some(page.name),
            skipped: Vec::new(),
            omitted: ifpdf_render::Omissions::default(),
            repaired: ifpdf_render::RepairedSet::default(),
            noted: ifpdf_render::RepairedSet::default(),
        })
    }
}
