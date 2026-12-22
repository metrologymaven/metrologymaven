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

/// The times of a file. Each one is given to its reading, or named.
#[derive(Default)]
struct Times {
    /// By characteristic, 0 for all of them, and occurrence.
    placed: BTreeMap<(u32, u32), String>,
    /// Two times for one reading.
    twice: BTreeSet<(u32, u32)>,
    /// Those without a number, by the reading that they follow.
    unnumbered: BTreeSet<(u32, u32)>,
    /// Characteristics whose times without a number do not follow their readings, so that none can be placed.
    unclear: BTreeSet<u32>,
    unplaced: Vec<String>,
    /// Characteristics with a time that is not used, 0 for all.
    lost: BTreeSet<u32>,
}

impl Times {
    fn line(&mut self, line: &str, repetitions: &BTreeMap<u32, u32>) {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let index: Option<Vec<u32>> = key.split('/').skip(1).map(|i| i.parse().ok()).collect();
        let at = match index.as_deref() {
            Some([i, n]) => Some((*i, *n)),
            // It follows its reading, in a file that numbers neither.
            Some([i]) if *i > 0 => match repetitions.get(i).map(|n| (*i, *n)) {
                Some(at) if !self.placed.contains_key(&at) => {
                    self.unnumbered.insert(at);
                    Some(at)
                }
                _ => {
                    self.unclear.insert(*i);
                    None
                }
            },
            _ => None,
        };
        let usable = value.len() <= MAX_TIME && !value.trim().is_empty();
        match at.filter(|_| usable) {
            Some(at) => {
                if self.placed.get(&at).is_some_and(|other| other != value) {
                    self.twice.insert(at);
                    self.lose(at.0, key);
                } else {
                    self.placed.insert(at, value.to_owned());
                }
            }
            None => self.lose(index.and_then(|i| i.first().copied()).unwrap_or(0), key),
        }
    }

    fn lose(&mut self, characteristic: u32, key: &str) {
        self.lost.insert(characteristic);
        self.unplaced.push(key.chars().take(MAX_TIME).collect());
    }

    /// Gives each row its time, and returns the keys of the times that belong to no row for certain.
    fn place(mut self, rows: &mut [crate::trans::model::SourceRow], places: &[(u32, u32)]) -> Vec<String> {
        for (at, time) in std::mem::take(&mut self.placed) {
            let unclear = self.unnumbered.contains(&at) && self.unclear.contains(&at.0);
            if unclear || self.twice.contains(&at) {
                self.lose(at.0, &format!("{TIME}/{}/{}", at.0, at.1));
            } else {
                self.placed.insert(at, time);
            }
        }
        let mut used = BTreeSet::new();
        for (row, (i, n)) in rows.iter_mut().zip(places) {
            let found = [(*i, *n), (0, *n)].into_iter().find_map(|at| Some((at, self.placed.get(&at)?)));
            if let Some((at, time)) = found {
                row.measured_at = Some(time.clone());
                used.insert(at);
            }
        }
        let unused: Vec<_> = self.placed.keys().copied().filter(|at| !used.contains(at)).collect();
        for (i, n) in unused {
            self.lose(i, &format!("{TIME}/{i}/{n}"));
        }
        for (row, (i, _)) in rows.iter_mut().zip(places) {
            row.time_unplaced = row.measured_at.is_none() && (self.lost.contains(i) || self.lost.contains(&0));
        }
        self.unplaced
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
        if s.len() > exchange::LINE || s.contains(['\r', '\0']) {
            return Err(malformed());
        }
        if s.strip_prefix(TIME).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', ' '])) {
            raw.push(SourceText::new(s));
            times.line(s, &repetitions);
            continue;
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
            places.push((i, n));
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
    for ((i, n), (value, earlier_part, line)) in places.iter().zip(read) {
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
    warnings.extend(times.place(&mut rows, &places).into_iter().map(|key| ("time_unplaced", key)));
    let mut batch = input.batch(bytes, "results_aqdef", software.as_deref(), &rows, raw, &exchange::UnitPlace::Read)?;
    batch.normalized = normalized;
    batch.warnings.splice(..0, warnings);
    Ok(batch)
}
