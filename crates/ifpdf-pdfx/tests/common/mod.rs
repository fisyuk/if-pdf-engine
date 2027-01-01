//! Common parts of the `ifpdf-pdfx` tests: the base B_X4 of the P1b mutation pairs (`pairs.rs`) and
//! of the P2b guard (`guard.rs`).
#![allow(dead_code)]

use ifpdf_conform::{Options, Report};
use ifpdf_model::Bytes;
use ifpdf_pdfx::{check_bytes, registry_names};

pub const UUID: &str = "uuid:1b4e28ba-2fa1-11d2-883f-0016d3cca427";

#[derive(Clone)]
pub struct Base {
    pub catalog: String,
    pub page: String,
    pub header: String,
    pub props: Vec<String>,
    pub dc_prefix: String,
    pub meta_dict: String,
    pub hex: bool,
    pub intent: String,
    pub profile: Vec<u8>,
    pub info: String,
    pub trailer: String,
    pub trapnet: String,
    pub ap: String,
    /// Extra namespace declarations and `rdf:Description` attributes (with a leading space).
    pub description: String,
    /// Extra objects from number 10 (bodies).
    pub extra: Vec<String>,
    /// The dictionary of the `/Pages` node (object 2).
    pub pages: String,
    /// An object with an explicit number in a separate xref subsection (number, body).
    pub far: Option<(u32, String)>,
    /// `/N` of the output intent profile stream (object 6).
    pub profile_n: u8,
}

pub fn profile(version: [u8; 2], class: &[u8; 4], space: &[u8; 4]) -> Vec<u8> {
    let mut bytes = vec![0u8; 132];
    bytes[..4].copy_from_slice(&132u32.to_be_bytes());
    bytes[8..10].copy_from_slice(&version);
    bytes[12..16].copy_from_slice(class);
    bytes[16..20].copy_from_slice(space);
    bytes[20..24].copy_from_slice(b"Lab ");
    bytes[36..40].copy_from_slice(b"acsp");
    bytes
}

pub fn oci() -> &'static str {
    registry_names().find(|name| *name == "FOGRA39").unwrap()
}

impl Base {
    pub fn x4() -> Base {
        let p = |s: &str| s.to_string();
        Base {
            catalog: p("/Type /Catalog /Pages 2 0 R /Metadata 4 0 R /OutputIntents [5 0 R]"),
            page: p("/Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /TrimBox [10 10 602 782]"),
            header: p("id=\"W5M0MpCehiHzreSzNTczkc9d\""),
            props: vec![
                p("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>"),
                p(
                    "<DC:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Title</rdf:li></rdf:Alt></DC:title>",
                ),
                p("<xmp:CreateDate>2026-01-01T11:00:00Z</xmp:CreateDate>"),
                p("<xmp:ModifyDate>2026-01-02T10:00:00+00:00</xmp:ModifyDate>"),
                p("<xmp:MetadataDate>2026-01-02T10:00:00+00:00</xmp:MetadataDate>"),
                p("<xmp:CreatorTool>Tool</xmp:CreatorTool>"),
                p("<pdf:Producer>Producer</pdf:Producer>"),
                p("<pdf:Trapped>False</pdf:Trapped>"),
                format!("<xmpMM:DocumentID>{UUID}</xmpMM:DocumentID>"),
                p("<xmpMM:VersionID>1</xmpMM:VersionID>"),
                p("<xmpMM:RenditionClass>default</xmpMM:RenditionClass>"),
            ],
            dc_prefix: p("dc"),
            meta_dict: p("/Type /Metadata /Subtype /XML"),
            hex: false,
            intent: format!(
                "/Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({}) \
                 /RegistryName (http://www.color.org) /OutputCondition (Offset) /Info (Offset) \
                 /DestOutputProfile 6 0 R",
                oci()
            ),
            profile: profile([2, 0x10], b"prtr", b"CMYK"),
            info: p("/Title (Title) /Creator (Tool) /Producer (Producer) \
                 /CreationDate (D:20260101120000+01'00') /ModDate (D:20260102100000Z) \
                 /Trapped /False /GTS_PDFXVersion (PDF/X-4)"),
            trailer: p("/Info 7 0 R /ID [<0011> <0011>]"),
            trapnet: p("/Type /Annot /Subtype /TrapNet /Rect [0 0 0 0] /F 4 /AP << /N 9 0 R >>"),
            ap: p("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /PCM /DeviceCMYK"),
            description: String::new(),
            extra: Vec::new(),
            pages: p("/Type /Pages /Count 1 /Kids [3 0 R]"),
            far: None,
            profile_n: 4,
        }
    }

