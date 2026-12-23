//! Combined DFQ (indexed K-lines, UTF-8). Unknown K-fields remain untrusted record evidence.
use super::*;
use crate::{
    csv::map::{DecimalMark, Delimiter, Dialect, Field, LineEnding},
    exchange::{self, Batch, Input},
    trans::model::SourceText,
};
/// The time of a reading. It is no field of `aqdef-kset@1`, so its lines also stay raw evidence like those of
/// every other field that the table does not have. What it means is not verified against a file of a vendor, so
/// it never stops an import: a time that belongs to no reading for certain is named in a warning.
const TIME: &str = "K0004";
/// Longest time text.
const MAX_TIME: usize = 64;
/// Times that a warning names.
const NAMED: usize = 5;

/// Why a time is given to no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Lost {
    /// Longer than [`MAX_TIME`] or empty, or with a key that is not that of one reading.
    Unusable,
    /// No reading has its number.
    NoReading,
    /// It has no number, although the readings have, or some of them.
    NoNumber,
    /// It has no number and does not stand directly after a reading.
    NotAfter,
    /// Several readings have its number.
    Repeated,
    /// It stands with another part than the reading of its number, and the parts count for themselves.
    OtherPart,
    /// Another time is stated for the same reading.
    Twice,
}

impl Lost {
    fn why(self) -> &'static str {
        match self {
            Lost::Unusable => "cannot be read as the time of a value",
            Lost::NoReading => "have the number of no value",
            Lost::NoNumber => {
                "do not fit the values, because only one of the two has numbers, or some of the values have none"
            }
            Lost::NotAfter => "have no number, and it is not clear whether each stands before or after its value",
            Lost::Repeated => "have a number that several values have",
            Lost::OtherPart => "stand with another part than the value of their number",
            Lost::Twice => "contradict another time of the same value",
        }
    }
}

/// A reading of a characteristic as the file writes it.
struct Place {
    characteristic: u32,
    /// Its number, or that of its place among those of the characteristic.
    occurrence: u32,
    numbered: bool,
    /// How many part numbers stand before it.
    part: u32,
}

/// The times of a file. Each one is given to its reading if that is certain, or named.
#[derive(Default)]
struct Times {
    /// Characteristic, 0 for all of them, number, how many part numbers and how many values stand before it, and
    /// time.
    numbered: Vec<(u32, u32, [usize; 2], String)>,
    /// Characteristic, how many of its readings stood before, and time.
    following: Vec<(u32, u32, String)>,
    lost: Vec<(Lost, u32, String)>,
}

impl Times {
    fn line(&mut self, line: &str, before: [usize; 2], repetitions: &BTreeMap<u32, u32>) {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let index: Option<Vec<u32>> = key.split('/').skip(1).map(|i| i.parse().ok()).collect();
        let usable = value.len() <= MAX_TIME && !value.trim().is_empty() && !value.contains(['\r', '\0']);
        match index.as_deref().filter(|_| usable) {
            Some([i, n]) => self.numbered.push((*i, *n, before, value.to_owned())),
            Some([i]) if *i > 0 => {
                self.following.push((*i, repetitions.get(i).copied().unwrap_or(0), value.to_owned()));
            }
            _ => self.lose(Lost::Unusable, index.and_then(|i| i.first().copied()).unwrap_or(0), key.to_owned()),
        }
    }

    fn lose(&mut self, why: Lost, characteristic: u32, key: String) {
        self.lost.push((why, characteristic, key.chars().take(MAX_TIME).collect()));
    }

