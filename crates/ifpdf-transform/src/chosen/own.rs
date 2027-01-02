//! A colour of its own for an item whose setting serves others too: written before its first
//! operator, and undone behind its last one.
use ifpdf_content::{Pos, Span};

use super::colour::{Edits, Names, Painter, Rank, Shape};
use super::shading::Fate;
use super::{Chosen, Outcomes, Reason, Target, room, store};
use crate::error::{Error, code};

const PARTS: &str = "not supported yet: it begins and ends in different streams, or begins elsewhere in another run";
const INSIDE: &str = "not supported yet: it is painted inside the path of another operator";
const BETWEEN: &str =
    "not supported yet: between the start of its path and its painting stands another operator";
const NO_OLD: &str = "not supported yet: the colour behind it cannot be set again in its stream";
const ELSEWHERE: &str = "not supported yet: its pattern is named in another stream";
const TWO_WAYS: &str = "its runs need different colours";

/// Why an item can have no colour of its own: one text for all items with the reason.
pub(super) struct Refusals {
    parts: Reason,
    inside: Reason,
    between: Reason,
    no_name: Reason,
    elsewhere: Reason,
    no_old: Reason,
    two_ways: Reason,
}

/// Whether the path `text` clips. `None`: it holds more than construction, `W`, `W*` and the
/// painting operator at its end (ISO 32000-2, Figure 9).
fn clips(text: &[u8]) -> Option<bool> {
    let (mut clips, mut painted) = (false, false);
    for line in text.split(|byte| matches!(byte, b'\r' | b'\n')) {
        let line = line.split(|byte| *byte == b'%').next().unwrap_or_default();
        let blank = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\0' | b'\x0c');
        for word in line.split(blank).filter(|word| !word.is_empty()) {
            if painted {
                return None;
            }
            match word {
                b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => {}
                b"W" | b"W*" => clips = true,
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => painted = true,
                word if word
                    .iter()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.')) => {}
                _ => return None,
            }
        }
    }
    painted.then_some(clips)
}

