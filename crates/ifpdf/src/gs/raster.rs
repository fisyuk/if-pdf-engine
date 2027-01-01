//! The CMYK devices of the gs mode (R3, R4, R5, R7, R10, R11): `tiffsep`, `tiff32nc`, `pamcmyk32`,
//! `inkcov`, `ink_cov`. Each selected page is a separate call of the `separate` API (R11: the work
//! limit is per call): it computes the plates and the composite, the CLI only names the files by
//! the gs rule and writes the output.
//!
//!
//! - `tiffsep` — plates and a TIFF composite; the names are R4;
//! - `tiff32nc`, `pamcmyk32`, `inkcov`, `ink_cov` — an 8-bit CMYK composite from the process
//!   plates of the render, all spot inks of the page go to `unavailable` (R3: ISO 32000-2 §8.6.6.4,
//!   the alternate colour space); in a document with overprint of a spot ink they keep their plates
//!   and the composite adds them, here and on the devices below;
//! - `tiffscaled32` — `tiff32nc` with `-dDownScaleFactor`;
//! - `tiffsep1` — the `tiffsep` plates through the default screens into bilevel TIFF files, no
//!   composite; `tiffscaled4` — the `tiff32nc` composite through the error diffusion into a 1-bit
//!   CMYK TIFF;
//! - `tiff64nc` — a 16-bit CMYK composite from the 16-bit plates, spot inks as on `tiff32nc`;
//!   `psdcmyk`, `psdcmyk16` — the plates of the page as channels of one PSD;
//!   `jpegcmyk` — an 8-bit CMYK JPEG composite, spot inks as on `tiff32nc`;
//! - the files take their names at the end of the run ([`Files`]).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_content::edit::annots::Drawing;
use ifpdf_host::{HostFile, MemorySink, OutputSink, Resources, SinkKind};
use ifpdf_icc::Model;
use ifpdf_model::{BoxKind, Document, ObjId};
use ifpdf_separate::{
    Bits, CompositeFormat, Compression, FileNames, Format, KeepBlack, KeepCmyk, OneBit,
    OneBitCompression, Options, PlateKind, Prefix, Screens, Separate,
};

use super::boxes;
use super::cond;
use super::condition::{self, Choice, Conditions};
use super::exec::{Opened, Report, repair_code};
use super::joined::{self, Joined};
use super::output::Output;
use super::parse::{Form, Switch, Value};
use super::plan::{InputKeys, Plan};
use super::proof::{output_bitmap, pass_bytes};
use super::simulated;
use super::switches::Kind;
use crate::CliError;
use crate::files::{Files, direct};

/// Process inks in plate order.
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// The P3 device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Dev {
    Tiffsep,
    Tiff32nc,
    Pamcmyk32,
    /// Share of pixels with ink.
    Inkcov,
    /// Mean tone × 100.
    InkCov,
    /// CMYK composite, 16 bit.
    Tiff64nc,
    /// PSD CMYK 8 bit: plate channels.
    Psdcmyk,
    /// PSD CMYK 16 bit.
    Psdcmyk16,
    /// JPEG CMYK 8 bit.
    Jpegcmyk,
    /// `tiff32nc` with `-dDownScaleFactor`.
    Tiffscaled32,
    /// Screened `tiffsep` plates, bilevel TIFF.
    Tiffsep1,
    /// Diffused `tiff32nc` composite, 1-bit CMYK TIFF.
    Tiffscaled4,
}

impl Dev {
    fn of(name: &str) -> Result<Dev, CliError> {
        Ok(match name {
            "tiffsep" => Dev::Tiffsep,
            "tiff32nc" => Dev::Tiff32nc,
            "pamcmyk32" => Dev::Pamcmyk32,
            "inkcov" => Dev::Inkcov,
            "ink_cov" => Dev::InkCov,
            "tiff64nc" => Dev::Tiff64nc,
            "psdcmyk" => Dev::Psdcmyk,
            "psdcmyk16" => Dev::Psdcmyk16,
            "jpegcmyk" => Dev::Jpegcmyk,
            "tiffscaled32" => Dev::Tiffscaled32,
            "tiffsep1" => Dev::Tiffsep1,
            "tiffscaled4" => Dev::Tiffscaled4,
            other => {
                return Err(CliError::new(
                    "device.not_ready",
                    format!("device {other} is not available yet"),
                ));
            }
        })
    }

    /// Files are written by `separate` straight to disk (TIFF; PSD to a file — the name exactly
    /// from the template); otherwise — the page file in memory (PAM, JPEG, PSD to `-o -`).
    fn disk(self, output: &Output) -> bool {
        match self {
            Dev::Tiffsep
            | Dev::Tiff32nc
            | Dev::Tiff64nc
            | Dev::Tiffscaled32
            | Dev::Tiffsep1
            | Dev::Tiffscaled4 => true,
            Dev::Psdcmyk | Dev::Psdcmyk16 => matches!(output, Output::File(_)),
            Dev::Pamcmyk32 | Dev::Inkcov | Dev::InkCov | Dev::Jpegcmyk => false,
        }
    }

    fn psd(self) -> bool {
        matches!(self, Dev::Psdcmyk | Dev::Psdcmyk16)
    }

    /// `-dDownScaleFactor` applies; on the other CMYK devices the switch has no effect at any
    /// value (gs measurement). `jpegcmyk` only checks the value: N above 1 is refused there by
    /// the class table (K1j ruling, outcome (b)). `tiffscaled4` sums the N × N blocks before the
    /// diffusion; `tiffsep1` writes full size, as gs.
    ///
    fn downscales(self) -> bool {
        matches!(
            self,
            Dev::Tiffsep
                | Dev::Tiffscaled32
                | Dev::Psdcmyk
                | Dev::Psdcmyk16
                | Dev::Jpegcmyk
                | Dev::Tiffscaled4
        )
    }

    /// Plates written as `tiffsep` names them.
    fn plates(self) -> bool {
        matches!(self, Dev::Tiffsep | Dev::Tiffsep1)
    }
}

/// `-dDownScaleFactor=N` of the CMYK device of the run: 1 where it has no effect; elsewhere
/// [`downscale_factor`]. Before rendering and before writing.
pub(super) fn factor(plan: &Plan) -> Result<u32, CliError> {
    if Dev::of(plan.device.name)?.downscales() {
        downscale_factor(plan)
    } else {
        Ok(1)
    }
}

/// `-dDownScaleFactor=N` on a device it applies to (the CMYK ones of [`Dev::downscales`];
/// the RGB and gray ones of [`super::switches::DOWNSCALED`] and the error diffusion devices):
/// 1 without the switch; an integer 1…8 written as an integer, and -r/N at least 1 on both
/// axes; otherwise `switch.value` before rendering.
pub(super) fn downscale_factor(plan: &Plan) -> Result<u32, CliError> {
    let Some(switch) = last(&plan.switches, "DownScaleFactor") else {
        return Ok(1);
    };
    let max = ifpdf_separate::DOWNSCALE_MAX;
    let n = match switch.value {
        Value::Int(n) => u32::try_from(n).ok().filter(|n| (1..=max).contains(n)),
        _ => None,
    }
    .ok_or_else(|| {
        CliError::new(
            "switch.value",
            format!(
                "{}: the factor is a whole number 1 to {max} on {}",
                switch.raw, plan.device.name
            ),
        )
    })?;
    let axes = plan.resolution.unwrap_or([f64::from(plan.ppi); 2]);
    if axes.iter().any(|r| r / f64::from(n) < 1.0) {
        return Err(CliError::new(
            "switch.value",
            format!(
                "{}: the resolution {} x {} divided by {n} is below 1",
                switch.raw, axes[0], axes[1]
            ),
        ));
    }
    Ok(n)
}

