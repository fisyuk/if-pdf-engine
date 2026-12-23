//! Fixtures of gs 10.08.0 output for downsampling and compression.
//!
//! Run — on a Mac with the reference gs (the `gsref` manifest, `GS_VERSION` 10.08.0): `cargo run -p
//! ifpdf-image --example gs_fixtures -- [folder]`, the default folder is
//! `crates/ifpdf-image/tests/fixtures/downsample`. gs is only an external program: the input is its
//! own synthetics ([`synth::input`]), the output is parsed by `ifpdf-model`, `ifpdf-content` and
//! `ifpdf-image`.
//!
//! A fixture file is the header lines `# …` (gs version, command, case, sha256 of the input
//! samples, the output), an empty line, then the data: the output samples as lines (Flate forced)
//! or gs's DCT stream. `auto.txt` — gs's filter choice without keys, `auto_low.txt` — for gray of 2
//! and 4 bits with ×2 downsampling and `-dGrayImageDepth=8`. The module [`synth`] is included by
//! the tests (`tests/gs_fixtures.rs`).

pub mod synth {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use ifpdf_content::{Flow, Image, Interpreter, Options, Paint, PaintKind, Sink, Src};
    use ifpdf_image::{Layout, Limits};
    use ifpdf_model::filter::Work;
    use ifpdf_model::{Bytes, Document, Limits as DocLimits};
    use sha2::{Digest, Sha256};

    /// gs keys of all runs.
    pub const BASE: [&str; 12] = [
        "-q",
        "-dNOPAUSE",
        "-dBATCH",
        "-dSAFER",
        "-sDEVICE=pdfwrite",
        "-dCompressPages=false",
        "-dWriteObjStms=false",
        "-dWriteXRefStm=false",
        "-dOmitInfoDate",
        "-dOmitID",
        "-dOmitXMP",
        "-dMaxInlineImageSize=0",
    ];

