//! The P1 rules on synthetics: for each rule a file that violates it; the files of the other cases
//! satisfy it. Relations:
//! - our set of violated P1 rules = the set the case is built for (all three parts);
//!
//!
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeSet;

use common::{ID, framed_pdf, full, pdf};
use ifpdf_conform::testing::verapdf::{Flavour, VeraPdf};
use ifpdf_conform::{Level, Options, Part, RuleSet, Status};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, SET, check, check_bytes, check_bytes_with};

/// A case: the name, the bytes, the violated P1 rules of parts 2 and 3 and of part 1.
struct Case {
    name: &'static str,
    bytes: Vec<u8>,
    two: &'static [&'static str],
    one: &'static [&'static str],
}

fn case(
    name: &'static str,
    bytes: Vec<u8>,
    two: &'static [&'static str],
    one: &'static [&'static str],
) -> Case {
    Case {
        name,
        bytes,
        two,
        one,
    }
}

/// The catalog (1), `/Pages` (2), an A4 page (3) and the objects `extra` from number 4.
fn doc(catalog: &str, page: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    doc_with(catalog, page, extra, ID)
}

fn doc_with(catalog: &str, page: &str, extra: &[Vec<u8>], trailer: &str) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] {page} >>").into_bytes(),
    ];
    objects.extend(extra.iter().cloned());
    pdf(&objects, trailer)
}

/// A stream with dictionary `dict` and data `data`, `/Length` by the data.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// An annotation appearance — an empty form.
fn form() -> Vec<u8> {
    stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", b"")
}

/// An ICC profile: a 128-byte header and an empty tag table.
fn icc(class: &[u8; 4], space: &[u8; 4], major: u8) -> Vec<u8> {
    let mut header = vec![0u8; 132];
    header[0..4].copy_from_slice(&132u32.to_be_bytes());
    header[8] = major;
    header[9] = 0x10;
    header[12..16].copy_from_slice(class);
    header[16..20].copy_from_slice(space);
    header[20..24].copy_from_slice(b"XYZ ");
    header[36..40].copy_from_slice(b"acsp");
    let components = match space {
        b"GRAY" => 1,
        b"CMYK" => 4,
        _ => 3,
    };
    stream(&format!("/N {components}"), &header)
}

/// A page with one annotation (4) and an appearance (5).
fn annot(dict: &str) -> Vec<u8> {
    doc(
        "",
        "/Annots [4 0 R]",
        &[format!("<< /Type /Annot {dict} >>").into_bytes(), form()],
    )
}

const GOOD_ANNOT: &str = "/Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R >>";

/// A catalog with an `/OpenAction` action.
fn action(dict: &str) -> Vec<u8> {
    doc(&format!("/OpenAction << {dict} >>"), "", &[])
}

/// A form: the widget field `widget` (4) on a page, an appearance (5).
fn acroform(form_extra: &str, widget: &str) -> Vec<u8> {
    doc(
        &format!("/AcroForm << /Fields [4 0 R] {form_extra} >>"),
        "/Annots [4 0 R]",
        &[
            format!(
                "<< /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /F 4 /P 3 0 R /T (f) {widget} >>"
            )
            .into_bytes(),
            form(),
        ],
    )
}

/// A signature on a field's child: the child widget `kid` (4), a signature dictionary with
/// `Digest*` and a `/ByteRange` not over the file (5), the parent field `parent` (6) in `/Fields`;
/// `/Perms` — DocMDP.
fn sig_family(kid: &str, parent: &str) -> Vec<u8> {
    doc(
        "/Perms << /DocMDP 5 0 R >> /AcroForm << /Fields [6 0 R] /SigFlags 3 >>",
        "/Annots [4 0 R]",
        &[
            format!(
                "<< /Type /Annot /Subtype /Widget /Parent 6 0 R {kid} /Rect [0 0 0 0] /F 4 /P 3 0 R >>"
            )
            .into_bytes(),
            b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <00> \
              /Reference [<< /Type /SigRef /TransformMethod /DocMDP /DigestMethod /MD5 >>] >>".to_vec(),
            format!("<< {parent} /Kids [4 0 R] >>").into_bytes(),
        ],
    )
}

/// Layers: an OCG (4) and configurations.
fn layers(ocp: &str) -> Vec<u8> {
    layers_with("/OCGs [4 0 R]", ocp)
}

/// Layers: an OCG (4), an own `/OCGs` and configurations.
fn layers_with(ocgs: &str, ocp: &str) -> Vec<u8> {
    doc(
        &format!("/OCProperties << {ocgs} {ocp} >>"),
        "",
        &[b"<< /Type /OCG /Name (a) >>".to_vec()],
    )
}

/// The output intents of the catalog and the profiles from number 4.
fn intents(list: &str, profiles: &[Vec<u8>]) -> Vec<u8> {
    doc(&format!("/OutputIntents [{list}]"), "", profiles)
}

fn intent(subtype: &str, profile: u32, extra: &str) -> String {
    format!(
        "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier (x) \
         /DestOutputProfile {profile} 0 R {extra} >>"
    )
}

/// Object 4 in the catalog under the key `/X`.
fn with_x(body: Vec<u8>) -> Vec<u8> {
    doc("/X 4 0 R", "", &[body])
}

/// The bytes `prefix` before `%PDF-`; the offsets of the last xref section and of `startxref` are
/// from byte 0 of the input (shifted by the length of `prefix`).
fn from_zero(bytes: &[u8], prefix: &[u8]) -> Vec<u8> {
    let shift = prefix.len();
    let number = |digits: &[u8]| -> usize {
        std::str::from_utf8(digits)
            .expect("digits")
            .parse()
            .expect("number")
    };
    let start = bytes
        .windows(6)
        .rposition(|window| window == b"\nxref\n")
        .expect("xref")
        + 6;
    let trailer = start
        + bytes[start..]
            .windows(7)
            .position(|window| window == b"trailer")
            .expect("trailer");
    let mut out = prefix.to_vec();
    out.extend_from_slice(&bytes[..start]);
    for line in bytes[start..trailer].split_inclusive(|byte| *byte == b'\n') {
        if line.len() == 20 && line[17] == b'n' {
            out.extend_from_slice(format!("{:010}", number(&line[..10]) + shift).as_bytes());
            out.extend_from_slice(&line[10..]);
        } else {
            out.extend_from_slice(line);
        }
    }
    let tail = &bytes[trailer..];
    let at = tail
        .windows(10)
        .rposition(|window| window == b"startxref\n")
        .expect("startxref")
        + 10;
    let end = at
        + tail[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .expect("EOL");
    out.extend_from_slice(&tail[..at]);
    out.extend_from_slice((number(&tail[at..end]) + shift).to_string().as_bytes());
    out.extend_from_slice(&tail[end..]);
    out
}

/// Replace the bytes `from` with `to` of the same length.
fn patch(mut bytes: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len(), "replacement of the same length");
    let at = bytes
        .windows(from.len())
        .position(|window| window == from)
        .expect("there is something to replace");
    bytes[at..at + from.len()].copy_from_slice(to);
    bytes
}

/// A file with an xref stream (without a binary comment and `/ID`).
fn xref_stream() -> Vec<u8> {
    ifpdf_cos::testing::stream_document(
        "1.7",
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
        ],
    )
}

/// A linearized file (the first body is a `/Linearized` dictionary, `/L` is the file length): the
/// first-page section (the last `startxref` points to it) comes right after the bodies, the main
/// one — at the end of the file (ISO 32000-1, Annex F). The `/ID` is in the first-page trailer
/// (`head`) or the main one (`old`).
fn linearized(head: &str, old: &str) -> Vec<u8> {
    let objects = [
        b"<< /Linearized 1 /L 0000000000 >>".to_vec(),
        b"<< /Type /Catalog /Pages 3 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [4 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 3 0 R /MediaBox [0 0 595 842] >>".to_vec(),
    ];
    let base = patch(pdf(&objects, old), b"/Root 1 0 R", b"/Root 2 0 R");
    let at = base
        .windows(6)
        .rposition(|window| window == b"\nxref\n")
        .expect("xref")
        + 1;
    let section = |prev: usize| {
        format!(
            "xref\n0 1\n0000000000 65535 f\r\ntrailer\n<< /Size 5 /Root 2 0 R /Prev {prev:010} {head} >>\nstartxref\n0\n%%EOF\n"
        )
    };
    let size = section(0).len();
    let mut bytes = base[..at].to_vec();
    bytes.extend_from_slice(section(at + size).as_bytes());
    let text = String::from_utf8_lossy(&base[at..]).into_owned();
    let (main, _) = text.rsplit_once("startxref\n").expect("startxref");
    bytes.extend_from_slice(format!("{main}startxref\n{at}\n%%EOF\n").as_bytes());
    let length = format!("/L {:010}", bytes.len());
    patch(bytes, b"/L 0000000000", length.as_bytes())
}

/// A second `/ID`: the second string is different.
const ID2: &str = "/ID [<0123456789ABCDEF0123456789ABCDEF> <FFFF456789ABCDEF0123456789ABCDEF>]";

