//! PDF and XMP dates: parsing, `/Info` ↔ XMP equality, writing, the date 'one second later than
//! the data'. The calendar is Gregorian; the system clock is not read.
//!
//! - A PDF date is ISO 32000-2 §7.9.4 and PDF Reference 1.6 §3.8.3: `D:` (optional per PDF
//!   Reference 1.6), the year, then in a row the optional month, day, hours, minutes, seconds and
//!   the zone `Z`, `±HH`, `±HH'`, `±HH'mm`, `±HH'mm'` (a trailing apostrophe: ISO 32000-2 §7.9.4
//!   note 2: accept); `Z00'00'` (a zero tail after `Z`) too. Without a zone the zone is unknown
//!   (PDF Reference 1.6 §3.8.3).
//! - An XMP date is ISO 16684-1:2012 §8.2.1.2: `YYYY`, `YYYY-MM`, `YYYY-MM-DD`,
//!   `YYYY-MM-DDThh:mm[:ss[.s]][TZD]`, `TZD` is `Z` or `±hh:mm`; without `TZD` the zone is unknown.
//!
//! Missing components default as in a PDF date: month and day 01, the rest 0 (T42).
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Document, Object};

use crate::Error;

/// The date error code.
pub const CODE: &str = "conform.date";

/// URI of the `xmp` namespace (ISO 16684-1 §8.4).
const XMP: &str = "http://ns.adobe.com/xap/1.0/";

/// A date: the components from the year to the second, the fraction of a second (nanoseconds;
/// `None` is not set) and the zone, an offset from UTC in minutes (`None` is not set). `==` is
/// equality of the components; equality by T42 is [`Date::same`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub nanos: Option<u32>,
    pub zone: Option<i16>,
}

fn error(message: impl Into<String>) -> Error {
    Error::new(CODE, message)
}

