//! Taking over a folder of result files (RPT.CATALOG.IMPORT.BATCH, D-115), as far as it needs no file: the
//! order of the files, which of them are already in, and what to run next. The composition reads the files.

use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::cmp::Ordering;
use std::collections::BTreeMap;

pub const COMMAND: &str = "stats.import_history@1";
/// More files than this in one folder are refused.
pub const MAX_FILES: usize = 10_000;

/// The definition of [`COMMAND`].
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![CommandDef::from_json(include_bytes!("batch.json"))?])
}

/// Names in the order in which people read them: numbers by their value (`part2` before `part10`), letters
/// without regard to case. Folders are compared one by one. Different names are never equal.
pub fn by_name(a: &str, b: &str) -> Ordering {
    let mut left = a.split('/');
    let mut right = b.split('/');
    loop {
        match (left.next(), right.next()) {
            (Some(x), Some(y)) => match segment(x, y) {
                Ordering::Equal => {}
                other => return other,
            },
            (None, None) => return a.cmp(b),
            (x, y) => return x.is_some().cmp(&y.is_some()),
        }
    }
}

fn segment(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) else {
            return a.len().cmp(&b.len());
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let (m, rest_a) = number(a);
            let (n, rest_b) = number(b);
            match m.len().cmp(&n.len()).then_with(|| m.cmp(n)) {
                Ordering::Equal => (a, b) = (rest_a, rest_b),
                other => return other,
            }
        } else {
            match x.to_lowercase().cmp(y.to_lowercase()) {
                Ordering::Equal => {
                    a = a.get(x.len_utf8()..).unwrap_or_default();
                    b = b.get(y.len_utf8()..).unwrap_or_default();
                }
                other => return other,
            }
        }
    }
}

/// The digits in front without leading zeros, and the rest.
fn number(s: &str) -> (&str, &str) {
    let end = s.bytes().take_while(u8::is_ascii_digit).count();
    let (digits, rest) = s.split_at_checked(end).unwrap_or((s, ""));
    (digits.trim_start_matches('0'), rest)
}

/// What the project has already: the place of the first file with a content, and the last content of a place.
#[derive(Debug, Default)]
pub struct Known {
    content: BTreeMap<Digest, First>,
    places: BTreeMap<String, Digest>,
}

/// The first file with some content: its place, and the stage that has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct First {
    pub place: String,
    pub stage: String,
}

/// What becomes of a file, before it is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    New,
    /// The same content came from this place.
    Duplicate(First),
    /// Other content came from the same place.
    Changed,
}

impl Known {
    /// A file that is in the project.
    pub fn add(&mut self, place: &str, content: Digest, stage: &str) {
        self.content.entry(content).or_insert_with(|| First { place: place.to_owned(), stage: stage.to_owned() });
        self.places.insert(place.to_owned(), content);
    }

    /// Whether a file came in from this place, with whatever content.
    pub fn has_place(&self, place: &str) -> bool {
        self.places.contains_key(place)
    }

    pub fn standing(&self, place: &str, content: &Digest) -> Standing {
        if let Some(first) = self.content.get(content) {
            Standing::Duplicate(first.clone())
        } else if self.places.contains_key(place) {
            Standing::Changed
        } else {
            Standing::New
        }
    }
}

/// The command line that continues with these parameters, as `sh` and PowerShell both take it. `None` if a
/// value cannot be written for both.
pub fn command_line(params: &[(String, String)]) -> Option<String> {
    call_line("stats import-history", params)
}

/// A call of `command`, such as `import results-csv`, with these parameters.
pub fn call_line(command: &str, params: &[(String, String)]) -> Option<String> {
    let mut line = format!("fid {command}");
    for (name, value) in params {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_.:/".contains(c);
        line.push_str(&format!(" --{} ", name.replace('_', "-")));
        if !value.is_empty() && value.chars().all(plain) {
            line.push_str(value);
        } else if !value.contains(['"', '$', '`', '\\', '!', '\u{201c}', '\u{201d}', '\u{201e}'])
            && !value.chars().any(char::is_control)
        {
            line.push_str(&format!("\"{value}\""));
        } else {
            return None;
        }
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(place: &str) -> First {
        First { place: place.into(), stage: "S".into() }
    }

    #[test]
    fn numbers_in_names_count_as_numbers() {
        let ordered = [
            "2023/part10.csv",
            "2024/a.csv",
            "2024/part2.csv",
            "2024/Part02b.csv",
            "2024/part10/x.csv",
            "2024/part10.csv",
            "part1.csv",
            "part99999999999999999999999.csv",
            "part100000000000000000000000.csv",
            "Teil 3.csv",
            "\u{e4}.csv",
        ];
        for (i, a) in ordered.iter().enumerate() {
            for (j, b) in ordered.iter().enumerate() {
                assert_eq!(by_name(a, b), i.cmp(&j), "{a} {b}");
            }
        }
        assert_ne!(by_name("a01", "a1"), Ordering::Equal);
        assert_ne!(by_name("A", "a"), Ordering::Equal);
    }

    #[test]
    fn a_file_is_new_a_duplicate_or_changed() {
        let [one, two, three] = [1, 2, 3].map(|n| Digest::from_bytes([n; 32]));
        let mut known = Known::default();
        known.add("in/a.csv", one, "S");
        known.add("in/b.csv", two, "S");
        assert_eq!(known.standing("in/c.csv", &three), Standing::New);
        assert_eq!(known.standing("in/a.csv", &one), Standing::Duplicate(first("in/a.csv")));
        assert_eq!(known.standing("in/copy.csv", &one), Standing::Duplicate(first("in/a.csv")));
        assert_eq!(known.standing("in/a.csv", &three), Standing::Changed);
        // The content of another file under this name is in the project, so nothing is missing.
        assert_eq!(known.standing("in/a.csv", &two), Standing::Duplicate(first("in/b.csv")));
    }

    #[test]
    fn the_next_command_can_be_typed_or_is_not_given() {
        let line = |value: &str| command_line(&[("source_software".into(), value.into())]);
        assert_eq!(line("CMM").as_deref(), Some("fid stats import-history --source-software CMM"));
        assert_eq!(line("CMM 7").as_deref(), Some("fid stats import-history --source-software \"CMM 7\""));
        assert_eq!(line("a$b"), None);
        assert_eq!(line("a\nb"), None);
    }
}
