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
pub const COMMAND: &str = "import.results_aqdef@1";
pub fn import(bytes: &[u8], input: &Input<'_>) -> Result<Batch> {
    if bytes.len() > exchange::MAX_INPUT {
        return Err("limit_exceeded".into());
    }
    let table = kset::load(kset::TABLE)?;
    let mut raw = vec![];
    let mut fields: BTreeMap<u32, BTreeMap<Field, String>> = BTreeMap::new();
    let mut count = None;
    let mut part = None;
    let mut software = None;
    let mut rows = vec![];
    let mut warnings = vec![];
    let mut normalized = 0;
    // By characteristic, 0 for all of them, and occurrence.
    let mut times = BTreeMap::<(u32, u32), String>::new();
    let mut places = vec![];
    // Characteristics whose times without a number do not follow their readings, so that none can be placed.
    let mut unclear = BTreeSet::new();
    let mut unnumbered = BTreeSet::new();
    let mut unplaced = vec![];
    let mut repetitions = BTreeMap::<u32, u32>::new();
    let data = crate::csv::map::decode_utf8(bytes).map_err(|_| "malformed")?;
    for (line, s) in data.lines().enumerate() {
        let malformed = || Error::malformed(line + 1, "dfq");
        if s.len() > exchange::LINE || s.contains(['\r', '\0']) {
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
            if k == TIME {
                let at = match (i, stage) {
                    (Some(i), Some(n)) => Some((i, n)),
                    // It follows its reading, in a file that numbers neither.
                    (Some(i), None) => match repetitions.get(&i) {
                        Some(n) if !times.contains_key(&(i, *n)) => {
                            unnumbered.insert((i, *n));
                            Some((i, *n))
                        }
                        _ => {
                            unclear.insert(i);
                            None
                        }
                    },
                    _ => None,
                };
                match at {
                    Some(at) if value.len() <= MAX_TIME && !value.trim().is_empty() && !times.contains_key(&at) => {
                        times.insert(at, value.into());
                    }
                    _ => unplaced.push(key.to_owned()),
                }
                continue;
            }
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
                "part_id" => part = Some(value),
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
            let id = input.link(
                fields.get(&Field::CharacteristicId).map(String::as_str),
                fields.get(&Field::CharacteristicName).map(String::as_str),
            )?;
            let n = repetitions.entry(i).or_default();
            *n = n.checked_add(1).ok_or_else(malformed)?;
            let mut r = exchange::source_row(fields, id);
            r.value = Some(value);
            r.part = part.clone();
            let n = stage.unwrap_or(*n);
            r.source_occurrence = Some(n);
            places.push((i, n));
            rows.push(r)
        } else if row.level == "char" {
            fields.insert(f, value);
        }
    }
    if count.map(|n| n as usize) != Some(fields.len()) || rows.is_empty() {
        return Err(Error::malformed(1, "K0100"));
    }
    let mut used = BTreeSet::new();
    times.retain(|at, _| {
        let clear = !(unnumbered.contains(at) && unclear.contains(&at.0));
        if !clear {
            unplaced.push(format!("{TIME}/{}", at.0));
        }
        clear
    });
    for (row, (i, n)) in rows.iter_mut().zip(places) {
        let found = [(i, n), (0, n)].into_iter().find_map(|at| Some((at, times.get(&at)?)));
        if let Some((at, time)) = found {
            row.measured_at = Some(time.clone());
            used.insert(at);
        }
    }
    unplaced.extend(times.keys().filter(|at| !used.contains(at)).map(|(i, n)| format!("{TIME}/{i}/{n}")));
    warnings.extend(unplaced.into_iter().map(|key| ("time_unplaced", key)));
    let mut batch = input.batch(bytes, "results_aqdef", software.as_deref(), &rows, raw)?;
    batch.normalized = normalized;
    batch.warnings = warnings;
    Ok(batch)
}