/// `-dMinFeatureSize=M` on the error diffusion devices: without the switch, 0 and 1 — plain
/// diffusion (`false`); 2, 3, 4 — R35 §2.3 (`true`); any other value is `switch.value` before
/// rendering.
pub(super) fn min_feature(plan: &Plan) -> Result<bool, CliError> {
    let Some(switch) = last(&plan.switches, "MinFeatureSize") else {
        return Ok(false);
    };
    match switch.value {
        Value::Int(m @ 0..=4) => Ok(m >= 2),
        _ => Err(CliError::new(
            "switch.value",
            format!(
                "{}: the value is a whole number 0 to 4 on {}",
                switch.raw, plan.device.name
            ),
        )),
    }
}

/// `-sCompression` of a 1-bit TIFF device: none, lzw, pack, g3, g4, crle; other values were
/// refused by the class table. Without the switch: `default`.
///
pub(super) fn onebit_compression(plan: &Plan, default: OneBitCompression) -> OneBitCompression {
    match last(&plan.switches, "Compression").and_then(|s| s.value.text()) {
        Some("none") => OneBitCompression::None,
        Some("lzw") => OneBitCompression::Lzw,
        Some("pack") => OneBitCompression::PackBits,
        Some("g3") => OneBitCompression::G3,
        Some("g4") => OneBitCompression::G4,
        Some("crle") => OneBitCompression::Mh,
        _ => default,
    }
}

/// The last key named `name`.
pub(crate) fn last<'a>(switches: &'a [Switch], name: &str) -> Option<&'a Switch> {
    switches.iter().rev().find(|s| s.name == name)
}

/// The writing of an ink in a plate name by gs (R4; `%` → `%25`, `:` → `%3A`, `\` → `%5C`;
/// `(`, `)`, space — as is): bytes outside printable ASCII, `/`, `%`, `:`, `\` — `%XX` in
/// capitals.
pub fn ink_record(name: &[u8]) -> String {
    let mut out = String::with_capacity(name.len());
    for &b in name {
        if (0x20..=0x7e).contains(&b) && !matches!(b, b'/' | b'%' | b':' | b'\\') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The plate name by the composite name (R4; §1, §2 E): a composite on `.tif`/`.tiff` without
/// regard to
/// case — the base + `(<writing>)` + the same extension in lower case; otherwise — the whole name +
/// `(<writing>).tif`.
pub fn plate_name(composite: &str, record: &str) -> String {
    let lower = composite.to_ascii_lowercase();
    for ext in [".tiff", ".tif"] {
        if lower.ends_with(ext) {
            let base = &composite[..composite.len() - ext.len()];
            return format!("{base}({record}){ext}");
        }
    }
    format!("{composite}({record}).tif")
}

/// Names of `tiffsep` of a page: the composite is the file name of the output page, the plates are
/// R4. A spot ink whose entry case-insensitively matches a process ink gets its own number among
/// the spot inks of the page from 0, as in gs (measurement P3, P3-C: `YELLOW`, `yellow` first —
/// `YELLOW0`, `yellow1`; `cyan`, `Black0`, `BLACK` — `cyan0`, `Black0`, `BLACK2`). A name that even
/// after this case-insensitively matches one already given gets the smallest number from 0 at which
/// the name case-insensitively matches neither a given one nor the entry of any ink of the page by
/// the census (`Gold`, `GOLD`, `GOLD0` → `Gold`, `GOLD1`, `GOLD0`): gs leaves it as is, and on a
/// case-insensitive volume (APFS, NTFS by default) a plate overwrites the earlier one (P3-C:
/// `Gold`, `GOLD` — one file) — a deliberate difference.
struct GsNames {
    composite: String,
    used: Mutex<Vec<String>>,
    /// Entries of all spot inks of the page in lower case (census).
    inks: Vec<String>,
}

impl GsNames {
    fn new(composite: String, spots: &[Vec<u8>]) -> GsNames {
        GsNames {
            composite,
            used: Mutex::new(PROCESS.iter().map(|p| p.to_ascii_lowercase()).collect()),
            inks: spots
                .iter()
                .map(|s| ink_record(s).to_ascii_lowercase())
                .collect(),
        }
    }
}

impl FileNames for GsNames {
    fn plate(&self, _page: u32, kind: PlateKind, spot: usize, ink: &[u8], _ext: &str) -> String {
        let mut record = ink_record(ink);
        if kind == PlateKind::Spot {
            let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
            if PROCESS.iter().any(|p| p.eq_ignore_ascii_case(&record)) {
                // `spot` in `separate` counts from 1, in gs from 0.
                record = format!("{record}{}", spot.saturating_sub(1));
            }
            let taken = |name: &str, used: &[String]| {
                let lower = name.to_ascii_lowercase();
                used.contains(&lower) || self.inks.contains(&lower)
            };
            let suffixed = !record.eq_ignore_ascii_case(&ink_record(ink));
            if used.contains(&record.to_ascii_lowercase()) || suffixed && taken(&record, &used) {
                let mut k = 0u32;
                while taken(&format!("{record}{k}"), &used) {
                    k += 1;
                }
                record = format!("{record}{k}");
            }
            used.push(record.to_ascii_lowercase());
        }
        plate_name(&self.composite, &record)
    }

    fn composite(&self, _page: u32, _ext: &str) -> String {
        self.composite.clone()
    }

    fn check(&self, name: &str) -> Result<(), ifpdf_separate::Error> {
        gs_name(name).map_err(|text| ifpdf_separate::Error::new("output.name", text))
    }
}

/// Characters gs writes in a file name as they are (measurement P3, P3-C). On Windows an OS
/// refusal is an ordinary output error.
const GS_WRITES: [char; 6] = ['*', '?', '"', '<', '>', '|'];

/// The file name rule of `tiffsep` and `tiff32nc` (composite and plates): the same as
/// `ifpdf_host::check_output_name` of `separate`, but the characters [`GS_WRITES`] are written. The
/// error is a text with the original name.
fn gs_name(name: &str) -> Result<(), String> {
    let plain: String = name
        .chars()
        .map(|c| if GS_WRITES.contains(&c) { '_' } else { c })
        .collect();
    ifpdf_host::check_output_name(&plain)
        .map_err(|e| e.text.replace(&format!("{plain:?}"), &format!("{name:?}")))
}

/// Sink on disk: files in the folder `dir`, new ones of the run's list.
struct Disk<'a> {
    dir: PathBuf,
    files: &'a Files,
    kind: SinkKind,
}

/// The kind of a sink over `target`: one that takes the finished bytes at once gets them from the
/// memory, and the free space of a device volume is no limit.
pub(super) fn sink_kind(target: &Path) -> SinkKind {
    match direct(target) {
        true => SinkKind::Memory,
        false => SinkKind::Disk,
    }
}

impl OutputSink for Disk<'_> {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, ifpdf_host::Error> {
        let path = self.dir.join(name);
        let path = path.to_string_lossy();
        match self.files.create(&path) {
            Ok(file) => Ok(Box::new(file)),
            Err(e) => Err(ifpdf_host::Error::new(
                "output.write",
                format!("{path}: {e}"),
            )),
        }
    }

    fn free_space(&self) -> Option<u64> {
        ifpdf_host::free_space(&self.dir)
    }

    fn kind(&self) -> SinkKind {
        self.kind
    }
}

