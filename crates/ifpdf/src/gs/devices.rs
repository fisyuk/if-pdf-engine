//! Devices of the gs mode: the table is data; the help and the tests are built from it.
//!

use crate::CliError;

/// The device family: the class of keys depends on it (R5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    /// CMYK: plates, composite, coverage.
    Cmyk,
    /// RGB.
    Rgb,
    /// Gray devices.
    Gray,
    /// `nullpage`, `-dNODISPLAY`: parsing and drawing without output.
    Null,
    Pdfwrite,
    /// `txtwrite`: text extraction.
    Text,
    /// `bbox`: the box of the marks of each page, to stderr.
    Bbox,
}

/// A row of the table R3.
#[derive(Clone, Copy, Debug)]
pub struct Device {
    pub name: &'static str,
    pub family: Family,
    /// The group of devices that were implemented together.
    pub landing: &'static str,
    /// The device runs now; otherwise `device.not_ready`.
    pub ready: bool,
    /// With `-d<PREFIX>Proof` before the first input — a print proof; without it — output in the
    /// device colour space.
    pub proof: bool,
    /// The output is a file with rewinding: it does not write to stdout (R2).
    pub seekable: bool,
    /// The resolution without `-r` (§2 A).
    pub ppi: u32,
}

const fn dev(name: &'static str, family: Family, landing: &'static str, seekable: bool) -> Device {
    let ready = matches!(
        family,
        Family::Null
            | Family::Pdfwrite
            | Family::Cmyk
            | Family::Rgb
            | Family::Gray
            | Family::Text
            | Family::Bbox
    );
    // Proof by key — all RGB and gray devices.
    let proof = matches!(family, Family::Rgb | Family::Gray);
    // The `tiffscaled*` family: 600 ppi, as gs (measure p5_dev2).
    let ppi = match name.as_bytes() {
        b"inkcov" | b"ink_cov" => 75,
        b"tiffscaled8" | b"tiffscaled24" | b"tiffscaled32" => 600,
        // `tiffscaled` and `tiffscaled4` as their family.
        b"tiffscaled" | b"tiffscaled4" => 600,
        // As gs.
        b"bbox" => 4000,
        _ => 72,
    };
    Device {
        name,
        family,
        landing,
        ready,
        proof,
        seekable,
        ppi,
    }
}

/// The devices of the first version (R3).
pub const DEVICES: [Device; 30] = [
    dev("nullpage", Family::Null, "P1", false),
    dev("pdfwrite", Family::Pdfwrite, "P2", false),
    dev("tiffsep", Family::Cmyk, "P3", true),
    dev("tiff32nc", Family::Cmyk, "P3", true),
    dev("pamcmyk32", Family::Cmyk, "P3", false),
    dev("inkcov", Family::Cmyk, "P3", false),
    dev("ink_cov", Family::Cmyk, "P3", false),
    dev("png16m", Family::Rgb, "P5a", false),
    dev("pngalpha", Family::Rgb, "P5a", false),
    dev("png16malpha", Family::Rgb, "P5a", false),
    dev("jpeg", Family::Rgb, "P5b", false),
    dev("tiff24nc", Family::Rgb, "P5b", true),
    dev("pnggray", Family::Gray, "P5b", false),
    dev("jpeggray", Family::Gray, "P5b", false),
    dev("tiffgray", Family::Gray, "P5b", true),
    dev("tiff64nc", Family::Cmyk, "cmyk", true),
    dev("psdcmyk", Family::Cmyk, "cmyk", false),
    dev("psdcmyk16", Family::Cmyk, "cmyk", false),
    dev("jpegcmyk", Family::Cmyk, "cmyk", false),
    dev("tiffscaled32", Family::Cmyk, "cmyk-scaled", true),
    dev("txtwrite", Family::Text, "text", false),
    dev("tiffscaled8", Family::Gray, "scaled", true),
    dev("tiffscaled24", Family::Rgb, "scaled", true),
    dev("tiffsep1", Family::Cmyk, "one-bit", true),
    dev("tiffscaled4", Family::Cmyk, "one-bit", true),
    dev("pbmraw", Family::Gray, "one-bit", false),
    dev("pngmono", Family::Gray, "one-bit", false),
    dev("pngmonod", Family::Gray, "one-bit", false),
    dev("tiffscaled", Family::Gray, "one-bit", true),
    dev("bbox", Family::Bbox, "bbox", false),
];

/// Notable gs devices that are absent (R3, the last row).
pub const NOT_SUPPORTED: [&str; 11] = [
    "tiff48nc",
    "png48",
    "png256",
    "psdrgb",
    "psdrgb16",
    "ps2write",
    "eps2write",
    "docxwrite",
    "pdfimage8",
    "pdfocr8",
    "xpswrite",
];

/// The list of device names of the first version for the error text.
pub fn supported() -> String {
    DEVICES
        .iter()
        .map(|d| d.name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The device by the name `-sDEVICE`: not in the table — `device.unsupported` (gs gives code 1 on
/// an
/// unknown device, §1).
pub fn find(name: &str) -> Result<&'static Device, CliError> {
    DEVICES.iter().find(|d| d.name == name).ok_or_else(|| {
        CliError::new(
            "device.unsupported",
            format!("device {name} is not supported; supported: {}", supported()),
        )
    })
}

/// `nullpage`; `-dNODISPLAY` gives it too (stronger than `-sDEVICE`: `Use.html`, measurement P1).
pub fn null() -> &'static Device {
    &DEVICES[0]
}

/// The device is in the table, but its part is ahead — `device.not_ready`. The eight RGB
/// and grey devices run with `-d<PREFIX>Proof` (print proof) and without it (output in
/// the device colour space).
pub fn ready(device: &Device) -> Result<(), CliError> {
    if device.ready {
        Ok(())
    } else {
        Err(CliError::new(
            "device.not_ready",
            format!("device {} is not available yet", device.name),
        ))
    }
}
