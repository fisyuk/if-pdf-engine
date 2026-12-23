//! Per-line results of a run with resuming after an interruption: each finished task 'page ×
//! resolution' is appended as a JSON line to `progress.jsonl` of the report directory; a run with
//! `--resume` and the same `--out` takes the finished lines and does not repeat their tasks. The
//! first line is the run header (command, side, recipes): a foreign header is an error, not a
//! mixed report. A line that could not be read (cut off by a write) counts as not done.
//!
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};

use crate::aa::{SignGroup, SignTest};
use crate::arbiter::Decision;
use crate::classes::{Group, Marks, Presence, Region, UnitResult, UnitResults, Verdict};
use crate::report::Window;
use crate::run::{DpiResult, FrameNote, Outcome, Times};
use crate::side::{Refusal, RefusalKind};
use crate::smooth::{SmoothStats, Source};
use crate::{Bits, Error, Frame, hex, inks, parse_sha256};

/// File format: `2` — a header with the limits of the run, a line with `gate`, `side_bands` and
/// `plates_single` (rebase risk 2).
pub const FORMAT: &str = "gsref-progress-2";
/// File name in the report directory.
pub const FILE: &str = "progress.jsonl";

/// Codes of 'no reference' (`Outcome::NoReference`) — a line returns a `&'static str` by them.
const NO_REFERENCE: [&str; 14] = [
    "input.changed",
    "gs.error",
    "gs.exit",
    "gs.nopage",
    "gs.inks",
    "gs.spots",
    "gs.timeout",
    "gs.signal",
    "gs.unreadable",
    "gs.fontmap",
    "gs.cidfont",
    "gs.memory",
    "stand.limit",
    "stand.spool",
];

/// Reasons why a twin is not accepted (`DpiResult::twin_refusal`): the codes of 'no reference'
/// and `gs.bands`.
const TWIN_REFUSAL: [&str; 1] = ["gs.bands"];

/// Codes of a comparison refusal (`UnitResults::refusal`).
const COMPARE_REFUSAL: [&str; 3] = ["side.bits", "side.format", "side.kind"];

type Key = (usize, u32, u32, [u8; 32]);

/// Finished tasks and the results file.
pub struct Progress {
    done: HashMap<Key, DpiResult>,
    file: Mutex<File>,
}

impl Progress {
    /// Open `<dir>/progress.jsonl`: with `resume` — read the finished lines (the header must match
    /// `header`), otherwise — start the file with the header.
    pub fn open(dir: &Path, header: &Value, resume: bool) -> Result<Self, Error> {
        let path = dir.join(FILE);
        let fail = |e: std::io::Error| Error::new("report", format!("{}: {e}", path.display()));
        let head = serde_json::to_string(header).unwrap_or_default();
        let mut done = HashMap::new();
        let existing = resume.then(|| fs::read_to_string(&path).ok()).flatten();
        let file = match existing {
            Some(text) => {
                let mut lines = text.lines();
                if lines.next() != Some(head.as_str()) {
                    return Err(Error::new(
                        "args",
                        format!("{}: totals of another run", path.display()),
                    ));
                }
                for line in lines {
                    if let Some((key, result)) = serde_json::from_str::<Value>(line)
                        .ok()
                        .as_ref()
                        .and_then(read_line)
                    {
                        done.insert(key, result);
                    }
                }
                // A cut-off last line: the next write starts on a new line.
                let mut file = OpenOptions::new().append(true).open(&path).map_err(fail)?;
                if !text.is_empty() && !text.ends_with('\n') {
                    file.write_all(b"\n").map_err(fail)?;
                }
                file
            }
            None => {
                let mut file = File::create(&path).map_err(fail)?;
                writeln!(file, "{head}").map_err(fail)?;
                file
            }
        };
        Ok(Self {
            done,
            file: Mutex::new(file),
        })
    }

    /// Finished tasks.
    pub fn len(&self) -> usize {
        self.done.len()
    }

    pub fn is_empty(&self) -> bool {
        self.done.is_empty()
    }

