//! A count of the work of a check for the tests: how many elements were copied, compared or walked,
//! by the kind of work. Outside the tests it is nothing.
#[cfg(test)]
use std::{cell::RefCell, collections::BTreeMap};

#[cfg(test)]
thread_local! {
    static DONE: RefCell<BTreeMap<&'static str, usize>> = const { RefCell::new(BTreeMap::new()) };
}

/// Counts `n` steps of the work `what`.
pub(crate) fn add(what: &'static str, n: usize) {
    #[cfg(test)]
    DONE.with(|done| *done.borrow_mut().entry(what).or_default() += n);
    #[cfg(not(test))]
    let _ = (what, n);
}

/// What `run` gives, and the steps of `what` it took.
#[cfg(test)]
pub(crate) fn counting<T>(what: &'static str, run: impl FnOnce() -> T) -> (T, usize) {
    DONE.with(|done| done.borrow_mut().clear());
    let out = run();
    let steps = DONE.with(|done| done.borrow().get(what).copied().unwrap_or(0));
    eprintln!("tally {what}: {steps}");
    (out, steps)
}

/// A PDF from the object bodies 1… in the order of their numbers; the first is the catalog.
#[cfg(test)]
pub(crate) fn pdf(bodies: &[String]) -> Vec<u8> {
    let mut out = b"%PDF-1.6\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1);
    for (index, body) in bodies.iter().enumerate() {
        table.push_str(&format!("{:010} 00000 n \n", out.len()));
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(table.as_bytes());
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            bodies.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// [`pdf`] opened.
#[cfg(test)]
pub(crate) fn open(bodies: &[String]) -> ifpdf_model::Document {
    let limits = ifpdf_model::Limits::default();
    ifpdf_model::Document::open(ifpdf_model::Bytes::from(pdf(bodies)), &limits).expect("a file")
}

/// `count` pages from object `first` on, their tree in object 2, all with the entries `own`.
#[cfg(test)]
pub(crate) fn pages(catalog: &str, first: usize, count: usize, own: &str) -> Vec<String> {
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", first + index))
        .collect();
    let mut out = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Count {count} /Kids [{kids}] >>"),
    ];
    out.resize(first - 1, "null".to_string());
    let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] {own} >>");
    out.extend(std::iter::repeat_n(page, count));
    out
}

#[cfg(test)]
mod tests {
    use ifpdf_conform::{Level, Limits, Options, Part, Report};
    use ifpdf_model::ObjId;

    use super::{counting, open, pages, pdf};
    use crate::facts::Intents;
    use crate::{X1a2003, X4};

    fn check(bodies: &[String], part: &'static Part, items: Option<u64>) -> Report {
        let mut limits = Limits::default();
        limits.ceiling.items = items.unwrap_or(limits.ceiling.items);
        let part = Some(part);
        let bytes = ifpdf_model::Bytes::from(pdf(bodies));
        crate::check_bytes(bytes, &Options { part, limits }).expect("a report")
    }