/// Folder and file name of the output name.
pub(super) fn split(name: &str) -> (PathBuf, String) {
    let path = Path::new(name);
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let file = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    (dir, file)
}

/// API error — the code as is (the codes of `separate` are static).
fn api(error: ifpdf_separate::Error, label: &str) -> CliError {
    let code = match error.code {
        Cow::Borrowed(code) => code,
        Cow::Owned(_) => "separate.error",
    };
    CliError::new(code, format!("{label}: {}", error.text))
}

/// The bytes a printing condition gives — RGB, CMYK, output. A CMYK one is the source of
/// DeviceCMYK and the output profile (ISO 15930-7, 6.4.2.1, 6.4.2.4), an RGB one the source of
/// DeviceRGB (6.4.2.3), each in the slots no profile key names. On an RGB or gray device
/// `-sDefaultCMYKProfile` names both slots of a CMYK one, and `-sOutputICCProfile` none: it is the
/// profile of the device. One the device cannot use gives nothing ([`condition::refused`]): one
/// too long for the file of `jpegcmyk`. `pdfwrite` asks for a conversion and for the black keys,
/// and takes the output slot not at `=RGB` and `=Gray`, whose destination is no condition's.
///
pub(crate) fn fills<'a>(plan: &Plan, choice: &'a Choice) -> [Option<&'a Arc<[u8]>>; 3] {
    let Choice::Condition(condition) = choice else {
        return [None; 3];
    };
    if condition::refused(plan, condition).is_some() {
        return [None; 3];
    }
    let bytes = |key: &str| free(plan, key).then_some(&condition.bytes);
    let output = match simulated::additive(plan.kind) {
        true => "DefaultCMYKProfile",
        false => "OutputICCProfile",
    };
    match condition.model {
        Model::Cmyk => [None, bytes("DefaultCMYKProfile"), bytes(output)],
        _ => [bytes("DefaultRGBProfile"), None, None],
    }
}

/// The profile key `key` names no file.
pub(super) fn free(plan: &Plan, key: &str) -> bool {
    last(&plan.switches, key).is_none_or(|s| s.value.text().is_none())
}

/// Two pages with the choices `a` and `b` have the same profiles, byte for byte. A slot named by a
/// key is filled on neither, one a page leaves holds the built-in profile. On `pdfwrite` only the
/// slots count that change something there: at `=CMYK` the numbers of DeviceCMYK stay, at `=RGB`
/// those of DeviceRGB, and beside both `=RGB` and `=Gray` the output profile is no condition's.
///
pub(crate) fn same(plan: &Plan, a: &Choice, b: &Choice) -> bool {
    let builtin = ifpdf_render::Profiles::default();
    let own = builtin.bytes();
    let own = [own.rgb, own.cmyk, own.output];
    let pairs = fills(plan, a).into_iter().zip(fills(plan, b)).zip(own);
    let model = crate::pdfwrite::plan::conversion(&plan.switches).map(|(model, _)| model);
    let counts = match model.filter(|_| plan.kind == Kind::Pdfwrite) {
        None => [true; 3],
        Some(ifpdf_transform::Model::Cmyk) => [true, false, true],
        Some(ifpdf_transform::Model::Gray) => [true, true, false],
        Some(ifpdf_transform::Model::Rgb) => [false, true, false],
    };
    let pairs = pairs.zip(counts).filter(|(_, counts)| *counts);
    pairs.into_iter().all(|((pair, own), _)| match pair {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        (Some(one), None) | (None, Some(one)) => **one == *own,
        (None, None) => true,
    })
}

/// The profiles of the pages of one input: a set is built once per profile object of a printing
/// condition, since the links of colour live in it, and dropped after its last page.
pub(super) struct Sets<'a> {
    plan: &'a Plan,
    doc: &'a Document,
    conditions: &'a Conditions,
    /// By profile object, `None` — the set without a condition: the pages left, and the set.
    sets: BTreeMap<Option<ObjId>, (usize, Option<ifpdf_render::Profiles>)>,
}

