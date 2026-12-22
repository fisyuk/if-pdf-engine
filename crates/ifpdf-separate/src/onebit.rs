//! 1-bit output (brief S1-78 P5b, decisions 2, 5, 6): the halftone sits between the 8-bit plates
//! of the render and the 1-bit files of `ifpdf_plates`.
//!
//! - [`OneBit::Plates`] (`tiffsep1`): every plate, process and spot, after every render key and
//!   the device link, through the default screen of its ink ([`Screens`]) into one bilevel TIFF;
//!   no composite file. The screen takes the render rows as they come (it has no state).
//! - [`OneBit::Composite`] (`tiffscaled4`): the 8-bit CMYK composite of the plates with an
//!   equivalent (the `tiff32nc` rule), the plain sums of its N × N blocks, then the error
//!   diffusion into one 1-bit CMYK TIFF. The diffusion takes the rows in order; the mean of the
//!   downscale never runs before it.
//!
//! The 1-bit planes of a page are held in memory (an eighth of an 8-bit plate). When the page
//! ends, each file is encoded and written at once, its bytes dropped before the next one; the
//! files are then committed as a batch, as the 8-bit files.

use std::sync::Arc;

use ifpdf_host::{CommitError, HostFile};
use ifpdf_model::Warning;
use ifpdf_plates::{
    Diffuse, Diffusion, Equivalent, OneBitCompression, Screen, ScreenInk, composite_row8,
    downscale_add, tiff_bilevel, tiff_cmyk1,
};
use ifpdf_render::{Plates, Samples};

use crate::{Error, Job, PROCESS, PageData, PlateData, PlateKind, names};

/// The default screens of a run at one resolution (brief S1-78 P5b, decision 5): cyan, magenta,
/// yellow, black and spot. A screen is a function of (rx, ry, ink): build it once per run and
/// share it across pages. Two values are equal when their resolutions are.
#[derive(Clone, Debug)]
pub struct Screens {
    axes: [f64; 2],
    set: Arc<[Screen; 5]>,
}

impl Screens {
    /// The screens at the resolution per axis `axes` (rx, ry) in ppi, fractional values as they
    /// are. A resolution the screen cannot take is `separate.ticket`.
    pub fn new(axes: [f64; 2]) -> Result<Screens, Error> {
        let [rx, ry] = axes;
        let one = |ink| {
            Screen::new(rx, ry, ink).map_err(|e| {
                Error::new("separate.ticket", format!("screen at {rx} × {ry} ppi: {e}"))
            })
        };
        Ok(Screens {
            axes,
            set: Arc::new([
                one(ScreenInk::Cyan)?,
                one(ScreenInk::Magenta)?,
                one(ScreenInk::Yellow)?,
                one(ScreenInk::Black)?,
                one(ScreenInk::Spot)?,
            ]),
        })
    }

    /// The resolution the screens were built for.
    pub fn axes(&self) -> [f64; 2] {
        self.axes
    }

    /// The screen of a plate: a process ink by its index in C, M, Y, K, a spot ink otherwise.
    fn of(&self, process: Option<usize>) -> &Screen {
        let [c, m, y, k, spot] = &*self.set;
        match process {
            Some(0) => c,
            Some(1) => m,
            Some(2) => y,
            Some(3) => k,
            _ => spot,
        }
    }
}

impl PartialEq for Screens {
    fn eq(&self, other: &Screens) -> bool {
        self.axes == other.axes
    }
}

/// 1-bit output of a run (brief S1-78 P5b); `None` in [`crate::Options::onebit`] leaves every
/// file as before.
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

/// The 1-bit planes of one page being built.
pub(crate) struct OnePage {
    /// Output size.
    width: u32,
    height: u32,
    /// Render width.
    render_width: u32,
    /// The next render row expected.
    next: u32,
    mode: Mode,
    warnings: Vec<Warning>,
}