    pub fn x4p() -> Base {
        let mut base = Base::x4();
        base.props[0] = "<pdfxid:GTS_PDFXVersion>PDF/X-4p</pdfxid:GTS_PDFXVersion>".to_string();
        base.info = base.info.replace("(PDF/X-4)", "(PDF/X-4p)");
        base.intent = format!(
            "/Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({}) \
             /RegistryName (http://www.color.org) /OutputCondition (Offset) /Info (Offset) \
             /DestOutputProfileRef << /ProfileName (Profile) /CheckSum <00112233445566778899aabbccddeeff> \
             /ProfileCS (CMYK) /ICCVersion <02100000> \
             /URLs [<< /FS /URL /F (http://example.org/profile.icc) >>] >>",
            oci()
        );
        base
    }

    pub fn xmp(&self) -> String {
        let props = self
            .props
            .join("\n")
            .replace("DC:", &format!("{}:", self.dc_prefix));
        format!(
            "<?xpacket begin=\"\u{feff}\" {}?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
             <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
             <rdf:Description rdf:about=\"\" xmlns:{}=\"http://purl.org/dc/elements/1.1/\" \
             xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
             xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\" \
             xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\"{}>\n{props}\n</rdf:Description>\n\
             </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>",
            self.header, self.dc_prefix, self.description
        )
    }

