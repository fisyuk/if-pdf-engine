//! Shared by the colour conversion without a raster (`ifpdf-color/tests/cases.rs`) and the A3
//! synthetics with a raster (`ifpdf-render/tests/color.rs`).
//!
use super::cells::BASE;

/// The plates of the §10 page.
pub const PLATES: [&str; 8] = ["C", "M", "Y", "K", "SpotA", "SpotB", "cyan", "Spot"];

/// The cases of §10: number, cell content (without the painting — [`content`] adds it), plates 8/16
/// bit (the rest 0). No P02: byte 0 in a name — a refusal of `ifpdf-cos`, its own test.
pub const CASES: &[(&str, &str, &str)] = &[
    ("Q01", "0 0 0 0 k", "все 0"),
    ("Q02", "0.0000153 0 0 0 k", "все 0"),
    ("Q03", "0.0000306 0 0 0 k", "C 0/2"),
    ("Q04", "0.00196 0 0 0 k", "C 0/128"),
    ("Q05", "0.002 0 0 0 k", "C 0/130"),
    ("Q06", "0.003 0 0 0 k", "C 0/196"),
    ("Q07", "0.003898680 0 0 0 k", "C 0/254"),
    ("Q08", "0.003921569 0 0 0 k", "C 1/256"),
    ("Q09", "0.007843137 0 0 0 k", "C 2/512"),
    ("Q10", "0.070588235 0 0 0 k", "C 18/4625"),
    ("Q11", "0.078431373 0 0 0 k", "C 20/5141"),
    ("Q12", "0.1 0 0 0 k", "C 25/6553"),
    ("Q13", "0.25 0 0 0 k", "C 63/16383"),
    ("Q14", "0.250003815 0 0 0 k", "C 63/16383"),
    ("Q15", "0.3 0 0 0 k", "C 76/19660"),
    ("Q16", "0.5 0 0 0 k", "C 127/32767"),
    ("Q17", "0.501960784 0 0 0 k", "C 128/32896"),
    ("Q18", "0.75 0 0 0 k", "C 191/49151"),
    ("Q19", "0.996078431 0 0 0 k", "C 254/65277"),
    ("Q20", "0.998039216 0 0 0 k", "C 255/65407"),
    ("Q21", "0.999 0 0 0 k", "C 255/65469"),
    ("Q22", "1 0 0 0 k", "C 255/65535"),
    ("Q23", "1.5 0 0 0 k", "C 255/65535"),
    ("Q24", "-0.5 0 0 0 k", "все 0"),
    ("Q25", ".5 0 0 0 k", "C 127/32767"),
    ("Q26", "0.12345678901234567890123 0 0 0 k", "C 31/8091"),
    ("S01", "/SA cs 0.5 scn", "SpotA 127/32767"),
    ("S02", "/SA cs 0.003898680 scn", "SpotA 1/256"),
    ("S03", "/SA cs 0.003921569 scn", "SpotA 1/256"),
    ("S04", "/SA cs 0.00196 scn", "SpotA 0/128"),
    ("S05", "/SA cs 0.25 scn", "SpotA 63/16383"),
    ("S06", "/SA cs 0.070321202 scn", "SpotA 18/4609"),
    ("S07", "/SA cs 1 scn", "SpotA 255/65535"),
    ("S08", "/SA cs 1.5 scn", "SpotA 255/65535"),
    ("S09", "/SC cs 0.003898680 scn", "C 1/256"),
    ("S10", "/Scy cs 0.5 scn", "cyan 127/32767"),
    ("A01", "/XN cs 0.5 scn", "C 127/32767"),
    ("A02", "/XN cs 0.070321202 scn", "C 17/4607"),
    ("A03", "/XN cs 0.003898680 scn", "C 0/254"),
    ("A04", "/XN cs 0.25 scn", "C 63/16383"),
    ("A05", "/XG cs 0.5 scn", "K 127/32767"),
    ("A06", "/XG cs 0.25 scn", "K 191/49151"),
    ("A07", "/XG cs 0.0703 scn", "K 238/60928"),
    ("I01", "/IC cs 1 sc", "C 1/256; M 254/65279"),
    ("I02", "/IC cs 64 sc", "C 64/16448; M 191/49087"),
    ("I03", "/IC cs 128 sc", "C 128/32896; M 127/32639"),
    ("I04", "/IC cs 255 sc", "C 255/65535"),
    ("I05", "/IC cs 2.49999 sc", "C 2/514; M 253/65021"),
    ("I06", "/IC cs 2.5 sc", "C 3/770; M 252/64765"),
    ("I07", "/IC cs -1 sc", "M 255/65535"),
    ("I08", "/IC cs 300 sc", "C 255/65535"),
    ("I09", "/IG cs 1 sc", "K 254/65279"),
    ("I10", "/IG cs 127 sc", "K 128/32896"),
    ("I11", "/IG cs 128 sc", "K 127/32639"),
    (
        "N01",
        "/NAB cs 0.5 0.25 scn",
        "SpotA 127/32767; SpotB 63/16383",
    ),
    ("N02", "/NAA cs 0.3 0.8 scn", "SpotA 76/19660"),
    ("N03", "/NCM cs 0.5 0 scn", "C 127/32767"),
    ("N04", "/NNo cs 0.5 0.25 scn", "SpotB 63/16383"),
    ("N05", "/NNN cs 1 1 scn", "все 0"),
    ("G01", "0 g", "K 255/65535"),
    ("G02", "0.003921569 g", "K 254/65279"),
    ("G03", "0.5 g", "K 127/32767"),
    ("G04", "0.261714657 g", "K 188/48383"),
    ("G05", "1 g", "все 0"),
    ("G06", "/ISG cs 0.5 sc", "K 127/32767"),
    (
        "G07",
        "/CG cs 0.5 sc",
        "C 123/31743; M 99/25474; Y 98/25210; K 50/13033",
    ),
    ("G08", "/Perceptual ri 0 g", "K 255/65307"),
    ("G09", "/Perceptual ri 0.003921569 g", "K 254/65051"),
    ("G10", "0.0625 g", "K 240/61440"),
    ("G11", "/Perceptual ri 0.0625 g", "K 239/61226"),
    ("G12", "0.5625 g", "K 112/28672"),
    ("G13", "/Perceptual ri 0.5625 g", "K 111/28572"),
    ("G14", "/Saturation ri 0.5 g", "K 127/32653"),
    ("G15", "/AbsoluteColorimetric ri 0.5625 g", "K 112/28672"),
    ("G16", "/RP gs 0.5625 g", "K 111/28572"),
    ("G17", "/RA gs 0.0625 g", "K 240/61440"),
    ("G18", "/Bogus ri 0.0625 g", "K 240/61440"),
    (
        "G19",
        "/Perceptual ri /RelativeColorimetric ri 0.0625 g",
        "K 240/61440",
    ),
    ("G20", "/Perceptual ri /XG cs 0.25 scn", "K 191/48981"),
    ("G21", "/XG cs 0.25 scn", "K 191/49151"),
    ("G22", "/Perceptual ri /IG cs 128 sc", "K 127/32525"),
    // G23: §10 — K 111/28572 with the gs profiles (ICCBased — the gs default profile); with set
    // `gsref.txt`, ICCBased equal to `gray`, under Perceptual — the link `gray` → `output`.
    //
    (
        "G23",
        "/Perceptual ri /ISG cs 0.5625 sc",
        "C 112/28749; M 88/22733; Y 88/22733; K 35/9026",
    ),
    ("G24", "/Perceptual ri 1 g", "все 0"),
    ("G25", "/Perceptual ri 0 0 0 0.5 k", "K 127/32767"),
    (
        "R01",
        "0 0 0 rg",
        "C 220/56409; M 200/51326; Y 170/43532; K 237/60710",
    ),
    ("R02", "1 1 1 rg", "все 0"),
    ("R03", "1 0 0 rg", "M 235/60326; Y 249/63865"),
    (
        "R04",
        "0.5 0.5 0.5 rg",
        "C 124/31933; M 100/25644; Y 99/25368; K 52/13319",
    ),
    (
        "R05",
        "/L cs 0 0 0 sc",
        "C 220/56409; M 200/51326; Y 170/43532; K 237/60710",
    ),
    ("R06", "/L cs 100 0 0 sc", "Y 0/2"),
    (
        "R07",
        "/L cs 50 0 0 sc",
        "C 130/33468; M 105/27098; Y 104/26738; K 62/15909",
    ),
    ("R08", "/L cs 50 100 -100 sc", "C 162/41544; M 211/54099"),
    (
        "R09",
        "/CR cs 0.5 0.5 0.5 sc",
        "C 124/31749; M 99/25470; Y 98/25214; K 50/13033",
    ),
    ("R10", "/ISR cs 1 0 0 sc", "M 235/60326; Y 249/63865"),
    (
        "R11",
        "/IPU cs 0 1 0 0 sc",
        "C 1/258; M 227/58164; Y 22/5765",
    ),
    ("R12", "/IIC cs 0 1 0 0 sc", "M 255/65535"),
    ("R13", "/IBA cs 0.5 0.25 0 0 sc", "C 127/32767; M 63/16383"),
    // R14: its own value by the standard (A2) — clamp 1.5 to the profile range, like R02.
    ("R14", "/IRg cs 1.5 1.5 1.5 sc", "все 0"),
    ("F01", "/FT0L cs 0.3 scn", "C 77/19736"),
    ("F02", "/FT0L cs 1 scn", "C 255/65535"),
    ("F03", "/FT0C cs 0.25 scn", "C 127/32767"),
    ("F04", "/FT0C cs 0.5 scn", "C 255/65535"),
    ("F05", "/FT0LZ cs 0.25 scn", "C 127/32767"),
    ("F06", "/FT0E cs 0.3 scn", "C 179/46055"),
    ("F07", "/FT0E3 cs 0.3 scn", "C 77/19736"),
    ("F08", "/FT0D cs 0.3 scn", "C 178/45797"),
    // F09 in gs — K 127/32767 (`cs` skipped); the engine — a refusal, 'draft' — a skip (A2).
    ("F09", "/FT0S cs 0.5 scn", "все 0"),
    ("F10", "/FT2 cs 0.5 scn", "C 70/17962"),
    ("F11", "/FT2n cs 0.5 scn", "C 230/58982"),
    ("F12", "/FT3 cs 0.5 scn", "C 51/13107"),
    ("F13", "/FT3 cs 0.5001 scn", "C 204/52430"),
    ("F14", "/FT4F cs 0.3 scn", "все 0"),
    ("F15", "/FT4R cs 0.35 scn", "C 102/26214"),
    ("F16", "/FT4U cs 0.5 scn", "C 85/21845"),
    ("F17", "/FT4Z cs 0.5 scn", "все 0"),
    ("F18", "/FT4X cs 0.3 scn", "C 76/19660"),
    (
        "O01",
        "/OP1 gs 0 1 0 0 k",
        "C 255/65535; M 255/65535; SpotA 255/65535",
    ),
    ("O02", "/OP0 gs 0 1 0 0 k", "M 255/65535; SpotA 255/65535"),
    ("O03", "0 1 0 0 k", "M 255/65535"),
    (
        "O04",
        "/OP1 gs 0.00196 1 0 0 k",
        "C 255/65535; M 255/65535; SpotA 255/65535",
    ),
    (
        "O05",
        "/OP1 gs 0.00197 1 0 0 k",
        "C 0/128; M 255/65535; SpotA 255/65535",
    ),
    (
        "O06",
        "/OP1 gs 0 0 0 0 k",
        "C 255/65535; M 102/26214; SpotA 255/65535",
    ),
    ("O07", "/OP0 gs 0 0 0 0 k", "SpotA 255/65535"),
    (
        "O08",
        "/OP1 gs 0 0 0 1 k",
        "C 255/65535; M 102/26214; K 255/65535; SpotA 255/65535",
    ),
    (
        "O09",
        "/OP1 gs /SB cs 1 scn",
        "C 255/65535; M 102/26214; SpotA 255/65535; SpotB 255/65535",
    ),
    (
        "O10",
        "/OP1 gs /SB cs 0 scn",
        "C 255/65535; M 102/26214; SpotA 255/65535",
    ),
    ("O11", "/SB cs 1 scn", "SpotB 255/65535"),
    (
        "O12",
        "/OP1 gs /SC cs 0 scn",
        "M 102/26214; SpotA 255/65535",
    ),
    (
        "O13",
        "/OP1 gs /SAll cs 0.5 scn",
        "C 127/32767; M 127/32767; Y 127/32767; K 127/32767; SpotA 127/32767; \
         SpotB 127/32767; cyan 127/32767; Spot 127/32767",
    ),
    (
        "O14",
        "/SNone cs 1 scn",
        "C 255/65535; M 102/26214; SpotA 255/65535",
    ),
    ("O15", "/OP1 gs /XN cs 1 scn", "C 255/65535"),
    (
        "O16",
        "/OP1 gs /NMB cs 0 1 scn",
        "C 255/65535; SpotA 255/65535; SpotB 255/65535",
    ),
    (
        "O17",
        "/OP1 gs /IO cs 0 sc",
        "C 255/65535; M 102/26214; SpotA 255/65535",
    ),
    (
        "O18",
        "/OP1 gs /IO cs 1 sc",
        "C 255/65535; M 102/26214; SpotA 255/65535",
    ),
    ("O19", "/OP1 gs /IO cs 3 sc", "M 102/26214; SpotA 255/65535"),
    ("O20", "/OP1 gs 0.5 g", "K 127/32767; SpotA 255/65535"),
    (
        "O21",
        "/OP1 gs 1 0 0 rg",
        "M 235/60326; Y 249/63865; SpotA 255/65535",
    ),
    (
        "O22",
        "/OP1 gs /L cs 50 0 0 sc",
        "C 130/33468; M 105/27098; Y 104/26738; K 62/15909; SpotA 255/65535",
    ),
    (
        "O23",
        "/OP1 gs /IPU cs 0 1 0 0 sc",
        "C 1/258; M 227/58164; Y 22/5765; SpotA 255/65535",
    ),
    (
        "O24",
        "/OP1 gs /IIC cs 0 1 0 0 sc",
        "C 255/65535; M 255/65535; SpotA 255/65535",
    ),
    ("O25", "/OPf gs 0 1 0 0 k", "M 255/65535"),
    (
        "O26",
        "/opt gs 0 1 0 0 k",
        "C 255/65535; M 255/65535; SpotA 255/65535",
    ),
    // O27: the gs complaint (G) — an interpreter repair; values — as in gs and in 'draft'.
    ("O27", "/OPM2 gs 0 1 0 0 k", "M 255/65535; SpotA 255/65535"),
    (
        "O28",
        "0 1 0 0 k /OP1 gs",
        "C 255/65535; M 255/65535; SpotA 255/65535",
    ),
    (
        "O29",
        "/OPf gs 0 1 0 0 K 3 w 0 0.5 m 1 0.5 l S",
        "C 255/65535; M 255/65535; SpotA 255/65535",
    ),
    (
        "O30",
        "/opt gs 0 1 0 0 K 3 w 0 0.5 m 1 0.5 l S",
        "M 255/65535",
    ),
    ("P01", "/SE cs 0.5 scn", "K 127/32767"),
    (
        "P03",
        "/SAll cs 0.5 scn",
        "C 127/32767; M 127/32767; Y 127/32767; K 127/32767; SpotA 127/32767; \
         SpotB 127/32767; cyan 127/32767; Spot 127/32767",
    ),
];

/// The cell content: base O for cases O, then the case and the painting.
pub fn content(id: &str, case: &str) -> String {
    let base = if id.starts_with('O') { BASE } else { "" };
    let paint = if case.ends_with(" S") {
        ""
    } else {
        " 0 0 1 1 re f"
    };
    format!("q {base}{case}{paint} Q")
}
