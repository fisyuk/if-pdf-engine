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
/// `/Configs` beside `/D <<>>` and as `/D` of its own file. Catches a second rule for the states: B
/// of the first dictionary is in both arrays.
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
              <</Order [] /RBGroups [] /Intent /Design /AS [<</Event /Print /OCGs [102 0 R]>>]>> \
              <</Intent 5>> <</Intent [5]>> <</Intent [/View /A#20B /View]>> <</Intent []>>]",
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
        (report(&bytes), vec![0, 5, 6, 7, 8, 9, 10], "pdf.malformed"),
        (
            info(&gs, &Limits::default()).expect("a report"),
            vec![0, 3, 5, 6, 7, 8, 9, 10],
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
        assert_eq!(codes(5), ["pdf.oc"], "{notes:?}");
        assert_eq!(codes(6), ["pdf.oc"], "{notes:?}");
        // Of the intents only the broken kinds have a note.
        for (index, intents, counts, noted) in [
            (0, &["View"][..], true, 0),
            (6, &["Design"], false, 1),
            (7, &["View"], true, 1),
            (8, &["View"], true, 1),
            (9, &["A B", "View"], true, 0),
            (10, &[], false, 0),
        ] {
            let entry = entry(index);
            assert_eq!(entry.intents, intents, "{index}");
            assert!(
                entry.layers.iter().all(|layer| layer.counts == counts),
                "{index}: {:?}",
                entry.layers
            );
            assert_eq!(codes(index).len(), noted, "{index}: {notes:?}");
        }
        for part in ["/Zoom", "/Intent", "/Category of /AS item 0 is absent"] {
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

/// The categories of an entry of `/Configs` (§8.11.4.4): the group is on when every state it has
/// for them is, over all the dictionaries, in any order; without one it keeps its state. Each entry
/// gives the `print` and `print_set` of A (`/PrintState` on, `/ViewState` off), B (`/PrintState`
/// on, `/ExportState` off) and C (no `/Usage`), all on by default. `alternates_by_ the_standard`
/// has one state per group.
#[test]
fn alternates_by_category() {
    let of = |category: &str| format!("<</Event /Print /Category [{category}] /OCGs 110 0 R>>");
    let (print, export) = (of("/Print"), of("/Export"));
    let rows = [
        (of("/Print /View"), [(false, true), (true, true)]),
        (of("/View"), [(false, true), (true, false)]),
        (of("/Export"), [(true, false), (false, true)]),
        (format!("{print} {export}"), [(true, true), (false, true)]),
        (format!("{export} {print}"), [(true, true), (false, true)]),
    ];
    let entries: String = rows
        .iter()
        .map(|(usage, _)| format!("<</AS [{usage}]>>"))
        .collect();
    let bytes = layer_file(
        &format!("<</OCGs 110 0 R /D <<>> /Configs [{entries}]>>"),
        &[
            (
                101,
                b"<</Type /OCG /Name (A) /Usage <</Print <</PrintState /ON>> /View <</ViewState /OFF>>>>>>",
            ),
            (
                102,
                b"<</Type /OCG /Name (B) /Usage <</Print <</PrintState /ON>> /Export <</ExportState /OFF>>>>>>",
            ),
            (103, b"<</Type /OCG /Name (C)>>"),
            (110, b"[101 0 R 102 0 R 103 0 R]"),
        ],
    );
    let entries = data(&bytes).alternate_configs;
    assert_eq!(entries.len(), rows.len());
    for (entry, (usage, [a, b])) in entries.iter().zip(rows) {
        let found: Vec<_> = entry
            .layers
            .iter()
            .map(|layer| (layer.print == State::On, layer.print_set))
            .collect();
        assert_eq!(found, [a, b, (true, false)], "{usage}");
    }
}

/// `print_set` tells a state `/AS` applies from one that is there without it, as `/D` and as an
/// entry of `/Configs`: A has the default state as its `/PrintState`; B is off, in `/AS` without a
/// state, so on in print under `/D` alone, as in Ghostscript; C is outside `/AS`.
#[test]
fn print_state_is_told() {
    let dictionary = "<</OFF [102 0 R] /AS [<</Event /Print /Category [/Print] \
                      /OCGs [101 0 R 102 0 R]>>]>>";
    let bytes = layer_file(
        &format!("<</OCGs [101 0 R 102 0 R 103 0 R] /D {dictionary} /Configs [{dictionary}]>>"),
        &[
            (
                101,
                b"<</Type /OCG /Name (A) /Usage <</Print <</PrintState /ON>>>>>>",
            ),
            (102, b"<</Type /OCG /Name (B)>>"),
            (
                103,
                b"<</Type /OCG /Name (C) /Usage <</Print <</PrintState /OFF>>>>>>",
            ),
        ],
    );
    let data = data(&bytes);
    let (on, off) = (State::On, State::Off);
    let own: Vec<_> = data
        .layers
        .iter()
        .map(|layer| (layer.default, layer.print, layer.print_set))
        .collect();
    assert_eq!(own, [(on, on, true), (off, on, false), (on, on, false)]);
    let entry: Vec<_> = data.alternate_configs[0]
        .layers
        .iter()
        .map(|layer| (layer.default, layer.print, layer.print_set))
        .collect();
    assert_eq!(entry, [(on, on, true), (off, off, false), (on, on, false)]);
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

/// The pages of one file that lose content, each by one defect, with the reasons their note
/// `info.content_lost` names, and the pages that are drawn whole.
#[test]
fn lost_content_has_its_code() {
    const DRAW: &str = "0 0 10 10 re f ";
    let absent = 9999;
    let cut = format!("{DRAW}(abc");
    let drawn = |tail: &str| format!("{DRAW}{tail}");
    // One stored block of RFC 1951, 3.2.4, cut after its second fill of four: the text read ends
    // between two operators.
    let four = DRAW.repeat(4);
    let size = four.len() as u16;
    let mut packed = vec![0x78, 0x01, 1];
    packed.extend(size.to_le_bytes());
    packed.extend((!size).to_le_bytes());
    packed.extend(four.as_bytes());
    let short = packed[..7 + 2 * DRAW.len()].to_vec();
    let image = |size: usize, more: &str, data: &str| {
        format!("BI /W {size} /H {size} /BPC 8 /CS /G {more}ID {data} ")
    };
    let flate = |data: &[u8]| stream("/Filter /FlateDecode", data);
    let plain = |content: String| (String::from("# 0 R"), vec![stream("", content.as_bytes())]);
    let draw = || stream("", DRAW.as_bytes());

    // The reasons of the note (none: no note), the case, `/Contents` (`#`: the number of the next
    // stream), its streams.
    type Case = (&'static str, &'static str, (String, Vec<Vec<u8>>));
    let cases: Vec<Case> = vec![
        ("truncated", "L1 string", plain(cut.clone())),
        ("truncated", "L3 array", plain(drawn("[1 2"))),
        ("truncated", "L3 operand", plain(drawn("<</A"))),
        ("truncated", "L4 operands", plain(drawn("0 0 10"))),
        ("truncated", "L5 path", plain(drawn("0 0 m 10 10 l"))),
        ("truncated", "L6 operator", plain(drawn("0 0 10 10 r"))),
        (
            "truncated",
            "L7 image without EI",
            plain(drawn("BI /W 4 /H 4 /BPC 8 /CS /G ID abc")),
        ),
        (
            "image_data",
            "L11 image past EI",
            plain(image(40, "", "abcd EI") + DRAW),
        ),
        (
            "image_data",
            "L12 short image",
            plain(image(4, "/L 4 ", "abcd EI") + DRAW),
        ),
        (
            "operands",
            "Tj without operand",
            plain("BT /T 10 Tf Tj ET".into()),
        ),
        ("operands", "re with three", plain("0 0 10 re f".into())),
        ("truncated", "form", plain("/Cut Do".into())),
        (
            "truncated",
            "cell",
            plain("/Pattern cs /Cell scn 0 0 50 50 re f".into()),
        ),
        ("truncated", "glyph", plain("BT /T 10 Tf (a) Tj ET".into())),
        (
            "truncated",
            "L2 string cut by a part",
            (
                "[# 0 R # 0 R]".into(),
                vec![stream("", cut.as_bytes()), draw()],
            ),
        ),
        (
            "stream_data",
            "unknown filter",
            (
                "[# 0 R # 0 R]".into(),
                vec![stream("/Filter /Foo", DRAW.as_bytes()), draw()],
            ),
        ),
        (
            "truncated",
            "L8 Flate cut",
            ("# 0 R".into(), vec![flate(&short)]),
        ),
        // The same cut at the other entries of a content stream.
        (
            "truncated",
            "Flate cut, mask",
            plain(format!("/Mask gs {DRAW}")),
        ),
        (
            "truncated",
            "Flate cut, cell",
            plain("/Pattern cs /Short scn 0 0 50 50 re f".into()),
        ),
        (
            "truncated",
            "Flate cut, glyph",
            plain("BT /T 10 Tf (b) Tj ET".into()),
        ),
        (
            "truncated",
            "Flate cut, annotation",
            ("# 0 R /Annots [91 0 R]".into(), vec![draw()]),
        ),
        ("", "form of no bytes", plain("/Empty Do".into())),
        (
            "resource_kind",
            "L9 absent item",
            (format!("[# 0 R {absent} 0 R]"), vec![draw()]),
        ),
        (
            "resource_kind",
            "L10 absent /Contents",
            (format!("{absent} 0 R"), vec![]),
        ),
        ("", "J j M", plain("3 J 4 j 0.5 M 0 0 m 10 10 l S".into())),
        ("", "sc", plain(format!("/Spot cs 1 sc {DRAW}"))),
        ("", "form of zero width", plain("/Flat Do".into())),
        ("", "surplus Q", plain(format!("Q {DRAW}"))),
        ("", "open q", plain(format!("q {DRAW}"))),
        ("", "unknown operator", plain(format!("xy {DRAW}"))),
        ("", "unknown last word", plain(drawn("xy"))),
        (
            "",
            "word ended by white-space",
            plain(drawn("0 0 10 10 r\n")),
        ),
        ("", "m last", plain(drawn("0 0 m"))),
        ("", "clip path last", plain(drawn("0 0 10 10 re W"))),
        ("", "BT without ET", plain(drawn("BT"))),
        ("", "null item", ("[null # 0 R]".into(), vec![draw()])),
        (
            "",
            "Flate without checksum",
            ("# 0 R".into(), vec![flate(&packed)]),
        ),
        (
            "",
            "image without EI",
            plain(image(4, "", "abcdefghijklmnop") + DRAW),
        ),
        (
            "",
            "annotation not drawn yet",
            ("# 0 R /Annots [90 0 R]".into(), vec![draw()]),
        ),
    ];
    let box50 = "/Type /XObject /Subtype /Form /BBox [0 0 50 50]";
    let cell = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] \
                /XStep 9 /YStep 9 /Resources <<>>";
    let font = "<</Type /Font /Subtype /Type3 /FontBBox [0 0 500 500] /FontMatrix [0.001 0 0 0.001 \
                0 0] /FirstChar 97 /LastChar 98 /Widths [500 500] /Encoding <</Type /Encoding \
                /Differences [97 /a /b]>> /CharProcs <</a 82 0 R /b 89 0 R>> /Resources <<>>>>";
    let mut doc = Doc::new(Vec::new())
        .obj(80, &stream(box50, cut.as_bytes()))
        .obj(81, &stream(cell, cut.as_bytes()))
        .obj(82, &stream("", format!("500 0 d0 {cut}").as_bytes()))
        .obj(83, font.as_bytes())
        .obj(
            84,
            &stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 0 50]",
                DRAW.as_bytes(),
            ),
        )
        .obj(
            86,
            &stream(&format!("{box50} /Filter /FlateDecode"), b""),
        )
        .obj(
            87,
            &stream(
                &format!("{box50} /Group <</S /Transparency /CS /DeviceGray>> /Filter /FlateDecode"),
                &short,
            ),
        )
        .obj(88, &stream(&format!("{cell} /Filter /FlateDecode"), &short))
        .obj(89, &flate(&short))
        .obj(
            91,
            b"<</Type /Annot /Subtype /Stamp /Rect [0 0 50 50] /F 4 /AP <</N 92 0 R>>>>",
        )
        .obj(92, &stream(&format!("{box50} /Filter /FlateDecode"), &short))
        .obj(
            85,
            format!(
                "<</ExtGState <</Mask <</SMask <</S /Luminosity /G 87 0 R>>>>>> /XObject <</Cut 80 0 R /Flat 84 0 R /Empty 86 0 R>> /Pattern <</Cell 81 0 R /Short 88 0 R>> /Font \
                 <</T 83 0 R>> /ColorSpace <</Spot {}>>>>",
                sep("Ink")
            )
            .as_bytes(),
        )
        .obj(
            90,
            b"<</Type /Annot /Subtype /Link /Rect [60 10 90 30] /F 4 /Border [0 0 1 [3] 0 0]>>",
        );
    let (mut kids, mut number) = (Vec::new(), 100);
    for (_, _, (contents, streams)) in &cases {
        let mut contents = contents.clone();
        for body in streams {
            contents = contents.replacen('#', &number.to_string(), 1);
            doc = doc.obj(number, body);
            number += 1;
        }
        let page = format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources 85 0 R \
             /Contents {contents}>>"
        );
        doc = doc.obj(number, page.as_bytes());
        kids.push(format!("{number} 0 R"));
        number += 1;
    }
    let tree = format!(
        "<</Type /Pages /Count {} /Kids [{}]>>",
        kids.len(),
        kids.join(" ")
    );
    let bytes = doc.obj(2, tree.as_bytes()).bytes();
    let model = Document::open_gs_reading(
        Bytes::from(bytes),
        &ifpdf_model::Limits::default(),
        Repair::off(),
    )
    .expect("the file opens");
    let report = info(&model, &Limits::default()).expect("info");
    assert!(report.data.unread.is_empty(), "{:?}", report.notes);
    let found: Vec<(&str, String)> = (cases.iter().zip(1..))
        .map(|((_, name, _), page)| {
            let mut notes = (report.notes.iter())
                .filter(|note| note.page == Some(page) && note.code == "info.content_lost");
            let reasons = notes.next().map_or(String::new(), |note| {
                let (_, rest) = note.text.split_once('(').expect("the reasons");
                rest.split_once(')').expect("the reasons").0.to_owned()
            });
            assert!(notes.next().is_none(), "{name}: two notes");
            (*name, reasons)
        })
        .collect();
    let wanted: Vec<(&str, String)> = (cases.iter())
        .map(|(reasons, name, _)| (*name, (*reasons).to_owned()))
        .collect();
    assert_eq!(found, wanted, "{:#?}", report.notes);
}

/// 150 harmless notes of one code push out neither the lost content of a later page nor the first
/// note of another code; one more of their code is counted.
#[test]
fn a_new_code_survives_the_cap() {
    let words: String = (0..150).map(|index| format!("x{index} ")).collect();
    let report = report(
        &Doc::new(vec![
            Page::new(format!("BX {words}EX").as_bytes(), "<<>>"),
            Page::new(b"q /No Do", "<<>>"),
        ])
        .bytes(),
    );
    let codes: Vec<&str> = report.notes.iter().map(|note| note.code.as_ref()).collect();
    let (harmless, rest) = codes.split_at(100);
    assert!(
        harmless.iter().all(|code| *code == "pdf.content"),
        "{codes:?}"
    );
    assert_eq!(
        rest,
        ["pdf.gs_repair", "info.content_lost", "info.messages"]
    );
    let last = report.notes.last().expect("the last note");
    assert_eq!(last.text, "51 more notes are not shown");
}
