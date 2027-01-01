//! The texts of the report: a report repeats what the file writes once, so the texts it copies
//! have one budget for a call. A text is paid before it is copied; one that does not fit is left
//! out and counted, and one note of the call tells how many of each kind.
use ifpdf_content::ColorSpace;
use ifpdf_model::{Name, Object};

use crate::text;

/// The bytes of the texts of a report.
pub const TEXT_BYTES: usize = 64 << 20;

/// What a text takes beside its bytes in the file: what JSON adds to a name in a list.
pub const PRICE: usize = 16;

/// The bounds of a call that a test can make small.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// The bytes of [`Texts`].
    pub texts: usize,
    /// The bytes of the signature records of ink definitions, of first and of further ones each.
    pub signatures: usize,
    /// [`crate::mixing::HINT_ITEMS`].
    pub hints: usize,
    /// [`crate::layered::INK_STEPS`], for the layer inks and for the screening each.
    pub steps: usize,
}

impl Default for Bounds {
    fn default() -> Bounds {
        Bounds {
            texts: TEXT_BYTES,
            signatures: crate::pages::SIG_BYTES,
            hints: crate::mixing::HINT_ITEMS,
            steps: crate::layered::INK_STEPS,
        }
    }
}

/// The kinds of texts, in the order of the note.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Info,
    Layer,
    Step,
    StepType,
    Colorants,
    Mask,
    Font,
    Subtype,
    Ink,
    Component,
    Spot,
    Hints,
}

const KINDS: [(Kind, &str, &str); 12] = [
    (Kind::Info, "", "values of /Info"),
    (Kind::Layer, "", "layer names"),
    (Kind::Step, "", "processing steps"),
    (Kind::StepType, "", "types of processing steps"),
    (Kind::Colorants, "the colorants of ", "images"),
    (Kind::Mask, "the colour spaces of ", "image masks"),
    (Kind::Font, "", "names of fonts, their CMaps or programs"),
    (Kind::Subtype, "", "annotation subtypes of pages"),
    (Kind::Ink, "the inks of ", "halftones on pages"),
    (Kind::Component, "", "components of type 5 halftones"),
    (Kind::Spot, "", "names of spot functions"),
    (Kind::Hints, "the mixing hints of the last ", "sources"),
];

/// An element of an array of names is not a name.
#[derive(Debug, Eq, PartialEq)]
pub struct NotNames;

/// What is left of the budget, and how many texts of each kind were left out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct State {
    left: usize,
    out: [usize; KINDS.len()],
}

/// The budget of the texts of a call.
#[derive(Clone, Debug)]
pub struct Texts {
    max: usize,
    now: State,
    /// The state a failed page goes back to: that at its start, less what outlives the page.
    start: Option<State>,
}

impl Texts {
    pub fn new(bytes: usize) -> Texts {
        Texts {
            max: bytes,
            now: State {
                left: bytes,
                out: [0; KINDS.len()],
            },
            start: None,
        }
    }

    /// What is left.
    #[cfg(test)]
    pub fn left(&self) -> usize {
        self.now.left
    }

    /// A page starts: what it pays from here on can be given back.
    pub fn start_page(&mut self) {
        self.start = Some(self.now);
    }

    /// The page ended; a failed one gives its price back.
    pub fn end_page(&mut self, failed: bool) {
        if let Some(start) = self.start.take()
            && failed
        {
            self.now = start;
        }
    }

    fn pay(&mut self, bytes: usize) -> bool {
        match self.now.left.checked_sub(bytes) {
            Some(left) => {
                self.now.left = left;
                true
            }
            None => false,
        }
    }

    fn leave(&mut self, kind: Kind) {
        if let Some(out) = self.now.out.get_mut(kind as usize) {
            *out = out.saturating_add(1);
        }
    }

    /// Pays a text of `bytes` bytes; `false`: it does not fit and is left out.
    pub fn take(&mut self, kind: Kind, bytes: usize) -> bool {
        let taken = self.pay(bytes.saturating_add(PRICE));
        if !taken {
            self.leave(kind);
        }
        taken
    }

