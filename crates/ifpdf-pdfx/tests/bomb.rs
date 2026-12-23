//! The intent profile bomb (security finding of P1b): one large compressed profile referenced by
//! several intents and many TrapNets is decompressed once per pass and counted in the common
//! ceiling `Limits::ceiling.decoded`.
use ifpdf_conform::{Cause, Limits, Options, Report};
use ifpdf_cos::testing::{document, zlib};
use ifpdf_model::Bytes;
use ifpdf_pdfx::{X4, check_bytes};

/// The decompressed profile: a `prtr` CMYK 2.1 header and zeros — 4 MiB (≫ 1 MiB).
const SIZE: usize = 4 << 20;

/// The rules that read the intent profile header.
const PROFILE_RULES: [&str; 4] = [
    "pdfx.oi.profile_class",
    "pdfx.oi.profile_version",
    "pdfx.oi.channels",
    "pdfx.trapped.trapnet_keys",
];

/// A file: `gts` `GTS_PDFX` intents and `other` other ones — all with one profile (object 4,
/// Flate), `trapnets` TrapNet annotations on the page.
fn bomb(gts: usize, other: usize, trapnets: usize) -> Vec<u8> {
    let mut profile = vec![0u8; SIZE];
    profile[..4].copy_from_slice(&u32::try_from(SIZE).unwrap().to_be_bytes());
    profile[8..10].copy_from_slice(&[2, 0x10]);
    profile[12..16].copy_from_slice(b"prtr");
    profile[16..20].copy_from_slice(b"CMYK");
    profile[20..24].copy_from_slice(b"Lab ");
    profile[36..40].copy_from_slice(b"acsp");
    let packed = zlib(&profile);
    // 1 catalog, 2 page tree, 3 page, 4 profile, 5 TrapNet appearance, then the intents and
    // TrapNets.
    let intents = gts + other;
    let refs = |from: usize, count: usize| {
        (from..from + count)
            .map(|number| format!("{number} 0 R"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut objects = vec![
        format!(
            "<< /Type /Catalog /Pages 2 0 R /OutputIntents [{}] >>",
            refs(6, intents)
        )
        .into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [{}] >>",
            refs(6 + intents, trapnets)
        )
        .into_bytes(),
    ];
    let mut stream = format!(
        "<< /N 4 /Filter /FlateDecode /Length {} >>\nstream\n",
        packed.len()
    )
    .into_bytes();
    stream.extend_from_slice(&packed);
    stream.extend_from_slice(b"\nendstream");
    objects.push(stream);
    objects.push(
        b"<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /PCM /DeviceCMYK /Length 0 >>\nstream\n\nendstream"
            .to_vec(),
    );
    for index in 0..intents {
        let kind = if index < gts { "GTS_PDFX" } else { "GTS_PDFA1" };
        objects.push(
            format!(
                "<< /Type /OutputIntent /S /{kind} /OutputConditionIdentifier (FOGRA39) \
                 /DestOutputProfile 4 0 R >>"
            )
            .into_bytes(),
        );
    }
    for _ in 0..trapnets {
        objects.push(
            b"<< /Type /Annot /Subtype /TrapNet /Rect [0 0 0 0] /F 4 /AP << /N 5 0 R >> >>"
                .to_vec(),
        );
    }
    document(&objects)
}

fn report(bytes: &[u8], decoded: usize) -> Report {
    let mut limits = Limits::default();
    limits.ceiling.decoded = u64::try_from(decoded).unwrap();
    check_bytes(
        Bytes::from(bytes.to_vec()),
        &Options {
            part: Some(&X4),
            limits,
        },
    )
    .unwrap()
}

fn profile_unchecked(report: &Report) -> Vec<&'static str> {
    report
        .unchecked
        .iter()
        .filter(|unchecked| PROFILE_RULES.contains(&unchecked.rule))
        .map(|unchecked| unchecked.rule)
        .collect()
}

#[test]
fn profile_bomb_decodes_once_per_pass() {
    // 3 GTS_PDFX intents × 3 header rules; 1 GTS_PDFX + 2 other ones and 64 TrapNets (each has a
    // condition space from the profile).
    for (gts, other, trapnets) in [(3, 0, 0), (1, 2, 64)] {
        let bytes = bomb(gts, other, trapnets);
        assert!(
            bytes.len() < SIZE / 64,
            "the profile is not compressed: {}",
            bytes.len()
        );
        // A ceiling below one decompression: the profile rules are `unchecked`, not a panic. So
        // they read the profile and the ceiling from `Limits` works.
        let starved = report(&bytes, SIZE / 2);
        assert!(
            !profile_unchecked(&starved).is_empty(),
            "{gts} {other} {trapnets}: the rules did not read the profile"
        );
        // A ceiling of one and a half decompressions: a second decompression would exhaust it, and
        // a rule that asked for the profile after it would give `unchecked`.
        let once = report(&bytes, SIZE + SIZE / 2);
        assert_eq!(
            profile_unchecked(&once),
            Vec::<&str>::new(),
            "{gts} {other} {trapnets}: the profile is decompressed more than once"
        );
    }
}

/// A file: `count` `GTS_PDFX` intents, each with its own profile (objects 4…, Flate) with the same
/// compressed data `packed`.
fn distinct(count: usize, packed: &[u8]) -> Vec<u8> {
    // 1 catalog, 2 page tree, 3 page, then the profiles and intents.
    let first_intent = 4 + count;
    let refs = (first_intent..first_intent + count)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /OutputIntents [{refs}] >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_vec(),
    ];
    for _ in 0..count {
        let mut stream = format!(
            "<< /N 4 /Filter /FlateDecode /Length {} >>\nstream\n",
            packed.len()
        )
        .into_bytes();
        stream.extend_from_slice(packed);
        stream.extend_from_slice(b"\nendstream");
        objects.push(stream);
    }
    for index in 0..count {
        objects.push(
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) \
                 /DestOutputProfile {} 0 R >>",
                4 + index
            )
            .into_bytes(),
        );
    }
    document(&objects)
}

