//! `-sPAPERSIZE`: the names are from the section 'known paper sizes' of the gs documentation, the
//! sizes are by a gs 10.08 query (`currentpagedevice /PageSize`). The case of the name matters (gs
//! does not know `A4`).
//!
//!
//!

/// Name, width and height in pt.
const SIZES: [(&str, u16, u16); 56] = [
    ("11x17", 792, 1224),
    ("ledger", 1224, 792),
    ("legal", 612, 1008),
    ("letter", 612, 792),
    ("lettersmall", 612, 792),
    ("archA", 648, 864),
    ("archB", 864, 1296),
    ("archC", 1296, 1728),
    ("archD", 1728, 2592),
    ("archE", 2592, 3456),
    ("a0", 2384, 3370),
    ("a1", 1684, 2384),
    ("a2", 1191, 1684),
    ("a3", 842, 1191),
    ("a4", 595, 842),
    ("a4small", 595, 842),
    ("a5", 420, 595),
    ("a6", 297, 420),
    ("a7", 210, 297),
    ("a8", 148, 210),
    ("a9", 105, 148),
    ("a10", 73, 105),
    ("isob0", 2835, 4008),
    ("isob1", 2004, 2835),
    ("isob2", 1417, 2004),
    ("isob3", 1001, 1417),
    ("isob4", 709, 1001),
    ("isob5", 499, 709),
    ("isob6", 354, 499),
    ("c0", 2599, 3677),
    ("c1", 1837, 2599),
    ("c2", 1298, 1837),
    ("c3", 918, 1298),
    ("c4", 649, 918),
    ("c5", 459, 649),
    ("c6", 323, 459),
    ("jisb0", 2920, 4127),
    ("jisb1", 2064, 2920),
    ("jisb2", 1460, 2064),
    ("jisb3", 1032, 1460),
    ("jisb4", 729, 1032),
    ("jisb5", 516, 729),
    ("jisb6", 363, 516),
    ("b0", 2835, 4008),
    ("b1", 2004, 2835),
    ("b2", 1417, 2004),
    ("b3", 1001, 1417),
    ("b4", 709, 1001),
    ("b5", 499, 709),
    ("b6", 354, 499),
    ("flsa", 612, 936),
    ("flse", 612, 936),
    ("halfletter", 396, 612),
    ("hagaki", 283, 420),
    ("tabloid", 792, 1224),
    ("note", 612, 792),
];

/// The table names are the values of the `-sPAPERSIZE` class row (`When::Names`).
pub const NAMES: &[&str] = &[
    "11x17",
    "ledger",
    "legal",
    "letter",
    "lettersmall",
    "archA",
    "archB",
    "archC",
    "archD",
    "archE",
    "a0",
    "a1",
    "a2",
    "a3",
    "a4",
    "a4small",
    "a5",
    "a6",
    "a7",
    "a8",
    "a9",
    "a10",
    "isob0",
    "isob1",
    "isob2",
    "isob3",
    "isob4",
    "isob5",
    "isob6",
    "c0",
    "c1",
    "c2",
    "c3",
    "c4",
    "c5",
    "c6",
    "jisb0",
    "jisb1",
    "jisb2",
    "jisb3",
    "jisb4",
    "jisb5",
    "jisb6",
    "b0",
    "b1",
    "b2",
    "b3",
    "b4",
    "b5",
    "b6",
    "flsa",
    "flse",
    "halfletter",
    "hagaki",
    "tabloid",
    "note",
];

/// The paper size `name` in pt; an unknown name — none.
pub fn size(name: &str) -> Option<[f64; 2]> {
    SIZES
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|&(_, w, h)| [f64::from(w), f64::from(h)])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The class-line names and the size table are the same, in order.
    #[test]
    fn names_are_table() {
        assert!(NAMES.iter().eq(SIZES.iter().map(|(n, _, _)| n)));
        assert_eq!(size("A4"), None);
    }
}