    /// The input space.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Space {
        Gray,
        Rgb,
        Cmyk,
        /// `[/Lab << /WhitePoint [0.9505 1 1.089] >>]`, `/Range` by default.
        Lab,
    }

    impl Space {
        pub fn components(self) -> u8 {
            match self {
                Space::Gray => 1,
                Space::Rgb | Space::Lab => 3,
                Space::Cmyk => 4,
            }
        }
        pub fn name(self) -> &'static str {
            match self {
                Space::Gray => "/DeviceGray",
                Space::Rgb => "/DeviceRGB",
                Space::Cmyk => "/DeviceCMYK",
                Space::Lab => "[/Lab << /WhitePoint [0.9505 1 1.089] >>]",
            }
        }
        /// The gs key class.
        pub fn class(self) -> &'static str {
            match self {
                Space::Gray => "Gray",
                Space::Rgb | Space::Cmyk | Space::Lab => "Color",
            }
        }
    }

    /// A synthetic input: components in sequence, rows packed by `bits` bits (8 — a byte per
    /// sample).
    #[derive(Clone, Debug)]
    pub struct Input {
        pub name: String,
        pub width: u32,
        pub height: u32,
        pub space: Space,
        pub bits: u8,
        pub pixels: Vec<u8>,
    }

    impl Input {
        pub fn sha256(&self) -> String {
            hex(&Sha256::digest(&self.pixels))
        }
    }

    pub fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The libc `rand()` generator.
    struct Lcg(u32);

    impl Iterator for Lcg {
        type Item = u32;
        fn next(&mut self) -> Option<u32> {
            self.0 = (self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345)) & 0x7FFF_FFFF;
            Some(self.0 >> 16)
        }
    }

    fn clamp(v: i64) -> u8 {
        v.clamp(0, 255) as u8
    }

    /// Gray: a ramp along x with ±15 noise (`gray_noise` of the measurement script).
    fn gray_noise(w: u32, h: u32) -> Vec<u8> {
        let mut r = Lcg(3);
        let mut out = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                let noise = i64::from(r.next().unwrap_or(0) % 31) - 15;
                out.push(clamp(i64::from(x * 255 / w) + noise));
            }
        }
        out
    }

    /// Gray noise without a ramp, amplitude ±20.
    fn gray_flat_noise(w: u32, h: u32) -> Vec<u8> {
        let mut r = Lcg(5);
        (0..w * h)
            .map(|_| clamp(128 + i64::from(r.next().unwrap_or(0) % 41) - 20))
            .collect()
    }

    /// RGB 'photo': gradients with ±20 noise (`rgb_photo`).
    fn rgb_photo(w: u32, h: u32) -> Vec<u8> {
        let mut r = Lcg(7);
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                for base in [x * 255 / w, y * 255 / h, (x + y) * 127 / (w + h)] {
                    let noise = i64::from(r.next().unwrap_or(0) % 41) - 20;
                    out.push(clamp(i64::from(base) + noise));
                }
            }
        }
        out
    }

    /// RGB: four colours in blocks (`rgb_flat`).
    fn rgb_flat(w: u32, h: u32) -> Vec<u8> {
        let colors = [[255, 0, 0], [0, 128, 255], [255, 255, 255], [20, 20, 20]];
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let c = colors[((x * 4 / w + 2 * (y * 2 / h)) % 4) as usize];
                out.extend_from_slice(&c);
            }
        }
        out
    }

    /// RGB: gradients without noise (`rgb_grad`).
    fn rgb_grad(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                out.extend([x * 255 / w, y * 255 / h, (x + y) * 127 / (w + h)].map(|v| v as u8));
            }
        }
        out
    }

    //
    struct XorShift(u64);

    impl XorShift {
        fn new(seed: u64) -> XorShift {
            XorShift(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
        }
        fn below(&mut self, n: u64) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x % n
        }
    }

    /// `big` — 66…420 × 20…160, otherwise W·H·n < 10 000.
    ///
    ///
    fn mixed(seed: u64, big: bool) -> (u32, u32, Space, Vec<u8>) {
        let mut r = XorShift::new(seed);
        let space = match r.below(3) {
            0 => Space::Gray,
            1 => Space::Rgb,
            _ => Space::Cmyk,
        };
        let n = u64::from(space.components());
        let (w, h) = loop {
            let (w, h) = if big {
                (66 + r.below(355), 20 + r.below(141))
            } else {
                (65 + r.below(90), 8 + r.below(60))
            };
            if big || w * h * n < 10_000 {
                break (w as i64, h as i64);
            }
        };
        let kind = r.below(4);
        let amp = [0i64, 4, 8, 12, 16, 20, 30][r.below(7) as usize];
        let period = 4 + r.below(60) as i64;
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                for c in 0..n as i64 {
                    let base = match kind {
                        0 => (x * 255 / w + c * 40 + y) % 256,
                        1 => ((x / period + y / period + c) % 3) * 110,
                        2 => (x + c * 7) % period * 255 / period,
                        _ => 128 + ((x * 3 + y * 5 + c * 11) % period) * 4 - period * 2,
                    };
                    let noise = if amp == 0 {
                        0
                    } else {
                        r.below(2 * amp as u64 + 1) as i64 - amp
                    };
                    pixels.push(clamp(base + noise));
                }
            }
        }
        (w as u32, h as u32, space, pixels)
    }

    //
    //
    fn low(seed: u64) -> (u32, u32, u8, Vec<u8>) {
        let mut r = XorShift::new(seed);
        let bits: u8 = if seed.is_multiple_of(2) { 4 } else { 2 };
        let max = (1u32 << bits) - 1;
        let w = 130 + 2 * r.below(100) as u32;
        let h = 130 + 2 * r.below(60) as u32;
        let kind = r.below(3);
        let amp = r.below(4) as i64;
        let period = 3 + r.below(40) as u32;
        let row = (w as usize * usize::from(bits)).div_ceil(8);
        let mut data = vec![0u8; row * h as usize];
        for y in 0..h {
            for x in 0..w {
                let base = match kind {
                    0 => i64::from(x * max / w),
                    1 if (x / period + y / period).is_multiple_of(2) => 0,
                    1 => i64::from(max),
                    _ => i64::from(x % period * max / period),
                };
                let noise = if amp == 0 {
                    0
                } else {
                    r.below(2 * amp as u64 + 1) as i64 - amp
                };
                let v = (base + noise).clamp(0, i64::from(max)) as u8;
                let bit = x as usize * usize::from(bits);
                if let Some(byte) = data.get_mut(y as usize * row + bit / 8) {
                    *byte |= v << (8 - usize::from(bits) - bit % 8);
                }
            }
        }
        (w, h, bits, data)
    }

    /// An input by name.
    pub fn input(name: &str) -> Option<Input> {
        if let Some(seed) = name.strip_prefix("low") {
            let (width, height, bits, pixels) = low(seed.parse().ok()?);
            return Some(Input {
                name: name.to_string(),
                width,
                height,
                space: Space::Gray,
                bits,
                pixels,
            });
        }
        let gray = |w: u32, h: u32, pixels: Vec<u8>| (w, h, Space::Gray, pixels);
        let (width, height, space, pixels) = match name {
            "ramp9" => gray(
                9,
                9,
                (0..9)
                    .flat_map(|y| (0..9).map(move |x| (16 * x + y) as u8))
                    .collect(),
            ),
            "ramp12" => gray(12, 12, (0..144).map(|i| (20 * (i % 12)) as u8).collect()),
            "step12" => gray(
                12,
                12,
                (0..144).map(|i| if i % 12 < 6 { 0 } else { 255 }).collect(),
            ),
            "const128" => gray(36, 36, vec![128; 36 * 36]),
            "noise64" => gray(64, 64, gray_noise(64, 64)),
            "noise300" => gray(300, 300, gray_noise(300, 300)),
            "grayramp300" => gray(300, 300, gray_noise(300, 300)),
            "graynoise300" => gray(300, 300, gray_flat_noise(300, 300)),
            "rgb64" => (64, 64, Space::Rgb, rgb_photo(64, 64)),
            "photo64" => (64, 64, Space::Rgb, rgb_photo(64, 64)),
            "photo65" => (65, 64, Space::Rgb, rgb_photo(65, 64)),
            "photo300" => (300, 300, Space::Rgb, rgb_photo(300, 300)),
            "flat300" => (300, 300, Space::Rgb, rgb_flat(300, 300)),
            "grad300" => (300, 300, Space::Rgb, rgb_grad(300, 300)),
            // CMYK from the 'photo': (r, g, b, ⌊r/3⌋), as the `step0` group of the measurement
            // script.
            "cmyk300" => (
                300,
                300,
                Space::Cmyk,
                rgb_photo(300, 300)
                    .chunks(3)
                    .flat_map(|p| [p[0], p[1], p[2], p[0] / 3])
                    .collect(),
            ),
            "lab300" => (300, 300, Space::Lab, rgb_photo(300, 300)),
            mix if mix.starts_with("mixb") => mixed(mix.strip_prefix("mixb")?.parse().ok()?, true),
            mix if mix.starts_with("mix") => mixed(mix.strip_prefix("mix")?.parse().ok()?, false),
            line if line.starts_with("line24c") => {
                let c: u32 = line.strip_prefix("line24c")?.parse().ok()?;
                gray(
                    24,
                    24,
                    (0..576)
                        .map(|i| if i % 24 == c { 255 } else { 0 })
                        .collect(),
                )
            }
            _ => return None,
        };
        Some(Input {
            name: name.to_string(),
            width,
            height,
            space,
            bits: 8,
            pixels,
        })
    }

    /// A downsampling case: the input, the side of the drawing square (pt), the type, the
    /// threshold; the target 72.
    #[derive(Clone, Debug)]
    pub struct Case {
        pub input: String,
        pub side: f64,
        pub kind: String,
        pub threshold: f64,
    }

    impl Case {
        pub fn file(&self) -> String {
            format!(
                "{}_{}_{}_t{}.fix",
                self.input, self.side, self.kind, self.threshold
            )
        }
        /// gs keys: Flate forced, downsampling of the class to 72.
        pub fn keys(&self, space: Space) -> Vec<String> {
            let c = space.class();
            vec![
                format!("-dAutoFilter{c}Images=false"),
                format!("-d{c}ImageFilter=/FlateEncode"),
                format!("-dDownsample{c}Images=true"),
                format!("-d{c}ImageResolution=72"),
                format!("-d{c}ImageDownsampleType=/{}", self.kind),
                format!("-d{c}ImageDownsampleThreshold={}", self.threshold),
            ]
        }
    }

    /// Downsampling cases: synthetics, three types, f ≈ 2, 3, 4, 2.057, 2.4, 4.17 and 1.04 at
    /// threshold 1.0; the sides are binary fractions (pdfi reads the numbers exactly).
    ///
    pub fn cases() -> Vec<Case> {
        let mut out = Vec::new();
        let mut add = |input: &str, side: f64, kinds: &[&str], threshold: f64| {
            for kind in kinds {
                out.push(Case {
                    input: input.to_string(),
                    side,
                    kind: kind.to_string(),
                    threshold,
                });
            }
        };
        let all = ["Subsample", "Average", "Bicubic"];
        for side in [3.0, 4.5, 2.25] {
            add("ramp9", side, &all, 1.5);
        }
        for c in [10, 11] {
            for side in [8.0, 12.0, 6.0] {
                add(&format!("line24c{c}"), side, &all, 1.5);
            }
        }
        add("ramp12", 5.0, &all, 1.5);
        add("step12", 4.0, &["Bicubic", "Average"], 1.5);
        add("const128", 12.0, &["Bicubic"], 1.5);
        add("const128", 17.5, &["Bicubic"], 1.5);
        for side in [32.0, 21.5, 16.0, 31.125, 26.75, 15.375] {
            add("noise64", side, &all, 1.5);
        }
        add("noise64", 61.5, &all, 1.0);
        for side in [21.5, 26.75, 31.125] {
            add("rgb64", side, &all, 1.5);
        }
        add("noise300", 150.0, &["Bicubic"], 1.5);
        add("noise300", 146.0, &["Bicubic", "Subsample"], 1.5);
        add("noise300", 125.0, &["Bicubic", "Average"], 1.5);
        add("noise300", 100.0, &["Bicubic", "Average"], 1.5);
        add("noise300", 72.0, &["Bicubic"], 1.5);
        add("noise300", 75.0, &["Subsample"], 1.5);
        out
    }

    /// Inputs of the DCT comparison (`-dAutoFilter…=false`, without downsampling: DCT s = 90, `[2 1
    /// 1 2]`).
    pub const DCT: [&str; 4] = ["photo300", "grayramp300", "cmyk300", "lab300"];

    /// Inputs of the filter choice without keys (M§7, §9).
    ///
    ///
    ///
    pub const AUTO: [&str; 15] = [
        "photo300",
        "flat300",
        "grad300",
        "grayramp300",
        "graynoise300",
        "photo64",
        "photo65",
        "mix13",
        "mix38",
        "mix58",
        "mix367",
        "mixb10138",
        "mixb10241",
        "mixb10356",
        "mixb10391",
    ];

    /// Gray of 2 and 4 bits: gs's filter choice with ×2 downsampling (Subsample) and
    /// `-dGrayImageDepth=8` — the only path of 1–4 bits to DCT.
    pub const AUTO_LOW: [&str; 1] = ["low14"];

    /// The gs filter-choice keys for [`AUTO_LOW`].
    pub fn low_keys() -> Vec<String> {
        [
            "-dDownsampleGrayImages=true",
            "-dGrayImageResolution=72",
            "-dGrayImageDownsampleType=/Subsample",
            "-dGrayImageDepth=8",
        ]
        .map(String::from)
        .to_vec()
    }

    /// The drawing side for [`AUTO_LOW`]: f = 2 by the smaller side.
    pub fn low_side(input: &Input) -> f64 {
        f64::from(input.width.min(input.height)) / 2.0
    }

    /// The drawing matrix of a square `side` pt.
    pub fn matrix(side: f64) -> [f64; 6] {
        [side, 0.0, 0.0, side, 10.0, 10.0]
    }

    /// A page with the image `input` in a square `side` pt (Flate without a predictor).
    pub fn pdf(input: &Input, side: f64) -> Vec<u8> {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = z.write_all(&input.pixels);
        let data = z.finish().unwrap_or_default();
        let content = format!("q {side} 0 0 {side} 10 10 cm /Im0 Do Q");
        let mut objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 600] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len() + 1).into_bytes(),
        ];
        let mut image = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {} /BitsPerComponent {} /Filter /FlateDecode /Length {} >>\nstream\n",
            input.width,
            input.height,
            input.space.name(),
            input.bits,
            data.len()
        )
        .into_bytes();
        image.extend_from_slice(&data);
        image.extend_from_slice(b"\nendstream");
        objects.push(image);
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    /// The gs command line for the header.
    pub fn command(keys: &[String]) -> String {
        let mut parts: Vec<String> = vec!["gs".into()];
        parts.extend(BASE.iter().map(|s| s.to_string()));
        parts.extend(keys.iter().cloned());
        parts.push("-o out.pdf in.pdf".into());
        parts.join(" ")
    }

    /// Run gs: the input `pdf` with the keys `keys` in the folder `dir`; the result is the output
    /// bytes.
    pub fn run_gs(gs: &Path, dir: &Path, pdf: &[u8], keys: &[String]) -> Result<Vec<u8>, String> {
        let input = dir.join("in.pdf");
        let output = dir.join("out.pdf");
        std::fs::write(&input, pdf).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&output);
        let status = Command::new(gs)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args(BASE)
            .args(keys)
            .arg("-o")
            .arg(&output)
            .arg(&input)
            .output()
            .map_err(|e| e.to_string())?;
        if !status.status.success() {
            return Err(format!("gs: {}", String::from_utf8_lossy(&status.stderr)));
        }
        std::fs::read(&output).map_err(|e| e.to_string())
    }

    #[derive(Default)]
    struct Grab(Vec<Image>);

    impl Sink for Grab {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Image(image) = paint.kind {
                self.0.push(image.clone());
            }
            Flow::Continue
        }
    }

    /// The first image of the output: layout, filters, samples as lines and the raw stream.
    pub struct Output {
        pub layout: Layout,
        pub filters: Vec<String>,
        pub samples: Vec<u8>,
        pub raw: Vec<u8>,
    }

    pub fn output(pdf: &[u8]) -> Result<Output, String> {
        let doc = Document::open(Bytes::from(pdf.to_vec()), &DocLimits::default())
            .map_err(|e| e.to_string())?;
        let interpreter = Interpreter::new(&doc, Options::default())
            .map_err(|e| e.to_string())?
            .value;
        let page = doc
            .page(1)
            .ok_or("нет страницы")?
            .map_err(|e| e.to_string())?;
        let mut grab = Grab::default();
        interpreter
            .run(&page, &mut grab)
            .map_err(|e| e.to_string())?;
        let image = grab.0.first().ok_or("no image")?;
        let filters = image
            .filters
            .iter()
            .map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned())
            .collect();
        let raw = match &image.dict {
            Src::Value(value) => value.stream().map(|s| s.data.to_vec()).unwrap_or_default(),
            Src::Inline(_) => image.inline_data().unwrap_or_default().to_vec(),
        };
        let mut work = Work::new(usize::MAX);
        let mut opened = ifpdf_image::open(
            &doc,
            image,
            image.inline_data(),
            &Limits::default(),
            &mut work,
        )
        .map_err(|e| e.to_string())?;
        let layout = opened.layout();
        let mut samples = Vec::new();
        let notes = opened
            .rows(&mut work, |_, row| {
                samples.extend_from_slice(row);
                Flow::Continue
            })
            .map_err(|e| e.to_string())?
            .undrawn();
        if !notes.repairs.is_empty() || !notes.not_ready.is_empty() {
            return Err(format!("gs output opened with notes: {notes:?}"));
        }
        Ok(Output {
            layout,
            filters,
            samples,
            raw,
        })
    }

    /// A fixture: the header and the data.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Fixture {
        pub header: Vec<String>,
        pub data: Vec<u8>,
    }

    impl Fixture {
        pub fn bytes(&self) -> Vec<u8> {
            let mut out = Vec::new();
            for line in &self.header {
                out.extend_from_slice(format!("# {line}\n").as_bytes());
            }
            out.push(b'\n');
            out.extend_from_slice(&self.data);
            out
        }

        pub fn parse(bytes: &[u8]) -> Option<Fixture> {
            let split = bytes.windows(2).position(|w| w == b"\n\n")?;
            let head = std::str::from_utf8(bytes.get(..split)?).ok()?;
            let header = head
                .lines()
                .map(|l| l.strip_prefix("# ").map(str::to_string))
                .collect::<Option<Vec<_>>>()?;
            Some(Fixture {
                header,
                data: bytes.get(split + 2..)?.to_vec(),
            })
        }

        /// The value of a header line `key: value`.
        pub fn field(&self, key: &str) -> Option<&str> {
            self.header
                .iter()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(": "))
        }
    }

    /// A downsampling fixture: a gs run for a case.
    pub fn downsample(gs: &Path, dir: &Path, case: &Case) -> Result<Fixture, String> {
        let input = input(&case.input).ok_or("no input")?;
        let keys = case.keys(input.space);
        let out = output(&run_gs(gs, dir, &pdf(&input, case.side), &keys)?)?;
        let l = &out.layout;
        Ok(Fixture {
            header: vec![
                format!("gs {}", gsref::manifest::GS_VERSION),
                format!("команда: {}", command(&keys)),
                format!(
                    "случай: {} {} {} {}",
                    case.input, case.side, case.kind, case.threshold
                ),
                format!("вход sha256: {}", input.sha256()),
                format!(
                    "выход: {} {} {} {} {}",
                    l.width,
                    l.height,
                    l.components,
                    l.bits,
                    out.filters.join(",")
                ),
            ],
            data: out.samples,
        })
    }

    /// A DCT fixture: gs's DCT stream for an input without downsampling.
    pub fn dct(gs: &Path, dir: &Path, name: &str) -> Result<Fixture, String> {
        let input = input(name).ok_or("no input")?;
        let keys = vec![format!("-dAutoFilter{}Images=false", input.space.class())];
        let out = output(&run_gs(gs, dir, &pdf(&input, 100.0), &keys)?)?;
        Ok(Fixture {
            header: vec![
                format!("gs {}", gsref::manifest::GS_VERSION),
                format!("команда: {}", command(&keys)),
                format!("вход: {name}"),
                format!("вход sha256: {}", input.sha256()),
                format!("выход: {}", out.filters.join(",")),
            ],
            data: out.raw,
        })
    }

    /// gs's filter choice without keys.
    pub fn auto(gs: &Path, dir: &Path, name: &str) -> Result<String, String> {
        let input = input(name).ok_or("no input")?;
        let out = output(&run_gs(gs, dir, &pdf(&input, 100.0), &[])?)?;
        Ok(format!(
            "{name} {} {}",
            input.sha256(),
            out.filters.join(",")
        ))
    }

    /// gs's filter choice for the input [`AUTO_LOW`] with the keys [`low_keys`].
    pub fn auto_low(gs: &Path, dir: &Path, name: &str) -> Result<String, String> {
        let input = input(name).ok_or("no input")?;
        let out = output(&run_gs(
            gs,
            dir,
            &pdf(&input, low_side(&input)),
            &low_keys(),
        )?)?;
        Ok(format!(
            "{name} {} {}",
            input.sha256(),
            out.filters.join(",")
        ))
    }

    /// The fixture folder in the sources.
    pub fn folder() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/downsample")
    }

    /// The reference gs is found and checked against the manifest.
    pub fn reference_gs() -> Result<PathBuf, String> {
        let gs = PathBuf::from(gsref::manifest::DEFAULT_GS);
        gsref::manifest::verify(&gs).map_err(|e| e.to_string())?;
        Ok(gs)
    }
}