#[test]
fn failed_profile_decodes_count_against_the_pass_ceiling() {
    // A profile larger than the single-profile ceiling (64 MiB in `ifpdf-pdfx`) is cut by the
    // limit, and the cut decompression is also charged to the common counter. 8 different profiles
    // at a pass ceiling of 70 MiB: the first has its own limit, after it the remainder (6 MiB) is
    // below the profile ceiling — for the others the limit is common.
    const PROFILE: usize = 64 << 20;
    let bytes = distinct(8, &zlib(&vec![0u8; PROFILE + (4 << 10)]));
    let reasons = class_reasons(&report(&bytes, 70 << 20));
    assert_eq!(
        (
            count(&reasons, "FlateDecode budget"),
            count(&reasons, "total decompression budget of the file")
        ),
        (1, 7),
        "{reasons:#?}"
    );
}

/// A zlib stream: `size` zeros in stored blocks without compression, then a block of the forbidden
/// type (RFC 1951 §3.2.3: `BTYPE` 11 is an error) — decompression breaks off after the output.
fn broken_tail(size: usize) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut left = size;
    while left > 0 {
        let len = left.min(0xFFFF);
        let len16 = u16::try_from(len).unwrap();
        out.push(0x00);
        out.extend_from_slice(&len16.to_le_bytes());
        out.extend_from_slice(&(!len16).to_le_bytes());
        out.resize(out.len() + len, 0);
        left -= len;
    }
    out.push(0x07);
    out
}

#[test]
fn broken_profile_decodes_count_against_the_pass_ceiling() {
    // The profile breaks off not by the limit but by a broken block after 6 MiB of output: what was
    // given before the break is also charged. The pass ceiling is 10 MiB: for the second profile
    // the remainder 4 MiB is below its output — the limit is common; without charging both would
    // break off by the broken block.
    let bytes = distinct(2, &broken_tail(6 << 20));
    let reasons = class_reasons(&report(&bytes, 10 << 20));
    assert_eq!(
        count(&reasons, "total decompression budget of the file"),
        1,
        "{reasons:#?}"
    );
}

/// The `unchecked` causes of the profile class rule — one per `GTS_PDFX` intent.
fn class_reasons(report: &Report) -> Vec<String> {
    report
        .unchecked
        .iter()
        .filter(|unchecked| unchecked.rule == "pdfx.oi.profile_class")
        .map(|unchecked| unchecked.reason.clone())
        .collect()
}

fn count(reasons: &[String], what: &str) -> usize {
    reasons
        .iter()
        .map(|reason| reason.matches(what).count())
        .sum()
}

