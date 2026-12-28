//! The trace is the input contract for both generators. Check it before aggregating.
use super::parse;
use fid_canon::{to_canonical_bytes, CValue};
use fid_types::{CommandId, Digest};
use std::collections::{BTreeMap, BTreeSet};

type Fields = BTreeMap<String, CValue>;
pub(super) struct Trace {
    pub revision: String,
    pub manifest_sha256: String,
    pub tests_sha256: String,
    pub seeds: Vec<Seed>,
}

pub(super) struct Seed {
    pub id: String,
    pub file: String,
    pub area: String,
    pub state: String,
    pub reason: Option<String>,
    pub leaves: Vec<String>,
    pub commands: Vec<String>,
}

pub(super) fn digest(data: &[u8]) -> String {
    fid_canon::digest_bytes(data).to_string()
}

pub(super) fn valid_revision(s: &str) -> bool {
    s.len() <= 128
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

pub(super) fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub(super) fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

// Counts fit exactly within the bounded JSON input. CValue's explicit U64
// variant is a quoted wire string, whereas these reports use JSON integers.
pub(super) fn number(n: usize) -> CValue {
    CValue::Num(n as _)
}

pub(super) fn percent(live: usize, total: usize) -> usize {
    (100 * (live as u64)).checked_div(total as u64).unwrap_or(0) as usize
}

pub(super) fn cell(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\\' | '|' | '*' | '_' | '[' | ']' | '\x60' => {
                out.push('\\');
                out.push(c);
            }
            '\n' | '\r' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn string<'a>(m: &'a Fields, k: &str) -> Result<&'a str, String> {
    match m.get(k) {
        Some(CValue::Str(s)) if !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control) => Ok(s),
        _ => Err(format!("missing or invalid {k}")),
    }
}

pub(super) fn hash<'a>(m: &'a Fields, k: &str) -> Result<&'a str, String> {
    let s = string(m, k)?;
    Digest::parse(s).map_err(|_| format!("invalid {k}"))?;
    Ok(s)
}

fn list(m: &Fields, k: &str) -> Result<Vec<String>, String> {
    let Some(CValue::Arr(items)) = m.get(k) else { return Err(format!("invalid {k}")) };
    let mut out = BTreeSet::new();
    for item in items {
        let CValue::Str(s) = item else { return Err(format!("invalid {k} value")) };
        if s.is_empty() || s.len() > 256 || s.chars().any(char::is_control) || !out.insert(s.clone()) {
            return Err(format!("invalid or duplicate {k} entry"));
        }
    }
    Ok(out.into_iter().collect())
}

impl Seed {
    fn value(&self) -> CValue {
        let mut fields = Fields::new();
        for (k, s) in [("id", &self.id), ("file", &self.file), ("area", &self.area), ("state", &self.state)] {
            fields.insert(k.into(), text(s));
        }
        if let Some(reason) = &self.reason {
            fields.insert("reason".into(), text(reason));
        }
        for (k, items) in [("commands", &self.commands), ("leaves", &self.leaves)] {
            fields.insert(k.into(), CValue::Arr(items.iter().map(|s| text(s)).collect()));
        }
        CValue::Obj(fields)
    }

    fn from_row(row: &Fields) -> Result<Self, String> {
        let id = string(row, "id")?;
        let area = string(row, "area")?;
        let mut parts = id.split('.');
        if id.split('.').any(str::is_empty)
            || area != parts.by_ref().take(2).collect::<Vec<_>>().join(".")
            || parts.next().is_none()
        {
            return Err("invalid seed id or area".into());
        }
        let state = string(row, "state")?;
        let reason = match (state, row.get("reason")) {
            ("live" | "out-of-scope", None) => None,
            ("not-live", Some(CValue::Str(code)))
                if matches!(code.as_str(), "NO-LEAF" | "NO-COMMAND" | "AC-MISSING" | "AC-FAIL") =>
            {
                Some(code.clone())
            }
            _ => return Err("invalid state or reason".into()),
        };
        let commands = list(row, "commands")?;
        if commands.iter().any(|id| CommandId::parse(id).is_err()) {
            return Err("invalid command ID".into());
        }
        let leaves = list(row, "leaves")?;
        // Contradictory evidence can silently move an undeclared gap out of
        // an app's scope by disabling the fallback for commandless rows.
        let valid = match (state, reason.as_deref()) {
            ("out-of-scope", _) => commands.is_empty() || !leaves.is_empty(),
            (_, Some("NO-LEAF")) => leaves.is_empty() && commands.is_empty(),
            (_, Some("NO-COMMAND")) => !leaves.is_empty(),
            _ => !leaves.is_empty() && !commands.is_empty(),
        };
        if !valid {
            return Err(format!("inconsistent trace evidence for {id}"));
        }
        Ok(Self {
            id: id.into(),
            file: string(row, "file")?.into(),
            area: area.into(),
            state: state.into(),
            reason,
            leaves,
            commands,
        })
    }
}

impl Trace {
    pub fn bytes(&self, limit: usize) -> Result<Vec<u8>, String> {
        let inputs = obj([
            ("revision", text(&self.revision)),
            ("manifest_sha256", text(&self.manifest_sha256)),
            ("tests_sha256", text(&self.tests_sha256)),
        ]);
        // Keep canonical key order and encode one row at a time. Reserve room
        // for the closing delimiters and LF, also counted by the decoder.
        let mut bytes = b"{\"inputs\":".to_vec();
        bytes.extend(to_canonical_bytes(&inputs).map_err(|e| e.to_string())?);
        bytes.extend_from_slice(b",\"seeds\":[");
        let end = b"]}\n";
        let limit = limit.min(fid_canon::MAX_INPUT_BYTES).checked_sub(end.len()).ok_or("trace too large")?;
        for (i, seed) in self.seeds.iter().enumerate() {
            let row = to_canonical_bytes(&seed.value()).map_err(|e| e.to_string())?;
            if bytes.len() + usize::from(i != 0) + row.len() > limit {
                return Err("trace too large".into());
            }
            if i != 0 {
                bytes.push(b',');
            }
            bytes.extend_from_slice(&row);
        }
        bytes.extend_from_slice(end);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let CValue::Obj(doc) = parse(bytes).map_err(|e| e.to_string())? else {
            return Err("expected trace object".into());
        };
        let Some(CValue::Obj(inputs)) = doc.get("inputs") else { return Err("missing inputs".into()) };
        let revision = string(inputs, "revision")?;
        if !valid_revision(revision) {
            return Err("invalid revision".into());
        }
        let Some(CValue::Arr(rows)) = doc.get("seeds") else { return Err("missing seeds".into()) };
        if rows.is_empty() {
            return Err("no seed rows".into());
        }
        let mut seeds = BTreeMap::new();
        for v in rows {
            let CValue::Obj(row) = v else { return Err("invalid seed".into()) };
            let seed = Seed::from_row(row)?;
            if seeds.insert(seed.id.clone(), seed).is_some() {
                return Err("duplicate seed".into());
            }
        }
        Ok(Self {
            revision: revision.into(),
            manifest_sha256: hash(inputs, "manifest_sha256")?.into(),
            tests_sha256: hash(inputs, "tests_sha256")?.into(),
            seeds: seeds.into_values().collect(),
        })
    }
}