    /// Object bodies 1… in order of numbers.
    pub fn bodies(&self) -> Vec<Vec<u8>> {
        fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
            let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream");
            out
        }
        let xmp = self.xmp().into_bytes();
        let metadata = if self.hex {
            let hex: String = xmp.iter().map(|b| format!("{b:02x}")).collect::<String>() + ">";
            stream(
                &format!("{} /Filter /ASCIIHexDecode", self.meta_dict),
                hex.as_bytes(),
            )
        } else {
            stream(&self.meta_dict, &xmp)
        };
        let mut objects: Vec<Vec<u8>> = vec![
            format!("<< {} >>", self.catalog).into_bytes(),
            format!("<< {} >>", self.pages).into_bytes(),
            format!("<< {} >>", self.page).into_bytes(),
            metadata,
            format!("<< {} >>", self.intent).into_bytes(),
            stream(&format!("/N {}", self.profile_n), &self.profile),
            format!("<< {} >>", self.info).into_bytes(),
            format!("<< {} >>", self.trapnet).into_bytes(),
            stream(&self.ap, b""),
        ];
        objects.extend(self.extra.iter().map(|body| body.clone().into_bytes()));
        objects
    }

    pub fn bytes(&self) -> Vec<u8> {
        let objects = self.bodies();
        let mut pdf = b"%PDF-1.6\n".to_vec();
        let mut offsets = Vec::new();
        for (index, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let far = self.far.as_ref().map(|(num, body)| {
            let offset = pdf.len();
            pdf.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
            (*num, offset)
        });
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        let mut size = objects.len() as u32 + 1;
        if let Some((num, offset)) = far {
            pdf.extend_from_slice(format!("{num} 1\n{offset:010} 00000 n \n").as_bytes());
            size = num + 1;
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {size} /Root 1 0 R {} >>\nstartxref\n{xref}\n%%EOF\n",
                self.trailer
            )
            .as_bytes(),
        );
        pdf
    }

    /// A file with an xref stream section: objects `packed` (not streams) in an `/ObjStm` without a
    /// filter, `dict` — extra keys of the `/ObjStm` dictionary (with a leading space).
    pub fn objstm(&self, packed: &[u32], dict: &str) -> Vec<u8> {
        let objects = self.bodies();
        let count = objects.len() as u32;
        let (container, section) = (count + 1, count + 2);
        let mut pdf = b"%PDF-1.6\n".to_vec();
        let mut entries: Vec<(u8, u32, u16)> = vec![(0, 0, 65535)];
        let (mut head, mut data) = (String::new(), Vec::new());
        for (index, body) in objects.iter().enumerate() {
            let num = index as u32 + 1;
            if let Some(slot) = packed.iter().position(|p| *p == num) {
                head.push_str(&format!("{num} {} ", data.len()));
                data.extend_from_slice(body);
                data.push(b' ');
                entries.push((2, container, slot as u16));
            } else {
                entries.push((1, pdf.len() as u32, 0));
                pdf.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
                pdf.extend_from_slice(body);
                pdf.extend_from_slice(b"\nendobj\n");
            }
        }
        let mut content = head.clone().into_bytes();
        content.extend_from_slice(&data);
        entries.push((1, pdf.len() as u32, 0));
        pdf.extend_from_slice(
            format!(
                "{container} 0 obj\n<< /Type /ObjStm /N {} /First {}{dict} /Length {} >>\nstream\n",
                packed.len(),
                head.len(),
                content.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&content);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
        let xref = pdf.len() as u32;
        entries.push((1, xref, 0));
        let mut table = Vec::new();
        for (kind, field, index) in &entries {
            table.push(*kind);
            table.extend_from_slice(&field.to_be_bytes());
            table.extend_from_slice(&index.to_be_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "{section} 0 obj\n<< /Type /XRef /Size {} /W [1 4 2] /Root 1 0 R {} /Length {} >>\nstream\n",
                section + 1,
                self.trailer,
                table.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&table);
        pdf.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        pdf
    }

    pub fn report(&self, part: Option<&'static ifpdf_conform::Part>) -> Report {
        check_bytes(
            Bytes::from(self.bytes()),
            &Options {
                part,
                limits: Default::default(),
            },
        )
        .unwrap()
    }

    pub fn set(&mut self, prefix: &str, to: Option<&str>) {
        let index = self
            .props
            .iter()
            .position(|p| p.starts_with(prefix))
            .unwrap();
        match to {
            Some(to) => self.props[index] = to.to_string(),
            None => {
                self.props.remove(index);
            }
        }
    }
}

/// `profile` with a tag table of one `A2B1` entry (ICC.1:2010 §7.3; 15930-1 §6.3.2): the
/// count 1 at byte 128, the entry, and 12 bytes of tag data; the size field follows.
pub fn with_a2b1(mut profile: Vec<u8>) -> Vec<u8> {
    profile.truncate(128);
    profile.extend_from_slice(&1u32.to_be_bytes());
    profile.extend_from_slice(b"A2B1");
    profile.extend_from_slice(&144u32.to_be_bytes());
    profile.extend_from_slice(&12u32.to_be_bytes());
    profile.extend_from_slice(b"mft2\0\0\0\0\0\0\0\0");
    let size = profile.len() as u32;
    profile[..4].copy_from_slice(&size.to_be_bytes());
    profile
}

/// Bases of the old parts: the B_X4 objects with the claim in `/Info` (T1, T28) and no `pdfxid`
/// property; the output intent is a registry entry with its profile (2.1, `prtr`, CMYK), `/Trapped
/// /False`.
pub fn old_base(version: &str, conformance: Option<&str>) -> Base {
    let mut b = Base::x4();
    b.props.remove(0);
    b.profile = with_a2b1(b.profile);
    swap(
        &mut b.info,
        "/GTS_PDFXVersion (PDF/X-4)",
        &format!("/GTS_PDFXVersion ({version})"),
    );
    if let Some(conformance) = conformance {
        b.info
            .push_str(&format!(" /GTS_PDFXConformance ({conformance})"));
    }
    b
}

/// B_X1a2001.
pub fn x1a2001() -> Base {
    old_base("PDF/X-1:2001", Some("PDF/X-1a:2001"))
}

/// B_X3_2002.
pub fn x3_2002() -> Base {
    old_base("PDF/X-3:2002", None)
}

/// B_X1a2003.
pub fn x1a2003() -> Base {
    old_base("PDF/X-1a:2003", None)
}

/// B_X3_2003.
pub fn x3_2003() -> Base {
    old_base("PDF/X-3:2003", None)
}

/// A stream body with data `data`.
pub fn stream(dict: &str, data: &str) -> String {
    format!(
        "<< {dict} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// A report by bytes with a part and limits.
pub fn report_bytes(
    bytes: Vec<u8>,
    part: Option<&'static ifpdf_conform::Part>,
    limits: ifpdf_conform::Limits,
) -> Report {
    check_bytes(Bytes::from(bytes), &Options { part, limits }).unwrap()
}

/// A base with trapping (`pairs.rs`, `trapping()`): TrapNet 8 on the page, `Trapped True`.
pub fn trapped() -> Base {
    let mut b = Base::x4();
    b.page.push_str(" /Annots [8 0 R]");
    b.set("<pdf:Trapped", Some("<pdf:Trapped>True</pdf:Trapped>"));
    swap(&mut b.info, "/Trapped /False", "/Trapped /True");
    b
}

/// `text` as a PDF string in UTF-16BE with its mark (ISO 32000-2, 7.9.2.2).
pub fn utf16(text: &str) -> String {
    let units: String = text
        .encode_utf16()
        .map(|unit| format!("{unit:04X}"))
        .collect();
    format!("<FEFF{units}>")
}

pub fn swap(text: &mut String, from: &str, to: &str) {
    assert!(text.contains(from), "no {from:?}");
    *text = text.replace(from, to);
}

/// A rule pair with veraPDF `--flavour 2b` (Principle (d), section 8 of `requirements.md`): the
/// rule X-4, tests of profile `PDFA-2B` 1.30.4 (clause, number), a mutation of the base is the
/// violating file. The satisfying file is the base itself. The synthetic condition of the 'partial'
/// pairs is in the case comment with a reference to the row of section 8.
pub struct VeraCase {
    pub name: &'static str,
    pub rule: &'static str,
    pub tests: &'static [(&'static str, &'static str)],
    pub mutate: fn(&mut Base),
}

/// Principle (d): on the base and on every mutation our verdict on the pair rule (an `error`
/// finding with part X-4) equals the veraPDF verdict on the pair's tests. A mutation gives a
/// finding, the base does not (otherwise the comparison is empty). No veraPDF — skipped (with
/// `PDFE_VERAPDF_REQUIRED=1` — a panic).
pub fn verapdf_agrees(tag: &str, base: &Base, cases: &[VeraCase]) {
    use ifpdf_conform::Level;
    use ifpdf_conform::testing::verapdf::{Flavour, VeraPdf};
    let Some(vera) = VeraPdf::find() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("pdfe-pdfx-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("base.pdf"), base.bytes()).unwrap();
    for case in cases {
        let mut mutated = base.clone();
        (case.mutate)(&mut mutated);
        std::fs::write(dir.join(format!("{}.pdf", case.name)), mutated.bytes()).unwrap();
    }
    let run = vera.validate(&dir, Flavour::A2b);
    std::fs::remove_dir_all(&dir).unwrap();
    let mut mismatches = Vec::new();
    for case in cases {
        for (file, violating) in [("base".to_string(), false), (case.name.to_string(), true)] {
            let mut b = base.clone();
            if violating {
                (case.mutate)(&mut b);
            }
            let ours = b
                .report(Some(&ifpdf_pdfx::X4))
                .findings
                .iter()
                .any(|f| f.level == Level::Error && f.rule == case.rule);
            assert_eq!(ours, violating, "{file}: {}", case.rule);
            let outcome = run.files.get(&format!("{file}.pdf")).unwrap();
            let theirs = case
                .tests
                .iter()
                .any(|(clause, test)| outcome.failed(clause, test));
            if ours != theirs {
                mismatches.push(format!(
                    "{file}: {} ours={ours} veraPDF={theirs} ({outcome:?})",
                    case.rule
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:#?}");
}

/// A 1×1 CMYK image.
pub const IMAGE: &str =
    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8";
/// A type 1 halftone.
pub const TONE: &str = "/HalftoneType 1 /Frequency 60 /Angle 0 /SpotFunction /Round";

/// The P3b base: in the page resources ExtGState 10 and image 12, content 11.
pub fn gs() -> Base {
    let mut b = Base::x4();
    b.page.push_str(
        " /Resources << /ExtGState << /G0 10 0 R >> /XObject << /Im0 12 0 R >> >> /Contents 11 0 R",
    );
    b.extra = vec![
        "<< /Type /ExtGState /CA 1 >>".to_string(),
        stream("", "/G0 gs /Im0 Do"),
        stream(IMAGE, "abcd"),
    ];
    b
}

/// The `add` keys in ExtGState 10 of the base [`gs`].
pub fn gstate(m: &mut Base, add: &str) {
    swap(&mut m.extra[0], "/CA 1", &format!("/CA 1 {add}"));
}

/// The P3b base with widget 10 on the page: appearance 11 (a form), in its resources ExtGState 12
/// and image 14; page content 13.
pub fn widget_gs() -> Base {
    let mut b = Base::x4();
    b.page.push_str(" /Annots [10 0 R] /Contents 13 0 R");
    b.extra = vec![
        "<< /Type /Annot /Subtype /Widget /FT /Btn /T (w) /Rect [0 0 0 0] /F 4 /AP << /N 11 0 R >> >>".to_string(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] \
             /Resources << /ExtGState << /G0 12 0 R >> /XObject << /Im0 14 0 R >> >>",
            "/G0 gs /Im0 Do",
        ),
        "<< /Type /ExtGState /CA 1 >>".to_string(),
        stream("", ""),
        stream(IMAGE, "abcd"),
    ];
    b
}

/// The P3b base with a `/PatternType 2` pattern 13 in the page resources of [`gs`]: shading 14, the
/// pattern's ExtGState is direct.
pub fn pattern2() -> Base {
    let mut b = gs();
    swap(
        &mut b.page,
        "/XObject",
        "/Pattern << /P0 13 0 R >> /XObject",
    );
    b.extra
        .push("<< /PatternType 2 /Shading 14 0 R /ExtGState << /CA 1 >> >>".to_string());
    b.extra.push(
        "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 1 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >>"
            .to_string(),
    );
    b
}

/// Base B_X4rgb (design "P4", "Checks"): B_X4 with an RGB output intent (a monitor-class RGB
/// profile) for DeviceGray and soft masks.
pub fn x4rgb() -> Base {
    let mut b = Base::x4();
    b.profile = profile([2, 0x10], b"mntr", b"RGB ");
    b.profile_n = 3;
    b
}

/// Stream `dict` with `data` as ASCIIHex (binary data in a text body).
pub fn hex_stream(dict: &str, data: &[u8]) -> String {
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect::<String>() + ">";
    stream(&format!("{dict} /Filter /ASCIIHexDecode"), &hex)
}

/// Tint transform of `inputs` components into DeviceCMYK (type 4: drop the inputs, give 0 0 0 1).
pub fn tint(inputs: usize) -> String {
    let domain = "0 1 ".repeat(inputs);
    let pops = "pop ".repeat(inputs);
    stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        &format!("{{ {pops}0 0 0 1 }}"),
    )
}

/// Content base of P4 on B_X4 (design "P4", "Checks"): the page paints DeviceCMYK, ICCBased RGB
/// with a profile other than the intent's (10), Separation `/Spot` with the DeviceCMYK alternate
/// (tint 11) and DeviceN `[/Cyan /Spot]` with `/Colorants` (tint 12). Page resources: `/ColorSpace`
/// and `/ExtGState` `/G0` (13); content 14.
pub fn painted() -> Base {
    let mut b = Base::x4();
    b.page.push_str(
        " /Resources << /ColorSpace << /RGB [/ICCBased 10 0 R] \
         /S [/Separation /Spot /DeviceCMYK 11 0 R] \
         /N [/DeviceN [/Cyan /Spot] /DeviceCMYK 12 0 R \
         << /Colorants << /Spot [/Separation /Spot /DeviceCMYK 11 0 R] >> >>] >> \
         /ExtGState << /G0 13 0 R >> >> /Contents 14 0 R",
    );
    b.extra = vec![
        hex_stream("/N 3", &profile([2, 0x10], b"mntr", b"RGB ")),
        tint(1),
        tint(2),
        "<< /Type /ExtGState /CA 1 >>".to_string(),
        stream("", PAINTED),
    ];
    b
}

/// Content of [`painted`].
pub const PAINTED: &str = "0 0 0 1 k 0 0 1 1 re f /RGB cs 1 0 0 sc 0 0 1 1 re f \
                           /S cs 1 sc 0 0 1 1 re f /N cs 1 1 sc 0 0 1 1 re f";

/// Replace the page content of a [`painted`] base.
pub fn paint(b: &mut Base, content: &str) {
    b.extra[4] = stream("", content);
}