enum Mode {
    Plates {
        /// Per plate: name bytes, kind, spot number, process index.
        plates: Vec<(Vec<u8>, PlateKind, usize, Option<usize>)>,
        planes: Vec<Vec<u8>>,
    },
    Composite {
        diffusion: Diffusion,
        /// Equivalent per plate; `None`: left out ('draft').
        equivalents: Vec<Option<Equivalent>>,
        n: u32,
        /// Block sums of the output row being gathered; render rows in it.
        sums: Vec<u32>,
        gathered: u32,
        /// Output row.
        y: u32,
        planes: [Vec<u8>; 4],
        /// One composite render row.
        row: Vec<u8>,
    },
}

/// Bytes of a packed row of `w` pixels.
fn row_bytes(w: u32) -> usize {
    (w as usize).div_ceil(8)
}

/// The most memory, bytes, a 1-bit page holds beside the render rows (S1-94, decision 4): the
/// page planes ([`OnePage`]), a plane per plate in `tiffsep1` mode, four in composite mode with the
/// block sums, a composite render row and the diffusion rows (per component two `i64` and four
/// `bool` per output column); `out` — the output size, `render_width` — the render width.
pub(crate) fn reserve(onebit: &OneBit, plates: u64, out: (u32, u32), render_width: u32) -> u64 {
    let plane = (row_bytes(out.0) as u64).saturating_mul(u64::from(out.1));
    let width = u64::from(out.0);
    match onebit {
        OneBit::Plates { .. } => plates.saturating_mul(plane),
        OneBit::Composite { .. } => plane
            .saturating_mul(4)
            .saturating_add(width.saturating_mul(4 * 4))
            .saturating_add(u64::from(render_width).saturating_mul(4))
            .saturating_add(width.saturating_mul(4 * (2 * 8 + 4))),
    }
}