    /// Result of a finished task: the list line, the page, the resolution, the sha256 of the input.
    pub fn done(&self, line: usize, page: u32, dpi: u32, sha: &[u8; 32]) -> Option<DpiResult> {
        self.done.get(&(line, page, dpi, *sha)).cloned()
    }

    /// Append the result of a task as a line.
    pub fn record(
        &self,
        line: usize,
        page: u32,
        sha: &[u8; 32],
        result: &DpiResult,
    ) -> Result<(), Error> {
        let value = json!({
            "line": line,
            "page": page,
            "sha256": hex(sha),
            "result": dpi_value(result),
        });
        let mut text = serde_json::to_string(&value).unwrap_or_default();
        text.push('\n');
        let mut file = self
            .file
            .lock()
            .map_err(|_| Error::new("report", "the totals file is unavailable"))?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.flush())
            .map_err(|e| Error::new("report", format!("{FILE}: {e}")))
    }
}

fn read_line(value: &Value) -> Option<(Key, DpiResult)> {
    let line = usize::try_from(value.get("line")?.as_u64()?).ok()?;
    let page = u32::try_from(value.get("page")?.as_u64()?).ok()?;
    let sha = parse_sha256(value.get("sha256")?.as_str()?)?;
    let result = dpi_from(value.get("result")?)?;
    Some(((line, page, result.dpi, sha), result))
}

// ---------- write ----------

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

fn samples_hex(values: &[u16]) -> String {
    let mut out = String::with_capacity(values.len() * 4);
    for v in values {
        out.push_str(&format!("{v:04x}"));
    }
    out
}