/// An appended update: the object `number` and an xref section with `/Prev` to the former
/// `startxref`; in the trailer — `/Root {root} 0 R` and `trailer`.
fn update(mut bytes: Vec<u8>, number: u32, root: u32, trailer: &str) -> Vec<u8> {
    let prev = {
        let text = String::from_utf8_lossy(&bytes);
        let tail = text.rsplit("startxref\n").next().expect("startxref");
        tail.lines()
            .next()
            .expect("number")
            .trim()
            .parse::<usize>()
            .expect("offset")
    };
    let offset = bytes.len();
    bytes.extend_from_slice(format!("{number} 0 obj\n<< /A 1 >>\nendobj\n").as_bytes());
    let xref = bytes.len();
    bytes.extend_from_slice(
        format!(
            "xref\n{number} 1\n{offset:010} 00000 n\r\ntrailer\n<< /Size {} /Root {root} 0 R /Prev {prev} {trailer} >>\nstartxref\n{xref}\n%%EOF\n",
            number + 1
        )
        .as_bytes(),
    );
    bytes
}

/// A piece with the object frame `n` by a template: `{n}` is the number.
fn framed(template: &str, number: u32, body: &str) -> Vec<u8> {
    template
        .replace("{n}", &number.to_string())
        .replace("{body}", body)
        .into_bytes()
}

/// A file where the frame of object 3 (the page) is given by a template.
fn frame(template: &str) -> Vec<u8> {
    let objects = vec![
        framed(
            "{n} 0 obj\n{body}\nendobj\n",
            1,
            "<< /Type /Catalog /Pages 2 0 R >>",
        ),
        framed(
            "{n} 0 obj\n{body}\nendobj\n",
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        ),
        framed(
            template,
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
        ),
    ];
    framed_pdf(&objects, ID)
}

