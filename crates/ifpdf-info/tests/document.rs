//! 'Layers', 'Text and names', 'File', 'Refusals'.
mod common;

use common::*;
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_info::{InkKind, Limits, State, Work, info, inks_with};
use ifpdf_model::{Bytes, Document, ErrorKind, Name, ObjId, Object, Put, Repair, Version};
use sha2::{Digest, Sha256};

fn layers(catalog: &str, objects: &[(u32, &[u8])]) -> Vec<(Option<String>, State, State)> {
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>").catalog(catalog);
    for (number, body) in objects {
        doc = doc.obj(*number, body);
    }
    data(&doc.bytes())
        .layers
        .into_iter()
        .map(|layer| (layer.name, layer.default, layer.print))
        .collect()
}

#[test]
fn layer_states_and_names() {
    assert!(layers("", &[]).is_empty());
    let bare = Doc::one(b"0 0 10 10 re f", "<<>>").bytes();
    assert_eq!(data(&bare).layer_config, None);
    let found = layers(
        " /OCProperties <</OCGs [100 0 R 101 0 R] /D <</BaseState /OFF /ON [100 0 R]>>>>",
        &[
            (100, b"<</Type /OCG /Name (A)>>"),
            (101, b"<</Type /OCG /Name (B)>>"),
        ],
    );
    assert_eq!(
        found,
        [
            (Some("A".into()), State::On, State::On),
            (Some("B".into()), State::Off, State::Off)
        ]
    );
    let found = layers(
        " /OCProperties <</OCGs [100 0 R] /D <</AS [<</Event /Print /Category [/Print] /OCGs [100 0 R]>>]>>>>",
        &[(
            100,
            b"<</Type /OCG /Name (A) /Usage <</Print <</PrintState /OFF>>>>>>",
        )],
    );
    assert_eq!(found, [(Some("A".into()), State::On, State::Off)]);
    let found = layers(
        " /OCProperties <</OCGs [100 0 R 101 0 R] /D <<>>>>",
        &[
            (100, b"<</Type /OCG /Name <FEFF0410>>>"),
            (101, b"<</Type /OCG /Name 5>>"),
        ],
    );
    assert_eq!(found[0].0.as_deref(), Some("\u{0410}"));
    assert_eq!(found[1].0, None);
    let report = report(
        &Doc::one(b"", "<<>>")
            .catalog(" /OCProperties <</OCGs [101 0 R] /D <<>>>>")
            .obj(101, b"<</Type /OCG /Name 5>>")
            .bytes(),
    );
    assert!(codes(&report).iter().any(|code| code == "info.value"));
}