impl<'a> Sets<'a> {
    pub(super) fn new(plan: &'a Plan, doc: &'a Document, o: &'a Opened) -> Sets<'a> {
        let mut sets = Sets {
            plan,
            doc,
            conditions: &o.conditions,
            sets: BTreeMap::new(),
        };
        for &number in &o.pages {
            let id = sets.id(&sets.conditions.page(number).choice);
            sets.sets.entry(id).or_default().0 += 1;
        }
        sets
    }

    fn id(&self, choice: &Choice) -> Option<ObjId> {
        match choice {
            Choice::Condition(c) if fills(self.plan, choice).iter().any(Option::is_some) => {
                Some(c.profile)
            }
            _ => None,
        }
    }

    /// The set of page `number`, called once per entry of [`Opened::pages`].
    pub(super) fn of(&mut self, number: u32) -> Result<ifpdf_render::Profiles, CliError> {
        let choice = self.conditions.page(number).choice;
        let id = self.id(&choice);
        let (left, set) = self.sets.entry(id).or_default();
        let profiles = match set {
            Some(profiles) => profiles.clone(),
            None => set.insert(profiles(self.plan, self.doc, &choice)?).clone(),
        };
        *left = left.saturating_sub(1);
        if *left == 0 {
            self.sets.remove(&id);
        }
        Ok(profiles)
    }
}

/// The profiles of a page: the files of the profile keys (R5), then the printing condition of the
/// page, `choice` ([`fills`]), then the built-in ones. With neither a key nor a condition — the
/// built-in set as is (the output equals `separate` with defaults).
///
/// `-dUsePDFX3Profile` in any form decides alone: the run then has no conditions
/// (`exec::conditions`). With a CMYK output intent profile of the input at its number, that profile
/// is both the output profile and the source of DeviceCMYK, stronger than `-sDefaultCMYKProfile`
/// (measurement P3, P3-A; `GhostscriptColorManagement.html`); not CMYK and with
/// `-sOutputICCProfile` — a refusal in the plan.
///
/// On an RGB or gray device this is the set of the plates of an input drawn as in print:
/// `-sDefaultCMYKProfile` is the press, source and output at once, one `Arc`, so that DeviceCMYK
/// keeps its numbers; DeviceGray is the black ink, so `-sDefaultGrayProfile` is not read, and
/// `-sOutputICCProfile` is the profile of the device (`proof::device_profile`).
pub(super) fn profiles(
    plan: &Plan,
    doc: &Document,
    choice: &Choice,
) -> Result<ifpdf_render::Profiles, CliError> {
    // The notes of the read are printed by the condition on the file (`exec.rs` `checks`).
    let intent = match super::cond::output_profile(doc, &plan.switches)?.profile {
        Some((true, bytes)) => Some(bytes),
        _ => None,
    };
    let read = |name: &str| -> Result<Option<Arc<[u8]>>, CliError> {
        let Some(switch) = last(&plan.switches, name) else {
            return Ok(None);
        };
        let Some(path) = switch.value.text() else {
            return Ok(None);
        };
        std::fs::read(path)
            .map(|b| Some(Arc::from(b)))
            .map_err(|e| CliError::new("profile.read", format!("{}: {e}", switch.raw)))
    };
    let slot = |given: Option<&Arc<[u8]>>, key: &str| match given {
        Some(bytes) => Ok(Some(Arc::clone(bytes))),
        None => read(key),
    };
    let [rgb, cmyk, output] = fills(plan, choice);
    let rgb = slot(rgb, "DefaultRGBProfile")?;
    let cmyk = slot(intent.as_ref().or(cmyk), "DefaultCMYKProfile")?;
    let given = match simulated::additive(plan.kind) {
        true => [None, rgb, cmyk.clone(), cmyk],
        false => [
            read("DefaultGrayProfile")?,
            rgb,
            cmyk,
            slot(intent.as_ref().or(output), "OutputICCProfile")?,
        ],
    };
    if given.iter().all(Option::is_none) {
        return Ok(ifpdf_render::Profiles::default());
    }
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let [gray, rgb, cmyk, output] = given;
    Ok(ifpdf_render::Profiles::new(
        gray.unwrap_or_else(|| Arc::from(b.gray)),
        rgb.unwrap_or_else(|| Arc::from(b.rgb)),
        cmyk.unwrap_or_else(|| Arc::from(b.cmyk)),
        output.unwrap_or_else(|| Arc::from(b.output)),
    ))
}

/// Box of page `number` by the input keys (R5; the choice on the page — [`boxes`]) and a check of
/// the area of the selected box before the render ([`boxes::side`]). Without keys the page is not
/// read; if the page cannot be read the path is as before, the render gives the error. The check
/// gets the `ppi`, `resolution` and `media` of `plan`, the same values the page render gets, so on
/// a fixed canvas (`-g`, `-dFIXEDMEDIA`) the canvas counts.
pub(super) fn page_box(
    keys: &InputKeys,
    doc: &Document,
    number: u32,
    plan: &Plan,
    label: &str,
) -> Result<BoxKind, CliError> {
    if keys.boxes.is_empty() {
        return Ok(BoxKind::Media);
    }
    let Some(Ok(page)) = doc.page(number as usize) else {
        return Ok(boxes::choose(&keys.boxes, |_| false).kind);
    };
    let chosen = boxes::choose(&keys.boxes, |kind| boxes::drawn(&page, kind));
    if let Some(name) = chosen.name {
        let mut options = ifpdf_render::Options::new(plan.ppi);
        options.resolution = plan.resolution;
        options.media = plan.media;
        options.page_box = chosen.kind;
        boxes::side(&page, &options, name, label)?;
    }
    Ok(chosen.kind)
}

/// The census of [`spots`].
pub(super) struct Census {
    /// The spot inks of the page.
    spots: Vec<Vec<u8>>,
    /// The colourants dropped beyond the capacity (`ifpdf_content::PageInks::dropped`): no
    /// plate, painted through the alternate where the device lacks them.
    dropped: Vec<Vec<u8>>,
    /// The census holds `annotation_synth`.
    pub(super) synth: bool,
}

/// What the black step (`gs/black.rs`) made of one page, read alike by the page loop here and by
/// the one of `proof.rs`. The step made the annotations of a page with a drawing of the engine
/// page content: the notes the render would give of them are here. A page it left keeps that
/// drawing in the colour of the file.
pub(super) struct Stepped<'a> {
    label: &'a str,
    number: u32,
    notes: &'a [ifpdf_model::Warning],
    /// The step left the page.
    pub(super) left: bool,
}

impl<'a> Stepped<'a> {
    /// Page `number` of the input `label`; a note gs stops on is refused.
    pub(super) fn of(
        drawing: &'a Drawing,
        label: &'a str,
        number: u32,
    ) -> Result<Stepped<'a>, CliError> {
        let notes = drawing.pages.get(&(number as usize));
        let page = Stepped {
            label,
            number,
            notes: notes.map(Vec::as_slice).unwrap_or_default(),
            left: drawing.left.contains(&(number as usize)),
        };
        match (page.notes.iter()).find(|note| note.text.ends_with(ifpdf_model::GS_STOP)) {
            Some(stop) => Err(page.refused(&format!("not repaired: ({})", stop.text))),
            None => Ok(page),
        }
    }

    fn refused(&self, missing: &str) -> CliError {
        CliError::new(
            "render.not_ready",
            format!(
                "{}: page {}: {missing}{}",
                self.label,
                self.number,
                ifpdf_render::DRAFT_HINT
            ),
        )
    }

    /// gs converts such a drawing with the step as page content; on a page the step left it would
    /// stay in its own colour. It is refused by its kind, with the line of the render; `synth` is
    /// that of the page's [`Census`]. Under the 'draft' it is skipped instead
    /// ([`Stepped::viewer_appearances`]).
    ///
    pub(super) fn refuse_synth(&self, synth: bool, draft: bool) -> Result<(), CliError> {
        if !self.left || !synth || draft {
            return Ok(());
        }
        let kinds = std::collections::BTreeSet::from([ifpdf_content::Feature::AnnotationSynth]);
        Err(self.refused(&ifpdf_render::missing_list(&ifpdf_render::missing(&kinds))))
    }

    /// The viewer appearances of the render of the page: off only where the drawing is skipped, on
    /// a page the step left, under the 'draft'.
    pub(super) fn viewer_appearances(&self, draft: bool) -> bool {
        !(self.left && draft)
    }

    /// The warning lines of the page: those of its render, `lines`, and the notes of the step; the
    /// text of a note is the same whether the render gives it or the step, and each stands once.
    pub(super) fn warnings(
        &self,
        report: &mut Report,
        lines: impl IntoIterator<Item = (&'static str, String)>,
    ) {
        let own =
            (self.notes.iter()).map(|w| (w.code, format!("page {}: {}", self.number, w.text)));
        let mut seen = std::collections::BTreeSet::new();
        for (code, w) in lines.into_iter().chain(own) {
            // Repair codes — only by the end line.
            if repair_code(code) || (!self.notes.is_empty() && !seen.insert((code, w.clone()))) {
                continue;
            }
            report
                .warnings
                .push(format!("Warning: {code}: {}: {w}", self.label));
        }
    }
}

/// The place of the operands page `number` leaves at its end, before the part the step
/// added: the render's note of them as extra operands is no fault of the file.
pub(super) fn leftover(
    doc: &Document,
    drawing: &Drawing,
    number: u32,
) -> Option<(ifpdf_model::ObjId, usize)> {
    let &part = drawing.closing.get(&(number as usize))?;
    ifpdf_content::edit::annots::leftover(doc, number as usize, part)
}