fn cases() -> Vec<Case> {
    let base = doc("", "", &[]);
    let long_string = format!("/X ({})", "a".repeat(32_768));
    let longer_string = format!("/X ({})", "a".repeat(65_536));
    let big_array = format!("/X [{}]", "0 ".repeat(8_192));
    let big_dict = format!(
        "/X << {} >>",
        (0..4_096).map(|i| format!("/K{i} 0 ")).collect::<String>()
    );
    let long_name = format!("/X /{}", "n".repeat(128));
    vec![
        case("base", base.clone(), &[], &[]),
        case("full", full(), &["6.3.2-1", "6.3.2-2", "6.5.1-1"], &["6.5.3-2", "6.6.1-1"]),
        // 1: header
        case("header_2_0", patch(base.clone(), b"%PDF-1.7", b"%PDF-2.0"), &["6.1.2-1"], &[]),
        // Bytes before `%PDF-`: the parser reads offsets from `%`, the header is not at byte 0
        // (ISO 19005-2, 6.1.2); the comment after the header line is in place.
        case("header_junk", [b"SomeData\n".as_slice(), &base].concat(), &["6.1.2-1"], &["6.1.2-1"]),
        // The same, but the offsets are from byte 0 of the input: the parser does not cut the bytes
        // before `%PDF-`, the header line for 6.1.2-2 still starts with `%PDF-`.
        case("header_junk_zero", from_zero(&base, b"SomeData\n"), &["6.1.2-1"], &["6.1.2-1"]),
        case(
            "header_comment",
            patch(base.clone(), b"%\xE2\xE3\xCF\xD3", b"%abcd"),
            &["6.1.2-2"],
            &["6.1.2-2"],
        ),
        // 2: trailer, /ID, %%EOF
        case("id_missing", doc_with("", "", &[], ""), &["6.1.3-1"], &["6.1.3-1"]),
        // Linearized: the file trailer is the first-page trailer in all parts.
        case("id_first_page", linearized(ID, ""), &[], &[]),
        // Part 1, 6.1.3-4 (ISO 19005-1 Cor.2): equality is required when /ID is in both trailers;
        // veraPDF also catches /ID only in the main one (T30).
        case("id_main_only", linearized("", ID), &["6.1.3-1"], &["6.1.3-1"]),
        case("id_first_differs", linearized(ID, ID2), &[], &["6.1.3-4"]),
        // Linearized with an appended update: /L is not equal to the file length — the file is not
        // linearized (ISO 32000-1, Table F.1; ISO 19005-1 Cor.2, 6.1.3), the trailer is the last
        // one.
        case("lin_update_id", update(linearized(ID, ""), 5, 2, ID2), &[], &[]),
        case(
            "lin_update_no_id",
            update(linearized(ID, ""), 5, 2, ""),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        case(
            "id_first_empty",
            doc_with("", "", &[], "/ID [<> <0123456789ABCDEF0123456789ABCDEF>]"),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        case(
            "id_second_empty",
            doc_with("", "", &[], "/ID [<0123456789ABCDEF0123456789ABCDEF> <>]"),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        case(
            "id_both_empty",
            doc_with("", "", &[], "/ID [<> <>]"),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        // The /ID array and its strings are indirect objects: ISO 32000-1, Table 15 requires them
        // direct only with /Encrypt.
        case(
            "id_indirect",
            doc_with(
                "",
                "",
                &[b"[<0123456789ABCDEF0123456789ABCDEF> <0123456789ABCDEF0123456789ABCDEF>]"
                    .to_vec()],
                "/ID 4 0 R",
            ),
            &[],
            &[],
        ),
        case(
            "id_indirect_strings",
            doc_with(
                "",
                "",
                &[
                    b"<0123456789ABCDEF0123456789ABCDEF>".to_vec(),
                    b"<0123456789ABCDEF0123456789ABCDEF>".to_vec(),
                ],
                "/ID [4 0 R 5 0 R]",
            ),
            &[],
            &[],
        ),
        // A reference to a missing object is null (ISO 32000-1, 7.3.10), not an array.
        case(
            "id_indirect_missing",
            doc_with("", "", &[], "/ID 9 0 R"),
            &["6.1.3-1"],
            &["6.1.3-1"],
        ),
        case(
            "after_eof",
            [base.clone(), b"junk\n".to_vec()].concat(),
            &["6.1.3-3"],
            &["6.1.3-3"],
        ),
        // 3: xref
        case(
            "xref_double_space",
            patch_xref(&base, b"xref\n0 4\n", b"xref\n0  4\n"),
            &[],
            &["6.1.4-1"],
        ),
        case(
            "xref_eol",
            patch_xref(&base, b"\nxref\n", b"\nxref\n\n"),
            &["6.1.4-2"],
            &["6.1.4-2"],
        ),
        case("xref_stream", xref_stream(), &["6.1.2-2", "6.1.3-1"], &["6.1.2-2", "6.1.3-1", "6.1.4-3"]),
        // A scalar and a short array as an indirect object are read as direct.
        //
        case(
            "annot_flags_indirect",
            doc(
                "",
                "/Annots [4 0 R]",
                &[
                    b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 6 0 R /AP << /N 5 0 R >> >>".to_vec(),
                    form(),
                    b"2".to_vec(),
                ],
            ),
            &["6.3.2-2"],
            &["6.5.3-2"],
        ),
        case(
            "annot_subtype_indirect",
            doc(
                "",
                "/Annots [4 0 R]",
                &[
                    b"<< /Type /Annot /Subtype 6 0 R /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R >> >>".to_vec(),
                    form(),
                    b"/Square".to_vec(),
                ],
            ),
            &[],
            &[],
        ),
        case(
            "action_s_indirect",
            doc("/OpenAction << /S 4 0 R /JS (1) >>", "", &[b"/JavaScript".to_vec()]),
            &["6.5.1-1"],
            &["6.6.1-1"],
        ),
        case(
            "action_next_indirect",
            doc(
                "/OpenAction << /S /URI /URI (x) /Next 4 0 R >>",
                "",
                &[b"[<< /S /JavaScript /JS (1) >>]".to_vec()],
            ),
            &["6.5.1-1"],
            &["6.6.1-1"],
        ),
        case(
            "need_appearances_indirect",
            doc("/AcroForm << /Fields [] /NeedAppearances 4 0 R >>", "", &[b"true".to_vec()]),
            &["6.4.1-3"],
            &["6.9-1"],
        ),
        case(
            "filter_indirect",
            doc(
                "/X 4 0 R",
                "",
                &[
                    stream("/Filter 5 0 R", b"\x80\x0b\x60\x50\x22\x0c\x0c\x85\x01"),
                    b"/LZWDecode".to_vec(),
                ],
            ),
            &["6.1.7.2-1"],
            &["6.1.10-1"],
        ),
        case(
            "box_indirect",
            doc("", "/TrimBox [0 0 4 0 R 100]", &[b"2".to_vec()]),
            &["6.1.13-11"],
            &[],
        ),
        case(
            "oc_name_indirect",
            doc(
                "/OCProperties << /OCGs [4 0 R] /D << /Name 5 0 R /Order [4 0 R] >> >>",
                "",
                &[b"<< /Type /OCG /Name (a) >>".to_vec(), b"(d)".to_vec()],
            ),
            &[],
            &["6.1.13-1"],
        ),
        // `/FT /Sig` on the parent of a field: the signature is on the descendant field.
        //
        case(
            "sig_ft_inherited",
            sig_family("/T (k) /V 5 0 R", "/FT /Sig /T (s)"),
            &["6.1.12-2", "6.4.3-1"],
            &["6.9-2"],
        ),
        // A descendant without its own /FT and /T is a field widget, not a field: its /V is not the
        // signature of the field (there is no 6.4.3-1); 6.1.12-2 is by the signature from /Perms,
        // as for `perms_only_docmdp`.
        case(
            "sig_widget_value",
            sig_family("/V 5 0 R", "/FT /Sig /T (s)"),
            &["6.1.12-2"],
            &["6.9-2"],
        ),
        // 4: hexadecimal strings
        case("hex_odd", doc("/X <0A1>", "", &[]), &["6.1.6-1"], &["6.1.6-1"]),
        // `<0G>` in the catalog: `Document::open` does not accept it: the body is outside what is
        // parsed on open.
        case("hex_bad", with_x(b"<0G>".to_vec()), &["6.1.6-2"], &["6.1.6-2"]),

        // 5: streams
        case(
            "stream_length",
            with_x(b"<< /Length 4 >>\nstream\nabc\nendstream".to_vec()),
            &["6.1.7.1-1"],
            &["6.1.7-1"],
        ),
        // CRLF before `endstream`, `/Length` with CR: CR is the last byte of the data, the EOL is
        // LF.
        case(
            "stream_length_cr",
            with_x(b"<< /Length 4 >>\nstream\nabc\r\nendstream".to_vec()),
            &[],
            &[],
        ),
        // `stream` + CR without LF: `Document::open` does not accept it (`pdf.malformed`).
        case(
            "stream_no_eol",
            with_x(b"<< /Length 3 >>\nstream\nabcendstream".to_vec()),
            &["6.1.7.1-2"],
            &["6.1.7-2"],
        ),
        case(
            "stream_crlf_indirect_length",
            doc("/X 4 0 R", "", &[b"<< /Length 5 0 R >>\nstream\r\nabc\r\nendstream".to_vec(), b"3".to_vec()]),
            &[],
            &[],
        ),
        case(
            "stream_f",
            with_x(b"<< /Length 3 /F (ext.dat) >>\nstream\nabc\nendstream".to_vec()),
            &["6.1.7.1-3"],
            &["6.1.7-3"],
        ),
        // 6: filters
        case(
            "filter_lzw",
            with_x(stream("/Filter /LZWDecode", b"\x80\x0b\x60\x50\x22\x0c\x0c\x85\x01")),
            &["6.1.7.2-1"],
            &["6.1.10-1"],
        ),
        case(
            "filter_abbreviation",
            with_x(stream("/Filter /AHx", b"41>")),
            &["6.1.7.2-1"],
            &[],
        ),
        // 7: UTF-8 names
        case(
            "name_utf8",
            doc(
                "",
                "/Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R",
                &[
                    b"<< /Type /Font /Subtype /Type1 /BaseFont /Ab#FFcd >>".to_vec(),
                    stream("", b"BT /F1 12 Tf (a) Tj ET"),
                ],
            ),
            &["6.1.8-1"],
            &[],
        ),
        // 8: object frame
        case("frame_spaces", frame("{n}  0 obj\n{body}\nendobj\n"), &["6.1.9-1"], &["6.1.8-1"]),
        case("frame_obj_eol", frame("{n} 0 obj {body}\nendobj\n"), &["6.1.9-1"], &["6.1.8-1"]),
        case("frame_endobj_eol", frame("{n} 0 obj\n{body} endobj\n"), &["6.1.9-1"], &["6.1.8-1"]),
        case("frame_crlf", frame("{n} 0 obj\r\n{body}\r\nendobj\r\n"), &[], &[]),
        // 9: /Perms
        case(
            "perms_key",
            doc("/Perms << /Foo 4 0 R >>", "", &[b"<< /Type /Sig >>".to_vec()]),
            &["6.1.12-1"],
            &[],
        ),
        case(
            "perms_digest",
            doc(
                "/Perms << /DocMDP 5 0 R >> /AcroForm << /Fields [4 0 R] /SigFlags 3 >>",
                "/Annots [4 0 R]",
                &[
                    b"<< /Type /Annot /Subtype /Widget /FT /Sig /T (s) /V 5 0 R /Rect [0 0 0 0] /F 4 /P 3 0 R >>".to_vec(),
                    b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <00> \
                      /Reference [<< /Type /SigRef /TransformMethod /DocMDP /DigestMethod /MD5 >>] >>".to_vec(),
                ],
            ),
            &["6.1.12-2", "6.4.3-1"],
            &["6.9-2"],
        ),
        case(
            "perms_only_docmdp",
            doc(
                "/Perms << /DocMDP 4 0 R >>",
                "",
                &[b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <00> \
                    /Reference [<< /Type /SigRef /TransformMethod /DocMDP /DigestMethod /MD5 >>] >>".to_vec()],
            ),
            &["6.1.12-2"],
            &[],
        ),
        // 10: limits
        case("int_big", doc("/X 2147483648", "", &[]), &["6.1.13-1"], &["6.1.12-1"]),
        case("real_32768", doc("/X 32768.0", "", &[]), &[], &["6.1.12-2"]),
        case(
            "real_huge",
            doc(&format!("/X {}.0", "4".repeat(39)), "", &[]),
            &["6.1.13-2"],
            &["6.1.12-2"],
        ),
        case(
            "real_tiny",
            doc(&format!("/X 0.{}1", "0".repeat(40)), "", &[]),
            &["6.1.13-5"],
            &[],
        ),
        case("string_32768", doc(&long_string, "", &[]), &["6.1.13-3"], &[]),
        case("string_65536", doc(&longer_string, "", &[]), &["6.1.13-3"], &["6.1.12-3"]),
        case("name_128", doc(&long_name, "", &[]), &["6.1.13-4"], &["6.1.12-4"]),
        case("array_8192", doc(&big_array, "", &[]), &[], &["6.1.12-5"]),
        case("dict_4096", doc(&big_dict, "", &[]), &[], &["6.1.12-6"]),
        // 12: boxes
        case(
            "box_small",
            patch(base.clone(), b"/MediaBox [0 0 595 842]", b"/MediaBox [0 0 2.0 842]"),
            &["6.1.13-11"],
            &[],
        ),
        case("box_trim_big", doc("", "/TrimBox [0 0 20000 100]", &[]), &["6.1.13-11"], &[]),
        // 15: output intent
        case(
            "intent_good",
            intents(&intent("GTS_PDFA1", 4, ""), &[icc(b"prtr", b"CMYK", 2)]),
            &[],
            &[],
        ),
        case(
            "intent_class",
            intents(&intent("GTS_PDFA1", 4, ""), &[icc(b"scnr", b"RGB ", 2)]),
            &["6.2.3-1"],
            &["6.2.2-1"],
        ),
        case(
            "intent_v4",
            intents(&intent("GTS_PDFA1", 4, ""), &[icc(b"mntr", b"RGB ", 4)]),
            &[],
            &["6.2.2-1"],
        ),
        case(
            "intent_two_profiles",
            intents(
                &format!("{} {}", intent("GTS_PDFA1", 4, ""), intent("GTS_PDFX", 5, "")),
                &[icc(b"prtr", b"CMYK", 2), icc(b"prtr", b"CMYK", 2)],
            ),
            &["6.2.3-2"],
            &["6.2.2-2"],
        ),
        case(
            "intent_profile_ref",
            intents(
                &intent("GTS_PDFX", 4, "/DestOutputProfileRef << /URLs [(http://x)] >>"),
                &[icc(b"prtr", b"CMYK", 2)],
            ),
            &["6.2.3-3"],
            &[],
        ),
        // 36–39: annotations
        case("annot_good", annot(GOOD_ANNOT), &[], &[]),
        case(
            "annot_3d",
            annot("/Subtype /3D /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R >>"),
            &["6.3.1-1"],
            &["6.5.2-1"],
        ),
        case(
            "annot_polygon",
            annot("/Subtype /Polygon /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R >>"),
            &[],
            &["6.5.2-1"],
        ),
        case(
            "annot_no_f",
            annot("/Subtype /Square /Rect [0 0 10 10] /AP << /N 5 0 R >>"),
            &["6.3.2-1"],
            &["6.5.3-2"],
        ),
        case(
            "annot_hidden",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 6 /AP << /N 5 0 R >>"),
            &["6.3.2-2"],
            &["6.5.3-2"],
        ),
        case(
            "annot_toggle_no_view",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 260 /AP << /N 5 0 R >>"),
            &["6.3.2-2"],
            &[],
        ),
        case(
            "annot_ca",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4 /CA 0.5 /AP << /N 5 0 R >>"),
            &[],
            &["6.5.3-1"],
        ),
        case(
            "annot_c",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4 /C [1 0 0] /AP << /N 5 0 R >>"),
            &[],
            &["6.5.3-3"],
        ),
        case(
            "annot_no_ap",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4"),
            &["6.3.3-1"],
            &[],
        ),
        case(
            "annot_ap_d",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 5 0 R /D 5 0 R >>"),
            &["6.3.3-2"],
            &["6.5.3-4"],
        ),
        case(
            "annot_n_dict",
            annot("/Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N << /On 5 0 R >> >>"),
            &["6.3.3-4"],
            &["6.5.3-6"],
        ),
        case(
            "widget_btn_stream",
            acroform("", "/FT /Btn /AP << /N 5 0 R >>"),
            &["6.3.3-3"],
            &["6.5.3-5"],
        ),
        case("widget_no_ap", acroform("", "/FT /Tx"), &["6.3.3-1"], &["6.9-2"]),
        // 40: forms
        case("widget_good", acroform("", "/FT /Tx /AP << /N 5 0 R >>"), &[], &[]),
        case(
            "widget_a",
            acroform("", "/FT /Tx /AP << /N 5 0 R >> /A << /S /URI /URI (http://x) >>"),
            &["6.4.1-1"],
            &["6.6.1-3"],
        ),
        case(
            "widget_aa",
            acroform("", "/FT /Tx /AP << /N 5 0 R >> /AA << /E << /S /URI /URI (http://x) >> >>"),
            &["6.4.1-1", "6.4.1-2"],
            &["6.6.2-1", "6.6.2-2"],
        ),
        case(
            "need_appearances",
            acroform("/NeedAppearances true", "/FT /Tx /AP << /N 5 0 R >>"),
            &["6.4.1-3"],
            &["6.9-1"],
        ),
        case(
            "xfa",
            acroform("/XFA (x)", "/FT /Tx /AP << /N 5 0 R >>"),
            &["6.4.2-1"],
            &[],
        ),
        case("needs_rendering", doc("/NeedsRendering true", "", &[]), &["6.4.2-2"], &[]),
        case("needs_rendering_false", doc("/NeedsRendering false", "", &[]), &["6.4.2-2"], &[]),
        // 41: signature
        case(
            "signature_range",
            doc(
                "/AcroForm << /Fields [4 0 R] /SigFlags 3 >>",
                "/Annots [4 0 R]",
                &[
                    b"<< /Type /Annot /Subtype /Widget /FT /Sig /T (s) /V 5 0 R /Rect [0 0 0 0] /F 4 /P 3 0 R >>".to_vec(),
                    b"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <00> >>".to_vec(),
                ],
            ),
            &["6.4.3-1"],
            &["6.9-2"],
        ),
        // 42: actions
        case("action_javascript", action("/S /JavaScript /JS (x)"), &["6.5.1-1"], &["6.6.1-1"]),
        case("action_hide", action("/S /Hide /T (x)"), &["6.5.1-1"], &["6.6.1-1"]),
        case("action_named", action("/S /Named /N /Print"), &["6.5.1-2"], &["6.6.1-2"]),
        case("action_named_ok", action("/S /Named /N /NextPage"), &[], &[]),
        case(
            "action_next",
            action("/S /URI /URI (http://x) /Next [<< /S /Launch /F (a) >>]"),
            &["6.5.1-1"],
            &["6.6.1-1"],
        ),
        case("action_unknown", action("/S /Foo"), &[], &[]),
        case("action_setocgstate", action("/S /SetOCGState /State []"), &["6.5.1-1"], &[]),
        case(
            "javascript_not_action",
            doc("/A << /S /JavaScript /JS (x) >>", "", &[]),
            &[],
            &[],
        ),
        // 43: /AA
        case(
            "catalog_aa",
            doc("/AA << /WC << /S /URI /URI (http://x) >> >>", "", &[]),
            &["6.5.2-1"],
            &["6.6.2-3"],
        ),
        case(
            "page_aa",
            doc("", "/AA << /O << /S /URI /URI (http://x) >> >>", &[]),
            &["6.5.2-2"],
            &[],
        ),
        // 49: layers
        case("oc_good", layers("/D << /Name (d) /Order [4 0 R] >>"), &[], &["6.1.13-1"]),
        case("oc_no_name", layers("/D << /Order [4 0 R] >>"), &["6.9-1"], &["6.1.13-1"]),
        case(
            "oc_duplicate",
            layers("/D << /Name (d) >> /Configs [<< /Name (d) >>]"),
            &["6.9-2"],
            &["6.1.13-1"],
        ),
        case("oc_order", layers("/D << /Name (d) /Order [] >>"), &["6.9-3"], &["6.1.13-1"]),
        // Two OCGs with one /Name, one of them in /Order: 'references to all OCGs' (ISO 19005-2,
        // 6.9) is by objects, not by names.
        case(
            "oc_order_same_name",
            doc(
                "/OCProperties << /OCGs [4 0 R 5 0 R] /D << /Name (d) /Order [4 0 R] >> >>",
                "",
                &[
                    b"<< /Type /OCG /Name (a) >>".to_vec(),
                    b"<< /Type /OCG /Name (a) >>".to_vec(),
                ],
            ),
            &["6.9-3"],
            &["6.1.13-1"],
        ),
        // An /OCGs reference to a missing object is null (ISO 32000-1, 7.3.10), not an OCG.
        case(
            "oc_ocgs_null",
            layers_with("/OCGs [4 0 R 9 0 R]", "/D << /Name (d) /Order [4 0 R] >>"),
            &[],
            &["6.1.13-1"],
        ),
        case(
            "oc_as",
            layers("/D << /Name (d) /AS [<< /Event /View /Category [/View] /OCGs [4 0 R] >>] >>"),
            &["6.9-4"],
            &["6.1.13-1"],
        ),
        // 50, 51
        case(
            "alternate_presentations",
            doc("/Names << /AlternatePresentations << /Names [] >> >>", "", &[]),
            &["6.10-1"],
            &[],
        ),
        case("pres_steps", doc("", "/PresSteps << /Type /NavNode >>", &[]), &["6.10-2"], &[]),
        case("requirements", doc("/Requirements []", "", &[]), &["6.11-1"], &[]),
    ]
}

/// Replace in the xref table (nothing shifts after `startxref`: the table is at the end).
fn patch_xref(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = bytes
        .windows(from.len())
        .rposition(|window| window == from)
        .expect("there is something to replace");
    [&bytes[..at], to, &bytes[at + from.len()..]].concat()
}

//
//
const EXCEPTIONS: &[(&str, u8, &str, &str)] = &[
    // T24: an empty /ID string, either one, is a violation; veraPDF 2b catches only both, 1b
    // neither.
    ("id_first_empty", 1, "6.1.3-1", "Т24"),
    ("id_first_empty", 2, "6.1.3-1", "Т24"),
    ("id_first_empty", 3, "6.1.3-1", "Т24"),
    ("id_second_empty", 1, "6.1.3-1", "Т24"),
    ("id_second_empty", 2, "6.1.3-1", "Т24"),
    ("id_second_empty", 3, "6.1.3-1", "Т24"),
    ("id_both_empty", 1, "6.1.3-1", "Т24"),
    // T30: ISO 19005-1 Cor.2, 6.1.3 — 'if the ID keyword is present in both the first page trailer
    // dictionary and the last trailer dictionary'; /ID only in the main trailer does not fall under
    // the rule, veraPDF catches it.
    ("id_main_only", 1, "6.1.3-4", "Т30"),
    // T36: ISO 19005-2, 6.1.2 — 'The file header shall begin at byte zero'; with offsets from byte
    // 0 veraPDF does not catch bytes before `%PDF-`.
    ("header_junk_zero", 1, "6.1.2-1", "Т36"),
    ("header_junk_zero", 2, "6.1.2-1", "Т36"),
    ("header_junk_zero", 3, "6.1.2-1", "Т36"),
    // T23: a type outside the ISO lists is not a violation; veraPDF permits by a list.
    ("action_unknown", 1, "6.6.1-1", "Т23"),
    ("action_unknown", 2, "6.5.1-1", "Т23"),
    ("action_unknown", 3, "6.5.1-1", "Т23"),
    // T6, T23: part 1 — SetOCGState (PDF 1.5) is not in the list of 6.6.1.
    ("action_setocgstate", 1, "6.6.1-1", "T6, T23"),
    // Interpretation of ISO 19005-2 and -3, clause 6.1.12: 'If DocMDP is present, then the
    // Signature References dictionary … shall not contain … DigestMethod' — the references of any
    // DocMDP signature, including one only from /Perms; veraPDF looks at the signatures of fields.
    (
        "perms_only_docmdp",
        2,
        "6.1.12-2",
        "interpretation of ISO, clause 6.1.12",
    ),
    (
        "perms_only_docmdp",
        3,
        "6.1.12-2",
        "interpretation of ISO, clause 6.1.12",
    ),
    (
        "sig_widget_value",
        2,
        "6.1.12-2",
        "interpretation of ISO, clause 6.1.12",
    ),
    (
        "sig_widget_value",
        3,
        "6.1.12-2",
        "interpretation of ISO, clause 6.1.12",
    ),
    // Interpretation of ISO 19005-2 and -3, clause 6.9: 'shall contain references to all OCGs in
    // the conforming file' — by objects; veraPDF compares OCGs with /Order by /Name.
    (
        "oc_order_same_name",
        2,
        "6.9-3",
        "interpretation of ISO, clause 6.9",
    ),
    (
        "oc_order_same_name",
        3,
        "6.9-3",
        "interpretation of ISO, clause 6.9",
    ),
    // Interpretation of ISO 19005-2 and -3, clause 6.4.2: 'a document's Catalog shall not contain
    // the NeedsRendering key' — the mere presence of the key is a violation; veraPDF catches only
    // true.
    (
        "needs_rendering_false",
        2,
        "6.4.2-2",
        "interpretation of ISO, clause 6.4.2",
    ),
    (
        "needs_rendering_false",
        3,
        "6.4.2-2",
        "interpretation of ISO, clause 6.4.2",
    ),
];

/// P1 rules of part `part` with status `Checked`.
fn p1_rules(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| entry.landing == "P1" && entry.rule.status == Status::Checked)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| entry.rule.id)
        .collect()
}

fn number(part: &Part) -> u8 {
    if *part == A1B {
        1
    } else if *part == A2B {
        2
    } else {
        3
    }
}

/// Our violated P1 rules (id tails without `pdfa<n>:`).
fn ours(bytes: &[u8], part: &'static Part) -> BTreeSet<String> {
    let rules = p1_rules(part);
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    let report = check_bytes(Bytes::from(bytes.to_vec()), &options).expect("check");
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&finding.rule))
        .filter_map(|finding| {
            finding
                .rule
                .split_once(':')
                .map(|(_, tail)| tail.to_owned())
        })
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for part in [&A1B, &A2B, &A3B] {
            let declared: BTreeSet<String> = if number(part) == 1 {
                case.one
            } else {
                case.two
            }
            .iter()
            .map(|tail| (*tail).to_owned())
            .collect();
            let found = ours(&case.bytes, part);
            if found != declared {
                wrong.push(format!(
                    "{} по {}: {found:?} вместо {declared:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_p1_rule_has_a_violating_case() {
    let cases = cases();
    // Without a case: `/Encrypt` is not opened by `Document::open` (`pdf.encrypted`; 6.1.3-2 is
    // `check_bytes`, T4); 8,388,608 objects is a file > 160 MB. Part 1 6.1.2-1 is `header_junk`.
    let without = [
        "pdfa1:6.1.3-2",
        "pdfa2:6.1.3-2",
        "pdfa3:6.1.3-2",
        "pdfa1:6.1.12-7",
        "pdfa2:6.1.13-7",
        "pdfa3:6.1.13-7",
    ];
    for part in [&A1B, &A2B, &A3B] {
        for rule in p1_rules(part) {
            let tail = rule.split_once(':').map(|(_, tail)| tail).unwrap_or(rule);
            let covered = cases.iter().any(|case| {
                if number(part) == 1 {
                    case.one
                } else {
                    case.two
                }
                .contains(&tail)
            });
            assert!(covered || without.contains(&rule), "{rule} has no case");
        }
    }
}

#[test]
fn verapdf_agrees_on_p1_rules() {
    let Some(vera) = VeraPdf::find() else {
        return;
    };
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p1-{}", std::process::id()));
    let dir = root.join("cases");
    std::fs::create_dir_all(&dir).expect("folder");
    let cases = cases();
    for (index, case) in cases.iter().enumerate() {
        std::fs::write(dir.join(format!("{index}.pdf")), &case.bytes).expect("file");
    }
    let mut mismatches = Vec::new();
    let mut pairs = 0usize;
    for (flavour, part) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ] {
        let run = vera.validate(&dir, flavour);
        for (index, case) in cases.iter().enumerate() {
            let outcome = run
                .files
                .get(&format!("{index}.pdf"))
                .expect("outcome of the file");
            let ours = ours(&case.bytes, part);
            for rule in p1_rules(part) {
                let tail = rule.split_once(':').map(|(_, tail)| tail).unwrap_or(rule);
                let (clause, test) = tail.rsplit_once('-').expect("clause and number");
                let theirs = outcome.failed(clause, test);
                let mine = ours.contains(tail);
                pairs += 1;
                let excused = EXCEPTIONS
                    .iter()
                    .any(|(name, n, r, _)| *name == case.name && *n == number(part) && *r == tail);
                if mine != theirs && !excused {
                    mismatches.push(format!(
                        "{} {} {tail}: ours {mine}, veraPDF {theirs}",
                        case.name, part.name
                    ));
                }
                if mine == theirs && excused {
                    mismatches.push(format!(
                        "{} {} {tail}: the exception is not needed",
                        case.name, part.name
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).ok();
    println!(
        "P1: 'file, rule' pairs {pairs}, divergences {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "divergences from veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// T3: a byte violation in the body of an earlier revision is a finding.
#[test]
fn bytes_rules_read_previous_revisions() {
    let first = doc("/X <0A1>", "", &[]);
    let startxref = {
        let text = String::from_utf8_lossy(&first);
        let tail = text.rsplit("startxref\n").next().expect("startxref");
        tail.lines()
            .next()
            .expect("number")
            .trim()
            .parse::<usize>()
            .expect("offset")
    };
    let mut bytes = first.clone();
    let offset = bytes.len();
    bytes.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let xref = bytes.len();
    bytes.extend_from_slice(
        format!(
            "xref\n1 1\n{offset:010} 00000 n\r\ntrailer\n<< /Size 4 /Root 1 0 R /Prev {startxref} {ID} >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .as_bytes(),
    );
    for part in [&A1B, &A2B] {
        let tails = ours(&bytes, part);
        assert!(tails.contains("6.1.6-1"), "{}: {tails:?}", part.name);
    }
    let latest = ours(&doc("", "", &[]), &A2B);
    assert!(latest.is_empty());
}

/// Non-interference: `check` does not change the document.
#[test]
fn check_does_not_change_the_document() {
    let doc = Document::open(Bytes::from(full()), &Limits::default()).expect("opens");
    let fingerprint = |doc: &Document| {
        let store = doc.store();
        (
            store.changed().count(),
            store.next_id(),
            doc.catalog().clone(),
        )
    };
    let before = fingerprint(&doc);
    let options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    check(&doc, &options).expect("check");
    assert_eq!(fingerprint(&doc), before);
}

/// Determinism: two processes give one report. Only the report lines (label `REPORT`) are compared,
/// without the libtest service output of the child process (it holds the run time).
#[test]
fn two_processes_give_one_report() {
    const CHILD: &str = "PDFE_PDFA_P1_CHILD";
    const REPORT: &str = "отчёт: ";
    if std::env::var_os(CHILD).is_some() {
        for part in [&A1B, &A2B] {
            let options = Options {
                part: Some(part),
                ..Options::default()
            };
            let report = check_bytes(Bytes::from(full()), &options).expect("check");
            println!("{REPORT}{:?}", report.findings);
        }
        return;
    }
    let exe = std::env::current_exe().expect("test");
    let run = || {
        let output = std::process::Command::new(&exe)
            .args(["--exact", "two_processes_give_one_report", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("child process");
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).expect("UTF-8");
        let lines: Vec<String> = stdout
            .lines()
            .filter(|line| line.starts_with(REPORT))
            .map(str::to_owned)
            .collect();
        assert_eq!(lines.len(), 2, "report lines: {stdout}");
        lines.join("\n")
    };
    let first = run();
    assert!(
        first.contains("6.5.1-1"),
        "report of the child process: {first}"
    );
    assert_eq!(first, run());
}

/// Bombs: a long `/Next` chain, a `/Next` cycle, a `/Parent` cycle of fields and bookmarks — no
/// panics and no hangs; the time of the chain grows linearly.
#[test]
fn bombs_end_in_linear_time() {
    let chain = |length: u32| {
        let mut extra = Vec::new();
        for index in 0..length {
            let next = if index + 1 < length {
                format!("/Next {} 0 R", index + 5)
            } else {
                String::new()
            };
            extra.push(format!("<< /S /URI /URI (x) {next} >>").into_bytes());
        }
        doc("/OpenAction 4 0 R", "", &extra)
    };
    // The least of `cpu_time::ROUNDS` thread-CPU samples per length, the two lengths taking
    // turns.
    let chains = [chain(20_000), chain(40_000)];
    let [short, long] = cpu_time::least(cpu_time::ROUNDS, |index| {
        cpu_time::spent(|| ours(&chains[index], &A2B)).0
    })
    .map(|time| time.as_secs_f64());
    println!("chain /Next: 20,000 — {short:.3} s, 40,000 — {long:.3} s");
    assert!(
        long < short * 4.0 + 0.5,
        "time is not linear: {short} → {long}"
    );
    let cycle = doc(
        "/OpenAction 4 0 R /Outlines 6 0 R /AcroForm << /Fields [8 0 R] >>",
        "",
        &[
            b"<< /S /URI /URI (x) /Next 5 0 R >>".to_vec(),
            b"<< /S /URI /URI (y) /Next 4 0 R >>".to_vec(),
            b"<< /First 7 0 R >>".to_vec(),
            b"<< /Title (a) /Next 7 0 R /First 7 0 R >>".to_vec(),
            b"<< /T (a) /Kids [9 0 R] >>".to_vec(),
            b"<< /T (b) /Kids [8 0 R] /Parent 8 0 R >>".to_vec(),
        ],
    );
    assert!(ours(&cycle, &A2B).is_empty());
}

/// A catalog with `/Metadata` does not hinder the P1 rules (the claim path).
#[test]
fn claimed_file_is_checked_by_claim() {
    let bytes = common::minimal(Some(&common::packet(&common::claim_elements("2", "B"))));
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("opens");
    let report = check(&doc, &Options::default()).expect("check");
    assert_eq!(report.part, Some(&A2B));
    let p1 = p1_rules(&A2B);
    assert!(
        report
            .findings
            .iter()
            .all(|finding| !p1.contains(&finding.rule))
    );
}

/// A part 2 report with the ceilings of steps `items` and of decompression `decoded`.
fn report_with(bytes: &[u8], items: u64, decoded: u64) -> ifpdf_conform::Report {
    let mut options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    options.limits.ceiling.items = items;
    options.limits.ceiling.decoded = decoded;
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("check")
}

fn is_unchecked(report: &ifpdf_conform::Report, rule: &str) -> bool {
    report
        .unchecked
        .iter()
        .any(|unchecked| unchecked.rule == rule)
}

/// Layers bomb: one configuration 2,000 times in `/Configs`, `/Order` — one array of 2,000
/// references. The configuration and `/Order` are parsed once; the budget ran out — 6.9-x
/// 'unchecked'.
#[test]
fn layer_bomb_is_bounded() {
    let configs = "5 0 R ".repeat(2_000);
    let order = format!("[{}]", "4 0 R ".repeat(2_000));
    let bytes = doc(
        &format!("/OCProperties << /OCGs [4 0 R] /D 5 0 R /Configs [{configs}] >>"),
        "",
        &[
            b"<< /Type /OCG /Name (a) >>".to_vec(),
            b"<< /Name (d) /Order 6 0 R >>".to_vec(),
            order.into_bytes(),
        ],
    );
    let small = report_with(&bytes, 100, u64::MAX);
    assert!(
        is_unchecked(&small, "pdfa2:6.9-1"),
        "budget 100: {:?}",
        small.unchecked
    );
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
    // also measures the load of the machine. The check runs on the calling thread.
    //
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, tails) = cpu_time::spent(|| ours(&bytes, &A2B));
        last = Some(tails);
        spent
    });
    let tails = last.expect("cpu_time::least takes at least one sample");
    println!("layer bomb: {:.3} s", elapsed.as_secs_f64());
    assert!(
        tails.contains("6.9-2"),
        "repeated name of one configuration: {tails:?}"
    );
    assert!(elapsed.as_secs_f64() < 2.0);
}

/// `/Order` bomb in the first layers configuration: the budget ran out on `/Order` — 6.9-3
/// 'unchecked', while 6.9-1 and 6.9-4 of the second configuration are checked to the end.
#[test]
fn order_bomb_keeps_other_layer_rules() {
    let order = format!("[{}]", "4 0 R ".repeat(2_000));
    let bytes = doc(
        "/OCProperties << /OCGs [4 0 R] /D 5 0 R /Configs [6 0 R] >>",
        "",
        &[
            b"<< /Type /OCG /Name (a) >>".to_vec(),
            format!("<< /Name (d) /Order {order} >>").into_bytes(),
            b"<< /AS [] >>".to_vec(),
        ],
    );
    for (items, order_checked) in [(100, false), (u64::MAX, true)] {
        let report = report_with(&bytes, items, u64::MAX);
        let failed: BTreeSet<&str> = report.findings.iter().map(|found| found.rule).collect();
        assert_eq!(
            !is_unchecked(&report, "pdfa2:6.9-3"),
            order_checked,
            "budget {items}: {:?}",
            report.unchecked
        );
        for rule in ["pdfa2:6.9-1", "pdfa2:6.9-4"] {
            assert!(
                failed.contains(rule) && !is_unchecked(&report, rule),
                "budget {items}, {rule}: {failed:?}, {:?}",
                report.unchecked
            );
        }
    }
}

/// The `pdfa` set of the rules of landings `0` — a choice as with `pdfa_stand --landings` (by the
/// `landing` field of the table): the rules of the other landings are not in the set, their
/// traversals do not run (`Collector::wants`).
struct Landings(&'static [&'static str]);

/// Rules P1–P2b-2 and the own ones of 5.1, met on the same walks: the subject of the annotations
/// bomb test is the annotation handling of P1; the content pass of P3a-1a has its own test by the
/// work count (`checks/content/tests.rs`).
static EARLIER: Landings = Landings(&["P1", "P2a", "P2b-1", "P2b-2", "syntax"]);

impl RuleSet for Landings {
    fn set(&self) -> &'static str {
        SET.set()
    }

    fn parts(&self) -> &'static [&'static Part] {
        SET.parts()
    }

    fn rules(&self) -> Vec<&'static ifpdf_conform::Rule> {
        RULES
            .iter()
            .filter(|entry| self.0.contains(&entry.landing))
            .map(|entry| &entry.rule)
            .collect()
    }

    fn claims(
        &self,
        doc: &Document,
        limits: &ifpdf_conform::Limits,
    ) -> Result<Vec<ifpdf_conform::Claim>, ifpdf_conform::Error> {
        SET.claims(doc, limits)
    }

    fn identify(
        &self,
        doc: &Document,
        limits: &ifpdf_conform::Limits,
    ) -> Result<ifpdf_conform::Identified, ifpdf_conform::Error> {
        SET.identify(doc, limits)
    }

    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[ifpdf_conform::Scope],
        limits: &ifpdf_conform::Limits,
        out: &mut ifpdf_conform::Collector,
    ) -> Result<(), ifpdf_conform::Error> {
        SET.run(doc, part, scopes, limits, out)
    }

    fn maintain(
        &self,
        batch: &mut ifpdf_model::Batch<'_>,
        claim: &ifpdf_conform::Claim,
        edit: ifpdf_conform::Edit,
        date: &ifpdf_conform::Date,
    ) -> Result<(), ifpdf_conform::Error> {
        SET.maintain(batch, claim, edit, date)
    }

    fn drop_claim(
        &self,
        batch: &mut ifpdf_model::Batch<'_>,
        claim: &ifpdf_conform::Claim,
    ) -> Result<(), ifpdf_conform::Error> {
        SET.drop_claim(batch, claim)
    }
}

/// Annotations bomb: 300 pages with one `/Annots` array of 2,000 references to one annotation — the
/// array and the annotation are checked once; the budget ran out — 'unchecked'. The time is that of
/// the check by the P1–P2b-2 rules ([`EARLIER`]).
#[test]
fn annotation_bomb_is_bounded() {
    let pages = 300u32;
    let annots = pages + 3;
    let kids: String = (0..pages)
        .map(|index| format!("{} 0 R ", index + 3))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>").into_bytes(),
    ];
    for _ in 0..pages {
        objects.push(
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Annots {annots} 0 R >>")
                .into_bytes(),
        );
    }
    objects.push(format!("[{}]", format!("{} 0 R ", annots + 1).repeat(2_000)).into_bytes());
    objects.push(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N {} 0 R >> >>",
            annots + 2
        )
        .into_bytes(),
    );
    objects.push(form());
    let bytes = pdf(&objects, ID);
    let small = report_with(&bytes, 200, u64::MAX);
    assert!(
        is_unchecked(&small, "pdfa2:6.3.1-1"),
        "budget 200: {:?}",
        small.unchecked
    );
    // The actions of unvisited annotations are not collected — the action rules are 'unchecked'.
    for rule in ["pdfa2:6.5.1-1", "pdfa2:6.5.1-2"] {
        assert!(is_unchecked(&small, rule), "budget 200, {rule}");
    }
    // The time of the open and the check is the least of `cpu_time::ROUNDS` thread-CPU
    // samples: one wall-clock sample also measures the load of the machine. Both run on the
    // calling thread.
    let options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let input = Bytes::from(bytes.clone());
        let (spent, report) = cpu_time::spent(|| {
            let doc = Document::open(input, &Limits::default()).expect("opening");
            ifpdf_conform::check(&doc, &EARLIER, &options).expect("check")
        });
        last = Some(report);
        spent
    });
    let report = last.expect("cpu_time::least takes at least one sample");
    let elapsed = elapsed.as_secs_f64();
    println!("annotation bomb: {elapsed:.3} s");
    let rules = p1_rules(&A2B);
    let failed: Vec<&str> = report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&finding.rule))
        .map(|finding| finding.rule)
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
    // The rules of the set are only those of `EARLIER`: no id outside the set.
    assert!(
        report
            .unchecked
            .iter()
            .all(|item| item.rule != ifpdf_conform::RULE_RULE),
        "{:?}",
        report.unchecked
    );
    assert!(elapsed < 2.0);
}