    /// Gives each row its time where that is certain, and returns what to say about the others.
    fn place(mut self, rows: &mut [crate::trans::model::SourceRow], places: &[Place]) -> Vec<(&'static str, String)> {
        let mut own: BTreeMap<(u32, u32), u32> = BTreeMap::new();
        let mut of_all: BTreeMap<u32, Vec<&Place>> = BTreeMap::new();
        // How many readings a characteristic has, and whether all of them have a number.
        let mut kinds: BTreeMap<u32, (u32, bool)> = BTreeMap::new();
        for place in places {
            *own.entry((place.characteristic, place.occurrence)).or_default() += 1;
            of_all.entry(place.occurrence).or_default().push(place);
            let kind = kinds.entry(place.characteristic).or_insert((0, true));
            kind.0 = kind.0.saturating_add(1);
            kind.1 &= place.numbered;
        }
        let all_numbered = places.iter().all(|p| p.numbered);
        // A general time is one of a part: its number must stand for one part, and once in a characteristic.
        let general = |n: u32| {
            let of = of_all.get(&n)?;
            let one_part = of.windows(2).all(|w| matches!(w, [a, b] if a.part == b.part));
            Some(one_part && of.iter().all(|p| own.get(&(p.characteristic, n)) == Some(&1)))
        };

        // Where a part begins to count anew, a number is one of the part in whose block it stands. If it does so
        // for one characteristic, it does for the others, which may have lost a value.
        let mut highest: BTreeMap<u32, (u32, u32, u32)> = BTreeMap::new();
        let mut anew: BTreeSet<u32> = BTreeSet::new();
        for place in places {
            // The part, the highest number of the parts before it and that of its own.
            let (part, before, own) = highest.entry(place.characteristic).or_insert((place.part, 0, 0));
            if *part != place.part {
                (*part, *before, *own) = (place.part, (*before).max(*own), 0);
            }
            *own = (*own).max(place.occurrence);
            if *before > 0 && place.occurrence <= *before {
                anew.insert(place.characteristic);
            }
        }
        // Behind all values the times of all parts can stand together. A time in the block of another part than its
        // value may be that of a value that is not there.
        let last = |i: u32| places.iter().rposition(|p| i == 0 || p.characteristic == i).unwrap_or(0);
        let mut behind: BTreeMap<u32, bool> = BTreeMap::new();
        for (i, _, [_, values], _) in &self.numbered {
            *behind.entry(*i).or_insert(true) &= *values > last(*i);
        }
        let elsewhere = |i: u32, n: u32, part: usize| {
            let of = of_all.get(&n).map(Vec::as_slice).unwrap_or_default();
            (!anew.is_empty() || behind.get(&i) != Some(&true))
                && of.iter().any(|p| (i == 0 || p.characteristic == i) && p.part as usize != part)
        };

        let mut found: BTreeMap<(u32, u32), Vec<String>> = BTreeMap::new();
        for (i, n, [part, _], time) in std::mem::take(&mut self.numbered) {
            let (once, numbered) = if i == 0 {
                (general(n), all_numbered)
            } else {
                (own.get(&(i, n)).map(|count| *count == 1), kinds.get(&i).is_some_and(|k| k.1))
            };
            let why = match once {
                None => Some(Lost::NoReading),
                // The number of a value that has none is only its place, and that is another one if one is left out.
                Some(_) if !numbered => Some(Lost::NoNumber),
                Some(false) => Some(Lost::Repeated),
                Some(true) if elsewhere(i, n, part) => Some(Lost::OtherPart),
                Some(true) => None,
            };
            match why {
                Some(why) => self.lose(why, i, format!("{TIME}/{i}/{n}")),
                None => found.entry((i, n)).or_default().push(time),
            }
        }
        let mut following: BTreeMap<u32, Vec<(u32, String)>> = BTreeMap::new();
        for (i, after, time) in std::mem::take(&mut self.following) {
            following.entry(i).or_default().push((after, time));
        }
        for (i, times) in following {
            let readings = kinds.get(&i).copied();
            // Each stands behind another reading, and one behind the last. Without that one they could as well
            // stand in front of their readings, with the first of them missing.
            let ordered = times.windows(2).all(|w| matches!(w, [a, b] if a.0 < b.0))
                && times.first().is_some_and(|t| t.0 > 0)
                && times.last().map(|t| t.0) == readings.map(|r| r.0);
            let unnumbered = !places.iter().any(|p| p.characteristic == i && p.numbered);
            let why = match readings {
                None => Some(Lost::NoReading),
                Some(_) if !unnumbered => Some(Lost::NoNumber),
                Some(_) if !ordered => Some(Lost::NotAfter),
                Some(_) => None,
            };
            for (n, time) in times {
                match why {
                    Some(why) => self.lose(why, i, format!("{TIME}/{i}")),
                    None => found.entry((i, n)).or_default().push(time),
                }
            }
        }
        found.retain(|(i, n), times| {
            let same = times.windows(2).all(|w| matches!(w, [a, b] if a.trim() == b.trim()));
            if !same {
                let key: String = format!("{TIME}/{i}/{n}");
                self.lost.extend(times.iter().map(|_| (Lost::Twice, *i, key.clone())));
            }
            same
        });
        // Where a time of the characteristic itself is lost, the general one is not known to be right.
        let doubtful: BTreeSet<u32> = self.lost.iter().map(|(_, i, _)| *i).filter(|i| *i > 0).collect();
        for (row, place) in rows.iter_mut().zip(places) {
            let of = |i: u32| found.get(&(i, place.occurrence)).and_then(|t| t.first());
            match (of(place.characteristic), of(0)) {
                (Some(own), Some(general)) if own.trim() != general.trim() => {
                    let key = format!("{TIME}/{}/{}", place.characteristic, place.occurrence);
                    self.lost.push((Lost::Twice, place.characteristic, key));
                }
                (Some(own), _) => row.measured_at = Some(own.clone()),
                (None, general) if !doubtful.contains(&place.characteristic) => row.measured_at = general.cloned(),
                _ => {}
            }
        }
        let without: BTreeSet<u32> = self.lost.iter().map(|(_, i, _)| *i).collect();
        let mut missing = 0_usize;
        for (row, place) in rows.iter_mut().zip(places) {
            row.time_unplaced =
                row.measured_at.is_none() && (without.contains(&place.characteristic) || without.contains(&0));
            missing += usize::from(row.time_unplaced);
        }
        let mut reasons: BTreeMap<Lost, Vec<&str>> = BTreeMap::new();
        for (why, _, key) in &self.lost {
            reasons.entry(*why).or_default().push(key);
        }
        let mut warnings = Vec::new();
        for (why, keys) in reasons {
            let more = if keys.len() > NAMED { ", ..." } else { "" };
            let shown = keys.iter().take(NAMED).copied().collect::<Vec<_>>().join(", ");
            warnings.push(("time_unplaced", format!("{} times {} ({shown}{more})", keys.len(), why.why())));
        }
        if missing > 0 {
            let text = format!(
                "{missing} of {} values have no time, because it is not certain which one is theirs",
                rows.len()
            );
            warnings.push(("values_without_time", text));
        }
        warnings
    }
}
pub const COMMAND: &str = "import.results_aqdef@1";
/// Whether two statements say the same: 0.5 and 0.50 are one number.
fn same(a: &str, b: &str, decimal: bool) -> bool {
    let number = |s: &str| crate::trans::model::Decimal::parse(s).filter(|_| decimal);
    a == b || matches!((number(a), number(b)), (Some(a), Some(b)) if a.cmp_value(&b).is_eq())
}
pub fn import(bytes: &[u8], input: &Input<'_>) -> Result<Batch> {
    if bytes.len() > exchange::MAX_INPUT {
        return Err("limit_exceeded".into());
    }
    let table = kset::load(kset::TABLE)?;
    let mut raw = vec![];
    let mut fields: BTreeMap<u32, BTreeMap<Field, String>> = BTreeMap::new();
    let mut count = None;
    let mut part: Option<String> = None;
    let mut several_parts = false;
    let mut parts = 0_u32;
    let mut software = None;
    let mut rows = vec![];
    let mut read = vec![];
    let mut warnings = vec![];
    let mut normalized = 0;
    let mut times = Times::default();
    let mut places = vec![];
    let mut repetitions = BTreeMap::<u32, u32>::new();
    let data = crate::csv::map::decode_utf8(bytes).map_err(|_| "malformed")?;
    for (line, s) in data.lines().enumerate() {
        let malformed = || Error::malformed(line + 1, "dfq");
        let sound = s.len() <= exchange::LINE && !s.contains(['\r', '\0']);
        if s.strip_prefix(TIME).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', ' '])) {
            if sound {
                raw.push(SourceText::new(s));
            }
            times.line(s, [parts as usize, places.len()], &repetitions);
            continue;
        }
        if !sound {
            return Err(malformed());
        }
        let (key, value) = s.split_once(' ').ok_or_else(malformed)?;
        let mut pieces = key.split('/');
        let k = pieces.next().ok_or_else(malformed)?;
        if k.len() != 5 || !k.starts_with('K') || !k.bytes().skip(1).all(|b| b.is_ascii_digit()) {
            return Err(malformed());
        }
        let i = pieces.next().map(str::parse::<u32>).transpose().map_err(|_| malformed())?;
        let stage = pieces.next().map(str::parse::<u32>).transpose().map_err(|_| malformed())?;
        if pieces.next().is_some() {
            return Err(malformed());
        }
        let Some(row) = table.fields.get(k) else {
            raw.push(SourceText::new(s));
            warnings.push(("kfield_unmapped", k.into()));
            continue;
        };
        if value.len() > row.max {
            return Err(malformed());
        }
        let mut value = value.to_owned();
        if row.kind == "decimal" {
            let mark = if value.contains(',') { DecimalMark::Comma } else { DecimalMark::Point };
            let d = Dialect::new(Delimiter::Semicolon, mark, true, LineEnding::Crlf).map_err(|_| malformed())?;
            let v = d.to_point_decimal(&value).map_err(|_| malformed())?;
            normalized += usize::from(v != value);
            value = v;
        }
        if row.level == "part" {
            if i.is_some() || stage.is_some() {
                return Err(malformed());
            }
            match row.maps_to.as_str() {
                "count" => count = Some(value.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(malformed)?),
                "part_id" => {
                    several_parts |= part.as_ref().is_some_and(|before| *before != value);
                    parts = parts.saturating_add(1);
                    part = Some(value);
                }
                "source_software" => {
                    if let Some(src) = value.strip_prefix("source_software=") {
                        software = Some(src.split(" | ").next().unwrap_or("").to_string())
                    }
                }
                _ => {}
            }
            continue;
        }
        let i = i.filter(|i| *i != 0 && count.is_some_and(|n| *i <= n)).ok_or_else(malformed)?;
        let f = Field::parse(&row.maps_to).ok_or_else(malformed)?;
        let fields = fields.entry(i).or_default();
        if f == Field::Actual {
            let n = repetitions.entry(i).or_default();
            *n = n.checked_add(1).ok_or_else(malformed)?;
            let n = stage.unwrap_or(*n);
            places.push(Place { characteristic: i, occurrence: n, numbered: stage.is_some(), part: parts });
            read.push((value, part.clone(), u32::try_from(line + 1).ok()));
        } else if row.level == "char" {
            // Which of two statements about a characteristic holds is not guessed.
            if fields.get(&f).is_some_and(|before| !same(before, &value, row.kind == "decimal")) {
                return Err(Error::malformed(line + 1, format!("dfq: {key} was stated before with another value")));
            }
            fields.entry(f).or_insert(value);
        }
    }
    // Which part a value belongs to is only clear if every part stands before its values, or there is one.
    let unclear = several_parts && read.iter().any(|(_, part, _)| part.is_none());
    // What a file states about a characteristic can also come after its values.
    for (Place { characteristic: i, occurrence: n, .. }, (value, earlier_part, line)) in places.iter().zip(read) {
        let fields = fields.get(i).ok_or("malformed")?;
        let id = input.link(
            fields.get(&Field::CharacteristicId).map(String::as_str),
            fields.get(&Field::CharacteristicName).map(String::as_str),
        )?;
        let mut r = exchange::source_row(fields, id);
        r.value = Some(value);
        // The part can come after the values too, if the file has only one.
        r.part = if unclear { None } else { earlier_part.or_else(|| part.clone()) };
        r.source_occurrence = Some(*n);
        r.source_line = line;
        rows.push(r);
    }
    if count.map(|n| n as usize) != Some(fields.len()) || rows.is_empty() {
        return Err(Error::malformed(1, "K0100"));
    }
    if unclear {
        let text =
            "the file has several parts and values before the first of them; no value was given a part, because \
                    the file does not say whether a part stands before or after its values";
        warnings.push(("part_unclear", text.to_owned()));
    }
    warnings.extend(times.place(&mut rows, &places));
    let beside = crate::trans::model::BesideResults { raw, ..Default::default() };
    let mut batch =
        input.batch(bytes, "results_aqdef", software.as_deref(), &rows, beside, &exchange::UnitPlace::Read)?;
    batch.normalized = normalized;
    batch.warnings.splice(..0, warnings);
    Ok(batch)
}