/// `-dPrinted=false` on an input a black step edits: refused where the print and the screen draw a
/// different page, for the step follows the print (`cond::printed`).
pub(super) fn screen_beside_black(plan: &Plan, opened: &[Opened]) -> Result<(), CliError> {
    if !plan.inputs.iter().any(|source| source.keys.screen)
        || crate::pdfwrite::plan::black(&plan.switches, false, plan.kind)?.is_none()
    {
        return Ok(());
    }
    for (source, o) in plan.inputs.iter().zip(opened) {
        let read = source.keys.screen && !o.pages.is_empty();
        let Some(doc) = o.doc.as_ref().filter(|_| read) else {
            continue;
        };
        if let Some(reason) = cond::printed(doc, &o.pages, !source.keys.hide_annots)? {
            return Err(CliError::new(
                "switch.unsupported",
                format!(
                    "-dPrinted=false with -dBlackText or -dBlackVector: {}: {reason}",
                    o.label
                ),
            ));
        }
    }
    Ok(())
}

/// The interpreter of a census of the render's pages: what [`spots`] counts and what the sign of
/// overprint (`super::spot_overprint`) looks through are the objects the render draws.
pub(super) fn interpreter<'d>(
    doc: &'d Document,
    keys: &super::plan::InputKeys,
    viewer: bool,
    force: ifpdf_content::Force,
    cancel: &ifpdf_host::Cancel,
) -> Result<ifpdf_content::Interpreter<'d>, ifpdf_model::Error> {
    let mut interpreter = cond::interpreter(
        doc,
        keys,
        ifpdf_content::Options {
            limits: ifpdf_content::Limits::default(),
            annotations: cond::annotations(keys),
            device: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        },
    )?
    .value;
    // The census polls the cancel flag of the run.
    interpreter.set_cancel(cancel.clone());
    // The census of the render under the same keys.
    interpreter.set_force(force);
    // The gs reading of what gs draws.
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(viewer);
    Ok(interpreter)
}

/// Spot inks of the page by the interpreter census — the same as `separate` sees —, the
/// colourants it dropped and whether it holds `annotation_synth`. `viewer` is the
/// viewer-appearances switch of the run: off on a page the black step left with an annotation
/// the engine draws itself; the spot list is the same either way.
///
pub(super) fn spots(
    doc: &Document,
    number: u32,
    keys: &super::plan::InputKeys,
    viewer: bool,
    force: ifpdf_content::Force,
    label: &str,
    cancel: &ifpdf_host::Cancel,
) -> Result<Census, CliError> {
    let at = |e: ifpdf_model::Error| {
        CliError::new(
            e.kind.code(),
            format!("{label}: page {number}: {}", e.message),
        )
    };
    let page = doc
        .page(number as usize)
        .ok_or_else(|| CliError::new("pages.not_found", format!("{label}: page {number}")))?
        .map_err(at)?;
    let interpreter = interpreter(doc, keys, viewer, force, cancel).map_err(at)?;
    let outcome = interpreter.inks(&page).map_err(at)?;
    let synth = outcome
        .features
        .contains(&ifpdf_content::Feature::AnnotationSynth);
    let bytes = |names: &[ifpdf_model::Name]| names.iter().map(|n| n.as_bytes().to_vec()).collect();
    Ok(Census {
        spots: bytes(&outcome.inks.spots),
        dropped: bytes(&outcome.inks.dropped),
        synth,
    })
}

/// The `inkcov`/`ink_cov` line by an 8-bit CMYK PAM composite (§1, §2 A; the format — measurement
/// P3: `%8.5f` separated by spaces and ` CMYK OK`). `inkcov` — the share of pixels with a non-zero
/// channel;
/// `ink_cov` — the mean tint of the channel × 100 over the 8-bit values.
pub fn coverage(pam: &[u8], tone: bool) -> Result<String, CliError> {
    let bad = || CliError::new("internal.encode", "composite is not PAM CMYK 8 bit");
    let end = pam
        .windows(7)
        .position(|w| w == b"ENDHDR\n")
        .ok_or_else(bad)?
        + 7;
    let data = pam.get(end..).ok_or_else(bad)?;
    if data.is_empty() || data.len() % 4 != 0 {
        return Err(bad());
    }
    let n = (data.len() / 4) as f64;
    let mut count = [0u64; 4];
    let mut sum = [0u64; 4];
    for px in data.as_chunks::<4>().0 {
        for ((count, sum), &v) in count.iter_mut().zip(sum.iter_mut()).zip(px) {
            *count += u64::from(v != 0);
            *sum += u64::from(v);
        }
    }
    let value = |c: usize| {
        if tone {
            sum[c] as f64 * 100.0 / (n * 255.0)
        } else {
            count[c] as f64 / n
        }
    };
    Ok(format!(
        "{:8.5} {:8.5} {:8.5} {:8.5} CMYK OK\n",
        value(0),
        value(1),
        value(2),
        value(3)
    ))
}

/// File names of `tiffsep` (composite and plates by the spot ink census) and `tiff32nc` (composite)
/// of all selected pages — before the first render (R7; a name longer than the volume limit is an
/// error before the render). The name rule is [`gs_name`], the same as `GsNames` has at file
/// creation: 1…255 bytes, without `/ \ :` and control characters; `* ? " < > |` are written, as in
/// gs (measurement P3, P3-C).
fn check_names(
    plan: &Plan,
    output: &Output,
    opened: &[Opened],
    drawings: &[Drawing],
    plates: bool,
    cancel: &ifpdf_host::Cancel,
) -> Result<(), CliError> {
    let Output::File(t) = output else {
        return Ok(());
    };
    let mut n = 0u32;
    for ((source, o), drawing) in plan.inputs.iter().zip(opened).zip(drawings) {
        let Some(doc) = &o.doc else { continue };
        for &number in &o.pages {
            n += 1;
            let (_, file) = split(&t.name(n));
            let mut all = vec![file.clone()];
            if plates {
                let force = super::keys::keys(&plan.switches).force;
                let spots = spots(
                    doc,
                    number,
                    &source.keys,
                    !drawing.left.contains(&(number as usize)),
                    force,
                    &o.label,
                    cancel,
                )?
                .spots;
                let names = GsNames::new(file, &spots);
                for ink in PROCESS {
                    all.push(names.plate(number, PlateKind::Process, 0, ink.as_bytes(), "tif"));
                }
                for (i, ink) in spots.iter().enumerate() {
                    all.push(names.plate(number, PlateKind::Spot, i + 1, ink, "tif"));
                }
            }
            for name in &all {
                gs_name(name).map_err(|text| {
                    CliError::new("output.name", format!("{}: page {number}: {text}", o.label))
                })?;
            }
        }
    }
    Ok(())
}