/// Profiles bomb (Flate): 200 different profiles — the common decompression budget runs out,
/// 6.2.3-1 'unchecked'; 2,000 intents with one profile — the header is decompressed once and the
/// budget suffices.
#[test]
fn intent_bomb_is_bounded() {
    let plain = icc(b"prtr", b"CMYK", 2);
    let at = plain
        .windows(7)
        .position(|window| window == b"stream\n")
        .expect("stream")
        + 7;
    let flate = stream(
        "/N 4 /Filter /FlateDecode",
        &ifpdf_cos::testing::zlib(&plain[at..at + 132]),
    );
    let many: String = (0..200)
        .map(|index| intent("GTS_PDFA1", index + 4, ""))
        .collect();
    let profiles: Vec<Vec<u8>> = (0..200).map(|_| flate.clone()).collect();
    let distinct = intents(&many, &profiles);
    let small = report_with(&distinct, u64::MAX, 2_000);
    assert!(
        is_unchecked(&small, "pdfa2:6.2.3-1"),
        "unpacking 2,000 bytes: {:?}",
        small.unchecked
    );
    let same = intents(&intent("GTS_PDFA1", 4, "").repeat(2_000), &[flate]);
    let report = report_with(&same, u64::MAX, 2_000);
    assert!(ours(&same, &A2B).is_empty());
    assert!(
        !is_unchecked(&report, "pdfa2:6.2.3-1"),
        "{:?}",
        report.unchecked
    );
}