/// A file with the OCGs `objects` and the catalog `/OCProperties` `properties`.
fn layer_file(properties: &str, objects: &[(u32, &[u8])]) -> Vec<u8> {
    let catalog = format!(" /OCProperties {properties}");
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>").catalog(&catalog);
    for (number, body) in objects {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

/// `/Order` entries as (level, layer, label).
fn order(report: &ifpdf_info::Report) -> Vec<(u32, Option<usize>, Option<&str>)> {
    let config = report.data.layer_config.as_ref().expect("a configuration");
    config
        .order
        .iter()
        .map(|entry| (entry.level, entry.layer, entry.label.as_deref()))
        .collect()
}

/// The `/Order` walk by ISO 32000-2 §8.11.4.3, Examples 1 and 2 (objects 101… for 1…, `/OCGs` in
/// number order), and Example 2 with an OCG outside `/OCGs`, a text string that does not open an
/// array, a repeat and a labelled array after an OCG. Catches a wrong sublayer, label or skip
/// rule.
#[test]
fn layer_order_examples() {
    let ocg = |name: &str| format!("<</Type /OCG /Name ({name})>>").into_bytes();
    let groups = [ocg("1"), ocg("2"), ocg("3"), ocg("4"), ocg("9")];
    let objects: Vec<(u32, &[u8])> = [101, 102, 103, 104, 109]
        .into_iter()
        .zip(groups.iter().map(Vec::as_slice))
        .collect();
    let example1 = report(&layer_file(
        "<</OCGs [101 0 R 102 0 R 103 0 R 104 0 R] /D <</Order [[(Frog Anatomy) 101 0 R 102 0 R] \
         [(Tree Anatomy) 103 0 R 104 0 R]]>>>>",
        &objects,
    ));
    assert_eq!(
        order(&example1),
        [
            (0, None, Some("Frog Anatomy")),
            (1, Some(0), None),
            (1, Some(1), None),
            (0, None, Some("Tree Anatomy")),
            (1, Some(2), None),
            (1, Some(3), None),
        ]
    );
    let groups3 = "/OCGs [101 0 R 102 0 R 103 0 R]";
    let example2 = report(&layer_file(
        &format!("<<{groups3} /D <</Order [101 0 R [102 0 R 103 0 R]]>>>>"),
        &objects,
    ));
    assert_eq!(
        order(&example2),
        [(0, Some(0), None), (1, Some(1), None), (1, Some(2), None)]
    );
    let skips = report(&layer_file(
        &format!(
            "<<{groups3} /D <</Order [101 0 R [102 0 R 103 0 R] 109 0 R (x) 101 0 R \
             [(Group) 102 0 R]]>>>>"
        ),
        &objects,
    ));
    assert_eq!(
        order(&skips),
        [
            (0, Some(0), None),
            (1, Some(1), None),
            (1, Some(2), None),
            (0, Some(0), None),
            (0, None, Some("Group")),
            (1, Some(1), None),
        ]
    );
    let notes: Vec<_> = skips
        .notes
        .iter()
        .filter(|note| note.code == "pdf.oc")
        .collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(
        notes.iter().all(|note| note.text.starts_with("/Order")),
        "{notes:?}"
    );
}

/// `/Name`, `/Locked`, `/RBGroups`, `id` and `counts`. Catches `counts` by the bare standard, a
/// kept empty radio array, a radio repeat listed twice, a wrong `id` or `locked`, and a `counts()`
/// refusal that refuses the call.
#[test]
fn layer_config_keys() {
    let objects: [(u32, &[u8]); 6] = [
        (101, b"<</Type /OCG /Name (A)>>"),
        (102, b"<</Type /OCG /Name (B)>>"),
        (103, b"<</Type /OCG /Name (C) /Intent /Design>>"),
        (104, b"<</Type /OCG /Name (D)>>"),
        (105, b"<</Type /OCG /Name (H) /Intent 106 0 R>>"),
        (106, b"106 0 R"),
    ];
    let report = report(&layer_file(
        "<</OCGs [101 0 R 102 0 R 103 0 R 104 0 R 105 0 R] /D <</Name (Config) /Locked [101 0 R] \
         /RBGroups [[101 0 R 102 0 R] [] [103 0 R 103 0 R]]>>>>",
        &objects,
    ));
    let found = &report.data;
    let config = found.layer_config.as_ref().expect("a configuration");
    assert_eq!(config.name.as_deref(), Some("Config"));
    assert_eq!(config.rb_groups, [vec![0, 1], vec![2]]);
    let ids: Vec<_> = found.layers.iter().map(|layer| layer.id).collect();
    assert_eq!(ids, [[101, 0], [102, 0], [103, 0], [104, 0], [105, 0]]);
    let flags: Vec<_> = found
        .layers
        .iter()
        .map(|layer| (layer.locked, layer.counts))
        .collect();
    assert_eq!(
        flags,
        [
            (true, true),
            (false, true),
            (false, false),
            (false, true),
            (false, true)
        ]
    );
    let radio: Vec<_> = report
        .notes
        .iter()
        .filter(|note| note.text.contains("/RBGroups"))
        .collect();
    assert_eq!(radio.len(), 1, "{radio:?}");
    assert!(radio[0].text.contains("empty"), "{radio:?}");
    let intent: Vec<_> = report
        .notes
        .iter()
        .filter(|note| note.text.starts_with("layer 105 0"))
        .collect();
    assert_eq!(intent.len(), 1, "{intent:?}");
    assert_eq!(intent[0].code, "pdf.malformed", "{intent:?}");
    let view = data(&layer_file(
        "<</OCGs [101 0 R] /D <</Intent /Design>>>>",
        &[(101, b"<</Type /OCG /Name (V) /Intent /View>>")],
    ))
    .layers;
    assert!(view.iter().all(|layer| layer.counts), "{view:?}");
}

/// A dictionary gives the same name, order, radio groups, states and locks as an entry of
/// `/Configs` beside `/D <<>>` and as `/D` of its own file. Catches a second rule for the states:
/// the two rules of `/D` differ on B of the first dictionary.
#[test]
fn alternate_reads_as_d() {
    let objects: [(u32, &[u8]); 3] = [
        (101, b"<</Type /OCG /Name (A)>>"),
        (102, b"<</Type /OCG /Name (B)>>"),
        (
            103,
            b"<</Type /OCG /Name (C) /Usage <</Print <</PrintState /OFF>>>>>>",
        ),
    ];
    let groups = "/OCGs [101 0 R 102 0 R 103 0 R]";
    for dictionary in [
        "<</BaseState /OFF /ON [101 0 R 102 0 R] /OFF [102 0 R]>>",
        "<</AS [<</Event /Print /Category [/Print] /OCGs [103 0 R]>>]>>",
        "<</BaseState /Foo /OFF [101 0 R]>>",
        "<</Name (X) /Order [[(Label) 101 0 R [102 0 R]] 103 0 R] /RBGroups [[101 0 R 102 0 R]] \
         /Locked [103 0 R]>>",
    ] {
        let alternate = data(&layer_file(
            &format!("<<{groups} /D <<>> /Configs [{dictionary}]>>"),
            &objects,
        ));
        let own = data(&layer_file(
            &format!("<<{groups} /D {dictionary}>>"),
            &objects,
        ));
        let config = own.layer_config.expect("a configuration");
        let [entry] = alternate.alternate_configs.as_slice() else {
            panic!("{dictionary}: {:?}", alternate.alternate_configs);
        };
        assert_eq!(entry.index, 0);
        assert_eq!(entry.name, config.name, "{dictionary}");
        assert_eq!(entry.order, config.order, "{dictionary}");
        assert_eq!(entry.rb_groups, config.rb_groups, "{dictionary}");
        let listed: Vec<_> = entry
            .layers
            .iter()
            .map(|layer| (layer.default, layer.print, layer.locked))
            .collect();
        let default: Vec<_> = own
            .layers
            .iter()
            .map(|layer| (layer.default, layer.print, layer.locked))
            .collect();
        assert_eq!(listed, default, "{dictionary}");
    }
}

/// The entries of `/Configs` where the standard has another rule than `/D` (Table 99: `/BaseState
/// /Unchanged`, absent `/Order`, `/RBGroups` and `/Locked`; §8.11.4.4: `/Category`, no
/// `/PrintState`), and the entries left out with one note each, in both readings.
#[test]
fn alternates_by_the_standard() {
    let depth = u32::try_from(ifpdf_model::Limits::default().depth).expect("a depth");
    let chain: Vec<(u32, String)> = (0..=depth)
        .map(|step| match step {
            step if step == depth => (200 + step, "[101 0 R]".into()),
            step => (200 + step, format!("[{} 0 R]", 201 + step)),
        })
        .collect();
    let mut objects: Vec<(u32, &[u8])> = vec![
        (101, b"<</Type /OCG /Name (A)>>"),
        (
            102,
            b"<</Type /OCG /Name (B) /Usage <</Print <</PrintState /OFF>>>>>>",
        ),
        (103, b"<</Type /OCG /Name (C)>>"),
        (
            104,
            b"<</Type /OCG /Name (D) /Usage <</Print <</PrintState /OFF>>>>>>",
        ),
        (
            110,
            b"<</OCGs [101 0 R 102 0 R 103 0 R 104 0 R] /D <</OFF [102 0 R 103 0 R] \
              /Order [[(Label) 101 0 R 102 0 R] 103 0 R] /RBGroups [[101 0 R 102 0 R]] \
              /Locked [101 0 R] /AS [<</Event /Print /Category [/Print] /OCGs [104 0 R]>>]>> \
              /Configs 111 0 R>>",
        ),
        (
            111,
            b"[<</BaseState /Unchanged /ON [102 0 R] /OFF 112 0 R>> 5 199 0 R <</AS 5>> \
              <</Order 200 0 R>> \
              <</OFF [101 0 R] /AS [<</Event /Print /Category [/Print /Zoom] \
              /OCGs [101 0 R 104 0 R]>> <</Event /Print /Category [/View] /OCGs [102 0 R]>>]>> \
              <</Order [] /RBGroups [] /Intent /Design /AS [<</Event /Print /OCGs [102 0 R]>>]>>]",
        ),
        (112, b"113 0 R"),
        (113, b"[101 0 R]"),
    ];
    objects.extend(
        chain
            .iter()
            .map(|(number, body)| (*number, body.as_bytes())),
    );
    let bytes = layer_file("110 0 R", &objects);
    let limits = ifpdf_model::Limits::default();
    let gs = Document::open_gs_reading(Bytes::from(bytes.clone()), &limits, Repair::gs())
        .expect("a file");
    let (on, off) = (State::On, State::Off);
    for (report, indexes, refused) in [
        (report(&bytes), vec![0, 5, 6], "pdf.malformed"),
        (
            info(&gs, &Limits::default()).expect("a report"),
            vec![0, 3, 5, 6],
            "pdf.oc",
        ),
    ] {
        let config = report.data.layer_config.as_ref().expect("a configuration");
        let entries = &report.data.alternate_configs;
        let found: Vec<_> = entries.iter().map(|entry| entry.index).collect();
        assert_eq!(found, indexes);
        let entry = |index| {
            let entry = entries.iter().find(|entry| entry.index == index);
            entry.expect("an entry")
        };
        let states = |index| {
            let layers = &entry(index).layers;
            let default: Vec<_> = layers.iter().map(|layer| layer.default).collect();
            let print: Vec<_> = layers.iter().map(|layer| layer.print).collect();
            let unchanged: Vec<_> = layers.iter().map(|layer| layer.unchanged).collect();
            assert!(layers.iter().all(|layer| !layer.locked), "{layers:?}");
            (default, print, unchanged)
        };
        assert_eq!(
            states(0),
            (
                vec![off, on, off, on],
                vec![off, on, off, on],
                vec![false, false, true, true]
            )
        );
        assert_eq!(
            states(5),
            (
                vec![off, on, on, on],
                vec![off, on, on, off],
                vec![false; 4]
            )
        );
        assert_eq!(
            states(6),
            (vec![on; 4], vec![on, off, on, on], vec![false; 4])
        );
        assert!(!config.order.is_empty() && !config.rb_groups.is_empty());
        for index in [0, 5] {
            assert_eq!(entry(index).order, config.order);
            assert_eq!(entry(index).rb_groups, config.rb_groups);
        }
        assert!(entry(6).order.is_empty() && entry(6).rb_groups.is_empty());
        let notes: Vec<_> = report
            .notes
            .iter()
            .filter(|note| note.text.contains("/Configs"))
            .collect();
        let codes = |index: usize| -> Vec<&str> {
            let name = format!("/Configs entry {index}");
            let notes = notes.iter().filter(|note| note.text.contains(&name));
            notes.map(|note| &*note.code).collect()
        };
        assert!(codes(0).is_empty(), "{notes:?}");
        assert_eq!(codes(1), ["pdf.oc"], "{notes:?}");
        assert_eq!(codes(2), ["pdf.missing_object"], "{notes:?}");
        assert_eq!(codes(3), [refused], "{notes:?}");
        assert_eq!(codes(4), ["info.limit"], "{notes:?}");
        assert_eq!(codes(5), ["pdf.oc"; 2], "{notes:?}");
        assert_eq!(codes(6), ["pdf.oc"; 2], "{notes:?}");
        for part in [
            "/Zoom",
            "/View)",
            "/Intent",
            "/Category of /AS item 0 is absent",
        ] {
            let count = notes.iter().filter(|note| note.text.contains(part)).count();
            assert!(count >= 1, "{part}: {notes:?}");
        }
        assert!(
            notes.iter().all(|note| {
                !note.code.starts_with("pdf.gs_") && note.code != "pdf.by_standard"
            }),
            "{notes:?}"
        );
    }
}

/// Catches keys swapped or misspelt (a), the type made required (b), a reference not followed (c),
/// noise notes on plain layers (d, e), a non-dictionary skipped without a note (f), a stream's
/// dictionary taken as `/GTS_Metadata` (g), a step without its required group (h), a lenient
/// string reading or a second note (i), the step dropped on a broken type (j), a missing object
/// read as a step (k), a lossy spelling of a name (l), a group reference not followed noted twice,
/// as missing and as absent (m).
///
///
#[test]
fn processing_steps() {
    let rows = [
        "/GTS_Metadata <</GTS_ProcStepsGroup /Structural /GTS_ProcStepsType /Cutting>>",
        "/GTS_Metadata <</GTS_ProcStepsGroup /White>>",
        "/GTS_Metadata 120 0 R",
        "",
        "/GTS_Metadata null",
        "/GTS_Metadata 5",
        "/GTS_Metadata 122 0 R",
        "/GTS_Metadata <</GTS_ProcStepsType /Cutting>>",
        "/GTS_Metadata <</GTS_ProcStepsGroup (Structural)>>",
        "/GTS_Metadata <</GTS_ProcStepsGroup /Positions /GTS_ProcStepsType 3>>",
        "/GTS_Metadata 999 0 R",
        "/GTS_Metadata <</GTS_ProcStepsGroup /X#C4#23>>",
        "/GTS_Metadata <</GTS_ProcStepsGroup 999 0 R>>",
    ];
    let numbers: Vec<u32> = (101..).take(rows.len()).collect();
    let groups: Vec<String> = numbers
        .iter()
        .map(|number| format!("{number} 0 R"))
        .collect();
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>")
        .catalog(&format!(
            " /OCProperties <</OCGs [{}] /D <<>>>>",
            groups.join(" ")
        ))
        .obj(120, b"<</GTS_ProcStepsGroup 121 0 R>>")
        .obj(121, b"/Structural")
        .obj(122, &stream("/GTS_ProcStepsGroup /Structural", b""));
    for (number, row) in numbers.iter().zip(rows) {
        doc = doc.obj(*number, format!("<</Type /OCG {row}>>").as_bytes());
    }
    let report = report(&doc.bytes());
    let ids: Vec<_> = report.data.layers.iter().map(|layer| layer.id[0]).collect();
    assert_eq!(ids, numbers);
    let found: Vec<_> = report
        .data
        .layers
        .iter()
        .map(|layer| {
            let step = layer.processing_step.as_ref()?;
            Some((step.group.as_str(), step.kind.as_deref()))
        })
        .collect();
    assert_eq!(
        found,
        [
            Some(("Structural", Some("Cutting"))),
            Some(("White", None)),
            Some(("Structural", None)),
            None,
            None,
            None,
            None,
            None,
            None,
            Some(("Positions", None)),
            None,
            Some(("X#c4#23", None)),
            None,
        ]
    );
    let noted: Vec<Vec<&str>> = numbers
        .iter()
        .map(|number| {
            let layer = format!(" {number} 0:");
            report
                .notes
                .iter()
                .filter(|note| note.text.contains(&layer))
                .map(|note| note.code.as_ref())
                .collect()
        })
        .collect();
    let broken = [
        false, false, false, false, false, true, true, true, true, true, true, false, true,
    ];
    let expected: Vec<Vec<&str>> = broken
        .into_iter()
        .map(|broken| {
            if broken {
                vec!["info.value"]
            } else {
                Vec::new()
            }
        })
        .collect();
    assert_eq!(noted, expected, "{:?}", report.notes);
}

#[test]
fn info_text_strings() {
    let doc = Doc::one(b"", "<<>>")
        .obj(
            100,
            b"<</Title <FEFF001B656E001B0041> /Author <EFBBBFC384> /Subject <18191A1B1C1D1E1F808182838485868788898A8B8C8D8E8F909192939495969798999A9B9C9D9EA0017F9FAD> /Trapped /True /Foo 5>>",
        )
        .trailer("/Info 100 0 R");
    let report = report(&doc.bytes());
    let info = &report.data.document_info;
    assert_eq!(info.get("Title").map(String::as_str), Some("A"));
    assert_eq!(info.get("Author").map(String::as_str), Some("Ä"));
    // ISO 32000-1, Table D.2.
    let expected: String = [
        0x02D8, 0x02C7, 0x02C6, 0x02D9, 0x02DD, 0x02DB, 0x02DA, 0x02DC, 0x2022, 0x2020, 0x2021,
        0x2026, 0x2014, 0x2013, 0x0192, 0x2044, 0x2039, 0x203A, 0x2212, 0x2030, 0x201E, 0x201C,
        0x201D, 0x2018, 0x2019, 0x201A, 0x2122, 0xFB01, 0xFB02, 0x0141, 0x0152, 0x0160, 0x0178,
        0x017D, 0x0131, 0x0142, 0x0153, 0x0161, 0x017E, 0x20AC, 0xFFFD, 0xFFFD, 0xFFFD, 0xFFFD,
    ]
    .into_iter()
    .filter_map(char::from_u32)
    .collect();
    assert_eq!(info.get("Subject"), Some(&expected));
    assert_eq!(info.get("Trapped").map(String::as_str), Some("True"));
    assert_eq!(info.get("Foo"), None);
    assert!(codes(&report).iter().any(|code| code == "info.value"));
}

#[test]
fn names_are_reversible() {
    let resources = format!(
        "<</ColorSpace <</A {} /B {} /C {}>>>>",
        sep("A#23C4"),
        sep("A#C4"),
        sep("#FF")
    );
    let bytes = Doc::one(
        b"/A cs 1 scn 0 0 10 10 re f /B cs 1 scn 0 0 10 10 re f /C cs 1 scn 0 0 10 10 re f",
        &resources,
    )
    .bytes();
    let data = data(&bytes);
    for name in ["A#23C4", "A#c4", "#ff"] {
        assert!(
            ink(&data, InkKind::Spot, name).is_some(),
            "{name}: {:?}",
            data.inks
        );
    }
}

#[test]
fn versions() {
    let file = |header: &str, catalog: &str| {
        data(
            &Doc::one(b"", "<<>>")
                .header(header)
                .catalog(catalog)
                .bytes(),
        )
        .file
    };
    let found = file("1.4", " /Version /1.7");
    assert_eq!(
        (found.header.as_str(), found.version.as_str()),
        ("1.4", "1.7")
    );
    assert_eq!(found.catalog_version.as_deref(), Some("1.7"));
    let found = file("1.7", " /Version /1.4");
    assert_eq!(found.version, "1.7");
    assert_eq!(found.catalog_version.as_deref(), Some("1.4"));
    let found = file("1.7", " /Version (1.7)");
    assert_eq!(found.catalog_version, None);
}

#[test]
fn ids_and_hash() {
    let id = "/ID [<0A0B> <0C0D>]";
    let doc = Doc::one(b"", "<<>>").trailer(id);
    let bytes = doc.bytes();
    let found = data(&bytes).file;
    assert_eq!(found.id, Some(["0a0b".to_string(), "0c0d".to_string()]));
    assert_eq!(found.bytes, bytes.len() as u64);
    let digest = Sha256::digest(&bytes);
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(found.sha256, hex);
    // Bytes before `%PDF-`: both are of the file as given, not of its tail.
    let given = [b"0123456789", bytes.as_slice()].concat();
    let model = Document::open_with(
        Bytes::from(given.clone()),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::gs(),
    )
    .expect("opened from %PDF-");
    let found = info(&model, &Limits::default()).expect("info").data.file;
    assert_eq!(found.bytes, given.len() as u64);
    let digest = Sha256::digest(&given);
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(found.sha256, hex);
    assert_eq!(
        data(&doc.stream_bytes()).file.id,
        Some(["0a0b".to_string(), "0c0d".to_string()])
    );
    let report = report(&Doc::one(b"", "<<>>").trailer("/ID [<0A0B>]").bytes());
    assert_eq!(report.data.file.id, None);
    assert!(codes(&report).iter().any(|code| code == "info.value"));
    // Chain: an update with its own /ID and /Prev.
    let base = Doc::one(b"", "<<>>").trailer("/ID [<AA> <BB>]");
    let mut builder = Builder(base.bytes());
    let previous = ifpdf_cos::testing::position(&builder.0, b"xref\n").expect("xref");
    let at = builder.obj(4, 0, &stream("", b"0 0 1 rg 0 0 10 10 re f"));
    let rows = [(4, Row::At(at, 0))];
    let size = base.bodies().keys().max().copied().unwrap_or(1) + 1;
    let xref = builder.table(
        &rows,
        &format!("/Size {size} /Root 1 0 R /Prev {previous} /ID [<AA> <CC>]"),
    );
    builder.startxref(xref);
    assert_eq!(
        data(&builder.0).file.id,
        Some(["aa".to_string(), "cc".to_string()])
    );
}

fn refused(bytes: &[u8]) -> ErrorKind {
    match Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default()) {
        Ok(doc) => match info(&doc, &Limits::default()) {
            Ok(_) => panic!("a refusal was expected"),
            Err(error) => error.kind,
        },
        Err(error) => error.kind,
    }
}

#[test]
fn encrypted_and_broken() {
    let encrypt = "/Encrypt 100 0 R";
    let filter = b"<</Filter /Standard /V 1 /R 2 /O <00> /U <00> /P -4>>";
    let classic = Doc::one(b"", "<<>>").obj(100, filter).trailer(encrypt);
    assert_eq!(refused(&classic.bytes()), ErrorKind::Encrypted);
    assert_eq!(refused(&classic.stream_bytes()), ErrorKind::Encrypted);
    // Chain: /Encrypt in the trailer of an update.
    let base = Doc::one(b"", "<<>>").obj(100, filter);
    let mut builder = Builder(base.bytes());
    let previous = ifpdf_cos::testing::position(&builder.0, b"xref\n").expect("xref");
    let at = builder.obj(4, 0, &stream("", b""));
    let size = base.bodies().keys().max().copied().unwrap_or(1) + 1;
    let xref = builder.table(
        &[(4, Row::At(at, 0))],
        &format!("/Size {size} /Root 1 0 R /Prev {previous} {encrypt}"),
    );
    builder.startxref(xref);
    assert_eq!(refused(&builder.0), ErrorKind::Encrypted);
    // Inexact xref: object entries 3 bytes earlier, `startxref` is exact.
    let plain = classic.bytes();
    let mut inexact = [
        b"%PDF-1.7\n\n\n\n".as_slice(),
        plain.get(9..).unwrap_or_default(),
    ]
    .concat();
    let tail = ifpdf_cos::testing::position(&inexact, b"startxref\n").expect("startxref");
    let xref = ifpdf_cos::testing::position(&inexact, b"xref\n").expect("xref");
    inexact.truncate(tail);
    inexact.extend_from_slice(format!("startxref\n{xref}\n%%EOF\n").as_bytes());
    assert_eq!(refused(&inexact), ErrorKind::Encrypted);
    let mut broken = Doc::one(b"", "<<>>").bytes();
    let at = ifpdf_cos::testing::position(&broken, b"xref\n").expect("xref");
    broken.truncate(at);
    broken.extend_from_slice(b"xref\ngarbage\ntrailer\n<<>>\nstartxref\n0\n%%EOF\n");
    assert_eq!(refused(&broken), ErrorKind::Malformed);
}

/// A `/OCProperties` the core refuses is read as absent: all optional content visible, a note
/// with the refusal code. gs hides the square of this shape under `/OFF`; the test pins the
/// core's absent reading (ISO 32000-2 §8.11.4.2). A hidden `BDC` sets `plates` and leaves
/// `painted` empty (`tests/inks.rs`, `hidden_bdc_sets_but_does_not_paint`), so `painted`
/// tells the readings apart.
#[test]
fn refused_layers_read_as_absent() {
    let resources = format!(
        "<</ColorSpace <</Spot {}>> /Properties <</L 100 0 R>>>>",
        sep("Spot")
    );
    let bytes = Doc::one(b"/OC /L BDC /Spot cs 1 scn 0 0 1 1 re f EMC", &resources)
        .obj(100, b"<</Type /OCG /Name (L)>>")
        .catalog(" /OCProperties <</OCGs 5 /D <</OFF [100 0 R]>>>>")
        .bytes();
    let page1 = Some(vec![[1, 1]]);
    let refused = "/OCProperties is refused (/OCGs is not an array: integer)";
    let report = report(&bytes);
    let data = &report.data;
    assert!(data.layers.is_empty(), "{:?}", data.layers);
    let config = data.layer_config.as_ref().expect("a refused configuration");
    let refusal = config.refused.as_ref().expect("the refusal");
    let message = open(&bytes).layers().expect_err("a refusal").message;
    assert_eq!(
        (refusal.code.as_str(), &refusal.text),
        ("pdf.malformed", &message)
    );
    assert!(config.order.is_empty() && config.rb_groups.is_empty());
    assert!(data.unread.is_empty(), "{:?}", data.unread);
    let spot = ink(data, InkKind::Spot, "Spot").expect("the ink Spot");
    assert_eq!((&spot.plates, &spot.painted), (&page1, &page1));
    let document: Vec<_> = report.notes.iter().filter(|n| n.page.is_none()).collect();
    assert_eq!(document.len(), 1, "{:?}", report.notes);
    assert_eq!(document[0].code, "pdf.malformed");
    assert!(
        document[0].text.starts_with(refused),
        "{}",
        document[0].text
    );
    let pages: Vec<_> = report.notes.iter().filter(|n| n.page == Some(1)).collect();
    assert!(!pages.is_empty(), "{:?}", report.notes);
    for note in pages {
        assert_eq!(note.code, "pdf.oc", "{note:?}");
        assert!(note.text.contains("/OCProperties is refused"), "{note:?}");
        assert!(!note.text.contains("in gs"), "{note:?}");
    }
    let list = inks_with(&open(&bytes), &Limits::default(), None).expect("inks_with");
    let spot = list
        .inks
        .iter()
        .find(|ink| ink.kind == InkKind::Spot && ink.name == "Spot")
        .expect("the ink Spot");
    assert_eq!(spot.painted, page1);
    assert!(list.notes.contains(document[0]), "{:?}", list.notes);
}

fn edited(edit: impl FnOnce(&mut Document)) -> ErrorKind {
    let bytes = Doc::one(b"0 0 10 10 re f", "<<>>")
        .obj(100, b"<</Title (T)>>")
        .bytes();
    let mut doc = open(&bytes);
    assert!(info(&doc, &Limits::default()).is_ok());
    edit(&mut doc);
    info(&doc, &Limits::default())
        .expect_err("edited — a refusal")
        .kind
}

#[test]
fn edited_documents_refuse() {
    assert_eq!(
        edited(|doc| {
            doc.add(Put::Object(Object::Int(1))).expect("add");
        }),
        ErrorKind::Unsupported
    );
    assert_eq!(
        edited(|doc| {
            let page = doc.page(1).expect("page").expect("page");
            let dict = page.dict().clone();
            doc.put(ObjId::new(3, 0), Put::Object(Object::Dict(dict)))
                .expect("put");
        }),
        ErrorKind::Unsupported
    );
    assert_eq!(
        edited(|doc| {
            doc.set_trailer(
                Name::new(b"Info".to_vec()),
                Some(Object::Ref(ObjId::new(100, 0))),
            )
            .expect("set_trailer");
        }),
        ErrorKind::Unsupported
    );
    assert_eq!(
        edited(|doc| doc.require_version(Version { major: 2, minor: 0 })),
        ErrorKind::Unsupported
    );
}

/// A data error after a valid header is read up to the fault with a `pdf.gs_repair` note instead
/// (D5 (b)).
///
#[test]
fn broken_page_is_a_record() {
    let second = |data: &[u8]| {
        let mut pages = vec![Page::new(b"0 0 10 10 re f", "<<>>"); 3];
        pages[1] = Page::new(b"", "<<>>");
        Doc::new(pages)
            .obj(6, &stream("/Filter /FlateDecode", data))
            .bytes()
    };
    let read = report(&second(b"\x78\x9c\xff\xff\xff\xff"));
    assert!(read.data.pages.iter().all(|page| page.error.is_none()));
    assert!(read.notes.iter().any(|note| {
        note.page == Some(2)
            && note.code == "pdf.gs_repair"
            && note.text.contains("the bytes decoded before it read")
    }));
    let report = report(&second(b"\x78\x02\xff\xff\xff\xff"));
    let pages = &report.data.pages;
    let broken: Vec<_> = pages.iter().filter(|page| page.error.is_some()).collect();
    assert_eq!(broken.len(), 1);
    assert_eq!(broken[0].numbers, [[2, 2]]);
    let full = pages
        .iter()
        .find(|page| page.error.is_none())
        .expect("full");
    assert_eq!(full.numbers, [[1, 1], [3, 3]]);
    assert!(full.features.is_some());
    assert!(report.notes.iter().any(|note| note.page == Some(2)));
}

/// Page 2 of 3 has an RGB fill before a form with a broken Flate stream — the number is in
/// `unread`, there is no RGB in the lists, pages 1 and 3 are complete; a file without errors —
/// `unread` is empty.
///
#[test]
fn broken_page_is_unread() {
    let mut pages = vec![Page::new(b"0 0 10 10 re f", "<<>>"); 3];
    pages[1] = Page::new(
        b"1 0 0 rg 0 0 5 5 re f /Fm Do",
        "<</XObject <</Fm 101 0 R>>>>",
    );
    let broken = Doc::new(pages).obj(
        101,
        &stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Filter /FlateDecode",
            b"\x78\x02\xff\xff\xff\xff",
        ),
    );
    let data = report(&broken.bytes()).data;
    assert_eq!(data.page_count, 3);
    assert_eq!(data.unread, [[2, 2]]);
    // The RGB fill of page 2 does not go into the lists before the error.
    assert_eq!(spaces(&data), ["DeviceGray 1 [page]"]);
    let full = data
        .pages
        .iter()
        .find(|page| page.error.is_none())
        .expect("full");
    assert_eq!(full.numbers, [[1, 1], [3, 3]]);
    assert!(full.features.is_some());
    let whole = Doc::new(vec![Page::new(b"1 0 0 rg 0 0 5 5 re f", "<<>>"); 3]);
    let data = report(&whole.bytes()).data;
    assert_eq!((data.page_count, data.unread.len()), (3, 0));
    assert_eq!(spaces(&data), ["DeviceRGB 3 [page]"]);
}

#[test]
fn notes_are_capped() {
    let content: String = (0..150).map(|index| format!("/CS{index} cs ")).collect();
    let report = report(&Doc::one(content.as_bytes(), "<<>>").bytes());
    assert_eq!(report.notes.len(), 101, "{:?}", report.notes.len());
    assert_eq!(
        report.notes.last().map(|note| note.code.as_ref()),
        Some("info.messages")
    );
}

/// The call limit note — also after 100 page notes before it.
#[test]
fn limit_note_survives_the_cap() {
    let content: String = (0..150).map(|index| format!("/CS{index} cs ")).collect();
    let bytes = Doc::new(vec![
        Page::new(content.as_bytes(), "<<>>"),
        Page::new(b"0 g", "<<>>"),
    ])
    .bytes();
    let limits = Limits {
        ceiling: Work {
            operators: 100,
            ..Work::default()
        },
        ..Limits::default()
    };
    let report = report_with(&bytes, &limits);
    let codes: Vec<&str> = report.notes.iter().map(|note| note.code.as_ref()).collect();
    assert_eq!(
        codes.iter().filter(|code| **code == "info.limit").count(),
        1
    );
    assert_eq!(codes.last(), Some(&"info.messages"));
    assert_eq!(codes.len(), 102);
}
