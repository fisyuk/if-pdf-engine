//! The 8-bit samples of the composite CMYK device against the plates.
//!
//! Two pages at 72 ppi (1 pt is 1 px), regions on whole pixels over a blank page, each region a
//! code path: fills, a coloured tiling pattern, an 8-bit DeviceRGB image through the ICC transform,
//! an axial shading and an interpolated image mask; the second page is composed for transparency.
//! Each page renders three times with `Process::Cmyk`: `Bits::Sixteen` gives the 16-bit colour
//! cv, `Bits::Eight` the plates, `Bits::Eight` with `contone_samples` the composite device. Per
//! pixel and plane: the plates are cv >> 8; the composite is the nearest 8-bit level
//! `quant::device_eight(cv)` (gs `tiff32nc`), except the shading of a page without the compositor,
//! which keeps the plates' value.
//!
//!
//! Catches: the composite still truncating on a band writer or in the compositor; the rounding
//! leaking into the plates or into a shading of a plain page.

mod common;

use common::{Pdf, open, stream};
use ifpdf_color::quant;
use ifpdf_render::{Bits, Options, Plates, Samples};

/// The page size in pt (and px).
const W: u32 = 256;
const H: u32 = 224;

/// A region in device pixels: columns [x0, x1), rows [y0, y1) from the top of the page.
#[derive(Clone, Copy)]
struct Region {
    name: &'static str,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl Region {
    /// The `re` operands of the region in default user space.
    fn re(&self) -> String {
        let (w, h) = (self.x1 - self.x0, self.y1 - self.y0);
        format!("{} {} {w} {h} re", self.x0, H - self.y1)
    }
}

/// (1) 512 cells of 4 × 4 px, 32 per row: `put_runs`.
const CELLS: Region = Region {
    name: "fills",
    x0: 0,
    y0: 0,
    x1: 128,
    y1: 64,
};
/// (2) A coloured tiling pattern, a 32 × 4 px cell of eight tints: `periodic`.
const PATTERN: Region = Region {
    name: "pattern",
    x0: 160,
    y0: 0,
    x1: 256,
    y1: 32,
};
/// (3) A 16 × 16 DeviceRGB image, 4 × 4 px per sample: `span`.
const IMAGE: Region = Region {
    name: "image",
    x0: 0,
    y0: 80,
    x1: 64,
    y1: 144,
};
/// (4) An axial K shading 0 → 1 along x: `linear`.
const SHADING: Region = Region {
    name: "shading",
    x0: 80,
    y0: 80,
    x1: 208,
    y1: 96,
};
/// (5) An 8 × 8 interpolated image mask: `cover`.
const MASK: Region = Region {
    name: "mask",
    x0: 80,
    y0: 112,
    x1: 144,
    y1: 176,
};