/// A broken annotation object — the annotation and action rules are 'unchecked', not a silent
/// skip.
#[test]
fn broken_object_is_unchecked() {
    let bytes = doc(
        "",
        "/Annots [4 0 R]",
        // A key without a value: the file opens, object 4 is not parsed (`pdf.malformed`).
        &[b"<< /Type /Annot /A >>".to_vec()],
    );
    let report = report_with(&bytes, u64::MAX, u64::MAX);
    for rule in ["pdfa2:6.3.1-1", "pdfa2:6.3.2-2", "pdfa2:6.5.1-1"] {
        assert!(
            is_unchecked(&report, rule),
            "{rule}: {:?}",
            report.unchecked
        );
    }
}

/// Byte ceiling: a file over the ceiling — 'unchecked' for all the body traversal rules, including
/// frames and the object count; a file of two xref sections exactly at the ceiling is checked (the
/// body is read once, however many sections there are).
#[test]
fn bytes_ceiling_covers_every_body_rule() {
    let bytes = update(doc("/X <0A1>", "", &[]), 4, 1, ID);
    let run = |ceiling: u64| {
        let mut options = Options {
            part: Some(&A2B),
            ..Options::default()
        };
        options.limits.ceiling.bytes = ceiling;
        check_bytes(Bytes::from(bytes.clone()), &options).expect("check")
    };
    let over = run(bytes.len() as u64 - 1);
    for rule in [
        "pdfa2:6.1.6-1",
        "pdfa2:6.1.13-1",
        "pdfa2:6.1.7.1-1",
        "pdfa2:6.1.7.1-2",
        "pdfa2:6.1.7.1-3",
        "pdfa2:6.1.9-1",
        "pdfa2:6.1.13-7",
    ] {
        assert!(is_unchecked(&over, rule), "{rule}: {:?}", over.unchecked);
    }
    let exact = run(bytes.len() as u64);
    assert!(
        !is_unchecked(&exact, "pdfa2:6.1.6-1"),
        "{:?}",
        exact.unchecked
    );
    assert!(
        exact
            .findings
            .iter()
            .any(|finding| finding.rule == "pdfa2:6.1.6-1")
    );
}