/// `-dNoUserUnit`: `/UserUnit` of the selected pages is removed by an in-memory edit of the
/// document, as in `pdfwrite` (R5).
pub(super) fn remove_user_units(plan: &Plan, opened: &mut [Opened]) -> Result<(), CliError> {
    for (source, o) in plan.inputs.iter().zip(opened.iter_mut()) {
        let Some(doc) = &mut o.doc else { continue };
        if source.keys.no_user_unit {
            // The distinct pages: a page list may draw a page twice, the edit takes each page
            // once; the run keeps the repeat.
            let mut seen = std::collections::BTreeSet::new();
            let pages: Vec<usize> = o
                .pages
                .iter()
                .filter(|&&p| seen.insert(p))
                .map(|&p| p as usize)
                .collect();
            // The edit of a document that is only drawn.
            doc.edits_for_drawing();
            doc.remove_user_units(&pages)
                .map_err(|e| CliError::new(e.kind.code(), format!("{}: {}", o.label, e.message)))?;
        }
    }
    Ok(())
}

/// The pages of the raster devices before anything is counted or drawn: the user units are removed
/// ([`remove_user_units`]), then every page of [`Opened::pages`] is measured with the options of
/// its render, downscale factor `factor`.
///
/// - A raster side of 0 pixels: the page leaves the run with one `pages.too_small` line, as gs
///   leaves it out, so no counter sees it; with `-dPDFSTOPONERROR` before the input it is
///   `separate.size`.
/// - A side of 1 to `factor` - 1 pixels: `separate.size` (gs writes a broken file, `s1386_scale`).
/// - A page that cannot be read or measured stays: the render gives its error.
pub(super) fn leave_out_tiny(
    plan: &Plan,
    opened: &mut [Opened],
    factor: u32,
    report: &mut Report,
) -> Result<(), CliError> {
    remove_user_units(plan, opened)?;
    let [x, y] = plan.resolution.unwrap_or([f64::from(plan.ppi); 2]);
    let ppi = if x == y {
        x.to_string()
    } else {
        format!("{x}x{y}")
    };
    for (source, o) in plan.inputs.iter().zip(opened.iter_mut()) {
        let Some(doc) = &o.doc else { continue };
        let mut drawn = Vec::with_capacity(o.pages.len());
        for &number in &o.pages {
            let label = format!("{}: page {number}", o.label);
            let options = page_size(plan, &source.keys, doc, number, &label)?;
            let raster = match doc.page(number as usize) {
                Some(Ok(page)) => ifpdf_render::geometry(&page, &options)
                    .ok()
                    .map(|read| (read.value.width, read.value.height)),
                _ => None,
            };
            let Some((width, height)) = raster else {
                drawn.push(number);
                continue;
            };
            if width == 0 || height == 0 {
                if source.keys.stop {
                    return Err(CliError::new(
                        "separate.size",
                        format!(
                            "{label}: raster {width} × {height} is empty; exclude the page with -sPageList"
                        ),
                    ));
                }
                report.warnings.push(format!(
                    "Warning: pages.too_small: {label}: the raster at {ppi} ppi is {width} × {height} pixels; the page is skipped"
                ));
                continue;
            }
            let (w, h) = (width / factor, height / factor);
            if w == 0 || h == 0 {
                return Err(CliError::new(
                    "separate.size",
                    format!(
                        "{label}: render raster {width} × {height} at downscale {factor}: the output {w} × {h} is empty; exclude the page with -sPageList or lower the factor"
                    ),
                ));
            }
            drawn.push(number);
        }
        o.pages = drawn;
    }
    Ok(())
}

/// The render options that give the raster size of page `number`: the resolution, the canvas and the
/// page box.
fn page_size(
    plan: &Plan,
    keys: &InputKeys,
    doc: &Document,
    number: u32,
    label: &str,
) -> Result<ifpdf_render::Options, CliError> {
    let mut options = ifpdf_render::Options::new(plan.ppi);
    options.resolution = plan.resolution;
    options.media = plan.media;
    options.page_box = page_box(keys, doc, number, plan, label)?;
    Ok(options)
}

/// The separation of page `page` with the raster size of `render` ([`page_size`]): its pass budget by
/// the rule of the RGB and gray devices. The output bitmap holds the four process samples of a
/// pixel; the plates of the spot inks are not counted.
pub(super) fn separate(
    plan: &Plan,
    page: &ifpdf_model::Page<'_>,
    render: &ifpdf_render::Options,
) -> Result<Separate, CliError> {
    let dev = Dev::of(plan.device.name)?;
    let sample = match dev {
        Dev::Tiffsep1 | Dev::Tiffscaled4 => 1,
        Dev::Tiff64nc | Dev::Psdcmyk16 => 16,
        _ => 8,
    };
    let bitmap = output_bitmap(page, render, factor(plan)?, 4 * sample);
    Ok(Separate {
        pass_bytes: pass_bytes(plan, false, bitmap),
        set_limits: set_limits(plan),
        ..Separate::default()
    })
}

/// Execute the CMYK device over the inputs already opened and checked (R7).
pub fn run(plan: &Plan, opened: &mut [Opened], report: &mut Report) -> Result<(), CliError> {
    let dev = Dev::of(plan.device.name)?;
    let downscale = factor(plan)?;
    let feature = if dev == Dev::Tiffscaled4 {
        min_feature(plan)?
    } else {
        false
    };
    let output = plan
        .output
        .as_ref()
        .ok_or_else(|| CliError::new("output.none", "the device needs an output file"))?;
    let total: usize = opened
        .iter()
        .filter(|o| o.doc.is_some())
        .map(|o| o.pages.len())
        .sum();
    // R7: before the render; the pages of `tiff32nc` and its kin go into one file.
    let one_file = joined::path(plan.device.name, output, total)?;
    // The values and the files of the colour keys, before any file is written.
    //
    super::keys::color(&plan.switches)?;
    super::keys::device_link(&plan.switches)?;
    // Before the census of the plate names and before the render.
    screen_beside_black(plan, opened)?;
    let drawings = super::black::run(plan, opened, report)?;
    if dev.disk(output) {
        check_names(
            plan,
            output,
            opened,
            &drawings,
            dev.plates(),
            &report.cancel,
        )?;
    }
    let mut files = Files::handled(report);
    let joined = one_file.map(|path| Joined::new(path, total, &files));
    let made = pages(
        plan,
        dev,
        (downscale, feature),
        (output, joined.as_ref()),
        (opened, &drawings),
        report,
        &files,
    );
    let made = made.and_then(|()| joined.map_or(Ok(()), Joined::finish));
    files.end(made)
}

/// Machine resources: memory and threads; threads from `-dNumRenderingThreads`, memory from
/// `--memory=<size>` (without the key — `Resources::for_machine`).
pub(super) fn resources(plan: &Plan) -> Resources {
    let (cores, physical) = (
        std::thread::available_parallelism().map_or(1, usize::from),
        ifpdf_host::physical_memory(),
    );
    resources_on(plan, cores, physical)
}

