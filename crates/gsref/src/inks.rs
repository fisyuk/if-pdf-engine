//! Colourant names: `%XX`, the `%%SeparationColor` list, the `tiffsep` file names (Z1).

/// Process colourants in plate order.
pub const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// Name for storing in `index.txt`, `report.json` and in the side files `dir`: bytes outside
/// `[A-Za-z0-9 ._-]` are written as `%XX` (upper-case digits).
pub fn encode(name: &[u8]) -> String {
    let mut out = String::with_capacity(name.len());
    for &byte in name {
        if byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'.' | b'_' | b'-') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Expand `%XX` (digits of any case). A `%` without two digits stays as it is.
pub fn decode(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while let Some(&byte) = text.get(i) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (
                text.get(i + 1).and_then(|&c| hex_digit(c)),
                text.get(i + 2).and_then(|&c| hex_digit(c)),
            )
        {
            out.push(high << 4 | low);
            i += 3;
            continue;
        }
        out.push(byte);
        i += 1;
    }
    out
}

fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Spot colourant names from the lines `%%SeparationColor: "<name>" 100% ink = c m y k CMYK` in
/// order.
///
/// The name is printed as raw bytes and may contain `"` and a line feed (Z1), so the end of the
/// entry is the first place after the start where `" 100% ink = <4 integers> CMYK` stands and after
/// it the end of the line or of the output.
pub fn separation_colors(output: &[u8]) -> Vec<Vec<u8>> {
    records(output)
        .into_iter()
        .map(|(_, name, _)| output.get(name).unwrap_or_default().to_vec())
        .collect()
}

/// `%%SeparationColor` entries in order: the name and four numbers — the CMYK equivalent of the
/// spot colourant in frac 0…32760. A number greater than 32 760 — the entry is unreadable:
/// `None`.
pub fn separation_records(output: &[u8]) -> Vec<(Vec<u8>, Option<[u16; 4]>)> {
    records(output)
        .into_iter()
        .map(|(_, name, next)| {
            let tail = output.get(name.end + TAIL.len()..next).unwrap_or_default();
            let mut numbers = [0u16; 4];
            let mut readable = true;
            let words = tail.split(|&b| b == b' ').filter(|w| !w.is_empty());
            for (slot, word) in numbers.iter_mut().zip(words) {
                let value = word
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .fold(0u32, |acc, &c| {
                        acc.saturating_mul(10).saturating_add(u32::from(c - b'0'))
                    });
                match u16::try_from(value) {
                    Ok(frac) if frac <= FRAC_MAX => *slot = frac,
                    _ => readable = false,
                }
            }
            let name = output.get(name).unwrap_or_default().to_vec();
            (name, readable.then_some(numbers))
        })
        .collect()
}

/// 100 % in frac: the largest `%%SeparationColor` number.
pub const FRAC_MAX: u16 = 32760;

/// Parts of the output taken by `%%SeparationColor` entries (start and end, including the line
/// feed): their lines are service ones.
pub fn separation_spans(output: &[u8]) -> Vec<(usize, usize)> {
    records(output)
        .into_iter()
        .map(|(start, _, next)| (start, next))
        .collect()
}

/// `%%SeparationColor` entries from the start of a line: start of the entry, bytes of the name,
/// start of the next line.
fn records(output: &[u8]) -> Vec<(usize, std::ops::Range<usize>, usize)> {
    const START: &[u8] = b"%%SeparationColor: \"";
    let mut found_records = Vec::new();
    let mut at = 0;
    while let Some(found) = find(output, START, at) {
        let line_start = found == 0 || output.get(found - 1) == Some(&b'\n');
        let name_start = found + START.len();
        at = name_start;
        if line_start && let Some((name_end, next)) = record_end(output, name_start) {
            found_records.push((found, name_start..name_end, next));
            at = next;
        }
    }
    found_records
}

/// Between the name and the numbers of the entry.
const TAIL: &[u8] = b"\" 100% ink = ";