/// Task result line: everything that `report.json`, `report.md` and the excerpts need.
pub fn dpi_value(r: &DpiResult) -> Value {
    let outcome = match &r.outcome {
        Outcome::Built { size, bits, planes } => json!({
            "built": {
                "size": [size.0, size.1],
                "bits": bits.depth(),
                "planes": planes.iter().map(|(n, h)| [inks::encode(n), hex(h)]).collect::<Vec<_>>(),
            }
        }),
        Outcome::Compared(results) => json!({ "compared": results_value(results) }),
        Outcome::NoReference(code) => json!({ "no_reference": code }),
        Outcome::Banded => json!({ "banded": true }),
        Outcome::Refused(refusal) => json!({
            "refused": {
                "kind": match refusal.kind {
                    RefusalKind::NotReady => "not_ready",
                    RefusalKind::Failed => "failed",
                },
                "reason": refusal.reason,
                "detail": refusal.detail,
            }
        }),
    };
    json!({
        "dpi": r.dpi,
        "key": r.key,
        "outcome": outcome,
        "complaint": r.complaint,
        "windows": r.windows.iter().map(|w| json!({
            "unit": w.unit,
            "k": w.k,
            "width": w.width,
            "height": w.height,
            "bits": w.bits.depth(),
            "rgb": w.rgb,
            "cmyk": w.cmyk,
            "side": w.side.iter().map(|c| samples_hex(c)).collect::<Vec<_>>(),
            "reference": w.reference.iter().map(|c| samples_hex(c)).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "times": [
            nanos(r.times.reference),
            nanos(r.times.side),
            nanos(r.times.compare),
            r.times.gs_rss,
            r.times.side_rss,
        ],
        "by_standard": r.by_standard,
        "gs_mode": r.gs_mode.map(Verdict::code),
        "gate": r.gate,
        "twin": r.twin.map(Verdict::code),
        "twin_cid": r.twin_cid,
        "twin_symbol": r.twin_symbol,
        "twin_refusal": r.twin_refusal,
        "substituted": r.substituted,
        "cid_fonts": r.cid_fonts,
        "symbol_fonts": r.symbol_fonts,
        "frame": r.frame.map(|f| json!({
            "reference": f.reference.name(),
            "over_budget": f.over_budget,
            "arbiter": f.arbiter.map(Decision::code),
            "single_incomplete": f.single_incomplete,
            "side_bands": f.side_bands.map(Verdict::code),
            "plates_single": f.plates_single,
        })),
    })
}

fn results_value(r: &UnitResults) -> Value {
    json!({
        "refusal": r.refusal,
        "side_size": [r.side_size.0, r.side_size.1],
        "ref_size": [r.ref_size.0, r.ref_size.1],
        "width": r.width,
        "height": r.height,
        "size_equal": r.size_equal,
        "plates_equal": r.plates_equal,
        "units": r.units.iter().map(unit_value).collect::<Vec<_>>(),
    })
}

fn unit_value(u: &UnitResult) -> Value {
    let hashes = |list: &[[u8; 32]]| list.iter().map(|h| hex(h)).collect::<Vec<_>>();
    json!({
        "name": inks::encode(&u.name),
        "presence": match u.presence {
            Presence::Both => "both",
            Presence::SideOnly => "side_only",
            Presence::ReferenceOnly => "reference_only",
        },
        "counts": [
            u.n, u.diff, u.rounding, u.shift, u.shift_plus, u.shift_minus,
            u.real, u.real_comps, u.real_big, u64::from(u.real_maxd), u.ink_ours, u.ink_ref,
        ],
        "page_bias": u.page_bias,
        "groups": u.biased_groups.iter().map(|g| [g.size, g.plus, g.minus]).collect::<Vec<_>>(),
        "marks": {
            "systematic_rounding": u.marks.systematic_rounding,
            "scattered_bias": u.marks.scattered_bias,
            "ink": u.marks.ink,
            "wide16": u.marks.wide16,
            "aa_sign": u.marks.aa_sign.as_ref().map(|s| json!({
                "plus": s.plus,
                "minus": s.minus,
                "whole_fails": s.whole_fails,
                "groups": s.groups,
                "failed": s.failed,
                "first_failed": s.first_failed.iter()
                    .map(|g| [u64::from(g.x0), u64::from(g.y0), u64::from(g.x1), u64::from(g.y1), g.plus, g.minus])
                    .collect::<Vec<_>>(),
            })),
        },
        "regions": u.regions.iter().map(|r| json!([r.bbox, r.area, r.max_delta, r.ink_delta])).collect::<Vec<_>>(),
        "hash_side": hashes(&u.hash_side),
        "hash_ref": hashes(&u.hash_ref),
        "smooth": u.smooth.iter().map(|s| json!({
            "source": s.source.code(),
            "numbers": [
                u64::from(s.threshold), s.mask, s.smooth, s.above, s.spots, s.spot_max,
                s.edge_shift, s.edge_smooth, s.edge_crack, u64::from(s.max_delta), s.at_max,
            ],
            "over": s.over,
            "histogram": s.histogram.iter().map(|(d, n)| [u64::from(*d), *n]).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

// ---------- read ----------

fn num(v: &Value) -> Option<u64> {
    v.as_u64()
}

fn u32_of(v: &Value) -> Option<u32> {
    u32::try_from(v.as_u64()?).ok()
}

fn pair(v: &Value) -> Option<(u32, u32)> {
    let a = v.as_array()?;
    Some((u32_of(a.first()?)?, u32_of(a.get(1)?)?))
}

fn bits_of(v: &Value) -> Option<Bits> {
    match v.as_u64()? {
        8 => Some(Bits::Eight),
        16 => Some(Bits::Sixteen),
        _ => None,
    }
}

fn numbers<const N: usize>(v: &Value) -> Option<[u64; N]> {
    let list = v.as_array()?;
    if list.len() != N {
        return None;
    }
    let mut out = [0u64; N];
    for (slot, item) in out.iter_mut().zip(list) {
        *slot = item.as_u64()?;
    }
    Some(out)
}

fn hashes(v: &Value) -> Option<Vec<[u8; 32]>> {
    v.as_array()?
        .iter()
        .map(|h| parse_sha256(h.as_str()?))
        .collect()
}

fn samples_from(text: &str) -> Option<Vec<u16>> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    text.as_bytes()
        .chunks(4)
        .map(|c| u16::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect()
}

fn verdict_of(v: &Value) -> Option<Option<Verdict>> {
    match v {
        Value::Null => Some(None),
        other => Verdict::parse(other.as_str()?).map(Some),
    }
}

fn static_code(list: &[&'static str], text: &str) -> Option<&'static str> {
    list.iter().copied().find(|c| *c == text)
}

/// Result of a task from the line [`dpi_value`].
pub fn dpi_from(v: &Value) -> Option<DpiResult> {
    let outcome = v.get("outcome")?;
    let outcome = if let Some(b) = outcome.get("built") {
        Outcome::Built {
            size: pair(b.get("size")?)?,
            bits: bits_of(b.get("bits")?)?,
            planes: b
                .get("planes")?
                .as_array()?
                .iter()
                .map(|p| {
                    let p = p.as_array()?;
                    Some((
                        inks::decode(p.first()?.as_str()?.as_bytes()),
                        parse_sha256(p.get(1)?.as_str()?)?,
                    ))
                })
                .collect::<Option<_>>()?,
        }
    } else if let Some(c) = outcome.get("compared") {
        Outcome::Compared(results_from(c)?)
    } else if let Some(code) = outcome.get("no_reference") {
        Outcome::NoReference(static_code(&NO_REFERENCE, code.as_str()?)?)
    } else if outcome.get("banded").is_some() {
        Outcome::Banded
    } else {
        let r = outcome.get("refused")?;
        Outcome::Refused(Refusal {
            kind: match r.get("kind")?.as_str()? {
                "not_ready" => RefusalKind::NotReady,
                "failed" => RefusalKind::Failed,
                _ => return None,
            },
            reason: r.get("reason")?.as_str()?.to_string(),
            detail: r.get("detail")?.as_str()?.to_string(),
        })
    };
    let windows = v
        .get("windows")?
        .as_array()?
        .iter()
        .map(|w| {
            let channels = |key: &str| -> Option<Vec<Vec<u16>>> {
                w.get(key)?
                    .as_array()?
                    .iter()
                    .map(|c| samples_from(c.as_str()?))
                    .collect()
            };
            Some(Window {
                unit: usize::try_from(num(w.get("unit")?)?).ok()?,
                k: usize::try_from(num(w.get("k")?)?).ok()?,
                width: u32_of(w.get("width")?)?,
                height: u32_of(w.get("height")?)?,
                bits: bits_of(w.get("bits")?)?,
                rgb: w.get("rgb")?.as_bool()?,
                cmyk: w.get("cmyk")?.as_bool()?,
                side: channels("side")?,
                reference: channels("reference")?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let [reference, side, compare, gs_rss, side_rss] = numbers::<5>(v.get("times")?)?;
    let frame = match v.get("frame")? {
        Value::Null => None,
        f => Some(FrameNote {
            reference: match f.get("reference")?.as_str()? {
                "single" => Frame::Single,
                "bands" => Frame::Bands,
                _ => return None,
            },
            over_budget: f.get("over_budget")?.as_bool()?,
            arbiter: match f.get("arbiter")? {
                Value::Null => None,
                a => Some(Decision::parse(a.as_str()?)?),
            },
            single_incomplete: f.get("single_incomplete")?.as_bool()?,
            side_bands: verdict_of(f.get("side_bands")?)?,
            plates_single: u32::try_from(f.get("plates_single")?.as_u64()?).ok()?,
        }),
    };
    Some(DpiResult {
        dpi: u32_of(v.get("dpi")?)?,
        key: v.get("key")?.as_str()?.to_string(),
        outcome,
        complaint: match v.get("complaint")? {
            Value::Null => None,
            c => Some(c.as_bool()?),
        },
        windows,
        times: Times {
            reference: Duration::from_nanos(reference),
            side: Duration::from_nanos(side),
            compare: Duration::from_nanos(compare),
            gs_rss,
            side_rss,
        },
        by_standard: num(v.get("by_standard")?)?,
        gs_mode: verdict_of(v.get("gs_mode")?)?,
        gate: v
            .get("gate")?
            .as_array()?
            .iter()
            .map(|g| g.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()?,
        twin: verdict_of(v.get("twin")?)?,
        // The lines of the earlier stand do not have them — default.
        twin_cid: match v.get("twin_cid") {
            None => false,
            Some(b) => b.as_bool()?,
        },
        // The lines of the earlier stand do not have them — default.
        twin_symbol: match v.get("twin_symbol") {
            None => false,
            Some(b) => b.as_bool()?,
        },
        twin_refusal: match v.get("twin_refusal") {
            None | Some(Value::Null) => None,
            Some(code) => {
                let code = code.as_str()?;
                Some(
                    static_code(&NO_REFERENCE, code)
                        .or_else(|| static_code(&TWIN_REFUSAL, code))?,
                )
            }
        },
        substituted: match v.get("substituted") {
            None => 0,
            Some(s) => num(s)?,
        },
        cid_fonts: match v.get("cid_fonts") {
            None => Vec::new(),
            Some(names) => names
                .as_array()?
                .iter()
                .map(|n| n.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()?,
        },
        symbol_fonts: match v.get("symbol_fonts") {
            None => Vec::new(),
            Some(names) => names
                .as_array()?
                .iter()
                .map(|n| n.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()?,
        },
        frame,
    })
}

fn results_from(v: &Value) -> Option<UnitResults> {
    Some(UnitResults {
        refusal: match v.get("refusal")? {
            Value::Null => None,
            r => Some(static_code(&COMPARE_REFUSAL, r.as_str()?)?),
        },
        side_size: pair(v.get("side_size")?)?,
        ref_size: pair(v.get("ref_size")?)?,
        width: u32_of(v.get("width")?)?,
        height: u32_of(v.get("height")?)?,
        size_equal: v.get("size_equal")?.as_bool()?,
        plates_equal: v.get("plates_equal")?.as_bool()?,
        units: v
            .get("units")?
            .as_array()?
            .iter()
            .map(unit_from)
            .collect::<Option<_>>()?,
    })
}

fn unit_from(v: &Value) -> Option<UnitResult> {
    let [
        n,
        diff,
        rounding,
        shift,
        shift_plus,
        shift_minus,
        real,
        real_comps,
        real_big,
        maxd,
        ink_ours,
        ink_ref,
    ] = numbers::<12>(v.get("counts")?)?;
    let marks = v.get("marks")?;
    let aa_sign = match marks.get("aa_sign")? {
        Value::Null => None,
        s => Some(SignTest {
            plus: num(s.get("plus")?)?,
            minus: num(s.get("minus")?)?,
            whole_fails: s.get("whole_fails")?.as_bool()?,
            groups: num(s.get("groups")?)?,
            failed: num(s.get("failed")?)?,
            first_failed: s
                .get("first_failed")?
                .as_array()?
                .iter()
                .map(|g| {
                    let [x0, y0, x1, y1, plus, minus] = numbers::<6>(g)?;
                    Some(SignGroup {
                        x0: u32::try_from(x0).ok()?,
                        y0: u32::try_from(y0).ok()?,
                        x1: u32::try_from(x1).ok()?,
                        y1: u32::try_from(y1).ok()?,
                        plus,
                        minus,
                    })
                })
                .collect::<Option<_>>()?,
        }),
    };
    let to_usize = |x: u64| usize::try_from(x).ok();
    Some(UnitResult {
        name: inks::decode(v.get("name")?.as_str()?.as_bytes()),
        presence: match v.get("presence")?.as_str()? {
            "both" => Presence::Both,
            "side_only" => Presence::SideOnly,
            "reference_only" => Presence::ReferenceOnly,
            _ => return None,
        },
        n,
        diff,
        rounding,
        shift,
        shift_plus,
        shift_minus,
        page_bias: v.get("page_bias")?.as_bool()?,
        biased_groups: v
            .get("groups")?
            .as_array()?
            .iter()
            .map(|g| {
                let [size, plus, minus] = numbers::<3>(g)?;
                Some(Group {
                    size: to_usize(size)?,
                    plus: to_usize(plus)?,
                    minus: to_usize(minus)?,
                })
            })
            .collect::<Option<_>>()?,
        real,
        real_comps,
        real_big,
        real_maxd: u32::try_from(maxd).ok()?,
        ink_ours,
        ink_ref,
        marks: Marks {
            systematic_rounding: to_usize(num(marks.get("systematic_rounding")?)?)?,
            scattered_bias: to_usize(num(marks.get("scattered_bias")?)?)?,
            ink: marks.get("ink")?.as_bool()?,
            wide16: match marks.get("wide16")? {
                Value::Null => None,
                w => Some(w.as_u64()?),
            },
            aa_sign,
        },
        regions: v
            .get("regions")?
            .as_array()?
            .iter()
            .map(|r| {
                let r = r.as_array()?;
                let bbox = r.first()?.as_array()?;
                let corner = |k: usize| u32_of(bbox.get(k)?);
                Some(Region {
                    bbox: [corner(0)?, corner(1)?, corner(2)?, corner(3)?],
                    area: to_usize(r.get(1)?.as_u64()?)?,
                    max_delta: u32_of(r.get(2)?)?,
                    ink_delta: r.get(3)?.as_i64()?,
                })
            })
            .collect::<Option<_>>()?,
        hash_side: hashes(v.get("hash_side")?)?,
        hash_ref: hashes(v.get("hash_ref")?)?,
        smooth: v
            .get("smooth")?
            .as_array()?
            .iter()
            .map(|s| {
                let [
                    threshold,
                    mask,
                    smooth,
                    above,
                    spots,
                    spot_max,
                    edge_shift,
                    edge_smooth,
                    edge_crack,
                    max_delta,
                    at_max,
                ] = numbers::<11>(s.get("numbers")?)?;
                let source = match s.get("source")?.as_str()? {
                    "shade" => Source::Shade,
                    "patch" => Source::Patch,
                    "interpolate" => Source::Interpolate,
                    _ => return None,
                };
                let histogram: BTreeMap<u32, u64> = s
                    .get("histogram")?
                    .as_array()?
                    .iter()
                    .map(|p| {
                        let [d, n] = numbers::<2>(p)?;
                        Some((u32::try_from(d).ok()?, n))
                    })
                    .collect::<Option<_>>()?;
                Some(SmoothStats {
                    source,
                    threshold: u32::try_from(threshold).ok()?,
                    mask,
                    smooth,
                    above,
                    over: s.get("over")?.as_bool()?,
                    spots,
                    spot_max,
                    edge_shift,
                    edge_smooth,
                    edge_crack,
                    max_delta: u32::try_from(max_delta).ok()?,
                    at_max,
                    histogram,
                })
            })
            .collect::<Option<_>>()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Plane, Rendered, Samples, Thresholds};

    fn raster(values: Vec<u8>, w: u32) -> Rendered {
        Rendered {
            width: w,
            height: values.len() as u32 / w,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Cyan \"x\"".to_vec(),
                ink: Samples::U8(values),
            }],
            rgb: None,
            composite: None,
        }
    }

    fn rgb(mid: u8) -> Rendered {
        let channel = |name: &[u8]| Plane {
            name: name.to_vec(),
            ink: Samples::U8((0..4).flat_map(|_| [0, mid, 255]).collect()),
        };
        Rendered {
            width: 3,
            height: 4,
            bits: Bits::Eight,
            plates: Vec::new(),
            rgb: Some(vec![channel(b"R"), channel(b"G"), channel(b"B")]),
            composite: None,
        }
    }

    fn result(outcome: Outcome, windows: Vec<Window>) -> DpiResult {
        DpiResult {
            dpi: 600,
            key: "k".into(),
            outcome,
            complaint: Some(true),
            windows,
            times: Times {
                reference: Duration::from_nanos(7),
                side: Duration::from_millis(3),
                compare: Duration::from_secs(2),
                gs_rss: 9,
                side_rss: 10,
            },
            by_standard: 2,
            gs_mode: Some(Verdict::Tolerance),
            gate: vec!["stroke".into(), "pattern \"b\"".into()],
            twin: None,
            twin_cid: true,
            twin_symbol: true,
            twin_refusal: Some("gs.cidfont"),
            substituted: 3,
            cid_fonts: vec!["SimHei".into(), "Gulim".into()],
            symbol_fonts: vec!["Symbol".into(), "ZapfDingbats".into()],
            frame: Some(FrameNote {
                reference: Frame::Bands,
                over_budget: false,
                arbiter: Some(Decision::Unexplained),
                single_incomplete: true,
                side_bands: Some(Verdict::Tolerance),
                plates_single: 3,
            }),
        }
    }

    /// The result line is read into the same result: the 'real' regions and excerpts, the 'smooth
    /// colour' mask, the anti-aliasing sign test, the side refusal, 'no reference'.
    #[test]
    fn line_round_trip() {
        let t = Thresholds::default();
        let w = 16;
        let reference: Vec<u8> = (0..w * w)
            .map(|i| if i % 5 == 0 { 0 } else { 100 })
            .collect();
        let mut side = reference.clone();
        for v in side.iter_mut().skip(40).take(30) {
            *v = 250;
        }
        let (a, b) = (raster(side, w as u32), raster(reference, w as u32));
        let mut smooth = crate::Smooth::new(w as u32, w as u32);
        for x in 0..4 {
            smooth.set(x, 3, Some(Source::Shade));
        }
        let compared = crate::smooth::compare_smooth(&a, &b, Some(&smooth), &t);
        assert!(compared.units[0].real > 0 && !compared.units[0].smooth.is_empty());
        let windows = crate::report::windows(&a, &b, &compared);
        assert!(!windows.is_empty());
        let aa = crate::aa::compare_aa_units(&rgb(160), &rgb(128), &crate::AaThresholds::default());
        assert!(aa.units[0].marks.aa_sign.is_some());
        let cases = [
            result(Outcome::Compared(compared), windows),
            result(Outcome::Compared(aa), Vec::new()),
            result(Outcome::NoReference("gs.memory"), Vec::new()),
            result(
                Outcome::Refused(Refusal {
                    kind: RefusalKind::NotReady,
                    reason: "kept: x".into(),
                    detail: String::new(),
                }),
                Vec::new(),
            ),
            result(
                Outcome::Built {
                    size: (2, 3),
                    bits: Bits::Sixteen,
                    planes: vec![(b"Die".to_vec(), [5; 32])],
                },
                Vec::new(),
            ),
        ];
        for case in cases {
            let text = serde_json::to_string(&dpi_value(&case)).unwrap();
            let back = dpi_from(&serde_json::from_str(&text).unwrap());
            assert_eq!(back.as_ref(), Some(&case), "{text}");
        }
        assert_eq!(dpi_from(&json!({"dpi": 1})), None);
    }

    /// A `stand.spool` line reads back, as a twin refusal too, so `--resume` keeps the
    /// outcome.
    #[test]
    fn stand_spool_round_trip() {
        let mut twin = result(Outcome::NoReference("gs.memory"), Vec::new());
        twin.twin_refusal = Some("stand.spool");
        for case in [
            result(Outcome::NoReference("stand.spool"), Vec::new()),
            twin,
        ] {
            let text = serde_json::to_string(&dpi_value(&case)).unwrap();
            let back = dpi_from(&serde_json::from_str(&text).unwrap());
            assert_eq!(back.as_ref(), Some(&case), "{text}");
        }
    }

    //
    //
    #[test]
    fn line_without_symbol_fields() {
        let case = result(Outcome::NoReference("gs.memory"), Vec::new());
        let mut value = dpi_value(&case);
        let object = value.as_object_mut().unwrap();
        assert!(object.remove("twin_symbol").is_some());
        assert!(object.remove("symbol_fonts").is_some());
        let back = dpi_from(&value).unwrap();
        assert!(!back.twin_symbol && back.symbol_fonts.is_empty(), "{value}");
        let expected = DpiResult {
            twin_symbol: false,
            symbol_fonts: Vec::new(),
            ..case
        };
        assert_eq!(back, expected);
    }
}