/// The best of three check times for part 2, in seconds. CPU time of the test thread (`cpu_time`),
/// not the wall clock; each of the three samples repeats the check up to `cpu_time::FLOOR`, so a
/// coarse clock cannot read 0.
fn best_time(bytes: &[u8]) -> f64 {
    (0..3)
        .map(|_| {
            cpu_time::per_run(|| (), |()| ours(bytes, &A2B))
                .0
                .as_secs_f64()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Doubling the input — the time is less than ×3 (a quadratic pass gives ×4).
fn assert_linear(what: &str, make: impl Fn(u32) -> Vec<u8>, size: u32) {
    let short = best_time(&make(size));
    let long = best_time(&make(size * 2));
    println!("{what}: {size} — {short:.3} s, {} — {long:.3} s", size * 2);
    assert!(
        long < short * 3.0,
        "{what}: time is not linear: {short} → {long}"
    );
}

/// Flat tree bomb: N pages under one `/Pages`, the pages have no `CropBox` — the search for the
/// inherited box goes to the root on every page. The `/Pages` dictionary with `/Kids` of N
/// references is not copied.
#[test]
fn flat_page_tree_scales_linearly() {
    let flat = |pages: u32| {
        let kids: String = (0..pages)
            .map(|index| format!("{} 0 R ", index + 3))
            .collect();
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>").into_bytes(),
        ];
        for _ in 0..pages {
            objects.push(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec());
        }
        pdf(&objects, ID)
    };
    assert_linear("flat page tree", flat, 10_000);
}

/// The work of the check by part 2 in steps of its budget: the least step ceiling
/// (`ceiling.items`, public `Options`) at which `unchecked` of the report is the same as
/// without a ceiling. Found by doubling, then halving the interval; a check complete at a
/// ceiling stays complete at any larger one (the budget only decides where the work stops).
fn steps(bytes: &[u8]) -> u64 {
    let unlimited = report_with(bytes, u64::MAX, u64::MAX).unchecked;
    let complete = |items: u64| report_with(bytes, items, u64::MAX).unchecked == unlimited;
    let mut high = 1;
    while !complete(high) {
        assert!(high < 1 << 40, "no complete check below 2^40 steps");
        high *= 2;
    }
    let mut low = high / 2;
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if complete(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

/// Layers bomb: N different configurations with one `/Order` by reference to N OCGs — the
/// comparison of `/OCGs` with `/Order` is done once per array, not once per configuration. Work is
/// counted in steps of the check budget ([`steps`]): the comparison costs OCGs plus `/Order`
/// members, once per array; once per configuration it would be N times that.
///
#[test]
fn shared_order_scales_linearly() {
    let shared = |count: u32| {
        let ocgs: String = (0..count)
            .map(|index| format!("{} 0 R ", index + 6))
            .collect();
        let configs: String = (1..count)
            .map(|index| format!("{} 0 R ", 6 + count + index))
            .collect();
        let mut objects = vec![
            format!(
                "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs 4 0 R /D {} 0 R /Configs 5 0 R >> >>",
                6 + count
            )
            .into_bytes(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
            format!("[{ocgs}]").into_bytes(),
            format!("[{configs}]").into_bytes(),
        ];
        for index in 0..count {
            objects.push(format!("<< /Type /OCG /Name (g{index}) >>").into_bytes());
        }
        for index in 0..count {
            objects.push(format!("<< /Name (c{index}) /Order 4 0 R >>").into_bytes());
        }
        pdf(&objects, ID)
    };
    assert!(ours(&shared(50), &A2B).is_empty());
    // Linear work is `a·N + b`: the step from 2N to 4N is exactly twice the step from N to
    // 2N. One comparison per configuration adds about 2N² steps and breaks the equality.
    let [one, two, four] = [250, 500, 1_000].map(|count| steps(&shared(count)));
    println!(
        "layer configurations with a shared /Order, 250, 500, 1000: steps {one}, {two}, {four}"
    );
    assert_eq!(four - two, 2 * (two - one), "steps {one}, {two}, {four}");
}

/// The findings of `report` in part 2 by rule tail, and that every rule of the set was decided.
fn tails(report: &ifpdf_conform::Report) -> Vec<&'static str> {
    assert!(report.unchecked.is_empty(), "{:?}", report.unchecked);
    let found = report.findings.iter();
    found
        .filter_map(|found| found.rule.strip_prefix("pdfa2:"))
        .collect()
}

/// [`doc`] with a claim of part 2, level B: the metadata stream is the last object.
fn claimed(page: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = extra.to_vec();
    objects.push(common::metadata(&common::packet(&common::claim_elements(
        "2", "B",
    ))));
    doc(
        &format!("/Metadata {} 0 R", 3 + objects.len()),
        page,
        &objects,
    )
}

fn in_part_two() -> Options {
    Options {
        part: Some(&A2B),
        ..Options::default()
    }
}

/// A page with `/Annots` `annots` and the annotation 4 `/Subtype` `kind` over the appearance 5, which
/// paints by `paint`, and the objects `extra` from 6.
fn with_annots(annots: &str, kind: &str, paint: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Annot {kind} /Rect [10 10 20 20] /F 4 /AP << /N 5 0 R >> >>")
            .into_bytes(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >>",
            paint.as_bytes(),
        ),
    ];
    objects.extend(extra.iter().cloned());
    claimed(&format!("/Resources << >> /Annots [{annots}]"), &objects)
}

/// A null item of `/Annots` and a reference to an undefined object are passed over with a note (ISO
/// 32000-1, 7.3.10): the verdict is that of the file without them, good or bad. Catches a good file
/// left undetermined and a bad one not judged.
#[test]
fn a_null_annotation_is_passed_over() {
    for (paint, expected) in [
        ("0 0 9 9 re n", None),
        ("1 0 0 rg 0 0 9 9 re f", Some("6.2.4.3-2")),
    ] {
        for null in ["", "null", "99 0 R"] {
            let bytes = with_annots(&format!("{null} 4 0 R"), "/Subtype /Square", paint, &[]);
            let report = check_bytes(Bytes::from(bytes), &in_part_two()).expect("check");
            assert_eq!(tails(&report), Vec::from_iter(expected), "{null}");
            let notes = report
                .notes
                .iter()
                .filter(|note| note.code == ifpdf_conform::NULL_ITEM);
            assert_eq!(notes.count(), usize::from(!null.is_empty()), "{null}");
        }
    }
}

/// Beside a null item, a widget without a field: the census of the list without nulls leaves it out, so
/// the content rules are not decided, never passed; a widget with a field is judged. Catches a skipped
/// annotation taken for a pass.
#[test]
fn a_widget_left_out_beside_a_null_item_is_unchecked() {
    for (field, left_out) in [("", true), ("/FT /Tx /T (a)", false)] {
        let widget = format!("/Subtype /Widget {field}");
        let bytes = with_annots("null 4 0 R", &widget, "0 0 9 9 re n", &[]);
        let report = check_bytes(Bytes::from(bytes), &in_part_two()).expect("check");
        assert_eq!(
            is_unchecked(&report, "pdfa2:6.2.4.3-2"),
            left_out,
            "{field}"
        );
    }
}

/// An annotation without `/Subtype` beside a page with text in a font that is not embedded: the
/// findings of the page stay (the list without nulls refuses such an annotation; it is for a page with
/// a null item alone).
#[test]
fn an_annotation_without_a_subtype_hides_nothing() {
    let bytes = claimed(
        "/Resources << /Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> \
         /Annots [5 0 R] /Contents 4 0 R",
        &[
            stream("", b"BT /H 9 Tf (a) Tj ET"),
            b"<< /Type /Annot /Rect [1 1 9 9] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
            form(),
        ],
    );
    let report = check_bytes(Bytes::from(bytes), &in_part_two()).expect("check");
    let found = tails(&report);
    for rule in ["6.3.1-1", "6.2.11.4.1-1"] {
        assert!(found.contains(&rule), "{rule}: {found:?}");
    }
}

/// A null `/AP`, written so or by a reference to null or to no object, is no entry (ISO 32000-1, 7.3.9,
/// 7.3.10): the findings are those of the annotation without the key.
#[test]
fn a_null_appearance_is_no_appearance() {
    let found = |part, subtype: &str, appearance: &str| {
        let bytes = claimed(
            "/Resources << >> /Annots [4 0 R]",
            &[
                format!("<< /Type /Annot /Subtype /{subtype} /Rect [1 1 9 9] /F 4 {appearance} >>")
                    .into_bytes(),
                b"null".to_vec(),
            ],
        );
        let options = Options {
            part: Some(part),
            ..Options::default()
        };
        let report = check_bytes(Bytes::from(bytes), &options).expect("check");
        assert!(report.unchecked.is_empty(), "{:?}", report.unchecked);
        let found = report.findings.iter().map(|found| found.rule);
        found.collect::<Vec<_>>()
    };
    for part in [&A1B, &A2B] {
        for subtype in ["Popup", "Square", "Widget /FT /Tx /T (a)"] {
            let without = found(part, subtype, "");
            for null in ["/AP null", "/AP 5 0 R", "/AP 99 0 R"] {
                let with = found(part, subtype, null);
                assert_eq!(with, without, "{} {subtype} {null}", part.name);
            }
        }
    }
}

/// `data` as a zlib stream (RFC 1950) of one stored block; `right`: with the adler32 of the data.
fn zlib(data: &[u8], right: bool) -> Vec<u8> {
    let length = u16::try_from(data.len()).expect("one block");
    let mut out = vec![0x78, 0x01, 0x01];
    out.extend(length.to_le_bytes());
    out.extend((!length).to_le_bytes());
    out.extend_from_slice(data);
    let (a, b) = data.iter().fold((1u32, 0u32), |(a, b), &byte| {
        let a = (a + u32::from(byte)) % 65_521;
        (a, (b + a) % 65_521)
    });
    let sum = (b << 16 | a) ^ if right { 0 } else { 0xFF };
    out.extend(sum.to_be_bytes());
    out
}

/// `bytes` of [`pdf`] with the cross-reference table replaced by a Flate stream.
fn with_xref_stream(bytes: &[u8], right: bool) -> Vec<u8> {
    let find = |word: &[u8]| bytes.windows(word.len()).position(|at| at == word);
    let xref = find(b"\nxref\n").expect("a table") + 1;
    let mut rows = vec![0, 0, 0, 0, 0, 255];
    let mut number = 1usize;
    while let Some(at) = find(format!("\n{number} 0 obj\n").as_bytes()) {
        rows.push(1);
        rows.extend(u32::try_from(at + 1).expect("a short file").to_be_bytes());
        rows.push(0);
        number += 1;
    }
    rows.push(1);
    rows.extend(u32::try_from(xref).expect("a short file").to_be_bytes());
    rows.push(0);
    let mut out = bytes[..xref].to_vec();
    out.extend(format!("{number} 0 obj\n").into_bytes());
    out.extend(stream(
        &format!(
            "/Type /XRef /W [1 4 1] /Size {} /Root 1 0 R {ID} /Filter /FlateDecode",
            number + 1
        ),
        &zlib(&rows, right),
    ));
    out.extend(format!("\nendobj\nstartxref\n{xref}\n%%EOF\n").into_bytes());
    out
}

/// `bytes` with the first `from` replaced by `to`.
fn changed(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    let at = bytes
        .windows(from.len())
        .position(|at| at == from.as_bytes());
    let at = at.expect("the text is there");
    [&bytes[..at], to.as_bytes(), &bytes[at + from.len()..]].concat()
}

/// A file read only with a repair breaks the syntax of ISO 32000-1 (ISO 19005-2, 5.1): a broken
/// `startxref`, moved entries, a cross-reference stream with a wrong adler32 (found by the open), a
/// number `5e1` in an object read later. Catches a repaired file that conforms, a repair of the open
/// left out by its name, one of a late body missed; the same files without the breach have no finding.
#[test]
fn a_repaired_file_does_not_conform() {
    let good = claimed(
        "/Resources << /ExtGState << /G 5 0 R >> >> /Contents 4 0 R",
        &[
            stream("", b"/G gs"),
            b"<< /Type /ExtGState /LW 50. >>".to_vec(),
        ],
    );
    let number = changed(&good, "/LW 50.", "/LW 5e1");
    let lost = changed(&good, "startxref\n", "startxref\n9");
    let first = format!("{:010} 00000 n", HEADER_LEN);
    let moved = changed(&good, &first, &format!("{:010} 00000 n", HEADER_LEN + 3));
    let opened = |bytes: &[u8]| {
        let repair = ifpdf_cos::Repair::gs();
        Document::open_with(Bytes::from(bytes.to_vec()), &Limits::default(), repair).expect("opens")
    };
    for (name, bytes, fails) in [
        ("good", good.clone(), false),
        ("startxref", lost, true),
        ("entries", moved, true),
        ("xref stream", with_xref_stream(&good, true), false),
        ("xref stream adler32", with_xref_stream(&good, false), true),
    ] {
        let expected = if fails { vec!["5.1-1"] } else { Vec::new() };
        let closed = check_bytes(Bytes::from(bytes.clone()), &in_part_two()).expect("a report");
        assert_eq!(tails(&closed), expected, "{name}");
        let open = check(&opened(&bytes), &in_part_two()).expect("check");
        assert_eq!(tails(&open), expected, "{name}, opened with repair");
    }
    let late = check(&opened(&number), &in_part_two()).expect("check");
    assert_eq!(tails(&late), ["5.1-1"]);
}

/// The length of [`common::HEADER`]: the offset of object 1.
const HEADER_LEN: usize = common::HEADER.len();

/// A Flate image with a wrong adler32 read after the open: the report is one, whether the image was
/// decoded before the check or not, and no rule of 5.1 names it. Catches a verdict that depends on
/// what was read before.
#[test]
fn a_decode_before_the_check_changes_nothing() {
    let image = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                 /ColorSpace /DeviceGray /Filter /FlateDecode";
    let bytes = claimed(
        "/Resources << /XObject << /I 5 0 R >> /ColorSpace << /DefaultGray \
         [/CalGray << /WhitePoint [0.95 1 1.09] >>] >> >> /Contents 4 0 R",
        &[stream("", b"/I Do"), stream(image, &zlib(&[0; 4], false))],
    );
    let repair = ifpdf_cos::Repair::gs();
    let opened =
        Document::open_with(Bytes::from(bytes), &Limits::default(), repair).expect("opens");
    let before = check(&opened, &in_part_two()).expect("check");
    let id = ifpdf_cos::ObjId { num: 5, r#gen: 0 };
    let parsed = opened.get(id).expect("reads").expect("is there");
    let ifpdf_cos::Body::Stream(stream) = &parsed.body else {
        panic!("{parsed:?}");
    };
    let mut work = ifpdf_cos::filter::Work::new(1 << 20);
    opened
        .decode(stream, 1 << 20, &mut work, |_| {})
        .expect("decodes");
    let codes = |doc: &Document| {
        doc.repair_warnings()
            .iter()
            .map(|w| w.code)
            .collect::<Vec<_>>()
    };
    assert_eq!(codes(&opened), ["pdf.repair_adler32"]);
    let after = check(&opened, &in_part_two()).expect("check");
    assert_eq!(before.findings, after.findings);
    assert_eq!(before.verdict, after.verdict);
    assert_eq!(tails(&after), Vec::<&str>::new());
}

/// The limits of the caller reach the open: a cap of cross-reference entries under those of the file
/// is `pdf.limit`, an error and not a report. Catches the default limits in their place.
#[test]
fn the_open_takes_the_limits_of_the_caller() {
    let bytes = Bytes::from(full());
    let check = |entries| {
        let limits = Limits {
            entries,
            ..Limits::default()
        };
        check_bytes_with(bytes.clone(), &limits, &in_part_two())
    };
    assert_eq!(check(2).expect_err("over the cap").code, "pdf.limit");
    assert!(check(Limits::default().entries).is_ok());
}