impl Chosen<'_, '_, '_> {
    /// Reads the paths that may get a colour of their own.
    pub(super) fn read_paths(&mut self) {
        if !self.copy_shared {
            return;
        }
        let mut wanted: Vec<(Target, Span)> = Vec::new();
        for (at, painter) in &self.colours.painters {
            let text = |own: usize, tone: usize| {
                let own = self.colours.settings.get(own);
                own.is_some_and(|own| own.tone(tone).is_some())
            };
            let needs = |(own, _, tone): &(usize, bool, usize)| text(*own, *tone);
            let span = Span {
                from: painter.begin,
                to: painter.span.to,
            };
            if painter.shape == Shape::Path
                && !painter.split
                && span.from.stream == span.to.stream
                && painter.links.iter().any(needs)
            {
                wanted.push((*at, span));
            }
        }
        for (at, span) in wanted {
            let text = self.source(&span).unwrap_or_default();
            self.pass.spend(1 + text.len() as u64 / 64);
            if let Some(painter) = self.colours.painters.get_mut(&at) {
                painter.clips = clips(&text);
            }
        }
    }

    pub(super) fn refusals(&mut self) -> Refusals {
        Refusals {
            parts: self.reason(code::NOT_READY, PARTS),
            inside: self.reason(code::NOT_READY, INSIDE),
            between: self.reason(code::NOT_READY, BETWEEN),
            no_name: self.reason(code::NOT_READY, super::colour::NO_NAME),
            elsewhere: self.reason(code::NOT_READY, ELSEWHERE),
            no_old: self.reason(code::NOT_READY, NO_OLD),
            two_ways: self.reason(code::CONTEXT, TWO_WAYS),
        }
    }

    /// Whether `painter` can set its colour for itself.
    pub(super) fn own_colour(&self, painter: &Painter, refusals: &Refusals) -> Fate {
        let left = |reason: &Reason| Fate::Left(reason.clone());
        let (from, to) = (painter.begin, painter.span.to);
        if let Some(reason) = self.colours.bad.get(&from.stream.id()) {
            return Fate::Left(reason.clone());
        }
        if painter.split || from.stream != to.stream {
            return left(&refusals.parts);
        }
        if painter.inside {
            return left(&refusals.inside);
        }
        if painter.shape == Shape::Path && painter.clips.is_none() {
            return left(&refusals.between);
        }
        for fill in [true, false] {
            let made = match painter.side(&self.colours.settings, fill) {
                Ok(Some(made)) => made,
                Ok(None) => continue,
                Err(()) => return left(&refusals.two_ways),
            };
            if let Some(Some(reason)) = painter.grounds.defaults.get(made.family) {
                return Fate::Left(reason.clone());
            }
            let devicen = self.visible() && painter.ruled(fill);
            if (made.pattern.is_some() || devicen) && !painter.grounds.named() {
                return left(&refusals.no_name);
            }
            if made.pattern.is_some() && !self.set_here(painter, fill) {
                return left(&refusals.elsewhere);
            }
            if painter.lasts() {
                match self.old(painter, fill) {
                    Ok(number) if !self.can_set_again(number, painter) => {
                        return left(&refusals.no_old);
                    }
                    Ok(_) => {}
                    Err(()) => return left(&refusals.two_ways),
                }
            }
        }
        Fate::Copy
    }

    /// All settings of the side stand in the stream of the item.
    fn set_here(&self, painter: &Painter, fill: bool) -> bool {
        let home = painter.begin.stream.id();
        let mut links = painter.links.iter().filter(|link| link.1 == fill);
        links.all(|(number, ..)| {
            let span = self.colours.settings.get(*number).and_then(|own| own.span);
            span.is_some_and(|span| {
                span.from.stream.id() == home && span.to.stream == span.from.stream
            })
        })
    }

    /// The setting in force behind the item; `Err` where the runs do not agree.
    fn old(&self, painter: &Painter, fill: bool) -> Result<usize, ()> {
        let mut found = None;
        for (number, ..) in painter.links.iter().filter(|link| link.1 == fill) {
            if *found.get_or_insert(*number) != *number {
                return Err(());
            }
        }
        found.ok_or(())
    }

    fn can_set_again(&self, number: usize, painter: &Painter) -> bool {
        let Some(own) = self.colours.settings.get(number) else {
            return false;
        };
        let here = self.set_here(painter, own.fill());
        here && own.again() && (!own.takes_space() || self.space_of(own).is_some())
    }

    /// The edits for the items that get a colour of their own.
    pub(super) fn own_edits(
        &mut self,
        names: &Names,
        fates: &Outcomes,
        edits: &mut Edits,
    ) -> Result<(), Error> {
        let visible = self.visible();
        let at = |at: Pos| Span { from: at, to: at };
        for (item, painter) in &self.colours.painters {
            if fates.get(item) != Some(&Fate::Copy) {
                continue;
            }
            let lasts = painter.lasts();
            let mut new = String::from(if lasts { "" } else { " q" });
            let mut behind = Vec::from(if lasts { &b""[..] } else { b" Q" });
            for fill in [true, false] {
                let Ok(Some(made)) = painter.side(&self.colours.settings, fill) else {
                    continue;
                };
                room(&self.pass, new.len() + made.length())?;
                let name = names.of(made, visible && painter.ruled(fill));
                new += &format!(" {}", made.text(fill, name));
                if let (true, Ok(old)) = (lasts, self.old(painter, fill)) {
                    room(&self.pass, new.len() + behind.len() + self.old_length(old))?;
                    behind.push(b' ');
                    // `can_set_again` has asked for it.
                    behind.extend(self.old_text(old).unwrap_or_default());
                }
            }
            new.push(' ');
            behind.push(b' ');
            store(&mut self.pass, new.len() + behind.len())?;
            edits.push((at(painter.begin), Rank::Before, new.into_bytes()));
            edits.push((at(painter.span.to), Rank::Behind, behind));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::clips;

    #[test]
    fn what_a_path_holds() {
        for (text, wanted) in [
            ("0 0 m 9 -.5 l\rh % W\n W* n", None),
            ("0 0 m 9 -.5 l\rh % 20 w\n f*", Some(false)),
            ("1 1 2 2 re W f", Some(true)),
            ("1 1 2 2 re 20 w f", None),
            ("1 1 2 2 re /G gs f", None),
            ("1 1 2 2 re", None),
        ] {
            assert_eq!(clips(text.as_bytes()), wanted, "{text}");
        }
    }
}
