//
//
//

use super::values::{BARE, CELL, File, ISO_CMYK, ISO_GRAY, ISO_RGB, PLAIN, file};

pub struct Row {
    pub name: String,
    pub bytes: Vec<u8>,
    /// The inks, a space between them; `CMYK` letters for the process inks.
    pub inks: &'static str,
}

/// The output intent on the profile `output` of the rows.
const INTENT: &str = "/OutputIntents [<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile 100 0 R>>]";
const RGB: &str = "/Group <</S /Transparency /CS /DeviceRGB>>";
const GRAY: &str = "/Group <</S /Transparency /CS /DeviceGray>>";
/// The groups in the profile of the intent and in another one.
const OWN: &str = "/Group <</S /Transparency /CS [/ICCBased 100 0 R]>>";
const FOREIGN: &str = "/Group <</S /Transparency /CS [/ICCBased 101 0 R]>>";

fn rows(files: Vec<(File<'_>, &'static str)>, output: &[u8], other: &[u8]) -> Vec<Row> {
    let row = |(file, inks): (File<'_>, _)| Row {
        name: file.name(),
        bytes: file.bytes(output, other),
        inks,
    };
    files.into_iter().map(row).collect()
}

/// T3: a painting by the groups and the mode it stands in; a row for each path of the code.
/// `output` and `other` are two CMYK profiles.
pub fn group_rows(output: &[u8], other: &[u8]) -> Vec<Row> {
    let (gray, key) = ("0 g ~", "/OP gs 0 0 0 1 k ~");
    let (mixed, spot) = ("/DN cs 1 1 scn ~", "/SA cs 1 scn ~");
    let mut files: Vec<(File<'static>, &'static str)> = Vec::new();
    let mut push = |file: File<'static>, inks: &'static str| files.push((file, inks));

    // The group of the page, whatever its `/S`.
    for (page, content, inks) in [
        (RGB, gray, "CMYK"),
        ("/Group <</CS /DeviceRGB>>", gray, "CMYK"),
        (
            "/Group <</S /Transparency /ColorSpace /DeviceRGB>>",
            gray,
            "CMYK",
        ),
        ("/Group <</S /Transparency /CS /Foo>>", gray, "CMYK"),
        (GRAY, key, "K"),
        (RGB, key, "CMYK"),
        (FOREIGN, gray, "CMYK"),
        (OWN, gray, "K"),
        (RGB, mixed, "CMYK"),
        (FOREIGN, mixed, "CMYK Spot"),
        (RGB, "/SA cs 1 scn ~ /SB cs 1 scn ~", "SpotA SpotB"),
        (RGB, "/AL cs 1 scn ~", "All"),
    ] {
        push(file(content).page(page).catalog(INTENT), inks);
    }

    // The group of a form: one that is not isolated takes the space around it. The outermost
    // converting group gives the process inks, the innermost one keeps or drops the spots.
    push(file("/FX Do").with("FX", RGB, key), "K");
    for (page, group, body, inks) in [
        (GRAY, ISO_RGB, gray, "K"),
        (GRAY, ISO_CMYK, mixed, "K Spot"),
        (FOREIGN, ISO_RGB, mixed, "CMYK"),
    ] {
        push(
            file("/FX Do")
                .page(page)
                .catalog(INTENT)
                .with("FX", group, body),
            inks,
        );
    }

    // The ways of a space to the page.
    for content in [
        "/XN cs 1 scn ~",
        "q 100 0 0 100 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /DN ID ab EI Q",
        "/HD sh",
        "/Pattern cs /QD scn ~",
    ] {
        push(file(content).page(RGB), "CMYK");
    }
    push(
        file("q 100 0 0 100 0 0 cm /I9 Do Q").page(RGB).with(
            "I9",
            "/BitsPerComponent 8 /ColorSpace $DN",
            "ab",
        ),
        "CMYK",
    );
    push(
        file("/PD cs 1 1 /CU scn ~").page(RGB).with("CU", BARE, "~"),
        "CMYK",
    );

    // One space in two places of a page; the forms of the second row inherit it.
    push(
        file("/CY cs 1 scn ~ /FX Do").with("FX", ISO_RGB, "/CY cs 1 scn ~"),
        "CMYK",
    );
    push(
        file("/DN cs 1 1 scn /FY Do ~")
            .with("FX", ISO_CMYK, "~")
            .with("FY", ISO_GRAY, "/FX Do"),
        "CK Spot",
    );

    // The mode, over Cyan alone.
    push(
        file("/OP gs 1 0 0 0 k ~ /DF gs /SA cs 1 scn ~"),
        "CMYK SpotA",
    );
    push(
        file("/OP gs 1 0 0 0 k ~ /DF gs /FX Do").with("FX", ISO_CMYK, "/ND gs /SA cs 1 scn ~"),
        "CMYK SpotA",
    );
    push(file("/OP gs 1 0 0 0 k ~ /MU gs /SA cs 1 scn ~"), "C SpotA");
    push(
        file("/OP gs 1 0 0 0 k ~")
            .page("/Annots [<</Type /Annot /Subtype /Stamp /F 4 /Rect [0 0 100 100] /BM /Difference /AP <</N @FX>>>>]")
            .with("FX", "", spot),
        "CMYK SpotA",
    );
    // In a converting group a spot ink alone puts ink on the process plates by the mode too, its own
    // or that of a group inside; the outermost group gives the inks.
    let over = "/SA cs 1 scn ~ /DF gs /SB cs 1 scn ~";
    push(file(over).page(RGB), "CMYK SpotA SpotB");
    push(file(over).page(GRAY), "K SpotA SpotB");
    push(
        file("/SA cs 1 scn ~ /DF gs /FX Do").page(RGB).with(
            "FX",
            ISO_CMYK,
            "/ND gs /SB cs 1 scn ~",
        ),
        "CMYK SpotA SpotB",
    );
    // A tiling pattern is painted as one object by the mode of its painting (ISO 32000-2, 11.6.7).
    push(
        file("/OP gs 1 0 0 0 k ~ /DF gs /Pattern cs /CK scn ~").with("CK", CELL, key),
        "CMYK",
    );
    push(
        file("/OP gs 1 0 0 0 k ~ /DF gs /PU cs 0 0 0 1 /CU scn ~").with("CU", BARE, "/OP gs ~"),
        "CMYK",
    );
    rows(files, output, other)
}