    /// Pays `copies` of an ink of `bytes` bytes, all or none. What the note counts is the halftone
    /// on its page, once: `short` tells that it is counted. An ink that does not fit is asked for
    /// again by each painting operator.
    pub fn ink(&mut self, copies: usize, bytes: usize, short: &mut bool) -> bool {
        let taken = self.pay(bytes.saturating_add(PRICE).saturating_mul(copies));
        if !taken && !std::mem::replace(short, true) {
            self.leave(Kind::Ink);
        }
        taken
    }

    /// Pays for one source of mixing hints; when it does not fit, the `last` ones, itself among
    /// them, are left out.
    pub fn sources(&mut self, price: usize, last: usize) -> bool {
        let taken = self.pay(price);
        if !taken {
            for _ in 0..last {
                self.leave(Kind::Hints);
            }
        }
        taken
    }

    /// A name, paid and spelled.
    pub fn name(&mut self, kind: Kind, name: &[u8]) -> Option<String> {
        self.take(kind, name.len()).then(|| text::name(name))
    }

    /// A list of names, all or none: the price beside the bytes first, then each name as it is
    /// reached. What was taken when one does not fit stays paid, so a list that never fits is not
    /// walked without end.
    pub fn names<'n, N>(&mut self, kind: Kind, names: N) -> Option<Vec<String>>
    where
        N: ExactSizeIterator<Item = &'n [u8]> + Clone,
    {
        let fits = self.pay(PRICE.saturating_mul(names.len()))
            && names.clone().all(|name| self.pay(name.len()));
        if !fits {
            self.leave(kind);
            return None;
        }
        Some(names.map(text::name).collect())
    }

    /// The names of an array, all or none, paid as in [`Texts::names`]: what was taken stays paid
    /// for an array that is refused or left out too, so one that many places refer to is not
    /// walked without end.
    pub fn array(&mut self, kind: Kind, items: &[Object]) -> Result<Option<Vec<String>>, NotNames> {
        if !self.pay(PRICE.saturating_mul(items.len())) {
            self.leave(kind);
            return Ok(None);
        }
        for item in items {
            #[cfg(test)]
            count::add(count::Kind::Listed, 1);
            let Object::Name(name) = item else {
                return Err(NotNames);
            };
            if !self.pay(name.as_bytes().len()) {
                self.leave(kind);
                return Ok(None);
            }
        }
        let names = items.iter().filter_map(Object::as_name);
        Ok(Some(names.map(text::name).collect()))
    }

    /// The names of an image's space.
    pub fn colorants(&mut self, space: &ColorSpace) -> Vec<String> {
        let names = match space {
            ColorSpace::Indexed { base, .. } => return self.colorants(base),
            ColorSpace::Separation { name, .. } => std::slice::from_ref(name),
            ColorSpace::DeviceN { names, .. } => names.as_slice(),
            _ => return Vec::new(),
        };
        self.names(Kind::Colorants, names.iter().map(Name::as_bytes))
            .unwrap_or_default()
    }

    /// Pays with `read` what outlives the page: a failed one does not give it back.
    pub fn kept<T>(&mut self, read: impl FnOnce(&mut Texts) -> T) -> T {
        let start = self.start.take();
        let before = self.now;
        let found = read(self);
        self.start = start.map(|start| {
            let mut kept = start;
            kept.left = start.left.saturating_sub(before.left - self.now.left);
            for ((out, now), before) in kept.out.iter_mut().zip(self.now.out).zip(before.out) {
                *out += now - before;
            }
            kept
        });
        found
    }

    /// The note of the call.
    pub fn note(&self) -> Option<String> {
        let parts: Vec<String> = KINDS
            .iter()
            .zip(self.now.out)
            .filter(|(_, out)| *out > 0)
            .map(|((_, before, after), out)| format!("{before}{out} {after}"))
            .collect();
        (!parts.is_empty()).then(|| {
            format!(
                "texts of the report: more than {} MB; left out: {}",
                self.max >> 20,
                parts.join(", ")
            )
        })
    }
}

