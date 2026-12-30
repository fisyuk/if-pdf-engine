//! Print profiles of five to seven inks made in code, for the tests of `ifpdf-icc` and
//! `ifpdf-preview`: two nodes an axis, each ink a factor of three bands of light, so that every
//! corner is known. The order of the channels is not that of CMYK. The format: ICC.1:2022, 7
//! and 10.12 (`mft2`), 10.5 (`clrt`).
#![allow(dead_code)]

/// The inks: the name and the share of light a solid leaves in three bands. Violet and then Green
/// are left out of a profile of fewer channels, so the four process inks are always there.
const SOLIDS: [(&str, [f64; 3]); 7] = [
    ("Orange", [0.85, 0.30, 0.03]),
    ("Black", [0.05, 0.05, 0.05]),
    ("Cyan", [0.08, 0.45, 0.75]),
    ("Green", [0.08, 0.55, 0.20]),
    ("Yellow", [0.90, 0.80, 0.06]),
    ("Magenta", [0.60, 0.08, 0.25]),
    ("Violet", [0.15, 0.06, 0.45]),
];

/// A profile before it is written: whole as [`Inks::new`] gives it, the fields may be changed.
pub struct Inks {
    pub class: [u8; 4],
    pub space: [u8; 4],
    /// The names of `clrt`; empty: no tag.
    pub names: Vec<&'static str>,
    /// The nodes of A2B0 and A2B1, the first channel slowest, Lab in the encoding of `mft2`; empty:
    /// no such tags.
    pub clut: Vec<u16>,
    channels: usize,
}

/// The number of the channel `name` in a profile of `channels` inks.
pub fn channel(channels: usize, name: &str) -> usize {
    let mut inks = solids(channels);
    inks.position(|(own, _)| own == name).expect("an ink")
}

/// The channels of Cyan, Magenta, Yellow and Black.
pub fn process(channels: usize) -> [usize; 4] {
    ["Cyan", "Magenta", "Yellow", "Black"].map(|name| channel(channels, name))
}

fn solids(channels: usize) -> impl Iterator<Item = (&'static str, [f64; 3])> {
    let left_out = move |name: &str| match name {
        "Violet" => channels < 7,
        "Green" => channels < 6,
        _ => false,
    };
    SOLIDS.into_iter().filter(move |(name, _)| !left_out(name))
}

impl Inks {
    pub fn new(channels: usize) -> Inks {
        let mut clut = Vec::new();
        for node in 0..1usize << channels {
            let mut light = [1.0; 3];
            for (at, (_, solid)) in solids(channels).enumerate() {
                if node >> (channels - 1 - at) & 1 == 1 {
                    for (light, solid) in light.iter_mut().zip(solid) {
                        *light *= solid;
                    }
                }
            }
            clut.extend(lab(light));
        }
        Inks {
            class: *b"prtr",
            space: [b'0' + channels as u8, b'C', b'L', b'R'],
            names: solids(channels).map(|(name, _)| name).collect(),
            clut,
            channels,
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut tags = Vec::new();
        if !self.clut.is_empty() {
            for sig in [b"A2B0", b"A2B1"] {
                tags.push((*sig, mft2(self.channels, 3, &self.clut)));
            }
        }
        // From L* alone: black with a support of cyan, magenta and yellow, and paper.
        let mut back = vec![0; 8 * self.channels];
        let dark = [40_000, 30_000, 30_000, 65_535];
        for node in back.chunks_mut(self.channels).take(4) {
            for (at, ink) in process(self.channels).into_iter().zip(dark) {
                node[at] = ink;
            }
        }
        tags.push((*b"B2A0", mft2(3, self.channels, &back)));
        if !self.names.is_empty() {
            let mut table = b"clrt\0\0\0\0".to_vec();
            table.extend((self.names.len() as u32).to_be_bytes());
            for name in &self.names {
                let mut field = [0; 38];
                field[..name.len()].copy_from_slice(name.as_bytes());
                table.extend(field);
            }
            tags.push((*b"clrt", table));
        }
        let mut white = b"XYZ \0\0\0\0".to_vec();
        white.extend(D50.iter().flat_map(|v| v.to_be_bytes()));
        tags.push((*b"wtpt", white));
        self.written(&tags)
    }

    fn written(&self, tags: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        let start = 128 + 4 + 12 * tags.len();
        let mut out = vec![0; 128];
        out.extend((tags.len() as u32).to_be_bytes());
        let mut at = start;
        for (sig, data) in tags {
            out.extend(sig);
            out.extend((at as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            at += data.len().next_multiple_of(4);
        }
        for (_, data) in tags {
            out.extend(data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        let size = (out.len() as u32).to_be_bytes();
        out[..4].copy_from_slice(&size);
        out[8..12].copy_from_slice(&0x0420_0000u32.to_be_bytes());
        out[12..16].copy_from_slice(&self.class);
        out[16..20].copy_from_slice(&self.space);
        out[20..24].copy_from_slice(b"Lab ");
        out[36..40].copy_from_slice(b"acsp");
        for (slot, v) in out[68..80].chunks_mut(4).zip(D50) {
            slot.copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

/// Where the entry of the tag `sig` begins in the tag table of `profile`: the signature, the offset
/// and the size, four bytes each.
pub fn entry(profile: &[u8], sig: &[u8; 4]) -> usize {
    let mut entries = (132..).step_by(12).take(16);
    let found = entries.find(|&at| profile[at..at + 4] == sig[..]);
    found.expect("the tag")
}

/// D50 in s15Fixed16: 0.9642, 1, 0.8249.
const D50: [u32; 3] = [0xF6D6, 0x1_0000, 0xD32D];

/// `lut16Type` of two nodes an axis, with straight curves.
fn mft2(inputs: usize, outputs: usize, clut: &[u16]) -> Vec<u8> {
    let mut out = b"mft2\0\0\0\0".to_vec();
    out.extend([inputs as u8, outputs as u8, 2, 0]);
    for at in 0..9 {
        let one: u32 = if at % 4 == 0 { 0x1_0000 } else { 0 };
        out.extend(one.to_be_bytes());
    }
    out.extend([0, 2, 0, 2]);
    out.extend([0, 0, 255, 255].repeat(inputs));
    out.extend(clut.iter().flat_map(|v| v.to_be_bytes()));
    out.extend([0, 0, 255, 255].repeat(outputs));
    out
}

/// Lab of the light, as shares of the white, in the 16-bit encoding of `mft2` (100 is 65280).
fn lab(light: [f64; 3]) -> [u16; 3] {
    let [x, y, z] = light.map(|t| {
        if t > 216.0 / 24389.0 {
            t.cbrt()
        } else {
            (24389.0 / 27.0 * t + 16.0) / 116.0
        }
    });
    let word = |v: f64, scale: f64| (v * scale).round() as u16;
    [
        word(116.0 * y - 16.0, 652.8),
        word(500.0 * (x - y) + 128.0, 256.0),
        word(200.0 * (y - z) + 128.0, 256.0),
    ]
}