/// T4: a region painted again, where the second run marks an ink by one bit of its word that the
/// first did not have.
pub fn repeat_rows(output: &[u8], other: &[u8]) -> Vec<Row> {
    let inherit = "~";
    let mut files: Vec<(File<'static>, &'static str)> = Vec::new();
    let mut push = |file: File<'static>, inks: &'static str| files.push((file, inks));

    // O, I and N: outside, inside DeviceGray, inside another group.
    for (content, inks) in [
        ("/OP gs /FG Do /FX Do", "CK"),
        ("/OP gs /FX Do /FG Do", "CK"),
        ("/FG Do /FR Do", "CMYK"),
    ] {
        push(
            file(content)
                .with("FX", "", "/CY cs 1 scn ~")
                .with("FG", ISO_GRAY, "/FX Do")
                .with("FR", ISO_RGB, "/FX Do"),
            inks,
        );
    }
    // S: the space around becomes CMYK.
    push(
        file("/FR Do /FS Do")
            .with("FX", "", "/DN cs 1 1 scn ~")
            .with("FR", ISO_RGB, "/FX Do")
            .with("FT", ISO_CMYK, "/FX Do")
            .with("FS", ISO_RGB, "/FT Do"),
        "CMYK Spot",
    );
    // A: the group around is composed by Difference; W: the painting is.
    push(
        file("/DF gs /FX Do /FY Do")
            .with("FX", "", "/ND gs /OP gs 1 0 0 0 k ~")
            .with("FY", PLAIN, "/FX Do"),
        "CMYK",
    );
    push(
        file("/FX Do /DF gs /FX Do").with("FX", "", "/OP gs 1 0 0 0 k ~"),
        "CMYK",
    );
    // The same modes inside a converting group: W, and W in DeviceGray, where it marks Black alone
    // and must not hide the four of another group; A of a group inside.
    push(
        file("/FX Do /DF gs /FX Do")
            .page(RGB)
            .with("FX", "", "/SA cs 1 scn ~"),
        "CMYK SpotA",
    );
    push(
        file("/FG Do /FR Do /FS Do")
            .with("FX", "", "/SA cs 1 scn ~")
            .with("FG", ISO_GRAY, "/DF gs /FX Do")
            .with("FR", ISO_RGB, "/FX Do")
            .with("FS", ISO_RGB, "/DF gs /FX Do"),
        "CMYK SpotA",
    );
    push(
        file("/FG Do /FR Do /FS Do")
            .with("FX", "", "/ND gs /SA cs 1 scn ~")
            .with("FY", PLAIN, "/FX Do")
            .with("FG", ISO_GRAY, "/DF gs /FY Do")
            .with("FR", ISO_RGB, "/FX Do")
            .with("FS", ISO_RGB, "/DF gs /FY Do"),
        "CMYK SpotA",
    );
    // f, s and m: overprint of fills, of strokes, and its mode.
    for (content, body) in [
        ("/OP gs /FX Do /OF gs /FX Do", "0 0 0 1 k ~"),
        (
            "/OP gs /FX Do /OS gs /FX Do",
            "0 0 0 1 K 20 w 20 20 50 50 re S",
        ),
        ("/OP gs /FX Do /OM gs /FX Do", "0 0 0 1 k ~"),
    ] {
        push(file(content).with("FX", "", body), "CMYK");
    }
    // The components of the fill and of the stroke, one after another.
    push(
        file(
            "/OP gs 0 0 0 0 k /FX Do 1 0 0 0 k /FX Do 0 1 0 0 k /FX Do 0 0 1 0 k /FX Do 0 0 0 1 k /FX Do",
        )
        .with("FX", "", inherit),
        "CMYK",
    );
    push(
        file(
            "0 0 0 0 K /FX Do 1 0 0 0 K /FX Do 0 1 0 0 K /FX Do 0 0 1 0 K /FX Do 0 0 0 1 K /FX Do",
        )
        .with("FX", "", "/OP gs 20 w 20 20 50 50 re S"),
        "CMYK",
    );
    // A component is seen outside alone: inside a group it says nothing.
    push(
        file("/OP gs 0 0 0 1 k /FX Do 1 0 0 0 k /FG Do /FX Do")
            .with("FX", "", inherit)
            .with("FG", ISO_GRAY, "/FX Do"),
        "CK",
    );
    // N1817: the stream that calls a form decides the space of its group.
    const DEFAULT: &str =
        "/Resources <</ColorSpace <</DefaultCMYK [/ICCBased 101 0 R]>> /XObject <</FX @FX>>>>";
    for content in ["/FX Do /FY Do", "/FY Do /FX Do"] {
        push(
            file(content)
                .with("FX", ISO_CMYK, "/OP gs 0 0 0 1 k ~")
                .with("FY", DEFAULT, "/FX Do"),
            "CMYK",
        );
    }
    // An inherited pattern: by the colour its cell begins with, and by its base colour.
    push(
        file("/OP gs 0 0 0 1 k /FY Do 1 0 0 0 k /FY Do")
            .with("CX", CELL, inherit)
            .with("FX", "", inherit)
            .with("FY", "", "/Pattern cs /CX scn /FX Do"),
        "CK",
    );
    push(
        file("/OP gs /PU cs 0 0 0 1 /CU scn /FX Do 1 0 0 0 /CU scn /FX Do")
            .with("CU", BARE, "/OP gs ~")
            .with("FX", "", inherit),
        "CK",
    );
    push(
        file("/OP gs /OU cs 0 0 0 1 scn /FX Do 1 0 0 0 scn /FX Do")
            .catalog(INTENT)
            .with("FX", "", inherit),
        "CK",
    );
    rows(files, output, other)
}
