//! Rebuilding the xref table by scanning the file.
//!
//! The chain is unreadable (a closed list of reasons, [`Cause`]) — the table is built anew from the
//! lexical scan ([`crate::scan`]) and replaces the chain entirely: the last body of a number, the
//! compressed objects of the found `/ObjStm` beat direct bodies, the trailer is the last candidate
//! with `/Root`, with no trailers — the catalog with the greatest number.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use super::{
    Base, Cache, Cause, Entry, File, Found, FoundBodies, History, Index, Kept, Kind, Lazy, Line,
    Opener, Revision, STRUCTURAL_BASE, SectionKind, container_offset, encrypted, header,
    is_catalog, length_holders, owners,
};
use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, Limits, Warning, limit, malformed};
use crate::indirect::{self, HeadKind};
use crate::ledger::{self, Ledger};
use crate::lexer::whitespace;
use crate::object::{Dict, Name, ObjId, Object};
use crate::objstm::Container;
use crate::repair::{Repair, RepairKind, hint};
use crate::scan::{self, Header, Scan};
use crate::xref::{Raw, direct_name, optional_int, root_of};

/// Rebuild the table of the input `input` whose `%PDF-` is at `pct` (T7: offsets from `%`).
pub(super) fn rebuild(
    input: Bytes,
    limits: &Limits,
    repair: Repair,
    pct: usize,
    cause: Cause,
    kept: Option<Box<Kept>>,
    ledger: &Ledger,
) -> Result<File, Error> {
    let base = if pct == 0 {
        Base::Start
    } else {
        Base::Percent(pct)
    };
    let bytes = match base {
        Base::Percent(pct) => input.tail(pct),
        Base::Start | Base::Zero(_) => input.clone(),
    };
    let mut warnings = Vec::new();
    let header = header(&bytes, &mut warnings)?;
    if pct > 0 {
        warnings.push(
            Warning::new(
                "pdf.header",
                format!("{pct} bytes before %PDF-; offsets are from % (§7.5.2)"),
            )
            .at(None, 0),
        );
    }
    let text = match &kept {
        Some(kept) => format!(
            "xref sections before the broken /Prev kept; the objects they do not list found by \
             scanning: {}",
            kept.cause
        ),
        None => format!("xref table rebuilt by scanning the file: {}", cause.text()),
    };
    warnings.push(Warning::new(RepairKind::Xref.code(), text).at(None, 0));
    let before = ledger.used();
    let mut scan = scan::scan(&bytes, 0, limits, ledger)?;
    scan.settle(ledger, before);
    let opener = Opener {
        ledger,
        structural_left: limits.structural_of(STRUCTURAL_BASE, input.len()),
        marker: bytes.len(),
        bytes,
        input,
        limits: *limits,
        repair,
        start: 0,
        warnings,
        items_left: limits.value_items,
        header,
        xref: 0,
        lengths: BTreeMap::new(),
        packed_lengths: BTreeMap::new(),
        cause: None,
        tolerant: true,
        unreadable: BTreeMap::new(),
        lost: BTreeMap::new(),
        keywords: None,
        kept: None,
    };
    opener.rebuild(&scan, kept.as_deref())
}

/// A compressed object found by the rebuild.
#[derive(Clone, Copy)]
struct Member {
    stream: u32,
    index: u32,
    /// The `/ObjStm` offset.
    container: usize,
}