/// [`resources`] of a machine with `cores` cores and `physical` bytes of memory.
fn resources_on(plan: &Plan, cores: usize, physical: Option<u64>) -> Resources {
    let (mut resources, _) = Resources::for_machine(cores, physical);
    if let Some(n) = last(&plan.switches, "NumRenderingThreads").and_then(|s| s.value.int()) {
        resources.threads = usize::try_from(n.max(1)).unwrap_or(1);
    }
    // A repeated key — the last one applies.
    if let Some(bytes) = plan
        .switches
        .iter()
        .rev()
        .find(|s| s.form == Form::Memory)
        .and_then(|s| s.value.int())
        .and_then(|n| u64::try_from(n).ok())
    {
        resources.memory = bytes;
    }
    resources
}

/// The render limits of `--limit=<name>=<count>`; of a repeated name the last one applies.
pub(super) fn set_limits(plan: &Plan) -> ifpdf_render::SetLimits {
    let of = |name: &str| {
        let mut switches = plan.switches.iter().rev();
        switches
            .find(|s| s.form == Form::Limit && s.name == name)
            .and_then(|s| s.value.int())
            .and_then(|count| u64::try_from(count).ok())
    };
    ifpdf_render::SetLimits {
        work: of("work"),
        pixels: of("pixels"),
        image_work: of("image_work"),
        shade_pieces: of("shade_pieces"),
    }
}