/// The samples of the `s196_image` request.
const IMAGE_HEX: &str = concat!(
    "DC0465AA1FAD1D5ADAE5AC1B1E5F1370796CFD10FF19AF601D04ACB41D022B4678733AF2DF5FAEB70859D1EE3910CB48",
    "95B5CC892911FF06B6622EDF3CF935FD4B9428CA097C44B3025E965FB3EA6DACD42D816E69AFE0E6874C9C04E7D2365D",
    "2C60C9EAF479F686A0EB9326E46212D50DCBB377156A6A3A68BA8EDB7408469EF3CEB30AF8D0DD68BBF85FFA24F2D2FC",
    "1887FB5C87BAB43832A59B1B3D107CF778D67FE26DF81191297E9395CB12C557CE5AF1D41618D719BC045B7E9965F1A2",
    "9471C42AAC6AA938C475C7AD3238021F053B2C991AFCEB15DECF68BAE07CBCD61E971B9A0B9DBE9763D392FCAFDFA28C",
    "97234562EBDD076570FF58896ACFF7CAEE3F1CE9E40A68E5DE938D389C7DBDD75B09D4E7E233443F4A8CC4A190D6B8B8",
    "DC615FD18E28BE590EAA501B508A6A3629E670DF5577BADC446D43BBA90817D6C0F67B086170D92DC912725B247EC2E2",
    "DAB1B2049E208074379A6F900CDD2E5E72F50948B658D197E9C38CB16ED3DD124462320C14A7AF3FFA0CDED613CE1386",
    "CB57A047E45BBED145B436D588FED20041F287B10F835F7465BA28461652DF88A213D9BF42EFB711B5DE077FC979BAE3",
    "A8584AA9E82DA84D509DE6986BE2A99ACF214C662A8CD5901137986789BBADF3518D13ADF51CA10194ACB0846CF58AF5",
    "2A7A91F5F3AB2F8632BA8145203DC36714887A7590C863C707E01EC270039AD18B163F24F6C3DE2BEF5D5AD1E6761379",
    "CA4216B910AA05D98330C70ACF85F066CBECEFAC894CFAB71F18BAC334DFB6604AB28032CD39A16EDF944414E1F3A6EC",
    "C1F4394306C09B629DE33AD361EFC3536BD04F961FEE4DBDF3052D97FEC4D19B4527B4A2C494D8643EB871B9C41F538B",
    "08951C9E5F4021FF977A1A4D7F708CAB2F7CFA801B42CAF5DB8CF92CB8E67E41F6F97F01E4A8366DA4ECA2EDBA70ED54",
    "57EBA0976341894D4D5968E692BC5CAB0EF31079069DA53DF1525D2E093B0DCE966D419EF50A2CA46B16569DAC1A0402",
    "297B66BD1D9783A856A5E5CAC3490450C2FA734D2814CC310DBC5D0B5C788F7E1E8A1A85810FEBE6ABDCD0774114E914",
);

/// The eight K tints of the pattern cell, 7 % and 90 % among them.
const TINTS: [&str; 8] = ["0.07", "0.1", "0.25", "0.5", "0.63", "0.9", "0.95", "0.99"];

/// The cells of (1): cell n has K = n/512, n = 0…511.
fn cells() -> String {
    let mut out = String::new();
    for n in 0..512u32 {
        let (x, y) = (CELLS.x0 + n % 32 * 4, CELLS.y0 + n / 32 * 4);
        let k = f64::from(n) / 512.0;
        out += &format!("0 0 0 {k} k {x} {} 4 4 re f\n", H - y - 4);
    }
    out
}

/// The axial shading of (4), clipped to its region.
fn shading() -> String {
    format!("q {} W n /Sh0 sh Q\n", SHADING.re())
}

const AXIAL: &str = "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceCMYK \
                     /Coords [80 0 208 0] /Function << /FunctionType 2 /Domain [0 1] \
                     /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >> /Extend [true true] >> >>";

/// Page 1: the five regions on a page without transparency.
fn page1() -> Pdf {
    let mut content = cells();
    content += &format!("/Pattern cs /P0 scn {} f\n", PATTERN.re());
    content += &format!(
        "q 64 0 0 64 {} {} cm BI /W 16 /H 16 /CS /DeviceRGB /BPC 8 /F /AHx ID {IMAGE_HEX}> EI Q\n",
        IMAGE.x0,
        H - IMAGE.y1
    );
    content += &shading();
    content += &format!(
        "q 0 0 0 0.07 k 64 0 0 64 {} {} cm /Im0 Do Q\n",
        MASK.x0,
        H - MASK.y1
    );
    let mut pdf = Pdf::new(&format!("0 0 {W} {H}"), &content);
    pdf.resources = format!("{AXIAL} /Pattern << /P0 5 0 R >> /XObject << /Im0 6 0 R >>");
    let tile: String = TINTS
        .iter()
        .enumerate()
        .map(|(i, t)| format!("0 0 0 {t} k {} 0 4 4 re f\n", 4 * i))
        .collect();
    pdf.objects = vec![
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 32 4] /XStep 32 /YStep 4 \
             /Resources << >>",
            tile.as_bytes(),
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true /Interpolate true \
             /BitsPerComponent 1",
            &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
        ),
    ];
    pdf
}