/// End of the name and start of the next line for an entry whose name begins with `from`.
fn record_end(output: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut at = from;
    while let Some(quote) = find(output, TAIL, at) {
        let mut i = quote + TAIL.len();
        let mut ok = true;
        for k in 0..4 {
            let digits = output
                .get(i..)
                .unwrap_or_default()
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if digits == 0 {
                ok = false;
                break;
            }
            i += digits;
            let sep = if k < 3 { b" ".as_slice() } else { b" CMYK" };
            if output.get(i..i + sep.len()) != Some(sep) {
                ok = false;
                break;
            }
            i += sep.len();
        }
        if ok {
            match output.get(i) {
                None => return Some((quote, i)),
                Some(b'\n') => return Some((quote, i + 1)),
                Some(b'\r') if output.get(i + 1) == Some(&b'\n') => return Some((quote, i + 2)),
                _ => {}
            }
        }
        at = quote + 1;
    }
    None
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let tail = haystack.get(from..)?;
    tail.windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| offset + from)
}

/// Expected file name of the spot colourant plate number `index` (from 0, in the order of
/// `%%SeparationColor`): a name equal to a process one ignoring case, but not exactly, gets a
/// decimal number (Z1).
pub fn expected_spot_name(name: &[u8], index: usize) -> Vec<u8> {
    let mut out = name.to_vec();
    if PROCESS
        .iter()
        .any(|process| name.eq_ignore_ascii_case(process) && name != *process)
    {
        out.extend_from_slice(index.to_string().as_bytes());
    }
    out
}

/// Whether there are two names among them that are equal ignoring ASCII case.
pub fn has_case_collision(names: &[Vec<u8>]) -> bool {
    let mut folded: Vec<Vec<u8>> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    folded.sort();
    folded
        .windows(2)
        .any(|pair| matches!(pair, [a, b] if a == b))
}

/// The `tiffsep` plates of a page: the colourant name and the file name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TiffsepPlate {
    pub name: Vec<u8>,
    pub file: Vec<u8>,
}