fn main() -> Result<(), String> {
    let folder = std::env::args()
        .nth(1)
        .map_or_else(synth::folder, std::path::PathBuf::from);
    let gs = synth::reference_gs()?;
    let dir = std::env::temp_dir().join(format!("s156-gs-fixtures-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let mut total = 0;
    for case in synth::cases() {
        let fixture = synth::downsample(&gs, &dir, &case)?;
        let bytes = fixture.bytes();
        total += bytes.len();
        std::fs::write(folder.join(case.file()), bytes).map_err(|e| e.to_string())?;
    }
    for name in synth::DCT {
        let bytes = synth::dct(&gs, &dir, name)?.bytes();
        total += bytes.len();
        std::fs::write(folder.join(format!("dct_{name}.fix")), bytes).map_err(|e| e.to_string())?;
    }
    let mut auto = format!(
        "# gs {}: выбор фильтра без ключей ({}); вход, sha256 отсчётов, фильтр\n",
        gsref::manifest::GS_VERSION,
        synth::command(&[])
    );
    for name in synth::AUTO {
        auto.push_str(&synth::auto(&gs, &dir, name)?);
        auto.push('\n');
    }
    total += auto.len();
    std::fs::write(folder.join("auto.txt"), auto).map_err(|e| e.to_string())?;
    let mut low = format!(
        "# gs {}: выбор фильтра у серого 2 и 4 бит с понижением ×2 ({}; квадрат — половина меньшей стороны, pt); вход, sha256 отсчётов, фильтр\n",
        gsref::manifest::GS_VERSION,
        synth::command(&synth::low_keys())
    );
    for name in synth::AUTO_LOW {
        low.push_str(&synth::auto_low(&gs, &dir, name)?);
        low.push('\n');
    }
    total += low.len();
    std::fs::write(folder.join("auto_low.txt"), low).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&dir);
    println!("fixtures: {} — {total} bytes", folder.display());
    Ok(())
}