    /// The findings of `rule` and its `unchecked` texts.
    fn of<'r>(report: &'r Report, rule: &str) -> (Vec<(Level, &'r str)>, Vec<&'r str>) {
        let found = report.findings.iter().filter(|found| found.rule == rule);
        let unread = report.unchecked.iter().filter(|item| item.rule == rule);
        (
            found
                .map(|found| (found.level, found.text.as_str()))
                .collect(),
            unread.map(|item| item.reason.as_str()).collect(),
        )
    }

    fn times(count: usize, text: impl Fn(usize) -> String) -> String {
        (0..count).map(text).collect()
    }

    #[test]
    fn values_are_not_copied() {
        let keys = times(1000, |index| format!("/K{index} {index} "));
        let shared = |list: &str| {
            let refs = "4 0 R ".repeat(300);
            let mut bodies = pages(&list.replace('@', &refs), 5, 1, "");
            bodies[3] = format!("<< /Type /OutputIntent /S /GTS_PDFX {keys} >>");
            bodies
        };
        // 300 references to one dictionary: each stands for it where it lies.
        let doc = open(&shared("/OutputIntents [@]"));
        let facts = crate::facts::Facts::read(&doc, &X4, &Limits::default());
        let Intents::List(intents, _) = &facts.intents else {
            panic!("no intents");
        };
        assert_eq!(intents.len(), 300);
        let one = intents[0].dict();
        assert!(
            intents
                .iter()
                .all(|intent| std::ptr::eq(intent.dict(), one))
        );
        let doc = open(&shared(
            "/OCProperties << /D << >> /OCGs [] /Configs [@] >>",
        ));
        let props = crate::oc::props(&doc).expect("read").expect("layers");
        let (_, variants) = props.configs.split_first().expect("/D");
        assert_eq!(variants.len(), 300);
        let one = variants[0].dict();
        assert!(
            variants
                .iter()
                .all(|config| std::ptr::eq(config.dict(), one))
        );
        let mut bodies = pages("", 4, 1, "");
        bodies[3] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /TrimBox [0 0 9 9] /Annots [{}] >>",
            times(300, |index| format!("{} 0 R ", index + 6))
        );
        bodies.push(format!("[{}]", "1 ".repeat(1000)));
        let annot = "<< /Type /Annot /Subtype /Link /Rect 5 0 R >>".to_string();
        bodies.extend(std::iter::repeat_n(annot, 300));
        let (_, read) = counting("numbers", || check(&bodies, &X4, None));
        assert!(read <= 4 * 300 + 8, "{read}");
        let filters = "/ASCIIHexDecode ".repeat(998);
        let mut bodies = pages("", 5, 1, "");
        bodies[3] = format!("[/LZWDecode {filters} /JBIG2Decode]");
        let stream = "<< /Length 1 /Filter 4 0 R >>\nstream\n1\nendstream".to_string();
        bodies.extend(std::iter::repeat_n(stream, 300));
        let (doc, limits) = (open(&bodies), Limits::default());
        let mut work = crate::convert::lzw::work(&limits);
        for num in 6..306 {
            let fix = crate::convert::lzw::fix_for(&doc, ObjId::new(num, 0), &limits, &mut work);
            assert!(fix.is_err_and(|reason| reason.contains("JBIG2Decode")));
        }
    }

    #[test]
    fn names_that_look_alike() {
        let state = "<< /Type /ExtGState /TR /Identity >>";
        for (names, count) in [
            (format!("/a#2Fb {state} /a << /b {state} >>"), 2),
            (format!("/#FE {state} /#FF {state}"), 2),
        ] {
            let own = format!("/Resources << /ExtGState << {names} >> >>");
            let report = check(&pages("", 3, 1, &own), &X4, None);
            let found = of(&report, crate::walk::TRANSFER).0;
            assert_eq!(found.len(), count, "{names}: {found:?}");
        }
    }

    #[test]
    fn nested_places_are_counted() {
        let refs = "3 0 R ".repeat(1000);
        let mut next = format!("<< /S /URI /Next [{refs}] >>");
        let mut resources = format!("<< /XObject [{refs}] >>");
        for _ in 0..50 {
            next = format!("<< /S /URI /Next {next} >>");
            resources = format!("<< /Resources {resources} >>");
        }
        for nested in [next, resources] {
            let mut bodies = pages("", 3, 1, "");
            bodies.push(format!("<< /Held {nested} >>"));
            let report = check(&bodies, &X4, Some(40_000));
            let unread = of(&report, crate::walk::ACTION).1;
            assert!(
                unread.iter().any(|text| text.contains("over the walk cap")),
                "{unread:?}"
            );
        }
    }

    /// 300 places that name one list of 1,000.
    #[test]
    fn shared_lists_are_read_once() {
        let own = |body: &str| pages("", 4, 300, body);
        let with = |mut bodies: Vec<String>, shared: String| {
            bodies[2] = shared;
            bodies
        };
        let after = |list: &str, each: &str| {
            let mut bodies = pages("", 4, 1, "");
            bodies[2] = list.to_string();
            bodies.extend(std::iter::repeat_n(each.to_string(), 300));
            bodies
        };
        let refs = format!("[{}]", "1 0 R ".repeat(1000));
        let mut nested = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Count 300 /Kids [3 0 R 4 0 R] >>".to_string(),
        ];
        for index in 0..300 {
            let node = 2 * index + 3;
            nested.push(format!(
                "<< /Type /Page /Parent {} 0 R /MediaBox [0 0 9 9] >>",
                node - 1
            ));
            nested.push(format!(
                "<< /Type /Pages /Count {} /Kids [{} 0 R {} 0 R] >>",
                299 - index,
                node + 2,
                node + 3
            ));
        }
        let mut inherited = own("");
        inherited[1] = inherited[1].replace(
            "/Count",
            &format!("/Resources << /XObject {refs} >> /Count"),
        );
        let links = format!(
            "[{}]",
            "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] >> ".repeat(1000)
        );
        let inks = format!("[{}]", times(1000, |index| format!("/Ink{index} ")));
        let keys = times(1000, |index| format!("/K{index} 1 0 R "));
        let form = "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group 3 0 R /Length 0 >>\n\
                    stream\n\nendstream";
        let group = format!("<< {keys} /S /Transparency >>");
        let normal = format!("[{}]", "/Normal ".repeat(1000));
        let uri = format!("[{}]", "<< /S /URI >> ".repeat(1000));
        type Row = (
            &'static str,
            Vec<String>,
            &'static Part,
            usize,
            &'static str,
            usize,
        );
        let rows: Vec<Row> = vec![
            ("nodes", nested, &X4, 900, "pdfx.actions", 0),
            ("resources", inherited, &X4, 1300, "pdfx.actions", 0),
            (
                "next",
                after(&uri, "<< /S /URI /Next 3 0 R >>"),
                &X4,
                1300,
                "pdfx.actions",
                1300,
            ),
            (
                "placed",
                with(own("/Annots 3 0 R"), links),
                &X4,
                1300,
                "pdfx.actions",
                0,
            ),
            (
                "inks",
                after(&inks, "[/DeviceN 3 0 R /DeviceCMYK 1 0 R]"),
                &X4,
                1300,
                "pdfx.actions",
                0,
            ),
            (
                "modes",
                after(&normal, "<< /Type /ExtGState /BM 3 0 R >>"),
                &X1a2003,
                1300,
                "pdfx.transparency.blend",
                0,
            ),
            (
                "keys",
                after(&group, form),
                &X1a2003,
                1301,
                "pdfx.transparency.group",
                300,
            ),
        ];
        let mut wrong = Vec::new();
        for (what, bodies, part, sum, rule, count) in rows {
            let (report, steps) = counting(what, || check(&bodies, part, None));
            assert_eq!(of(&report, rule).0.len(), count, "{what}");
            if steps > 2 * sum {
                wrong.push((what, steps));
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// The box of the root, a damaged one in a node between, an own one of a page.
    #[test]
    fn inherited_boxes() {
        let page = |own: &str, up: usize| {
            format!("<< /Type /Page /Parent {up} 0 R /TrimBox [0 0 20 20] {own} >>")
        };
        let bodies = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Count 5 /MediaBox [0 0 10 10] /Kids [3 0 R 4 0 R 5 0 R] >>"
                .to_string(),
            page("", 2),
            "<< /Type /Pages /Parent 2 0 R /Count 3 /MediaBox [0 0 1] /Kids [6 0 R 7 0 R 8 0 R] >>"
                .to_string(),
            page("", 2),
            page("", 4),
            page("/MediaBox [0 0 30 30]", 4),
            page("", 4),
        ];
        let report = check(&bodies, &X4, None);
        let rule = "pdfx.boxes.nesting";
        let at: Vec<u32> = report
            .findings
            .iter()
            .filter(|found| found.rule == rule)
            .filter_map(|found| Some(found.place.object?.num))
            .collect();
        assert_eq!(at, [3, 5]);
        let broken = |num| format!("page {num} 0: /MediaBox is not an array of 4 numbers");
        assert_eq!(of(&report, rule).1, [broken(6), broken(8)]);
    }

    const OUTSIDE: &str = "pdfx.annot.outside";

    /// `count` pages with one `/Annots` of `annots`; the boxes of a page by its index.
    fn annotated(count: usize, annots: &[&str], boxes: impl Fn(usize) -> String) -> Vec<String> {
        let mut bodies = pages("", 4, count, "");
        for (index, page) in bodies.iter_mut().skip(3).enumerate() {
            *page = format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots 3 0 R {} >>",
                boxes(index)
            );
        }
        let first = 4 + count;
        let refs = times(annots.len(), |index| format!("{} 0 R ", first + index));
        bodies[2] = format!("[{refs}]");
        bodies.extend(annots.iter().map(|text| text.to_string()));
        bodies
    }

    #[test]
    fn shared_annotations() {
        let link = "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] >>";
        let trim = |_| "/TrimBox [0 0 50 50]".to_string();
        let bodies = annotated(100, &[link; 500], trim);
        let (report, steps) = counting("annots", || check(&bodies, &X4, None));
        assert_eq!(of(&report, OUTSIDE).0.len(), 500);
        assert!(steps <= 2 * 500 + 200, "{steps}");
        let none = "<< /Type /Annot /Subtype /Link >>";
        let later = |index| if index == 0 { String::new() } else { trim(0) };
        let report = check(&annotated(3, &[none], later), &X4, None);
        assert_eq!(of(&report, OUTSIDE).1, ["annotation 7 0: no /Rect"]);
        let report = check(&annotated(3, &[none], |_| String::new()), &X4, None);
        assert_eq!(of(&report, OUTSIDE).1, [""; 0]);
        // Inside the tolerance on the first page, past it on the second, both again on the others.
        let near = "<< /Type /Annot /Subtype /Link /Rect [50 0 60 10] >>";
        let deep = "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] >>";
        let sizes = ["50.0005", "55", "50.0005", "56"];
        let boxes = |index: usize| format!("/TrimBox [0 0 {} 50]", sizes[index]);
        let report = check(&annotated(4, &[near, deep], boxes), &X4, None);
        let found = of(&report, OUTSIDE).0;
        let warnings = found.iter().filter(|found| found.0 == Level::Warning);
        assert_eq!((warnings.count(), found.len()), (1, 3), "{found:?}");
        let boxes = |index| format!("/TrimBox [0 0 {} 50]", 40 + index);
        let bodies = annotated(100, &[link; 500], boxes);
        let report = check(&bodies, &X4, Some(10_000));
        let unread = of(&report, OUTSIDE).1;
        assert_eq!(unread.len(), 1, "{unread:?}");
        assert!(unread[0].contains("Limits::ceiling.items"), "{unread:?}");
    }

    fn operators(count: usize) -> Vec<String> {
        let words = times(count, |index| format!("x{index} "));
        let mut bodies = pages("", 4, 1, "/Contents 3 0 R");
        bodies[2] = format!("<< /Length {} >>\nstream\n{words}\nendstream", words.len());
        bodies
    }

    #[test]
    fn words_are_looked_up() {
        let rule = crate::ops::UNKNOWN_OPERATOR;
        let (report, steps) = counting("words", || check(&operators(3000), &X4, None));
        let found = of(&report, rule).0;
        assert!(steps <= 3000, "{steps}");
        assert_eq!(found.len(), 1025);
        let last = "more than 1,024 different values in this stream, the rest is not listed";
        // The report sorts them by text.
        let lasts = found.iter().filter(|found| **found == (Level::Error, last));
        assert_eq!(lasts.count(), 1);
        let report = check(&operators(1024), &X4, None);
        let found = of(&report, rule).0;
        assert_eq!(found.len(), 1024);
        assert!(found.iter().all(|found| found.1 != last));
    }

    const ORDER: &str = "pdfx.oc.order";

    /// Configurations `configs` over the groups 10 to 19 of `/OCGs`; the objects 6 to 9 are `held`.
    fn layers(configs: &str, held: [String; 4]) -> Vec<String> {
        let groups = times(10, |index| format!("{} 0 R ", index + 10));
        let properties =
            format!("/OCProperties << /OCGs [{groups}] /D << /Name (D) >> /Configs [{configs}] >>");
        let mut bodies = pages(&properties, 3, 1, "");
        bodies.resize(5, "null".to_string());
        bodies.extend(held);
        bodies.extend((0..10).map(|index| format!("<< /Type /OCG /Name (L{index}) >>")));
        bodies
    }

    #[test]
    fn orders_are_walked_once() {
        let null = || "null".to_string();
        let long = format!("[{}]", "10 0 R ".repeat(1000));
        let held = || [long.clone(), null(), null(), null()];
        let configs = |order: &str| {
            times(200, |index| {
                format!("<< /Name (C{index}) /Order {order} >> ")
            })
        };
        let bodies = layers(&configs("6 0 R"), held());
        let (report, steps) = counting("order", || check(&bodies, &X4, None));
        assert_eq!(of(&report, ORDER).0.len(), 200);
        assert!(steps <= 1200, "{steps}");
        let report = check(&layers(&configs("[6 0 R]"), held()), &X4, Some(10_000));
        let unread = of(&report, ORDER).1;
        assert_eq!(unread.len(), 1, "{unread:?}");
        assert!(unread[0].contains("Limits::ceiling.items"), "{unread:?}");
    }

    /// What an `/Order` lacks is counted by the groups it names, not by all it reaches.
    #[test]
    fn orders_that_lack_a_group() {
        let refs = |from, to| times(to - from, |index| format!("{} 0 R ", from + index));
        let nine = refs(10, 19);
        let configs = [
            format!("[{nine}]"),
            format!("[(a) [{}]]", refs(11, 20)),
            format!("[{} 6 0 R]", refs(10, 15)),
            format!("[{nine} 7 0 R]"),
            format!("[{nine} 19 0 R 10 0 R]"),
        ];
        let configs: String = configs
            .iter()
            .enumerate()
            .map(|(index, order)| format!("<< /Name (C{index}) /Order {order} >> "))
            .collect();
        let held = [
            format!("[{}]", refs(15, 19)),
            "<< /Type /OCG /Name (X) >>".to_string(),
            "null".to_string(),
            "null".to_string(),
        ];
        let report = check(&layers(&configs, held), &X4, None);
        let lacks = |group| {
            let text = format!("/Order lacks 1 of 10 OCGs of /OCGs (first: {group} 0 R)");
            (Level::Error, text)
        };
        let found: Vec<(Level, String)> = of(&report, ORDER)
            .0
            .into_iter()
            .map(|(level, text)| (level, text.to_string()))
            .collect();
        assert_eq!(found, [lacks(19), lacks(10), lacks(19), lacks(19)]);
    }

    #[test]
    fn a_shared_name_is_decoded_once() {
        let name = format!("({})", "n".repeat(10_000));
        let null = || "null".to_string();
        let configs = "<< /Name 6 0 R >> ".repeat(200);
        let bodies = layers(&configs, [name, null(), null(), null()]);
        let (report, bytes) = counting("name", || check(&bodies, &X4, None));
        let found = of(&report, "pdfx.oc.name").0;
        assert_eq!(found.len(), 199);
        let texts: usize = found.iter().map(|found| found.1.len()).sum();
        assert!(texts + bytes < 64 << 10, "{texts} + {bytes}");
    }

    /// Pages that each paint with DeviceN spaces with the attributes `attributes`.
    fn inks(attributes: &[String], shared: Option<String>) -> Vec<String> {
        let spaces = times(attributes.len(), |index| {
            format!(
                "/C{index} [/DeviceN [/A /B] /DeviceCMYK 5 0 R {}] ",
                attributes[index]
            )
        });
        let paint = times(attributes.len(), |index| {
            format!("/C{index} cs 1 1 sc 0 0 1 1 re f ")
        });
        let own = format!("/Contents 3 0 R /Resources << /ColorSpace << {spaces} >> >>");
        let mut bodies = pages("", 6, 1, &own);
        bodies[2] = format!("<< /Length {} >>\nstream\n{paint}\nendstream", paint.len());
        bodies[3] = shared.unwrap_or_else(|| "null".to_string());
        bodies[4] = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 1 1 1] /N 1 >>".into();
        bodies
    }

    const MIXING: &str = "pdfx.color.mixing_consistent";

    #[test]
    fn printing_orders() {
        let hints = |order: &str, more: &str| {
            format!("<< /MixingHints << /PrintingOrder [{order}] {more} >> >>")
        };
        let ten = times(10, |index| format!("/I{index} "));
        let solid = times(1000, |index| format!("/I{index} 1 "));
        let shared = hints(&ten, &format!("/Solidities << {solid} >>"));
        let bodies = inks(&vec!["4 0 R".to_string(); 300], Some(shared));
        let (_, read) = counting("hints", || check(&bodies, &X4, None));
        assert!(read <= 1010, "{read}");
        let (_, compared) = counting("inks_compared", || check(&bodies, &X4, None));
        assert_eq!(compared, 0);
        let far =
            |base: usize, count| hints(&times(count, |index| format!("/J{} ", base + index)), "");
        let two = inks(&[far(0, 2000), far(2000, 2000)], None);
        let (report, compared) = counting("inks_compared", || check(&two, &X4, None));
        assert_eq!(of(&report, MIXING), (vec![], vec![]));
        assert!(compared <= 8000, "{compared}");
        let many: Vec<String> = (0..300).map(|index| far(10 * index, 10)).collect();
        let report = check(&inks(&many, None), &X4, Some(100_000));
        let unread = of(&report, MIXING).1;
        assert_eq!(unread.len(), 1, "{unread:?}");
        assert!(unread[0].contains("Limits::ceiling.items"), "{unread:?}");
    }

    /// The hints and the process dictionary past references, each read once however many spaces name
    /// it (ISO 32000-2, 7.3.10).
    #[test]
    fn indirect_hints_are_followed() {
        let solid = times(1000, |index| format!("/I{index} 1 "));
        let own = |more: &str| format!("<< /MixingHints 4 0 R {more} >>");
        let shared = format!("<< /DotGain << >> /Solidities << {solid} >> >>");
        let bodies = inks(&vec![own(""); 300], Some(shared));
        let (report, read) = counting("hints", || check(&bodies, &X4, None));
        assert_eq!(of(&report, "pdfx.color.mixing_dotgain").0.len(), 1);
        assert_eq!(read, 1000);
        let mut bodies = inks(
            &[
                "<< /MixingHints << /PrintingOrder 7 0 R /Solidities 8 0 R >> >>".to_string(),
                "<< /MixingHints 4 0 R /Process 9 0 R >>".to_string(),
            ],
            Some("<< /PrintingOrder [/B /A] /Solidities << /A 0.5 >> >>".to_string()),
        );
        bodies.extend(
            [
                "[/A /B]",
                "<< /A 1 >>",
                "<< /ColorSpace 10 0 R /Components [/A] >>",
                "[/Lab << /WhitePoint [1 1 1] >>]",
                "<< /Length 20 >>\nstream\n0123456789abcdefCMYK\nendstream",
            ]
            .map(String::from),
        );
        let intent = "<< /Type /OutputIntent /S /GTS_PDFX /DestOutputProfile 11 0 R >>";
        bodies[0] = format!("<< /Type /Catalog /Pages 2 0 R /OutputIntents [{intent}] >>");
        let report = check(&bodies, &X4, None);
        assert_eq!(of(&report, MIXING).0.len(), 2);
        let space = of(&report, "pdfx.color.process_space").0;
        assert_eq!(
            space.len(),
            1,
            "{:?}",
            of(&report, "pdfx.color.process_space")
        );
    }

    /// Repeated names count: `[A A B]` is not `[A B]`; one order twice is.
    #[test]
    fn orders_with_repeated_names() {
        let hints = |order: &str| format!("<< /MixingHints << /PrintingOrder [{order}] >> >>");
        let report = |orders: [&str; 2]| check(&inks(&orders.map(hints), None), &X4, None);
        let differs = "/PrintingOrder differs between /MixingHints";
        let found = report(["/A /A /B", "/A /B"]);
        assert_eq!(of(&found, MIXING).0, [(Level::Error, differs)]);
        assert_eq!(of(&report(["/A /B /C", "/D /A /B"]), MIXING).0, []);
    }

    #[test]
    fn spots_by_set() {
        let names = |from: usize| -> Vec<ifpdf_model::Name> {
            let name = |index| ifpdf_model::Name::new(format!("N{index}"));
            (from..from + 2000).map(name).collect()
        };
        let (own, process) = (names(0), names(1000));
        let (spots, steps) = counting("spots", || crate::color::spots(&own, &process).len());
        assert_eq!(spots, 1000);
        assert!(steps <= 4000, "{steps}");
        let mut bodies = pages("", 7, 200, "/Contents 3 0 R /Resources 4 0 R");
        let paint = "/C0 cs 1 1 sc /C0 CS 1 1 SC 0 0 1 1 re B";
        bodies[2] = format!("<< /Length {} >>\nstream\n{paint}\nendstream", paint.len());
        bodies[3] = "<< /ColorSpace << /C0 6 0 R >> >>".into();
        bodies[5] = "[/DeviceN [/A /B] /DeviceCMYK 5 0 R]".into();
        bodies[4] = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 1 1 1] /N 1 >>".into();
        let (report, steps) = counting("spots", || check(&bodies, &X4, None));
        assert_eq!(of(&report, "pdfx.color.devicen_colorants").0.len(), 2);
        // Two uses of the two names on a page: looked at once by each of the two rules. The run of
        // each page holds a space of its own.
        assert!(steps <= 2 * 2 * 200, "{steps}");
    }
}