/// Check of the composition of the `tiffsep` files. `files` — names from `read_dir` (bytes),
/// `spots` — the `%%SeparationColor` list. Returns the plates in order: process ones, then spot
/// ones; `None` — the composition is not the expected one (`gs.inks`).
///
/// First the expected names are compared with one another ignoring ASCII case: the volume of the
/// machine does not tell them apart, and a shared file may be broken (Z1). Then the set of files
/// must equal the expected one: the composite `p1.tif`, four process ones, the spot ones.
pub fn tiffsep_plates(files: &[Vec<u8>], spots: &[Vec<u8>]) -> Option<Vec<TiffsepPlate>> {
    let mut expected: Vec<Vec<u8>> = PROCESS.iter().map(|p| p.to_vec()).collect();
    for (index, spot) in spots.iter().enumerate() {
        expected.push(expected_spot_name(spot, index));
    }
    if has_case_collision(&expected) {
        return None;
    }
    let mut composite = false;
    let mut found: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for file in files {
        if file.as_slice() == b"p1.tif" {
            if composite {
                return None;
            }
            composite = true;
            continue;
        }
        let inner = file.strip_prefix(b"p1(")?.strip_suffix(b").tif")?;
        found.push((decode(inner), file.clone()));
    }
    if !composite || found.len() != expected.len() {
        return None;
    }
    let mut plates = Vec::with_capacity(expected.len());
    for (k, name) in expected.iter().enumerate() {
        let position = found.iter().position(|(decoded, _)| decoded == name)?;
        let (_, file) = found.swap_remove(position);
        let plate_name = match k.checked_sub(PROCESS.len()) {
            None => name.clone(),
            Some(spot) => spots.get(spot)?.clone(),
        };
        plates.push(TiffsepPlate {
            name: plate_name,
            file,
        });
    }
    found.is_empty().then_some(plates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_round_trip() {
        let name = b"a/b %\"(x)\n\xc3\x84".to_vec();
        let encoded = encode(&name);
        assert!(encoded.is_ascii());
        assert_eq!(decode(encoded.as_bytes()), name);
        // File names of gs (Z1): `a%2Fb`, `%C3%84`, `Cut%251`.
        assert_eq!(decode(b"a%2Fb"), b"a/b");
        assert_eq!(decode(b"%C3%84"), "Ä".as_bytes());
        assert_eq!(decode(b"Cut%251"), b"Cut%1");
        assert_eq!(decode(b"%c3%84"), "Ä".as_bytes());
        assert_eq!(decode(b"50%"), b"50%");
        assert_eq!(decode(b"%G1"), b"%G1");
    }

    #[test]
    fn suffix_rule() {
        // Z1: `YELLOW`, `cyan`, `YELLOW0` — files `YELLOW0`, `cyan1`, `YELLOW0`.
        assert_eq!(expected_spot_name(b"YELLOW", 0), b"YELLOW0");
        assert_eq!(expected_spot_name(b"cyan", 1), b"cyan1");
        assert_eq!(expected_spot_name(b"YELLOW0", 2), b"YELLOW0");
        assert_eq!(expected_spot_name(b"BLACK", 0), b"BLACK0");
        assert_eq!(expected_spot_name(b"Cyan1", 2), b"Cyan1");
        assert_eq!(expected_spot_name(b"Die", 7), b"Die");
        // An exact process name does not get into the list; the rule does not touch it.
        assert_eq!(expected_spot_name(b"Yellow", 3), b"Yellow");
    }

    #[test]
    fn case_insensitive_comparison() {
        assert!(has_case_collision(&[b"Die".to_vec(), b"DIE".to_vec()]));
        assert!(has_case_collision(&[b"cyan1".to_vec(), b"Cyan1".to_vec()]));
        assert!(!has_case_collision(&[b"Die".to_vec(), b"Die2".to_vec()]));
        // Non-ASCII letters are not folded by case.
        assert!(!has_case_collision(&[
            "Ä".as_bytes().to_vec(),
            "ä".as_bytes().to_vec()
        ]));
    }

    fn files(names: &[&[u8]]) -> Vec<Vec<u8>> {
        names.iter().map(|n| n.to_vec()).collect()
    }

    #[test]
    fn tiffsep_composition() {
        let spots = vec![
            b"PANTONE 185 C".to_vec(),
            b"a/b".to_vec(),
            b"Cut%1".to_vec(),
        ];
        let listing = files(&[
            b"p1.tif",
            b"p1(Cyan).tif",
            b"p1(Magenta).tif",
            b"p1(Yellow).tif",
            b"p1(Black).tif",
            b"p1(PANTONE 185 C).tif",
            b"p1(a%2Fb).tif",
            b"p1(Cut%251).tif",
        ]);
        let plates = tiffsep_plates(&listing, &spots).expect("the set is correct");
        let names: Vec<&[u8]> = plates.iter().map(|p| p.name.as_slice()).collect();
        assert_eq!(
            names,
            [
                b"Cyan".as_slice(),
                b"Magenta",
                b"Yellow",
                b"Black",
                b"PANTONE 185 C",
                b"a/b",
                b"Cut%1"
            ]
        );
        assert_eq!(plates[5].file, b"p1(a%2Fb).tif");

        // An extra file, a missing file, no composite.
        let mut extra = listing.clone();
        extra.push(b"p1(Other).tif".to_vec());
        assert!(tiffsep_plates(&extra, &spots).is_none());
        assert!(tiffsep_plates(&listing[..7], &spots).is_none());
        assert!(tiffsep_plates(&listing[1..], &spots).is_none());

        // `Die`/`DIE` — `gs.inks` before reading the files, even if the files are 'enough'.
        let spots = vec![b"Die".to_vec(), b"DIE".to_vec()];
        let listing = files(&[
            b"p1.tif",
            b"p1(Cyan).tif",
            b"p1(Magenta).tif",
            b"p1(Yellow).tif",
            b"p1(Black).tif",
            b"p1(Die).tif",
            b"p1(DIE).tif",
        ]);
        assert!(tiffsep_plates(&listing, &spots).is_none());

        // `YELLOW`, `YELLOW0` — `YELLOW0` twice.
        let spots = vec![b"YELLOW".to_vec(), b"YELLOW0".to_vec()];
        assert!(tiffsep_plates(&listing, &spots).is_none());

        // `yellow` with a suffix — the plate is found by the file name `yellow0`.
        let spots = vec![b"yellow".to_vec()];
        let listing = files(&[
            b"p1.tif",
            b"p1(Cyan).tif",
            b"p1(Magenta).tif",
            b"p1(Yellow).tif",
            b"p1(Black).tif",
            b"p1(yellow0).tif",
        ]);
        let plates = tiffsep_plates(&listing, &spots).expect("the set is correct");
        assert_eq!(plates[4].name, b"yellow");
        assert_eq!(plates[4].file, b"p1(yellow0).tif");
    }

    #[test]
    fn separation_color_records() {
        let output = b"%%SeparationColor: \"PANTONE 185 C\" 100% ink = 0 16380 32760 0 CMYK\n\
%%SeparationColor: \"a\"b\nc\" 100% ink = 1 2 3 4 CMYK\n\
%%SeparationColor: \"x\" 100% ink = 0 0 0 0 CMYK\" 100% ink = 5 6 7 8 CMYK\n\
warning: something\n\
%%SeparationColor: \"last\" 100% ink = 9 9 9 9 CMYK";
        let names = separation_colors(output);
        assert_eq!(
            names,
            [
                b"PANTONE 185 C".to_vec(),
                b"a\"b\nc".to_vec(),
                b"x\" 100% ink = 0 0 0 0 CMYK".to_vec(),
                b"last".to_vec()
            ]
        );
        let records = separation_records(output);
        let numbers: Vec<Option<[u16; 4]>> = records.iter().map(|(_, n)| *n).collect();
        assert_eq!(
            numbers,
            [
                Some([0, 16380, 32760, 0]),
                Some([1, 2, 3, 4]),
                Some([5, 6, 7, 8]),
                Some([9, 9, 9, 9])
            ]
        );
        // More than 32 760 — unreadable; exactly 32 760 — readable.
        let over = separation_records(
            b"%%SeparationColor: \"A\" 100% ink = 0 32761 0 0 CMYK\n\
%%SeparationColor: \"B\" 100% ink = 99999999999 0 0 0 CMYK\n\
%%SeparationColor: \"C\" 100% ink = 32760 32760 32760 32760 CMYK\n",
        );
        let over: Vec<Option<[u16; 4]>> = over.into_iter().map(|(_, n)| n).collect();
        assert_eq!(over, [None, None, Some([32760; 4])]);
        let record_names: Vec<Vec<u8>> = records.into_iter().map(|(n, _)| n).collect();
        assert_eq!(
            record_names, names,
            "the names are the same as those of separation_colors"
        );
        let spans = separation_spans(output);
        assert_eq!(spans.len(), 4);
        let mut rest = Vec::new();
        let mut at = 0;
        for (start, end) in spans {
            rest.extend_from_slice(&output[at..start]);
            at = end;
        }
        rest.extend_from_slice(&output[at..]);
        assert_eq!(rest, b"warning: something\n");
        // An entry not from the start of a line is not an entry.
        assert!(
            separation_colors(b"x %%SeparationColor: \"a\" 100% ink = 1 2 3 4 CMYK\n").is_empty()
        );
        // Without a tail — not an entry.
        assert!(separation_colors(b"%%SeparationColor: \"a\" 100% ink = 1 2 3 CMYK\n").is_empty());
    }
}