impl Job<'_> {
    /// A new 1-bit page of output size `out` and render size `render` from the first rows'
    /// planes.
    pub(crate) fn one_open(
        &self,
        number: u32,
        out: (u32, u32),
        render: (u32, u32),
        first: &Plates,
    ) -> Result<OnePage, Error> {
        let s = self.settings;
        let bytes = row_bytes(out.0).saturating_mul(out.1 as usize);
        let mut warnings = Vec::new();
        let mode = match &s.onebit {
            Some(OneBit::Plates { .. }) => {
                let mut spot = 0usize;
                let plates: Vec<_> = first
                    .planes
                    .iter()
                    .map(|plane| {
                        let name = plane.name.as_bytes().to_vec();
                        match PROCESS.iter().position(|p| p.as_bytes() == name) {
                            Some(i) => (name, PlateKind::Process, 0, Some(i)),
                            None => {
                                spot += 1;
                                (name, PlateKind::Spot, spot, None)
                            }
                        }
                    })
                    .collect();
                let planes = vec![vec![0u8; bytes]; plates.len()];
                Mode::Plates { plates, planes }
            }
            Some(OneBit::Composite { feature, .. }) => {
                let mut equivalents = Vec::with_capacity(first.planes.len());
                for plane in &first.planes {
                    equivalents.push(match plane.equivalent {
                        Some(e) => Some(Equivalent(e)),
                        None if s.draft => {
                            warnings.push(Warning {
                                code: "render.draft",
                                text: format!(
                                    "'draft': ink {} is not in the composite: its CMYK equivalent was not computed",
                                    names::ink(plane.name.as_bytes())
                                ),
                                object: None,
                                offset: None,
                            });
                            None
                        }
                        None => {
                            return Err(Error::new(
                                "render.not_ready",
                                format!(
                                    "page {number}: no CMYK equivalent of ink {}",
                                    names::ink(plane.name.as_bytes())
                                ),
                            ));
                        }
                    });
                }
                let n = s.downscale.max(1);
                Mode::Composite {
                    diffusion: Diffusion::new(Diffuse::Cmyk, out.0, n, *feature),
                    equivalents,
                    n,
                    sums: vec![0; out.0 as usize * 4],
                    gathered: 0,
                    y: 0,
                    planes: std::array::from_fn(|_| vec![0u8; bytes]),
                    row: vec![0; render.0 as usize * 4],
                }
            }
            None => {
                return Err(Error::new(
                    "internal.encode",
                    format!("page {number}: no 1-bit mode"),
                ));
            }
        };
        Ok(OnePage {
            width: out.0,
            height: out.1,
            render_width: render.0,
            next: 0,
            mode,
            warnings,
        })
    }

    /// Render rows `rows` from `y0` into the page's planes; the rows come in order.
    pub(crate) fn one_rows(
        &self,
        page: &mut OnePage,
        number: u32,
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
                Samples::U8(values) if values.len() >= need => samples.push(&plane.samples),
                Samples::U16(values) if values.len() >= need => samples.push(&plane.samples),
                _ => return Err(internal("1-bit output takes 8- or 16-bit plates".into())),
            }
        }
        let out_bytes = row_bytes(page.width);
        match &mut page.mode {
            Mode::Plates { plates, planes } => {
                let screens = match &self.settings.onebit {
                    Some(OneBit::Plates { screens, .. }) => screens,
                    _ => return Err(internal("no screens".into())),
                };
                if samples.len() != plates.len() {
                    return Err(internal(format!(
                        "{} plates in the rows, {} on the page",
                        samples.len(),
                        plates.len()
                    )));
                }
                for ((values, plate), plane) in samples.iter().zip(plates.iter()).zip(planes) {
                    let screen = screens.of(plate.3);
                    for r in 0..rows.height {
                        let y = y0 + r;
                        let at = y as usize * out_bytes;
                        let span = r as usize * w..(r as usize + 1) * w;
                        let Some(out) = plane.get_mut(at..at + out_bytes) else {
                            continue;
                        };
                        // S1-154 P1 D2: 16-bit rows are the screen input of the plate (the
                        // render maps each paint; under a device link the link maps them,
                        // S1-166 P2 D4); 8-bit rows (a page composed for gs) are screened by
                        // their samples.
                        match values {
                            Samples::U16(v) => {
                                if let Some(line) = v.get(span) {
                                    screen.row16(y, line, out);
                                }
                            }
                            Samples::U8(v) => {
                                if let Some(line) = v.get(span) {
                                    screen.row(y, line, out);
                                }
                            }
                        }
                    }
                }
            }
            Mode::Composite {
                diffusion,
                equivalents,
                n,
                sums,
                gathered,
                y,
                planes,
                row,
            } => {
                if samples.len() != equivalents.len() {
                    return Err(internal(format!(
                        "{} plates in the rows, {} on the page",
                        samples.len(),
                        equivalents.len()
                    )));
                }
                let mut eight = Vec::with_capacity(samples.len());
                for values in &samples {
                    match values {
                        Samples::U8(v) => eight.push(v.as_slice()),
                        Samples::U16(_) => {
                            return Err(internal("the 1-bit composite takes 8-bit plates".into()));
                        }
                    }
                }
                for r in 0..rows.height as usize {
                    if *y >= page.height {
                        break;
                    }
                    let lines: Vec<(&[u8], Equivalent)> = eight
                        .iter()
                        .zip(equivalents.iter())
                        .filter_map(|(values, e)| Some((values.get(r * w..(r + 1) * w)?, (*e)?)))
                        .collect();
                    composite_row8(&lines, row);
                    downscale_add(sums, row, *n, 4);
                    *gathered += 1;
                    if *gathered == *n {
                        let at = *y as usize * out_bytes;
                        let [c, m, yy, k] = planes;
                        let mut out: Vec<&mut [u8]> = [c, m, yy, k]
                            .into_iter()
                            .filter_map(|p| p.get_mut(at..at + out_bytes))
                            .collect();
                        diffusion.row(sums, &mut out);
                        sums.fill(0);
                        *gathered = 0;
                        *y += 1;
                    }
                }
            }
        }
        page.next = y0 + rows.height;
        Ok(())
    }

    /// The page's files: each written as soon as it is encoded, then committed as a batch.
    pub(crate) fn one_close(
        &self,
        page: OnePage,
        number: u32,
        used: &mut u64,
        notes: &mut crate::Notes,
    ) -> Result<PageData, Error> {
        let s = self.settings;
        for warning in &page.warnings {
            notes.add(Some(number), warning);
        }
        let n = f64::from(s.downscale.max(1));
        let [rx, ry] = s.axes();
        let (w, h) = (page.width, page.height);
        let mut commits: Vec<(String, Box<dyn HostFile>)> = Vec::new();
        let mut total = 0u64;
        let mut out = Vec::new();
        let mut composite = None;
        let mut cap = self.output_limit.saturating_sub(*used);
        match (&s.onebit, page.mode) {
            (Some(OneBit::Plates { compression, .. }), Mode::Plates { plates, planes }) => {
                for ((name, kind, spot, _), plane) in plates.into_iter().zip(planes) {
                    // One poll per plate file (brief S1-174, D4 item 4, M2 `tiffsep1`): the
                    // encode of one plate (CCITT G4 by default) is the writer's longest step.
                    self.poll()?;
                    let file = self.names.plate(number, kind, spot, &name, "tif");
                    let bytes = tiff_bilevel(w, h, &plane, [rx, ry], *compression, None, cap)
                        .map_err(|e| self.plates_error(number, *used, e))?;
                    cap = cap.saturating_sub(bytes.len() as u64);
                    out.push(PlateData {
                        ink: names::ink(&name),
                        kind,
                        file: file.clone(),
                    });
                    self.one_write(file, &bytes, &mut commits, &mut total)?;
                }
            }
            (Some(OneBit::Composite { compression, .. }), Mode::Composite { planes, .. }) => {
                let file = self.names.composite(number, "tif");
                let icc = s.icc.then(|| s.profiles.bytes().output);
                let [c, m, y, k] = &planes;
                let bytes =
                    tiff_cmyk1(w, h, [c, m, y, k], [rx / n, ry / n], *compression, icc, cap)
                        .map_err(|e| self.plates_error(number, *used, e))?;
                composite = Some(file.clone());
                self.one_write(file, &bytes, &mut commits, &mut total)?;
            }
            _ => {
                return Err(Error::new(
                    "internal.encode",
                    format!("page {number}: 1-bit mode changed"),
                ));
            }
        }
        // Nothing is committed once the flag is seen (brief S1-174, D3, D4 item 5).
        self.poll()?;
        ifpdf_host::commit_all(commits, self.threads).map_err(|error| match error {
            CommitError::Write(name, error) => Error::sink_write(&name, &error),
            CommitError::NotRun => Error::new("output.write", "file flush was not done"),
        })?;
        *used = used.saturating_add(total);
        Ok(PageData {
            page: number,
            width: w,
            height: h,
            plates: out,
            composite,
            skipped: Vec::new(),
            omitted: ifpdf_render::Omissions::default(),
            repaired: ifpdf_render::RepairedSet::default(),
        })
    }

    /// One encoded 1-bit file into a new sink file, kept for the page's batch commit.
    fn one_write(
        &self,
        name: String,
        bytes: &[u8],
        commits: &mut Vec<(String, Box<dyn HostFile>)>,
        total: &mut u64,
    ) -> Result<(), Error> {
        let mut file = self.create(&name)?;
        std::io::Write::write_all(&mut file, bytes)
            .map_err(|error| Error::sink_write(&name, &error))?;
        *total = total.saturating_add(bytes.len() as u64);
        commits.push((name, file));
        Ok(())
    }
}