/// Date bytes for the error text: up to 64 bytes, beyond that — '…' and the length.
fn quote(bytes: &[u8]) -> String {
    match bytes.get(..64) {
        Some(head) if bytes.len() > 64 => {
            format!("{}… ({} bytes)", String::from_utf8_lossy(head), bytes.len())
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 (H. Hinnant, 'chrono-Compatible Low-Level Date Algorithms').
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

impl Date {
    /// A date from components with range checks (year 0–9999, zone up to ±23:59).
    pub fn new(
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
        zone: Option<i16>,
    ) -> Result<Date, Error> {
        let date = Date {
            year,
            month,
            day,
            hour,
            minute,
            second,
            nanos: None,
            zone,
        };
        date.valid()?;
        Ok(date)
    }

    fn valid(&self) -> Result<(), Error> {
        let (year, month) = (i64::from(self.year), i64::from(self.month));
        let ok = self.year <= 9999
            && (1..=12).contains(&self.month)
            && self.day >= 1
            && i64::from(self.day) <= days_in_month(year, month)
            && self.hour <= 23
            && self.minute <= 59
            && self.second <= 59
            && self.nanos.is_none_or(|nanos| nanos < 1_000_000_000)
            && self.zone.is_none_or(|zone| zone.unsigned_abs() < 24 * 60);
        if ok {
            Ok(())
        } else {
            Err(error(format!("date is out of range: {self:?}")))
        }
    }

    /// Seconds of UTC since 1970-01-01T00:00:00Z without fractions; a date without a zone is taken
    /// as UTC (the 'later than the data' ordering).
    pub fn seconds(&self) -> i64 {
        let days = days_from_civil(
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        );
        days * 86_400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
            - i64::from(self.zone.unwrap_or(0)) * 60
    }

    /// The UTC date (zone 0) of the moment `seconds`.
    pub fn from_seconds(seconds: i64) -> Result<Date, Error> {
        let days = seconds.div_euclid(86_400);
        let rest = seconds.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        let narrow =
            |value: i64| u8::try_from(value).map_err(|_| error("instant is outside 0–9999"));
        let year = u16::try_from(year).map_err(|_| error("instant is outside 0–9999"))?;
        Date::new(
            year,
            narrow(month)?,
            narrow(day)?,
            narrow(rest / 3600)?,
            narrow(rest % 3600 / 60)?,
            narrow(rest % 60)?,
            Some(0),
        )
    }

    /// Equality by T42 (15930-7 §6.10.2): if both have a zone, the UTC instants are equal;
    /// otherwise the components are equal without a shift. The fractions of a second are compared
    /// only if both have them.
    pub fn same(&self, other: &Date) -> bool {
        let fractions = match (self.nanos, other.nanos) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        let moments = match (self.zone, other.zone) {
            (Some(_), Some(_)) => self.seconds() == other.seconds(),
            _ => {
                (
                    self.year,
                    self.month,
                    self.day,
                    self.hour,
                    self.minute,
                    self.second,
                ) == (
                    other.year,
                    other.month,
                    other.day,
                    other.hour,
                    other.minute,
                    other.second,
                )
            }
        };
        fractions && moments
    }

    /// Parses a PDF date (the bytes of a string after text decoding).
    pub fn parse_pdf(text: &[u8]) -> Result<Date, Error> {
        let bad = || error(format!("not a PDF date: {}", quote(text)));
        let body = text.strip_prefix(b"D:").unwrap_or(text);
        let mut at = 0usize;
        let digits = |at: &mut usize, count: usize| -> Option<u32> {
            let part = body.get(*at..*at + count)?;
            if !part.iter().all(u8::is_ascii_digit) {
                return None;
            }
            *at += count;
            Some(
                part.iter()
                    .fold(0u32, |sum, digit| sum * 10 + u32::from(digit - b'0')),
            )
        };
        let year = digits(&mut at, 4).ok_or_else(bad)?;
        let mut fields = [1u32, 1, 0, 0, 0];
        for slot in &mut fields {
            if body.get(at).is_some_and(u8::is_ascii_digit) {
                *slot = digits(&mut at, 2).ok_or_else(bad)?;
            } else {
                break;
            }
        }
        let zone = match body.get(at) {
            None => None,
            Some(b'Z') => {
                let rest = body.get(at + 1..).unwrap_or_default();
                if !rest.iter().all(|byte| matches!(byte, b'0' | b'\'')) {
                    return Err(bad());
                }
                at = body.len();
                Some(0)
            }
            Some(&sign @ (b'+' | b'-')) => {
                at += 1;
                let hours = digits(&mut at, 2).ok_or_else(bad)?;
                let mut minutes = 0;
                if body.get(at) == Some(&b'\'') {
                    at += 1;
                    if body.get(at).is_some_and(u8::is_ascii_digit) {
                        minutes = digits(&mut at, 2).ok_or_else(bad)?;
                        if body.get(at) == Some(&b'\'') {
                            at += 1;
                        }
                    }
                }
                if hours > 23 || minutes > 59 {
                    return Err(bad());
                }
                let offset = i16::try_from(hours * 60 + minutes).map_err(|_| bad())?;
                Some(if sign == b'-' { -offset } else { offset })
            }
            Some(_) => return Err(bad()),
        };
        if at != body.len() {
            return Err(bad());
        }
        let [month, day, hour, minute, second] = fields;
        let narrow = |value: u32| u8::try_from(value).map_err(|_| bad());
        let date = Date {
            year: u16::try_from(year).map_err(|_| bad())?,
            month: narrow(month)?,
            day: narrow(day)?,
            hour: narrow(hour)?,
            minute: narrow(minute)?,
            second: narrow(second)?,
            nanos: None,
            zone,
        };
        date.valid().map_err(|_| bad())?;
        Ok(date)
    }

    /// Parses an XMP date (ISO 16684-1 §8.2.1.2).
    pub fn parse_xmp(text: &str) -> Result<Date, Error> {
        let bad = || error(format!("not an XMP date: {}", quote(text.as_bytes())));
        let bytes = text.as_bytes();
        let mut at = 0usize;
        let digits = |at: &mut usize, count: usize| -> Option<u32> {
            let part = bytes.get(*at..*at + count)?;
            if !part.iter().all(u8::is_ascii_digit) {
                return None;
            }
            *at += count;
            Some(
                part.iter()
                    .fold(0u32, |sum, digit| sum * 10 + u32::from(digit - b'0')),
            )
        };
        let expect = |at: &mut usize, byte: u8| -> bool {
            if bytes.get(*at) == Some(&byte) {
                *at += 1;
                true
            } else {
                false
            }
        };
        let year = digits(&mut at, 4).ok_or_else(bad)?;
        let (mut month, mut day, mut hour, mut minute, mut second) = (1, 1, 0, 0, 0);
        let (mut nanos, mut zone) = (None, None);
        if expect(&mut at, b'-') {
            month = digits(&mut at, 2).ok_or_else(bad)?;
            if expect(&mut at, b'-') {
                day = digits(&mut at, 2).ok_or_else(bad)?;
                if expect(&mut at, b'T') {
                    hour = digits(&mut at, 2).ok_or_else(bad)?;
                    if !expect(&mut at, b':') {
                        return Err(bad());
                    }
                    minute = digits(&mut at, 2).ok_or_else(bad)?;
                    if expect(&mut at, b':') {
                        second = digits(&mut at, 2).ok_or_else(bad)?;
                        if expect(&mut at, b'.') {
                            let start = at;
                            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                                at += 1;
                            }
                            let fraction = bytes.get(start..at).unwrap_or_default();
                            if fraction.is_empty() {
                                return Err(bad());
                            }
                            let mut value = 0u32;
                            for index in 0..9 {
                                let digit = fraction.get(index).map_or(0, |d| u32::from(d - b'0'));
                                value = value * 10 + digit;
                            }
                            nanos = Some(value);
                        }
                    }
                    match bytes.get(at) {
                        None => {}
                        Some(b'Z') => {
                            at += 1;
                            zone = Some(0);
                        }
                        Some(&sign @ (b'+' | b'-')) => {
                            at += 1;
                            let hours = digits(&mut at, 2).ok_or_else(bad)?;
                            if !expect(&mut at, b':') {
                                return Err(bad());
                            }
                            let minutes = digits(&mut at, 2).ok_or_else(bad)?;
                            if hours > 23 || minutes > 59 {
                                return Err(bad());
                            }
                            let offset = i16::try_from(hours * 60 + minutes).map_err(|_| bad())?;
                            zone = Some(if sign == b'-' { -offset } else { offset });
                        }
                        Some(_) => return Err(bad()),
                    }
                }
            }
        }
        if at != bytes.len() {
            return Err(bad());
        }
        let narrow = |value: u32| u8::try_from(value).map_err(|_| bad());
        let date = Date {
            year: u16::try_from(year).map_err(|_| bad())?,
            month: narrow(month)?,
            day: narrow(day)?,
            hour: narrow(hour)?,
            minute: narrow(minute)?,
            second: narrow(second)?,
            nanos,
            zone,
        };
        date.valid().map_err(|_| bad())?;
        Ok(date)
    }

    fn zone(&self) -> Result<(char, u16, u16), Error> {
        self.valid()?;
        let zone = self.zone.ok_or_else(|| {
            error("date time zone is not set: the maintained date is written with a time zone")
        })?;
        let sign = if zone < 0 { '-' } else { '+' };
        let minutes = zone.unsigned_abs();
        Ok((sign, minutes / 60, minutes % 60))
    }

    /// The PDF date of the part basis: `D:YYYYMMDDHHmmSSOHH'mm'` with a trailing apostrophe (T31);
    /// zone 0 is `Z00'00'`. A missing zone is `conform.date`.
    pub fn pdf(&self) -> Result<Vec<u8>, Error> {
        let (sign, hours, minutes) = self.zone()?;
        let sign = if self.zone == Some(0) { 'Z' } else { sign };
        Ok(format!(
            "D:{:04}{:02}{:02}{:02}{:02}{:02}{sign}{hours:02}'{minutes:02}'",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
        .into_bytes())
    }

    /// The XMP date: `YYYY-MM-DDThh:mm:ss±hh:mm`, zone 0 is `Z` (T31). A missing zone is
    /// `conform.date`.
    pub fn xmp(&self) -> Result<String, Error> {
        let (sign, hours, minutes) = self.zone()?;
        let zone = if self.zone == Some(0) {
            "Z".to_string()
        } else {
            format!("{sign}{hours:02}:{minutes:02}")
        };
        Ok(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{zone}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        ))
    }
}

/// A value with an indirect reference — the value of the object.
fn resolve(doc: &Document, object: &Object) -> Result<Option<Body>, Error> {
    match object {
        Object::Ref(id) => Ok(doc.get(*id)?.map(|parsed| parsed.body.clone())),
        other => Ok(Some(Body::Object(other.clone()))),
    }
}

/// Dates of the file data: `/Info CreationDate`, `ModDate` and XMP `xmp:CreateDate`, `ModifyDate`,
/// `MetadataDate` (all occurrences in the top `rdf:Description`s). A value is present but is not a
/// date (not a string, does not parse, in XMP — not a simple value) — `conform.date`: the date
/// 'later than the data' does not rest on an incomplete list. `null` and a reference to a missing
/// object — no value (ISO 32000-2 §7.3.9).
fn data_dates(doc: &Document) -> Result<Vec<Date>, Error> {
    let mut dates = Vec::new();
    if let Some(info) = doc.info() {
        for key in ["CreationDate", "ModDate"] {
            let Some(value) = info.get(key.as_bytes()) else {
                continue;
            };
            match resolve(doc, value)? {
                None | Some(Body::Object(Object::Null)) => {}
                Some(Body::Object(Object::Str(bytes))) => {
                    let text = ifpdf_info::text(&bytes);
                    let date = Date::parse_pdf(text.as_bytes())
                        .map_err(|failure| error(format!("/Info {key}: {}", failure.message)))?;
                    dates.push(date);
                }
                Some(_) => return Err(error(format!("/Info {key}: not a string"))),
            }
        }
    }
    let Some(metadata) = doc.catalog().get(b"Metadata") else {
        return Ok(dates);
    };
    let Some(Body::Stream(stream)) = resolve(doc, metadata)? else {
        return Ok(dates);
    };
    let budget = ifpdf_xmp::XMP_BUDGET;
    let mut bytes = Vec::new();
    let decoded = doc.decode(&stream, budget, &mut Work::new(budget), |block| {
        bytes.extend_from_slice(block);
    })?;
    if decoded.image.is_some() {
        return Err(error("XMP is unreadable: image filter"));
    }
    let packet = ifpdf_xmp::parse(&bytes)
        .map_err(|failure| error(format!("XMP is unreadable: {}", failure.message)))?;
    for property in packet.properties() {
        let wanted = property.uri == XMP
            && matches!(
                property.name.as_str(),
                "CreateDate" | "ModifyDate" | "MetadataDate"
            );
        if !wanted {
            continue;
        }
        let ifpdf_xmp::Value::Text(text) = &property.value else {
            return Err(error(format!("xmp:{}: not a simple value", property.name)));
        };
        let date = Date::parse_xmp(text)
            .map_err(|failure| error(format!("xmp:{}: {}", property.name, failure.message)))?;
        dates.push(date);
    }
    Ok(dates)
}

/// The edit date by the decision of 2026-11-30: one second later than the latest data date, zone
/// UTC; a date without a zone is ordered as UTC, fractions of a second are dropped.
///
/// Refusals: there are no dates, a date exists but does not parse, the XMP packet does not parse or
/// the `/Metadata` stream has an image filter: `conform.date`; an object is unreadable or a stream
/// does not decompress (including over [`ifpdf_xmp::XMP_BUDGET`]): a core code (`pdf.*`).
pub fn after_data(doc: &Document) -> Result<Date, Error> {
    let latest = data_dates(doc)?
        .iter()
        .map(Date::seconds)
        .max()
        .ok_or_else(|| error("no data dates: the caller sets the edit date"))?;
    Date::from_seconds(latest.saturating_add(1))
}