/// Page by page: a `separate` call per page.
fn pages(
    plan: &Plan,
    dev: Dev,
    (downscale, feature): (u32, bool),
    (output, joined): (&Output, Option<&Joined<'_>>),
    (opened, drawings): (&[Opened], &[Drawing]),
    report: &mut Report,
    files: &Files,
) -> Result<(), CliError> {
    // BPC is always explicit (R5): the key or the gs rule at the default intent
    // (RelativeColorimetric — on; decision 2026-12-03).
    let bpc = last(&plan.switches, "BlackPtComp").is_none_or(|s| s.value != Value::Int(0));
    // `-dKPreserve` is the effective (last) value, as in the `pdfwrite` plan: 1 — K only,
    // 2 — K plane lcms; 0 and no key — off. The table lets 1 and 2 through only on CMYK
    // devices.
    let cmyk = match last(&plan.switches, "KPreserve").and_then(|s| s.value.int()) {
        Some(1) => KeepCmyk::LcmsKOnly,
        Some(2) => KeepCmyk::LcmsKPlane,
        _ => KeepCmyk::Off,
    };
    // Outside `ifpdf-color` only `..KeepBlack::OFF`, Ch1b will add fields.
    //
    #[allow(clippy::needless_update)]
    let keep_black = KeepBlack {
        cmyk,
        ..KeepBlack::OFF
    };
    // Render keys: the table lets them through on CMYK only.
    let mut keys = super::keys::keys(&plan.switches);
    keys.color = super::keys::color(&plan.switches)?;
    // The device link (item 7): the process plates of every page go through it.
    let device_link = super::keys::device_link(&plan.switches)?;
    let compression = match last(&plan.switches, "Compression").and_then(|s| s.value.text()) {
        // PSD and JPEG have no choice of compression: the key has no effect.
        //
        _ if dev.psd() || dev == Dev::Jpegcmyk => Compression::None,
        Some("lzw") => Compression::Lzw,
        Some("none") => Compression::None,
        _ if dev == Dev::Tiffsep => Compression::Lzw,
        _ => Compression::None,
    };
    // `-dJPEGQ`: 1…100; 0 and no key — 75.
    let quality = last(&plan.switches, "JPEGQ")
        .and_then(|s| s.value.int())
        .and_then(|q| u8::try_from(q).ok())
        .filter(|q| (1..=100).contains(q))
        .unwrap_or(75);
    let bits = match dev {
        Dev::Tiff64nc | Dev::Psdcmyk16 => Bits::Sixteen,
        _ => Bits::Eight,
    };
    // 1-bit output: the screens are built once per run.
    let onebit = match dev {
        Dev::Tiffsep1 => Some(OneBit::Plates {
            compression: onebit_compression(plan, OneBitCompression::G4),
            screens: Screens::new(plan.resolution.unwrap_or([f64::from(plan.ppi); 2]))
                .map_err(|e| api(e, plan.device.name))?,
        }),
        Dev::Tiffscaled4 => Some(OneBit::Composite {
            compression: onebit_compression(plan, OneBitCompression::None),
            feature,
        }),
        _ => None,
    };
    let mut resources = resources(plan);
    resources.cancel = report.cancel.clone();
    let mut n = 0u32;
    let mut text = String::new();
    let mut stream = Vec::new();
    let inputs = plan.inputs.iter().zip(opened).zip(drawings);
    for (index, ((source, o), drawing)) in inputs.enumerate() {
        let Some(doc) = &o.doc else { continue };
        let (Some(first), Some(last_page)) = (o.pages.first(), o.pages.last()) else {
            continue;
        };
        report
            .progress
            .push(format!("Processing pages {first} through {last_page}."));
        let mut sets = Sets::new(plan, doc, o);
        for (at, &number) in o.pages.iter().enumerate() {
            n += 1;
            report.progress.push(format!("Page {number}"));
            let stepped = Stepped::of(drawing, &o.label, number)?;
            let Census {
                spots: census,
                dropped,
                synth,
            } = spots(
                doc,
                number,
                &source.keys,
                !stepped.left,
                keys.force,
                &o.label,
                &report.cancel,
            )?;
            stepped.refuse_synth(synth, plan.draft)?;
            // A device without plates paints the colourants dropped beyond the capacity
            // through their alternate, as gs does. On a composite drawn as in print the
            // spot inks are planes too.
            let unavailable = if dev.plates() || dev.psd() {
                Vec::new()
            } else if o.simulated {
                dropped.to_vec()
            } else {
                census.iter().chain(&dropped).cloned().collect()
            };
            let label = format!("{}: page {number}", o.label);
            let size = page_size(plan, &source.keys, doc, number, &label)?;
            let options = Options {
                pages: Some(vec![number]),
                ppi: plan.ppi,
                resolution: plan.resolution,
                media: plan.media,
                downscale,
                device_link: device_link.clone(),
                page_box: size.page_box,
                composite: !dev.psd() && dev != Dev::Tiffsep1,
                annotations: cond::annotations(&source.keys),
                layers: cond::layers(&source.keys),
                draft: plan.draft,
                viewer_appearances: stepped.viewer_appearances(plan.draft),
                bpc,
                keep_black,
                keys: keys.clone(),
                unavailable,
                profiles: sets.of(number)?,
                compression,
                plates: dev.plates() || dev.psd(),
                composite_format: match dev {
                    Dev::Tiffsep
                    | Dev::Tiff32nc
                    | Dev::Tiff64nc
                    | Dev::Tiffscaled32
                    | Dev::Tiffsep1
                    | Dev::Tiffscaled4 => CompositeFormat::Tiff,
                    Dev::Jpegcmyk => CompositeFormat::Jpeg,
                    _ => CompositeFormat::Pam,
                },
                format: if dev.psd() { Format::Psd } else { Format::Tiff },
                bits,
                quality,
                icc: !matches!(
                    dev,
                    Dev::Tiffsep | Dev::Tiffsep1 | Dev::Pamcmyk32 | Dev::Inkcov | Dev::InkCov
                ),
                onebit: onebit.clone(),
                // `PageOffset`: the page translated on `media`.
                translate: plan.translate,
                image_filter: super::keys::image_filter(&plan.switches),
                leftover: leftover(doc, drawing, number).into_iter().collect(),
                ..Options::default()
            };
            let separate = match doc.page(number as usize) {
                Some(Ok(page)) => separate(plan, &page, &size)?,
                // The call gives the error of the page.
                _ => Separate::default(),
            };
            let mut done = match output {
                Output::File(t) if dev.disk(output) => {
                    let (dir, file) = split(&t.name(n));
                    let kind = sink_kind(&dir.join(&file));
                    let disk = Disk { dir, files, kind };
                    let sink: &dyn OutputSink = match joined {
                        Some(joined) => joined,
                        None => &disk,
                    };
                    let names = GsNames::new(file, &census);
                    separate
                        .run_named(doc, &options, &names, sink, resources.clone())
                        .map_err(|e| api(e, &o.label))?
                }
                _ => {
                    let sink = MemorySink::new();
                    let done = separate
                        .run_named(doc, &options, &Prefix("p"), &sink, resources.clone())
                        .map_err(|e| api(e, &o.label))?;
                    let ext = match dev {
                        Dev::Jpegcmyk => "jpg",
                        Dev::Psdcmyk | Dev::Psdcmyk16 => "psd",
                        _ => "pam",
                    };
                    let pam = sink.take(&format!("p{number}.{ext}")).ok_or_else(|| {
                        CliError::new("internal.encode", format!("{label}: no composite"))
                    })?;
                    match dev {
                        Dev::Pamcmyk32 | Dev::Jpegcmyk | Dev::Psdcmyk | Dev::Psdcmyk16 => {
                            emit(output, n, &pam, &mut stream, files)?
                        }
                        _ => {
                            let line = coverage(&pam, dev == Dev::InkCov)?;
                            match output {
                                Output::File(t) if t.number.is_some() => {
                                    files.put(&t.name(n), line.as_bytes())?;
                                }
                                _ => text.push_str(&line),
                            }
                        }
                    }
                    done
                }
            };
            // A call a page gives the warnings of the document each time: one line of each for the
            // input, as on the devices that open it once.
            if at > 0 {
                let of_file = |code: &str, text: &str| {
                    (doc.warnings().iter()).any(|w| w.code == code && w.text == text)
                };
                done.warnings.retain(|(code, text)| !of_file(code, text));
            }
            stepped.warnings(report, done.warnings);
            // One page per call: its set is the first page's of the data.
            if let Some(page) = done.data.pages.first() {
                super::omitted::records(report, (index, &o.label, number), &page.omitted)?;
            }
        }
    }
    // Without `%d` — everything in a row into one file or into stdout (R7).
    let tail: Vec<u8> = if text.is_empty() {
        stream
    } else {
        text.into_bytes()
    };
    if n > 0 && !dev.disk(output) {
        match output {
            Output::Stdout => report.data = tail,
            Output::File(t) if t.number.is_none() => files.put(&t.name(1), &tail)?,
            Output::File(_) => {}
        }
    }
    Ok(())
}

/// Page image: with `%d` its own file, otherwise into the shared stream.
pub(super) fn emit(
    output: &Output,
    n: u32,
    image: &[u8],
    stream: &mut Vec<u8>,
    files: &Files,
) -> Result<(), CliError> {
    match output {
        Output::File(t) if t.number.is_some() => files.put(&t.name(n), image),
        _ => {
            stream.extend_from_slice(image);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse, plan};
    use super::*;

    fn plan_of(args: &[&str]) -> Result<Plan, crate::CliError> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let mut read = |_: &str| -> Result<String, String> { Err("no @-files".into()) };
        let items = parse::parse(&args, &mut read)?;
        plan::plan(&items, None)
    }

    /// `--limit`: each name reaches its own field and no other, the last one of a repeated name
    /// applies, and after the first input the switch does not, as `--memory`.
    #[test]
    fn limit_switch_sets_its_field() {
        let with = |extra: &[&str]| {
            let mut args = vec!["-sDEVICE=tiffsep", "-o", "out_1.tif"];
            args.extend_from_slice(extra);
            set_limits(&plan_of(&args).expect("plan"))
        };
        let none = ifpdf_render::SetLimits::default();
        assert_eq!(with(&[]), none);
        assert_eq!(
            with(&[
                "--limit=work=1",
                "--limit=pixels=2",
                "--limit=image_work=3",
                "--limit=shade_pieces=4",
                "--limit=pixels=5",
            ]),
            ifpdf_render::SetLimits {
                work: Some(1),
                pixels: Some(5),
                image_work: Some(3),
                shade_pieces: Some(4),
            }
        );
        assert_eq!(with(&["in.pdf", "--limit=pixels=5"]), none);
    }

    /// Without the switch — `Resources::for_machine`; `--memory=4GiB` — memory 4 GiB, threads as
    /// before, a repeat — the last one; `-dNumRenderingThreads` — threads only; a wrong size — a
    /// refusal. After the first input the switch is not applied, as a device switch (neither an
    /// input switch, `--repair` nor an own `-dif…` switch): a `switch.ignored` warning, machine
    /// resources. Rollback O5 (the switch does not reach `resources()`, or without it not
    /// `for_machine`) — red.
    #[test]
    fn memory_switch_sets_memory_only() {
        let (cores, physical) = (8usize, Some(16u64 << 30));
        let (machine, _) = Resources::for_machine(cores, physical);
        let with = |extra: &[&str]| {
            let mut args = vec!["-sDEVICE=tiffsep", "-o", "out_1.tif"];
            args.extend_from_slice(extra);
            resources_on(&plan_of(&args).expect("plan"), cores, physical)
        };
        assert_eq!(with(&[]), machine);
        let four = Resources {
            memory: 4 << 30,
            ..machine.clone()
        };
        assert_ne!(four, machine);
        assert_eq!(with(&["--memory=4GiB"]), four);
        assert_eq!(with(&["--memory=1GiB", "--memory=4GiB"]), four);
        let threads = Resources {
            threads: 3,
            ..machine.clone()
        };
        assert_ne!(threads, machine);
        assert_eq!(with(&["-dNumRenderingThreads=3"]), threads);
        assert_eq!(
            with(&["-dNumRenderingThreads=3", "--memory=4GiB"]),
            Resources {
                threads: 3,
                memory: 4 << 30,
                ..Resources::default()
            }
        );
        for wrong in ["--memory=4XB", "--memory"] {
            let args = ["-sDEVICE=tiffsep", "-o", "out_1.tif", wrong];
            let Err(error) = plan_of(&args) else {
                panic!("{wrong}: the plan is without a refusal");
            };
            assert_eq!(error.code, "switch.value", "{wrong}");
        }
        let after = [
            "-sDEVICE=tiffsep",
            "-o",
            "out_1.tif",
            "in_1.pdf",
            "--memory=4GiB",
        ];
        let after = plan_of(&after).expect("plan");
        assert!(
            after
                .warnings
                .iter()
                .any(|w| w.contains("switch.ignored: --memory=4GiB")),
            "after the input: {:?}",
            after.warnings
        );
        assert_eq!(resources_on(&after, cores, physical), machine);
    }
}
