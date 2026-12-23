//! Kinds of gs departures from the standard in colour conversion: the standard rule is the
//! default, the gs rule of a kind only under a switch (the stand and the gs comparison tests).
//! A kind's index in `color_gs_differs` is its number minus 1.
//!

/// Number of kinds (C1…C12).
pub const COLOR_KINDS: usize = 12;

/// A kind of place where the gs colour rule differs from the standard.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum ColorKind {
    /// Ts1: DeviceGray → K = 1 − g (part 1).
    Gray,
    /// Ts2: Lab relative to `/WhitePoint` (part 2).
    LabWhite,
    /// Ts3: CalRGB, CalGray (part 2).
    Cal,
    /// Ts4: the intent at `Do` for the buffer of any group (part 3).
    IntentDo,
    /// Ts5: special colourant names; Ts5a is the empty name, `N`, `No`, `Non`: colourants with
    /// their own plate (count `Spent::names`).
    Names,
    /// Ts6: a form without its own `/Resources` takes the page resources (part Ts6).
    FormResources,
    /// Ts7: an ICC profile that is not understood → `/Alternate` (part 5).
    IccAlternate,
    /// Ts8: luminosity of the non-separable modes (part 6).
    Luminosity,
    /// Ts9: the `/CS` of the page group always (part 7).
    PageCs,
    /// C10: §11.7.2 in CIE-based groups (landing 7). No gs code (gs reproduces neither the
    /// standard nor the former engine path); count only.
    GroupCie,
    /// Ts11: `/UseBlackPtComp` (part 8).
    Bpc,
    /// C12: black point compensation at Perceptual and Saturation by ISO 18619; the gs rule
    /// is the lcms flag. Counted per colour event through an ISO 18619 link whose matrix
    /// differs from the lcms one.
    BpcIso,
}

impl ColorKind {
    /// All kinds in the order of the place.
    pub const ALL: [ColorKind; COLOR_KINDS] = [
        ColorKind::Gray,
        ColorKind::LabWhite,
        ColorKind::Cal,
        ColorKind::IntentDo,
        ColorKind::Names,
        ColorKind::FormResources,
        ColorKind::IccAlternate,
        ColorKind::Luminosity,
        ColorKind::PageCs,
        ColorKind::GroupCie,
        ColorKind::Bpc,
        ColorKind::BpcIso,
    ];

    /// The place in the `color_gs_differs` count.
    pub fn index(self) -> usize {
        self as usize
    }

    /// The kind name (the rollback name of the stand).
    pub fn name(self) -> &'static str {
        match self {
            ColorKind::Gray => "gray",
            ColorKind::LabWhite => "lab_white",
            ColorKind::Cal => "cal",
            ColorKind::IntentDo => "intent_do",
            ColorKind::Names => "names",
            ColorKind::FormResources => "form_resources",
            ColorKind::IccAlternate => "icc_alternate",
            ColorKind::Luminosity => "luminosity",
            ColorKind::PageCs => "page_cs",
            ColorKind::GroupCie => "group_cie",
            ColorKind::Bpc => "bpc",
            ColorKind::BpcIso => "bpc_iso",
        }
    }

    /// Whether the kind has a gs rule: only such a kind is switched and opens the comparison
    /// gate.
    pub fn has_gs_code(self) -> bool {
        matches!(
            self,
            ColorKind::Gray
                | ColorKind::LabWhite
                | ColorKind::Cal
                | ColorKind::FormResources
                | ColorKind::Luminosity
                | ColorKind::PageCs
                | ColorKind::BpcIso
        )
    }

    /// The kind by name ([`ColorKind::name`]).
    pub fn from_name(name: &str) -> Option<ColorKind> {
        ColorKind::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// The set of kinds for which the gs rule is in effect; empty (the default) means the rules of the
/// standard.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct ColorGs(u16);

impl ColorGs {
    /// The empty set: the rules of the standard.
    pub const NONE: ColorGs = ColorGs(0);

    /// All kinds with a gs rule (the 'gs mode = gs' of the sets).
    pub fn all_gs() -> ColorGs {
        ColorKind::ALL
            .into_iter()
            .filter(|kind| kind.has_gs_code())
            .fold(ColorGs::NONE, ColorGs::with)
    }

    /// The set with the kind `kind`.
    pub fn with(self, kind: ColorKind) -> ColorGs {
        ColorGs(self.0 | 1 << kind.index())
    }

    /// Whether the gs rule of the kind `kind` is in effect.
    pub fn has(self, kind: ColorKind) -> bool {
        self.0 & 1 << kind.index() != 0
    }

    /// The union of sets.
    pub fn union(self, other: ColorGs) -> ColorGs {
        ColorGs(self.0 | other.0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The kinds of the set in the order of the place.
    pub fn kinds(self) -> impl Iterator<Item = ColorKind> {
        ColorKind::ALL
            .into_iter()
            .filter(move |kind| self.has(*kind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names and places are one-to-one; 'gs mode = gs' — exactly the kinds with a gs code.
    #[test]
    fn names_and_sets() {
        for (i, kind) in ColorKind::ALL.into_iter().enumerate() {
            assert_eq!(kind.index(), i);
            assert_eq!(ColorKind::from_name(kind.name()), Some(kind));
            assert_eq!(ColorGs::all_gs().has(kind), kind.has_gs_code());
            assert!(ColorGs::NONE.with(kind).kinds().eq([kind]));
        }
        assert_eq!(ColorKind::from_name("нет"), None);
    }
}