/// Page 2: the cells of (1) and the shading of (4) on a page composed for transparency; a `/ca
/// 0.5` fill in a corner outside them only makes it composed. An isolated `/DeviceCMYK` group
/// drawn first, its fill in a corner outside the regions too, makes the regions be painted after
/// the compositor's target is set again at the group's pop.
fn page2() -> Pdf {
    let mut content = String::from("/Fx0 Do\n");
    content += &cells();
    content += &shading();
    content += &format!("q /G0 gs 0 0 0 1 k {} 6 10 10 re f Q\n", W - 16);
    let mut pdf = Pdf::new(&format!("0 0 {W} {H}"), &content);
    pdf.resources = format!("{AXIAL} /ExtGState << /G0 << /ca 0.5 >> >> /XObject << /Fx0 5 0 R >>");
    pdf.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 {W} {H}] \
             /Group << /S /Transparency /I true /CS /DeviceCMYK >>"
        ),
        format!("0 0 0 1 k {} 6 10 10 re f", W - 36).as_bytes(),
    )];
    pdf
}

fn render(pdf: &[u8], bits: Bits, contone: bool) -> Plates {
    let doc = open(pdf);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let mut options = Options::new(72);
    options.bits = bits;
    options.contone_samples = contone;
    ifpdf_render::render(&doc, &page, &options)
        .unwrap_or_else(|e| panic!("{bits:?}, contone {contone}: {e}"))
        .plates
}

/// The sample of plane `k` at (x, y).
fn sample(plates: &Plates, k: usize, x: u32, y: u32) -> u16 {
    let at = (y * plates.width + x) as usize;
    match &plates.planes[k].samples {
        Samples::U8(v) => u16::from(v[at]),
        Samples::U16(v) => v[at],
    }
}

/// Per pixel the plates are cv >> 8 in every compared region of both pages; the composite is
/// `quant::device_eight(cv)` in (1)–(3), (5) and on page 2, and the plates' value in (4).
///
#[test]
fn composite_eight_rounds_plates_cut() {
    let pages = [
        (
            "page 1",
            page1(),
            vec![
                (CELLS, true),
                (PATTERN, true),
                (IMAGE, true),
                (SHADING, false),
                (MASK, true),
            ],
        ),
        ("page 2", page2(), vec![(CELLS, true), (SHADING, true)]),
    ];
    let mut table = String::new();
    let mut failed = false;
    for (page, pdf, regions) in pages {
        let bytes = pdf.bytes();
        let cv = render(&bytes, Bits::Sixteen, false);
        let plates = render(&bytes, Bits::Eight, false);
        let contone = render(&bytes, Bits::Eight, true);
        let names = |p: &Plates| p.planes.iter().map(|q| q.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&cv), names(&plates), "{page}: the plate names");
        assert_eq!(names(&cv), names(&contone), "{page}: the plate names");
        for (region, rounds) in regions {
            let (mut cut, mut composite, mut of) = (0, 0, 0);
            for k in 0..cv.planes.len() {
                for y in region.y0..region.y1 {
                    for x in region.x0..region.x1 {
                        let v = sample(&cv, k, x, y);
                        let p = sample(&plates, k, x, y);
                        let c = sample(&contone, k, x, y);
                        let want = if rounds {
                            u16::from(quant::device_eight(v))
                        } else {
                            p
                        };
                        cut += usize::from(p != v >> 8);
                        composite += usize::from(c != want);
                        of += 1;
                    }
                }
            }
            failed |= cut + composite > 0;
            let rule = if rounds { "device_eight(cv)" } else { "plates" };
            table += &format!(
                "{page} {}: plates != cv >> 8 {cut}, composite != {rule} {composite}, of {of}\n",
                region.name
            );
        }
    }
    assert!(!failed, "mismatches per region:\n{table}");
}