/// The budgets of a call, spent by its document first and by its pages then.
pub struct Budgets {
    pub trees: crate::tree::Budget,
    pub texts: Texts,
    /// The bytes of the signature records of ink definitions.
    pub signatures: usize,
    /// The items of mixing hints.
    pub hints: usize,
    /// The names gone through for the layer inks and for the screening, each.
    pub steps: usize,
}

impl Budgets {
    pub fn new(bounds: &Bounds) -> Budgets {
        Budgets {
            trees: crate::tree::Budget::default(),
            texts: Texts::new(bounds.texts),
            signatures: bounds.signatures,
            hints: bounds.hints,
            steps: bounds.steps,
        }
    }
}

//
#[cfg(test)]
pub(crate) mod count {
    use std::cell::Cell;

    /// The bytes given to `text::name` and `text::text`; the bytes of signature records; the names
    /// and spaces looked at in `Mixing::apply`; the layer indexes copied or compared; the names of
    /// spaces gone through for the layer inks and the screening; the elements of arrays of names
    /// gone through.
    #[derive(Clone, Copy)]
    pub enum Kind {
        Spelled,
        Signed,
        Mixed,
        Layers,
        Walked,
        Listed,
    }

    thread_local! {
        static COUNTS: [Cell<usize>; 6] = const { [const { Cell::new(0) }; 6] };
    }

    pub fn add(kind: Kind, more: usize) {
        COUNTS.with(|counts| {
            let count = &counts[kind as usize];
            count.set(count.get() + more);
        });
    }

