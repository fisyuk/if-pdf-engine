//! Steps counted for the tests of the growth: an element compared, copied, visited or kept. Outside
//! the tests nothing is counted.

/// Counts `n` steps of `what`.
#[cfg(not(test))]
#[inline(always)]
pub(crate) fn add(_what: &'static str, _n: usize) {}

#[cfg(test)]
pub(crate) use testing::add;

#[cfg(test)]
pub(crate) mod testing {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use ifpdf_conform::{Limits, Options, Part, Report};
    use ifpdf_model::{Bytes, Document};

    use crate::{Converted, PdfaTarget, Policy};

    thread_local! {
        static STEPS: RefCell<BTreeMap<&'static str, usize>> = const { RefCell::new(BTreeMap::new()) };
    }

    pub(crate) fn add(what: &'static str, n: usize) {
        STEPS.with(|steps| *steps.borrow_mut().entry(what).or_default() += n);
    }

    /// The steps of `what` on this thread since [`reset`].
    pub(crate) fn of(what: &str) -> usize {
        STEPS.with(|steps| steps.borrow().get(what).copied().unwrap_or(0))
    }

    pub(crate) fn reset() {
        STEPS.with(|steps| steps.borrow_mut().clear());
    }

    /// The document of `objects`, from number 1.
    pub(crate) fn open(objects: &[Vec<u8>]) -> Document {
        let bytes = Bytes::from(ifpdf_cos::testing::document(objects));
        Document::open(bytes, &ifpdf_model::Limits::default()).expect("opens")
    }

    /// [`open`] converted to `part`, the steps counted anew.
    pub(crate) fn convert(
        objects: &[Vec<u8>],
        part: &'static Part,
        policy: Policy,
    ) -> (Document, Converted) {
        let mut doc = open(objects);
        let target = PdfaTarget {
            part,
            policy,
            output_intent: None,
            device_defaults: None,
            date: None,
            flatten: None,
            fonts: None,
        };
        reset();
        let converted = crate::convert(&mut doc, &target, &Limits::default()).expect("converts");
        (doc, converted)
    }

    /// The report of the check of `bytes` against `part` within `items` steps, the steps counted anew.
    pub(crate) fn check(bytes: Vec<u8>, part: &'static Part, items: u64) -> Report {
        let mut options = Options {
            part: Some(part),
            ..Options::default()
        };
        options.limits.ceiling.items = items;
        reset();
        crate::check_bytes(Bytes::from(bytes), &options).expect("checks")
    }

    /// The warnings of `converted` with `code`.
    pub(crate) fn notes<'c>(converted: &'c Converted, code: &str) -> Vec<&'c str> {
        let notes = converted.warnings.iter().filter(|note| note.code == code);
        notes.map(|note| note.text.as_str()).collect()
    }

    /// An XMP packet: `description` is the content of `rdf:RDF`.
    pub(crate) fn packet(description: &str) -> String {
        format!(
            "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
             <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
             <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
             {description}\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>"
        )
    }

    /// A file of one page whose catalog has the packet of `description` (object 4).
    pub(crate) fn with_packet(description: &str) -> Vec<Vec<u8>> {
        let packet = packet(description);
        vec![
            b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_vec(),
            ifpdf_cos::testing::stream_object(packet.as_bytes(), "/Type /Metadata /Subtype /XML"),
        ]
    }
}