/// `pages` pages painting with one four-channel ICCBased profile (object 4, `SIZE` bytes,
/// Flate) whose ICC.1 profile ID equals that of the small output intent profile
/// (object 6): the same profile by T6 b, decided without the intent's bytes.
fn shared_page_profile(pages: usize) -> Vec<u8> {
    let header = |size: usize| {
        let mut profile = vec![0u8; size];
        profile[..4].copy_from_slice(&u32::try_from(size).unwrap().to_be_bytes());
        profile[8..10].copy_from_slice(&[2, 0x10]);
        profile[12..16].copy_from_slice(b"prtr");
        profile[16..20].copy_from_slice(b"CMYK");
        profile[20..24].copy_from_slice(b"Lab ");
        profile[36..40].copy_from_slice(b"acsp");
        profile[84..100].fill(7);
        profile
    };
    let stream = |dict: &str, data: &[u8]| {
        let mut object = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        object.extend_from_slice(data);
        object.extend_from_slice(b"\nendstream");
        object
    };
    // 1 catalog, 2 page tree, 3 content, 4 page profile, 5 intent, 6 intent profile, then
    // the pages.
    let kids = (7..7 + pages)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [5 0 R] >>".to_vec(),
        format!("<< /Type /Pages /Count {pages} /Kids [{kids}] >>").into_bytes(),
        stream("", b"/P cs 0 0 0 1 sc 0 0 1 1 re f"),
        stream("/N 4 /Filter /FlateDecode", &zlib(&header(SIZE))),
        b"<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) \
          /DestOutputProfile 6 0 R >>"
            .to_vec(),
        stream("/N 4", &header(128)),
    ];
    for _ in 0..pages {
        objects.push(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 3 0 R \
              /Resources << /ColorSpace << /P [/ICCBased 4 0 R] >> >> >>"
                .to_vec(),
        );
    }
    document(&objects)
}

#[test]
fn page_profile_decodes_once_per_object() {
    // `pdfx.color.icc_same_as_oi` decides one profile object once, whatever the number of
    // pages using it, and reports each page from that.
    const RULE: &str = "pdfx.color.icc_same_as_oi";
    let pages = 3;
    let bytes = shared_page_profile(pages);
    let of_rule = |report: &Report| {
        (
            report.findings.iter().filter(|f| f.rule == RULE).count(),
            report.unchecked.iter().filter(|u| u.rule == RULE).count(),
        )
    };
    // A ceiling below one decode: the rule reads the profile under the ceiling.
    let (_, starved) = of_rule(&report(&bytes, SIZE / 2));
    assert_ne!(starved, 0, "the rule did not read the page profile");
    // Two decodes of the page profile per pass, the header of `pdfx.color.icc_version`
    // and the bytes of this rule; half a decode more: a third would drain the ceiling.
    assert_eq!(of_rule(&report(&bytes, 2 * SIZE + SIZE / 2)), (pages, 0));
}

/// File: `count` JPX images on one page (objects 4…), each `/Filter [/FlateDecode
/// /FlateDecode /JPXDecode]` with the same compressed data `packed`.
fn jpx_images(count: usize, packed: &[u8]) -> Vec<u8> {
    let names = (0..count)
        .map(|index| format!("/Im{index} {} 0 R", 4 + index))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
             /Resources << /XObject << {names} >> >> >>"
        )
        .into_bytes(),
    ];
    for _ in 0..count {
        let mut stream = format!(
            "<< /Type /XObject /Subtype /Image /Width 8 /Height 8 \
             /Filter [/FlateDecode /FlateDecode /JPXDecode] /Length {} >>\nstream\n",
            packed.len()
        )
        .into_bytes();
        stream.extend_from_slice(packed);
        stream.extend_from_slice(b"\nendstream");
        objects.push(stream);
    }
    document(&objects)
}

#[test]
fn jpx_over_the_decode_limit_is_unchecked_engine() {
    // JPX data over the 64 MiB of one decode is a limit of the engine, not a broken file: the four
    // `pdfx.jpx.*` rules give `unchecked` `Engine`.
    const ONE: usize = 64 << 20;
    let bytes = jpx_images(1, &zlib(&vec![0u8; ONE + (4 << 10)]));
    let report = report(&bytes, 1 << 30);
    let causes: Vec<Cause> = report
        .unchecked
        .iter()
        .filter(|unchecked| unchecked.rule.starts_with("pdfx.jpx."))
        .map(|unchecked| unchecked.cause)
        .collect();
    assert_eq!(causes, [Cause::Engine; 4], "{:#?}", report.unchecked);
}

#[test]
fn failed_jpx_decodes_count_against_the_pass_ceiling() {
    // The data of a JPXDecode image is decoded in the pass budget like a profile, and a decode cut
    // by its own limit is charged that limit, also when the cut link is not the last one and gave
    // nothing out. The first of two Flate links of 8 images goes over the 64 MiB limit of one
    // decode, pass ceiling 70 MiB: the first image reaches its own limit, the 6 MiB left are below
    // it for the other seven.
    const ONE: usize = 64 << 20;
    let bytes = jpx_images(8, &zlib(&vec![0u8; ONE + (4 << 10)]));
    let reasons: Vec<String> = report(&bytes, 70 << 20)
        .unchecked
        .iter()
        .filter(|unchecked| unchecked.rule == "pdfx.jpx.channels")
        .map(|unchecked| unchecked.reason.clone())
        .collect();
    assert_eq!(
        (
            count(&reasons, "FlateDecode budget"),
            count(&reasons, "total decompression budget of the file")
        ),
        (1, 7),
        "{reasons:#?}"
    );
}