    /// The count of `kind`, set back to 0.
    pub fn take(kind: Kind) -> usize {
        COUNTS.with(|counts| counts[kind as usize].take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::tests::{paged, stream, within};
    use crate::{Report, Request, Screening};
    use ifpdf_model::Document;

    /// What a call with 10,000 bytes for its texts gives, and the bytes it spelled.
    fn small(doc: &Document, request: &Request<'_>) -> (Report, usize) {
        count::take(count::Kind::Spelled);
        let report = within(doc, request, 10_000);
        (report, count::take(count::Kind::Spelled))
    }

    /// The one note of the texts.
    fn noted(report: &Report) -> &str {
        let notes: Vec<_> = (report.notes.iter())
            .filter(|note| note.text.starts_with("texts of the report"))
            .collect();
        let [note] = notes.as_slice() else {
            panic!("one note: {:?}", report.notes);
        };
        assert_eq!((note.page, &*note.code), (None, "info.limit"));
        note.text.split("left out: ").nth(1).unwrap_or_default()
    }

    /// 9 texts of 1,000 bytes fit in 10,000, the 11 others are left out, and none of them is
    /// copied.
    #[test]
    fn layer_names_fit_or_are_left_out() {
        let list: String = (0..20).map(|at| format!("{} 0 R ", 100 + at)).collect();
        let layers = |group: &str| {
            let catalog =
                format!("<</Type /Catalog /Pages 2 0 R /OCProperties <</OCGs [{list}] /D <<>>>>>>");
            let mut objects = vec![
                (1, catalog.into_bytes()),
                (5, format!("({})", "n".repeat(1_000)).into_bytes()),
                (6, format!("/{}", "g".repeat(1_000)).into_bytes()),
            ];
            for at in 0..20 {
                objects.push((100 + at, format!("<</Type /OCG {group}>>").into_bytes()));
            }
            paged(&[String::new()], &objects)
        };
        let (report, spelled) = small(&layers("/Name 5 0 R"), &Request::default());
        let named = report
            .data
            .layers
            .iter()
            .filter(|layer| layer.name.is_some());
        assert_eq!((report.data.layers.len(), named.count()), (20, 9));
        assert_eq!(noted(&report), "11 layer names");
        assert!(spelled <= 11_000, "{spelled}");

        let step = "/Name (L) /GTS_Metadata <</GTS_ProcStepsGroup 6 0 R>>";
        let (report, spelled) = small(&layers(step), &Request::default());
        let steps = (report.data.layers.iter()).filter(|layer| layer.processing_step.is_some());
        assert_eq!(steps.count(), 9);
        assert_eq!(noted(&report), "11 processing steps");
        assert!(spelled <= 11_000, "{spelled}");

        let step = "/Name (L) /GTS_Metadata <</GTS_ProcStepsGroup /G /GTS_ProcStepsType 6 0 R>>";
        let (report, _) = small(&layers(step), &Request::default());
        let steps: Vec<_> = (report.data.layers.iter())
            .filter_map(|layer| layer.processing_step.as_ref())
            .collect();
        assert_eq!(steps.len(), 20);
        assert_eq!(steps.iter().filter(|step| step.kind.is_some()).count(), 9);
        assert_eq!(noted(&report), "11 types of processing steps");
    }

    /// T1: the values of `/Info` with their keys.
    #[test]
    fn info_values_fit_or_are_left_out() {
        let keys: String = (0..20).map(|at| format!("/K{at:02} 5 0 R ")).collect();
        let doc = |more: &str| {
            let bytes = ifpdf_cos::testing::document(&[
                b"<</Type /Catalog /Pages 2 0 R>>".to_vec(),
                b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec(),
                ifpdf_cos::testing::page("[]", ""),
                format!("<<{keys}>>").into_bytes(),
                format!("({}{more})", "v".repeat(1_000)).into_bytes(),
            ]);
            let mut bytes = String::from_utf8(bytes).expect("text");
            let at = bytes.rfind("/Root").expect("the trailer");
            bytes.insert_str(at, "/Info 4 0 R ");
            let limits = ifpdf_model::Limits::default();
            Document::open(ifpdf_model::Bytes::from(bytes.into_bytes()), &limits).expect("open")
        };
        let (report, spelled) = small(&doc(""), &Request::default());
        assert_eq!(report.data.document_info.len(), 9);
        assert_eq!(report.data.document_info_kinds.len(), 9);
        assert_eq!(noted(&report), "11 values of /Info");
        assert!(spelled <= 11_000, "{spelled}");
    }

    /// T1: fonts on one name, and a subtype of an annotation on 20 pages.
    #[test]
    fn fonts_and_subtypes_fit_or_are_left_out() {
        let name = "F".repeat(1_000);
        let fonts: String = (0..20)
            .map(|at| format!("/F{at} {} 0 R ", 100 + at))
            .collect();
        let content: String = (0..20).map(|at| format!("/F{at} 9 Tf (a) Tj ")).collect();
        let mut objects = vec![
            (4, stream("", &format!("BT {content}ET"))),
            (5, format!("/{name}").into_bytes()),
        ];
        for at in 0..20 {
            let font = "<</Type /Font /Subtype /Type1 /BaseFont 5 0 R>>";
            objects.push((100 + at, font.as_bytes().to_vec()));
        }
        let keys = format!("/Contents 4 0 R /Resources <</Font <<{fonts}>>>>");
        let (report, spelled) = small(&paged(&[keys], &objects), &Request::default());
        let named = report.data.fonts.iter().filter(|font| font.name.is_some());
        assert_eq!((report.data.fonts.len(), named.count()), (20, 9));
        assert_eq!(noted(&report), "11 names of fonts, their CMaps or programs");
        assert!(spelled <= 11_000, "{spelled}");

        let annotation = format!("<</Type /Annot /Subtype /{name} /Rect [0 0 1 1]>>");
        let doc = paged(
            &vec!["/Annots [5 0 R]".to_string(); 20],
            &[(5, annotation.into_bytes())],
        );
        let (report, spelled) = small(&doc, &Request::default());
        let named: u32 = (report.data.pages.iter())
            .filter(|page| {
                page.annotations
                    .as_ref()
                    .is_some_and(|list| !list.is_empty())
            })
            .flat_map(|page| page.numbers.iter().map(|[from, to]| to - from + 1))
            .sum();
        assert_eq!(named, 9);
        assert_eq!(noted(&report), "11 annotation subtypes of pages");
        assert!(spelled <= 11_000, "{spelled}");
    }

    /// T1: the spot functions of a halftone of type 5, and an ink on 20 pages under `screening`.
    #[test]
    fn screening_texts_fit_or_are_left_out() {
        let request = Request {
            screening: Screening::Pages,
            ..Request::default()
        };
        let long = "s".repeat(1_000);
        let keys: String = (0..20).map(|at| format!("/K{at:02} 6 0 R ")).collect();
        let doc = paged(
            &["/Contents 4 0 R /Resources <</ExtGState <</G <</HT 5 0 R>>>>>>".to_string()],
            &[
                (4, stream("", "/G gs 0 0 1 1 re f")),
                (
                    5,
                    format!("<</Type /Halftone /HalftoneType 5 {keys}>>").into_bytes(),
                ),
                (
                    6,
                    format!("<</HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction /{long}>>")
                        .into_bytes(),
                ),
            ],
        );
        let (report, spelled) = small(&doc, &request);
        let screens = report.data.screening.as_ref().expect("the screening");
        let components = &screens[0].halftone.components;
        let spots = (components.iter()).filter(|part| part.halftone.spot_function.is_some());
        assert_eq!((components.len(), spots.count()), (20, 9));
        assert_eq!(noted(&report), "11 names of spot functions");
        // The tree of the dictionary has them once more, by the budget of the trees.
        assert!(spelled <= 11_000 + 20_000, "{spelled}");

        let space = format!("[/Separation /{long} /DeviceGray 7 0 R]");
        let doc = paged(
            &vec!["/Contents 4 0 R /Resources <</ColorSpace <</S 5 0 R>>>>".to_string(); 20],
            &[
                (4, stream("", "/S cs 0 0 1 1 re f")),
                (5, space.into_bytes()),
                (7, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
            ],
        );
        let (report, spelled) = small(&doc, &request);
        let screens = report.data.screening.as_ref().expect("the screening");
        let pages = &screens[0].pages;
        let inked = pages.iter().filter(|page| !page.inks.is_empty());
        assert_eq!((pages.len(), inked.count()), (20, 9));
        assert_eq!(noted(&report), "the inks of 11 halftones on pages");
        assert_eq!(report.data.inks.len(), 1);
        assert!(spelled <= 11_000, "{spelled}");

        // Four inks that do not fit, asked for by 50 operators, are one halftone on one page.
        //
        let content = "0 0 0 1 k 0 0 1 1 re f ".repeat(50);
        let doc = paged(
            &["/Contents 4 0 R".to_string()],
            &[(4, stream("", &content))],
        );
        let report = within(&doc, &request, 10);
        assert_eq!(noted(&report), "the inks of 1 halftones on pages");
    }

    /// A component of a type 5 halftone pays for its key, and an ink painted under type 5 pays
    /// twice, as its component has the name too.
    #[test]
    fn a_type_5_halftone_pays_for_its_names() {
        let request = Request {
            screening: Screening::Pages,
            ..Request::default()
        };
        let under = |keys: &str, ink: usize| {
            let resources = "/ExtGState <</G <</HT 5 0 R>>>> /ColorSpace <</S 8 0 R>>";
            let ink = "i".repeat(ink);
            let doc = paged(
                &[format!("/Contents 4 0 R /Resources <<{resources}>>")],
                &[
                    (4, stream("", "/G gs /S cs 0 0 1 1 re f")),
                    (
                        5,
                        format!("<</Type /Halftone /HalftoneType 5 {keys}>>").into_bytes(),
                    ),
                    (6, b"<</HalftoneType 1 /Frequency 60 /Angle 45>>".to_vec()),
                    (7, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
                    (
                        8,
                        format!("[/Separation /{ink} /DeviceGray 7 0 R]").into_bytes(),
                    ),
                ],
            );
            let (report, _) = small(&doc, &request);
            let screens = report.data.screening.as_ref().expect("the screening");
            let [screen] = screens.as_slice() else {
                panic!("one halftone");
            };
            let inks: usize = screen.pages.iter().map(|page| page.inks.len()).sum();
            (screen.halftone.components.len(), inks, report)
        };
        // 9 keys of 1,016 bytes fit, and an ink of 20 twice.
        let keys: String = (0..20).map(|at| format!("/{at:0>1000} 6 0 R ")).collect();
        let (components, inks, report) = under(&keys, 20);
        assert_eq!((components, inks), (9, 1));
        assert_eq!(noted(&report), "11 components of type 5 halftones");
        // 6,016 bytes fit once and not twice.
        let (components, inks, report) = under("/Default 6 0 R", 6_000);
        assert_eq!((components, inks), (1, 0));
        assert_eq!(noted(&report), "the inks of 1 halftones on pages");
    }

    /// A failed page gives back what it took, but not what outlives it.
    #[test]
    fn what_outlives_a_failed_page_stays_paid() {
        let mut texts = Texts::new(1_000);
        texts.start_page();
        assert!(texts.take(Kind::Font, 100));
        texts.kept(|texts| {
            assert!(texts.take(Kind::Spot, 200));
            assert!(!texts.take(Kind::Spot, 1_000));
        });
        assert!(!texts.take(Kind::Font, 1_000));
        texts.end_page(true);
        assert_eq!(texts.left(), 1_000 - 200 - PRICE);
        let note = texts.note().expect("a note");
        assert!(
            note.ends_with("left out: 1 names of spot functions"),
            "{note}"
        );
    }

    /// A type 5 halftone whose 20 keys refer to one component with a long array in
    /// `/SpotFunction`: the array is walked as often as its elements are paid, 2 times of 4,000
    /// bytes, whether it is a list of names or is refused for its last element.
    #[test]
    fn a_shared_array_of_names_is_walked_as_it_is_paid() {
        let request = Request {
            screening: Screening::Pages,
            ..Request::default()
        };
        let keys: String = (0..20).map(|at| format!("/K{at:02} 6 0 R ")).collect();
        let walk = |last: &str| {
            let names = "/s ".repeat(249);
            let part = format!("<</HalftoneType 1 /SpotFunction [{names}{last}]>>");
            let doc = paged(
                &["/Contents 4 0 R /Resources <</ExtGState <</G <</HT 5 0 R>>>>>>".to_string()],
                &[
                    (4, stream("", "/G gs 0 0 1 1 re f")),
                    (
                        5,
                        format!("<</Type /Halftone /HalftoneType 5 {keys}>>").into_bytes(),
                    ),
                    (6, part.into_bytes()),
                ],
            );
            count::take(count::Kind::Listed);
            let (report, _) = small(&doc, &request);
            let screens = report.data.screening.as_ref().expect("the screening");
            let components = &screens[0].halftone.components;
            let spots = (components.iter()).filter(|part| part.halftone.spot_function.is_some());
            let counts = (components.len(), spots.count());
            let refused = (report.notes.iter())
                .filter(|note| note.text.contains("an array of non-names"))
                .count();
            assert_eq!(noted(&report), "18 names of spot functions");
            (counts, refused, count::take(count::Kind::Listed))
        };
        assert_eq!(walk("/s"), ((20, 2), 0, 2 * 250));
        assert_eq!(walk("1"), ((20, 0), 2, 2 * 250));
    }

    /// T1: a list pays 16 for each name first and then its names as they are reached; what does
    /// not fit is left out and stays paid. A text of exactly what is left fits.
    #[test]
    fn a_list_is_paid_as_it_is_walked() {
        let names = |count: usize| vec![vec![b'n'; 37]; count];
        let left = |list: &[Vec<u8>]| {
            let mut texts = Texts::new(10_000);
            let found = texts.names(Kind::Colorants, list.iter().map(Vec::as_slice));
            (found.map(|list| list.len()), texts.left())
        };
        assert_eq!(left(&names(300)), (None, 20));
        assert_eq!(left(&names(700)), (None, 10_000));
        assert_eq!(left(&names(100)), (Some(100), 10_000 - 100 * 53));
        let mut texts = Texts::new(10_000);
        assert!(texts.take(Kind::Layer, 10_000 - PRICE));
        assert_eq!((texts.left(), texts.note()), (0, None));
    }

    /// T1: a page that fails after its image gives the price back: the image of the next page has
    /// its names. The mask of the first is paid with it.
    #[test]
    fn a_failed_page_gives_its_price_back() {
        let names: String = (0..80).map(|at| format!("/{at:0>84} ")).collect();
        let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8";
        let page = |content: u32| {
            format!(
                "/Contents {content} 0 R /Resources <</XObject <</I {} 0 R /Fm 30 0 R>>>>",
                content + 1
            )
        };
        let doc = paged(
            &[page(10), page(20)],
            &[
                // The zlib header of the form is wrong: the page fails after its image.
                (10, stream("", "/I Do /Fm Do")),
                (20, stream("", "/I Do")),
                (
                    30,
                    stream(
                        "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Filter /FlateDecode",
                        "\x78\x02aaaa",
                    ),
                ),
                (
                    11,
                    stream(&format!("{image} /ColorSpace 5 0 R"), &"0".repeat(80)),
                ),
                (
                    21,
                    stream(&format!("{image} /ColorSpace 5 0 R"), &"0".repeat(80)),
                ),
                (
                    5,
                    format!("[/DeviceN [{names}] /DeviceGray 7 0 R]").into_bytes(),
                ),
                (7, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
            ],
        );
        let (report, _) = small(&doc, &Request::default());
        assert_eq!(report.data.unread, [[1, 1]], "{:?}", report.notes);
        let [image] = report.data.images.as_slice() else {
            panic!("one image");
        };
        assert_eq!(
            image.space.as_ref().map(|space| space.colorants.len()),
            Some(80)
        );
        assert!(
            !report
                .notes
                .iter()
                .any(|note| note.text.starts_with("texts"))
        );
    }

    /// The image, its mask and the font of 20 pages are paid once each.
    #[test]
    fn what_many_pages_use_is_paid_once() {
        let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8";
        let doc = |pages: usize| {
            let keys = "/Contents 4 0 R /Resources <</XObject <</I 5 0 R>> /Font <</F 8 0 R>>>>";
            paged(
                &vec![keys.to_string(); pages],
                &[
                    (4, stream("", "/I Do BT /F 9 Tf (a) Tj ET")),
                    (
                        5,
                        stream(&format!("{image} /ColorSpace 9 0 R /SMask 6 0 R"), "0"),
                    ),
                    (6, stream(&format!("{image} /ColorSpace /DeviceGray"), "0")),
                    (7, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
                    (
                        8,
                        b"<</Type /Font /Subtype /Type1 /BaseFont /Font>>".to_vec(),
                    ),
                    (9, b"[/Separation /Spot /DeviceGray 7 0 R]".to_vec()),
                ],
            )
        };
        // The price of `/Spot`, `/DeviceGray` and `/Font`: a byte less leaves the last one out.
        let price = 3 * PRICE + 4 + 10 + 4;
        for pages in [1, 20] {
            let whole = within(&doc(pages), &Request::default(), price);
            let limited = whole.notes.iter().any(|note| note.code == "info.limit");
            assert!(!limited, "{pages}: {:?}", whole.notes);
            let less = within(&doc(pages), &Request::default(), price - 1);
            assert_eq!(noted(&less), "1 names of fonts, their CMaps or programs");
        }
    }

    /// T1: a long name is cut in the notes that tell it.
    #[test]
    fn a_long_name_is_cut_in_notes() {
        let long = "x".repeat(1_000);
        let hints =
            format!("<</MixingHints <</Solidities <</{long} 7>> /DotGain <</{long} (a)>>>>>>");
        let doc = paged(
            &["/Contents 4 0 R /Resources <</ColorSpace <</S 5 0 R>> \
               /ExtGState <</G <</HT 9 0 R>>>>>>"
                .to_string()],
            &[
                (4, stream("", "/G gs /S cs 0 0 1 1 re f")),
                (
                    5,
                    format!("[/DeviceN [/{long}] /DeviceGray 7 0 R {hints}]").into_bytes(),
                ),
                (7, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
                (9, format!("<</HalftoneType 5 /{long}a 1>>").into_bytes()),
            ],
        );
        let request = Request {
            screening: Screening::Pages,
            sample: Some(|_, _, _| None),
            ..Request::default()
        };
        let report = within(&doc, &request, TEXT_BYTES);
        for part in [
            "/Solidities /x",
            "/DotGain /x",
            "nor /Default",
            "not a halftone",
        ] {
            let note = report.notes.iter().find(|note| note.text.contains(part));
            let note = note.unwrap_or_else(|| panic!("{part}: {:?}", report.notes));
            assert!(note.text.len() < 400, "{part}: {}", note.text.len());
        }
    }
}