impl Opener<'_> {
    /// The rebuild needs the kind: outside the set — a refusal naming the kind (R1).
    fn need(&self, kind: RepairKind, what: &str) -> Result<(), Error> {
        if self.repair.contains(kind) {
            Ok(())
        } else {
            Err(malformed(format!(
                "xref rebuild needs kind {}: {what}{}",
                kind.name(),
                hint(kind)
            )))
        }
    }

    #[allow(clippy::too_many_lines)]
    fn rebuild(mut self, scan: &Scan, kept: Option<&Kept>) -> Result<File, Error> {
        let headers = &scan.headers;
        let length = self.bytes.len();
        // The boundary of a body is the start of the next scan header or the end of the file.
        let bound = |i: usize| headers.get(i + 1).map_or(length, |next| next.start);
        let span = |i: usize, header: &Header| header.start..header.end.unwrap_or_else(|| bound(i));
        // The entry a kept section lists for a number (§7.5.6).
        let listed = |num: u32| kept.and_then(|kept| kept.entries.get(&num).copied());

        // The kept entries go into the maps of the rebuilt table.
        if let Some(kept) = kept {
            self.ledger
                .charge(ledger::ROW, kept.entries.len(), kept.at)?;
        }

        // Index, item 1: the last body of a number; the bodies differ — the kind `duplicate`.
        let mut winners: BTreeMap<u32, usize> = BTreeMap::new();
        let mut differ = BTreeSet::new();
        // D7: the numbers a kept section frees that have a scanned body (`pv_del`).
        let mut freed = BTreeSet::new();
        // D7: a kept in-use entry whose offset is not a header of its number.
        let mut astray = BTreeMap::new();
        for (i, head) in headers.iter().enumerate() {
            if head.id.num == 0 {
                continue;
            }
            match listed(head.id.num) {
                None => {}
                Some(Raw::Direct { offset, r#gen }) => {
                    if offset == head.start && r#gen == head.id.r#gen {
                        self.ledger
                            .charge(ledger::BODY + ledger::WINNER, 1, head.start)?;
                        winners.insert(head.id.num, i);
                    }
                    continue;
                }
                Some(Raw::Free { .. }) => {
                    freed.insert(head.id.num);
                    continue;
                }
                Some(_) => continue,
            }
            if !winners.contains_key(&head.id.num) {
                let body = ledger::ROW + ledger::BODY + ledger::WINNER;
                self.ledger.charge(body, 1, head.start)?;
            }
            if let Some(previous) = winners.insert(head.id.num, i)
                && let Some(before) = headers.get(previous)
                && self.bytes.get(span(previous, before)) != self.bytes.get(span(i, head))
            {
                differ.insert(head.id.num);
            }
        }
        for (&num, raw) in kept.map(|kept| &kept.entries).into_iter().flatten() {
            if let Raw::Direct { offset, r#gen } = *raw
                && !winners.contains_key(&num)
            {
                astray.insert(num, (offset, r#gen));
            }
        }
        if winners.len() > self.limits.entries {
            return Err(limit("too many objects during the xref rebuild"));
        }
        let winner = |num: u32| {
            winners
                .get(&num)
                .and_then(|&i| headers.get(i).map(|h| (i, h)))
        };

        // Bodies: a body error is an unreadable body (item 2), not a refusal.
        let row = |number: u32, raw: Raw| Line {
            number,
            section: 0,
            kind: Kind::Live(raw),
        };
        let mut rows = Vec::with_capacity(winners.len());
        let mut found = Vec::with_capacity(winners.len());
        for (&num, &i) in &winners {
            let Some(head) = headers.get(i) else {
                continue;
            };
            rows.push(row(
                num,
                Raw::Direct {
                    offset: head.start,
                    r#gen: head.id.r#gen,
                },
            ));
            let limit = bound(i);
            let fix = indirect::Fix::of(self.repair);
            match indirect::scan_with(&self.bytes, head.start, limit, Some(head.id), false, fix) {
                Ok((parsed, warnings)) => {
                    self.warn(warnings, head.start)?;
                    let end = match parsed.kind {
                        HeadKind::Plain { end } => Some(end),
                        HeadKind::Stream { .. } => {
                            self.ledger.charge(ledger::REBUILT_STREAM, 1, head.start)?;
                            None
                        }
                    };
                    found.push(Found {
                        head: parsed,
                        offset: head.start,
                        section: 0,
                        live: true,
                        gone: false,
                        end,
                        data: None,
                        limit,
                    });
                }
                Err(error) if error.kind == ErrorKind::Malformed => {
                    self.ledger.charge(ledger::WARNING, 1, head.start)?;
                    self.unreadable.insert(num, error);
                }
                Err(error) => return Err(error),
            }
        }

        let history = History::of(std::iter::once(rows));
        let mut found = FoundBodies::of(found);

        // Index, item 3: the found `/ObjStm`; a broken one is a refusal (G10).
        let mut containers: BTreeMap<usize, Arc<Container>> = BTreeMap::new();
        let mut members_total = 0;
        let streams = found
            .iter()
            .filter_map(|body| match &body.head.kind {
                HeadKind::Stream { dict, .. } => self
                    .bytes
                    .get(dict.clone())
                    .is_some_and(|bytes| contains(bytes, b"ObjStm"))
                    .then(|| (body.offset, body.head.id, dict.clone())),
                HeadKind::Plain { .. } => None,
            })
            .collect::<Vec<_>>();
        for (offset, id, range) in streams {
            let objstm = indirect::dictionary(
                &self.bytes,
                range,
                Some(id),
                &self.limits,
                &mut self.items_left,
            )
            .map_or_else(
                |error| {
                    if error.kind == ErrorKind::Limit {
                        Err(error)
                    } else {
                        Ok(false)
                    }
                },
                |(dict, _)| Ok(direct_name(&dict, b"Type", b"ObjStm")),
            )?;
            if objstm {
                let container = self.read_container(
                    &mut found,
                    &history,
                    offset,
                    u32::MAX,
                    &mut members_total,
                )?;
                containers.insert(offset, Arc::new(container));
            }
        }
        // V-0.2: a compressed object of an `/ObjStm` beats a direct body in any order; of two
        // `/ObjStm` the later one in the file. The number of the `/ObjStm` itself is not overridden
        // by a compressed object.
        let mut packed: BTreeMap<u32, Member> = BTreeMap::new();
        // By number the offset, the first one in the file.
        let mut holders: BTreeMap<u32, usize> = BTreeMap::new();
        for (&offset, container) in &containers {
            #[cfg(any(test, feature = "testing"))]
            crate::testing::steps::add(1);
            holders.entry(container.id.num).or_insert(offset);
        }
        for (&offset, container) in &containers {
            for (index, (num, _)) in container.members.iter().enumerate() {
                if holders.contains_key(num) || listed(*num).is_some() {
                    continue;
                }
                let index = u32::try_from(index)
                    .map_err(|_| limit("too many compressed objects of /ObjStm"))?;
                self.ledger.charge(ledger::ROW, 1, offset)?;
                packed.insert(
                    *num,
                    Member {
                        stream: container.id.num,
                        index,
                        container: offset,
                    },
                );
            }
        }
        // D7: a compressed object a kept section lists, in the `/ObjStm` of its number.
        for (&num, raw) in kept.map(|kept| &kept.entries).into_iter().flatten() {
            let Raw::Packed { stream, index } = *raw else {
                continue;
            };
            #[cfg(any(test, feature = "testing"))]
            crate::testing::steps::add(1);
            let container = holders.get(&stream).copied().unwrap_or(usize::MAX);
            packed.insert(
                num,
                Member {
                    stream,
                    index,
                    container,
                },
            );
        }
        for (&num, member) in &packed {
            if listed(num).is_some() {
                continue;
            }
            if let Some((_, head)) = winner(num) {
                let direct = found.get(head.start).and_then(|body| {
                    self.bytes
                        .get(body.head.value.clone())
                        .map(|value| trim(value).to_vec())
                });
                let container = containers.get(&member.container);
                let packed_bytes =
                    container.and_then(|container| container.member(num, member.index).ok());
                // Without the kind `objstm` a lost member keeps its number against a direct body,
                // with no `duplicate`; its first read is refused naming `objstm`, and the direct
                // body is never taken.
                let unkinded_lost = container.is_some_and(|container| {
                    container.unkinded && container.lost.contains(&member.index)
                });
                if direct.as_deref() != packed_bytes && !unkinded_lost {
                    differ.insert(num);
                }
                found.remove(head.start);
                self.unreadable.remove(&num);
            }
        }
        if winners.len() + packed.len() > self.limits.entries {
            return Err(limit("too many objects during the xref rebuild"));
        }
        if let Some(&first) = differ.first() {
            self.need(
                RepairKind::Duplicate,
                &format!("the object number {first} has different bodies"),
            )?;
            for &num in &differ {
                let at = winner(num).map_or(0, |(_, head)| head.start);
                let text = if packed.contains_key(&num) {
                    "the object number has different bodies; the compressed object of /ObjStm is taken"
                } else {
                    "the object number has different bodies; the last one in the file is taken"
                };
                let id = Some(ObjId::new(num, 0));
                self.warn(
                    vec![Warning::new(RepairKind::Duplicate.code(), text).at(id, at)],
                    at,
                )?;
            }
        }

        // A compressed object takes the row of a direct body of its number.
        let mut rows = history.into_sections();
        rows.retain(|row| !packed.contains_key(&row.number));
        rows.extend(packed.iter().map(|(&num, member)| {
            let (stream, index) = (member.stream, member.index);
            row(num, Raw::Packed { stream, index })
        }));
        let history = History::of(std::iter::once(rows));
        self.frame_streams(&mut found, &history, &containers)?;

        // Merged entries: direct bodies (and unreadable ones) and compressed objects of `/ObjStm`.
        // One vector for the map, whose nodes are then full; of a number the last entry stays.
        let mut entries = Vec::new();
        entries.reserve_exact(
            kept.map_or(0, |kept| kept.entries.len()) + winners.len() + packed.len(),
        );
        // D7: the free entries of the kept sections stay free; a reference to one is null.
        for (&num, raw) in kept.map(|kept| &kept.entries).into_iter().flatten() {
            if let Raw::Free { r#gen } = *raw {
                entries.push((num, Entry::Free { r#gen }));
            }
        }
        for (&num, &(offset, r#gen)) in &astray {
            self.ledger.charge(ledger::WARNING, 1, offset)?;
            self.unreadable.insert(
                num,
                malformed("xref entry does not point to the header of its object")
                    .at(Some(ObjId::new(num, r#gen)), offset),
            );
            entries.push((
                num,
                Entry::Direct {
                    r#gen,
                    span: offset..offset,
                },
            ));
        }
        if !freed.is_empty() {
            self.warnings.push(
                Warning::new(
                    "pdf.by_standard",
                    format!(
                        "{} objects freed by a later section are read as null (ISO 32000-2, \
                         7.5.6)",
                        freed.len()
                    ),
                )
                .at(None, 0),
            );
        }
        for (&num, &i) in &winners {
            let Some(head) = headers.get(i) else {
                continue;
            };
            if packed.contains_key(&num) {
                continue;
            }
            let end = found
                .get(head.start)
                .and_then(|body| body.end)
                .unwrap_or_else(|| span(i, head).end);
            entries.push((
                num,
                Entry::Direct {
                    r#gen: head.id.r#gen,
                    span: head.start..end,
                },
            ));
        }
        for (&num, member) in &packed {
            entries.push((
                num,
                Entry::Packed {
                    stream: member.stream,
                    index: member.index,
                },
            ));
        }
        let entries = entries.into_iter().collect::<BTreeMap<_, _>>();
        let present = |id: ObjId| match entries.get(&id.num) {
            Some(Entry::Direct { r#gen, .. }) => *r#gen == id.r#gen,
            Some(Entry::Packed { .. }) => id.r#gen == 0,
            _ => false,
        };

        // Trailer (G4): the candidates are the dictionaries after `trailer` and the dictionary of
        // the xref stream at `startxref`; the last one with `/Root` is taken.
        let mut candidates = scan
            .trailers
            .iter()
            .map(|trailer| (trailer.at, trailer.dict.clone()))
            .collect::<Vec<_>>();
        // Each offset once: repeats of `startxref` at one place do not multiply the parse.
        let starts = scan
            .startxrefs
            .iter()
            .filter_map(|&(_, value)| usize::try_from(value).ok().filter(|at| *at < length))
            .collect::<BTreeSet<_>>();
        let positions = past_trivia(&self.bytes, &starts);
        for at in positions {
            let Some(HeadKind::Stream { dict: range, .. }) =
                found.get(at).map(|body| body.head.kind.clone())
            else {
                continue;
            };
            if let Some((dict, _)) = probe(indirect::dictionary(
                &self.bytes,
                range,
                None,
                &self.limits,
                &mut self.items_left,
            ))? && direct_name(&dict, b"Type", b"XRef")
            {
                candidates.push((at, dict));
            }
        }
        candidates.sort_by_key(|(at, _)| *at);
        candidates.dedup_by_key(|(at, _)| *at);
        let rooted = candidates
            .iter()
            .filter_map(|(at, dict)| root_of(dict).ok().flatten().map(|root| (*at, dict, root)))
            .collect::<Vec<_>>();
        let kept_root = kept.and_then(|kept| {
            root_of(&kept.trailer)
                .ok()
                .flatten()
                .map(|root| (kept.at, &kept.trailer, root))
        });
        let (mut trailer, mut root, trailer_at) = match kept_root.or(rooted.last().copied()) {
            Some((at, dict, root)) if kept_root.is_some() => (dict.clone(), Some(root), at),
            Some((at, dict, root)) => {
                if rooted.iter().any(|(_, _, other)| *other != root) {
                    self.need(
                        RepairKind::Trailer,
                        "trailers with /Root pointing to different objects",
                    )?;
                    self.warnings.push(
                        Warning::new(
                            RepairKind::Trailer.code(),
                            "trailers with /Root pointing to different objects; the last is taken",
                        )
                        .at(Some(root), at),
                    );
                }
                (dict.clone(), Some(root), at)
            }
            None if !candidates.is_empty() => {
                return Err(malformed("no /Root in the found trailers"));
            }
            None => (Dict::default(), None, 0),
        };
        if trailer.contains_key(b"Encrypt") {
            return Err(encrypted());
        }
        if let Some(id) = root {
            if !present(id) {
                return Err(
                    malformed("/Root of the found trailer points to a missing object")
                        .at(Some(id), trailer_at),
                );
            }
            if !self.catalog(&found, &containers, &history, &entries, id)? {
                root = None;
            }
        }
        let root = match root {
            Some(root) => root,
            None => {
                let id = self.find_catalog(&found, &entries)?;
                trailer.insert(Name::new(&b"Root"[..]), Object::Ref(id));
                id
            }
        };
        let highest = entries.keys().next_back().map_or(0, |num| num + 1);
        let declared = optional_int(&trailer, b"Size")
            .ok()
            .flatten()
            .and_then(|size| u32::try_from(size).ok());
        if declared.is_none() {
            trailer.insert(Name::new(&b"Size"[..]), Object::Int(i64::from(highest)));
        }
        // R3, 'Index', item 5: after a rebuild `/Size` cuts no numbers.
        let size = declared.unwrap_or(0).max(highest);
        // A kept compressed object whose object stream number does not fit a `u32`
        // (`Raw::Beyond`) reads as the chain reads it: missing by ISO 32000-2 Table 15, never a
        // member of the stream of its low 32 bits, kept only in its section, with the same
        // `pdf.size` line. Its number is listed, so no scanned body or member takes it.
        //
        let far = kept
            .map(|kept| &kept.entries)
            .into_iter()
            .flatten()
            .filter_map(|(&num, raw)| match *raw {
                Raw::Beyond { field, index } => Some((num, (field, index))),
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        if let (Some((first, (stream, _))), Some(kept)) = (far.first_key_value(), kept) {
            self.warnings.push(
                Warning::new(
                    "pdf.size",
                    format!(
                        "compressed objects in object streams above /Size {size}: {} (first {first} 0, \
                         object stream {stream}); the objects are missing (Table 15)",
                        far.len()
                    ),
                )
                .at(None, kept.at),
            );
        }
        let mut section = entries.clone();
        for (&num, &(_, index)) in &far {
            section.insert(
                num,
                Entry::Packed {
                    stream: u32::MAX,
                    index,
                },
            );
        }

        let owners = owners(&found);
        let length_holders = length_holders(&found);
        let located = found.located(|_| true);
        let containers = containers
            .into_values()
            .map(|container| (container.id.num, container))
            .collect::<BTreeMap<_, _>>();
        // R7: the order of warnings is by offset, then by code.
        self.warnings
            .sort_by(|a, b| (a.offset, a.code).cmp(&(b.offset, b.code)));
        Ok(File {
            header: self.header,
            index: Index {
                size,
                entries,
                revisions: vec![Revision {
                    offset: 0,
                    kind: SectionKind::Rebuilt,
                    trailer,
                    entries: section,
                }],
                orphans: BTreeSet::new(),
            },
            root,
            structural_used: self.structural_used(),
            warnings: self.warnings,
            #[cfg(any(test, feature = "testing"))]
            index_charged: self.ledger.highest(),
            limits: self.limits.in_force(self.input.len()),
            given_bytes: self.limits.file_bytes,
            repair: self.repair,
            located,
            containers,
            owners,
            orphan_offsets: BTreeMap::new(),
            length_holders,
            unreadable: self.unreadable,
            lazy: Lazy {
                far: far
                    .into_iter()
                    .map(|(num, (field, _))| (num, field))
                    .collect(),
                ..Default::default()
            },
            bytes: self.bytes,
            input: self.input,
            cache: Mutex::new(Cache::default()),
            external_files: super::ExternalFiles::Off,
            foreign: Vec::new(),
            #[cfg(any(test, feature = "testing"))]
            parses: Default::default(),
        })
    }

    /// The object `id` is a dictionary with `/Type /Catalog`.
    fn catalog(
        &mut self,
        found: &FoundBodies,
        containers: &BTreeMap<usize, Arc<Container>>,
        history: &History,
        entries: &BTreeMap<u32, Entry>,
        id: ObjId,
    ) -> Result<bool, Error> {
        let parsed = match entries.get(&id.num) {
            Some(Entry::Packed { stream, index }) => container_offset(history, 0, *stream)
                .and_then(|offset| containers.get(&offset))
                .map(|container| {
                    container.parse(
                        id,
                        *index,
                        &self.limits,
                        &mut self.items_left,
                        self.repair.contains(RepairKind::Number),
                    )
                }),
            Some(Entry::Direct { span, .. }) => found.get(span.start).map(|body| {
                indirect::parse_counted(
                    &self.bytes,
                    &body.head,
                    body.data.clone(),
                    &self.limits,
                    &mut self.items_left,
                    self.repair.contains(RepairKind::Number),
                )
            }),
            _ => None,
        };
        Ok(match parsed {
            Some(result) => probe(result)?.is_some_and(|parsed| is_catalog(&parsed.body)),
            None => false,
        })
    }

    /// Catalog search (G4): direct bodies with `/Type /Catalog`, the greatest number; compressed
    /// objects of `/ObjStm` are not visible. One — the kind `catalog`, several — `catalog_choice`.
    fn find_catalog(
        &mut self,
        found: &FoundBodies,
        entries: &BTreeMap<u32, Entry>,
    ) -> Result<ObjId, Error> {
        let mut catalogs = Vec::new();
        for (&num, entry) in entries {
            let Entry::Direct { r#gen, span } = entry else {
                continue;
            };
            let Some(body) = found.get(span.start) else {
                continue;
            };
            if !matches!(body.head.kind, HeadKind::Plain { .. })
                || !self
                    .bytes
                    .get(body.head.value.clone())
                    .is_some_and(|value| contains(value, b"Catalog"))
            {
                continue;
            }
            let id = ObjId::new(num, *r#gen);
            if probe(indirect::parse_counted(
                &self.bytes,
                &body.head,
                None,
                &self.limits,
                &mut self.items_left,
                self.repair.contains(RepairKind::Number),
            ))?
            .is_some_and(|parsed| is_catalog(&parsed.body))
            {
                catalogs.push((id, span.start));
            }
        }
        let Some(&(id, at)) = catalogs.last() else {
            return Err(malformed("xref rebuild: catalog not found"));
        };
        let kind = if catalogs.len() == 1 {
            RepairKind::Catalog
        } else {
            RepairKind::CatalogChoice
        };
        self.need(kind, "catalog found by search")?;
        let text = if catalogs.len() == 1 {
            String::from("catalog found by search")
        } else {
            format!(
                "{} catalogs found; the highest number is taken",
                catalogs.len()
            )
        };
        self.warnings
            .push(Warning::new(kind.code(), text).at(Some(id), at));
        Ok(id)
    }
}

/// The end of white space and comments from each start in `starts` — the same as
/// `Lexer::skip_trivia` from each, but in one forward pass (R8): lexers that are both in white
/// space or both in a comment at one byte go on the same way afterwards. So each byte has at most
/// two groups, and a byte is looked at once, not anew from each start (`n` starts in one stretch of
/// length `m` would give n·m).
fn past_trivia(bytes: &[u8], starts: &BTreeSet<usize>) -> BTreeSet<usize> {
    let mut ends = BTreeSet::new();
    let mut starts = starts.iter().copied().peekable();
    // Whether there are lexers in white space (looking at the byte `at`) and inside a comment.
    let (mut blank, mut comment) = (false, false);
    let mut at = 0;
    loop {
        if !blank && !comment {
            match starts.peek() {
                Some(&next) => at = at.max(next),
                None => break,
            }
        }
        while starts.next_if(|&start| start <= at).is_some() {
            blank = true;
        }
        let Some(&byte) = bytes.get(at) else {
            ends.insert(at);
            break;
        };
        // A comment ends before CR or LF; the line break itself is white space.
        if comment && (byte == b'\r' || byte == b'\n') {
            comment = false;
            blank = true;
        }
        if blank && !whitespace(byte) {
            blank = false;
            if byte == b'%' {
                comment = true;
            } else {
                ends.insert(at);
            }
        }
        at += 1;
    }
    // Starts past the end of the bytes (the call cuts them off): the lexer stays in place.
    ends.extend(starts);
    ends
}

/// A trial parse of the rebuild in the shared open budget (`Opener::items_left`): the limit is an
/// open error (`pdf.limit`), any other refusal is 'not this one' (`None`).
fn probe<T>(result: Result<T, Error>) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind == ErrorKind::Limit => Err(error),
        Err(_) => Ok(None),
    }
}

/// Bytes without white space at the edges.
fn trim(bytes: &[u8]) -> &[u8] {
    let lead = bytes.iter().take_while(|byte| whitespace(**byte)).count();
    let trail = bytes
        .iter()
        .rev()
        .take_while(|byte| whitespace(**byte))
        .count();
    bytes
        .get(lead..bytes.len().saturating_sub(trail).max(lead))
        .unwrap_or_default()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::past_trivia;
    use crate::lexer::Lexer;

    /// Two paths to one answer: `past_trivia` is the union of `Lexer::skip_trivia` from each start.
    /// All strings up to 6 bytes of white space, `%`, CR, LF and any other byte; the starts — each
    /// alone, all at once and every other one.
    #[test]
    fn past_trivia_is_skip_trivia() {
        let alphabet = *b" \t%\r\na";
        let skip = |bytes: &[u8], starts: &BTreeSet<usize>| {
            starts
                .iter()
                .map(|&start| {
                    let mut lexer = Lexer::new(bytes, start);
                    lexer.skip_trivia();
                    lexer.position()
                })
                .collect::<BTreeSet<_>>()
        };
        let mut strings = vec![Vec::new()];
        let mut checked = 0;
        for _ in 0..6 {
            strings = strings
                .iter()
                .flat_map(|prefix| {
                    alphabet
                        .iter()
                        .map(move |&byte| [prefix.as_slice(), &[byte]].concat())
                })
                .collect();
            for bytes in &strings {
                let all = (0..bytes.len()).collect::<BTreeSet<_>>();
                let even = (0..bytes.len()).step_by(2).collect::<BTreeSet<_>>();
                let single = (0..bytes.len()).map(|start| BTreeSet::from([start]));
                for starts in [all, even].into_iter().chain(single) {
                    assert_eq!(
                        past_trivia(bytes, &starts),
                        skip(bytes, &starts),
                        "{:?} from {starts:?}",
                        String::from_utf8_lossy(bytes)
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 300_000);
    }
}
