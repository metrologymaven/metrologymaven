//! ECO.APPS.LIST consumes the flat decision frontmatter written by tools/rfc.py.
//! The RFC tool owns the calendar and approvals. Here only the recorded result matters.

use std::fs::{self, Metadata, OpenOptions};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};

const IO: &str = "APPS-IO";
const MISSING: &str = "APPS-NO-RFC";
const STATUS: &str = "APPS-RFC-STATUS";
const PERIOD: &str = "APPS-RFC-PERIOD";
const MAX_FRONT: usize = 64 * 1024;

pub(super) fn valid_id(id: &str) -> bool {
    id.strip_prefix("D-")
        .or_else(|| id.strip_prefix("RFC-"))
        .is_some_and(|n| (3..=6).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

fn linked(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT includes junctions.
    }
    #[cfg(not(windows))]
    m.file_type().is_symlink()
}

fn find(records: &Path, id: &str) -> Result<PathBuf, &'static str> {
    let mut dir = PathBuf::new();
    for part in records.components() {
        dir.push(part);
        if !matches!(part, Component::Prefix(_)) {
            let m = fs::symlink_metadata(&dir).map_err(|_| IO)?;
            if linked(&m) || !m.is_dir() {
                return Err(IO);
            }
        }
    }
    // Count matches before opening any of them. A slugged record and an exact
    // filename for the same ID are ambiguous even if one is a dangling link.
    let mut found = None;
    for (i, item) in fs::read_dir(records).map_err(|_| IO)?.enumerate() {
        if i >= 100_000 {
            return Err(IO);
        }
        let item = item.map_err(|_| IO)?;
        let name = item.file_name();
        let suffix = name.as_encoded_bytes().strip_prefix(id.as_bytes()).and_then(|s| s.strip_suffix(b".md"));
        if suffix.is_some_and(|s| s.is_empty() || (s.starts_with(b"-") && s.len() > 1))
            && found.replace(item.path()).is_some()
        {
            return Err(MISSING);
        }
    }
    found.ok_or(MISSING)
}

pub(super) fn check(records: &Path, record_id: &str) -> Result<(), &'static str> {
    if !valid_id(record_id) {
        return Err(MISSING);
    }
    let path = find(records, record_id)?;
    let before = fs::symlink_metadata(&path).map_err(|_| IO)?;
    if linked(&before) || !before.is_file() {
        return Err(IO);
    }
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.read(true).open(path).map_err(|_| IO)?;
    let after = file.metadata().map_err(|_| IO)?;
    if linked(&after) || !after.is_file() {
        return Err(IO);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Err(IO);
        }
    }
    frontmatter(file, record_id)
}

fn frontmatter(source: impl Read, id: &str) -> Result<(), &'static str> {
    let mut reader = BufReader::new(source.take(MAX_FRONT as u64 + 1));
    let mut line = String::new();
    let mut total = 0;
    let (mut matched, mut accepted, mut long_enough) = (false, false, false);
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|_| IO)?;
        if n == 0 {
            return Err(STATUS);
        }
        total += n;
        if total > MAX_FRONT {
            return Err(IO);
        }
        let raw = line.strip_suffix("\r\n").or_else(|| line.strip_suffix('\n')).unwrap_or(&line);
        if raw.chars().any(|c| (c.is_control() && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}')) {
            return Err(STATUS);
        }
        if total == n {
            if raw.trim() != "---" {
                return Err(STATUS);
            }
            continue;
        }
        if raw.trim() == "---" {
            break;
        }
        if raw.trim().is_empty() || raw.trim_start().starts_with('#') {
            continue;
        }
        let (key, value) = raw.split_once(':').ok_or(STATUS)?;
        // ECO.COMM uses flat metadata and trims keys. An indented duplicate
        // must never override a top-level value in one reader but not the other.
        if key.is_empty() || key.starts_with(char::is_whitespace) {
            return Err(STATUS);
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        // Only top-level scalar fields count. Ambiguous repeated declarations fail closed.
        match key.trim_end() {
            "id" if matched || value != id => return Err(MISSING),
            "id" => matched = true,
            "status" if accepted || value != "accepted" => return Err(STATUS),
            "status" => accepted = true,
            "comment_period_days" => {
                // ECO.COMM.RFC records 1..=366 days as up to three decimal digits.
                if long_enough
                    || value.len() > 3
                    || !value.bytes().all(|b| b.is_ascii_digit())
                    || !matches!(value.parse::<u16>(), Ok(7..=366))
                {
                    return Err(PERIOD);
                }
                long_enough = true;
            }
            _ => {}
        }
    }
    if !matched {
        Err(MISSING)
    } else if !accepted {
        Err(STATUS)
    } else if !long_enough {
        Err(PERIOD)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_numeric_record_ids() {
        for id in ["D-004", "RFC-001", "D-123456"] {
            assert!(valid_id(id));
        }
        for id in ["", "D-1", "D-1234567", "RFC-../x", "D-001.md", "RFC-001/other", "D-123-extra"] {
            assert!(!valid_id(id));
        }
    }

    #[test]
    fn validates_only_the_bounded_header_even_for_a_large_non_utf8_body() {
        let mut doc = b"---\r\nid: D-004\r\nstatus: 'accepted'\r\ncomment_period_days: 7\r\n---\r\n".to_vec();
        doc.resize(MAX_FRONT * 2, 0xff);
        assert_eq!(frontmatter(&doc[..], "D-004"), Ok(()));
        assert_eq!(frontmatter(&doc[..], "D-005"), Err(MISSING));
        assert_eq!(frontmatter(&vec![b'a'; MAX_FRONT + 1][..], "D-004"), Err(IO));
    }

    #[test]
    fn ignores_body_claims_and_refuses_repeated_or_malformed_periods() {
        for period in ["3", "-7", "7.0", "7\ncomment_period_days: 10"] {
            let text = format!("---\nid: RFC-001\nstatus: accepted\ncomment_period_days: {period}\n---");
            assert_eq!(frontmatter(text.as_bytes(), "RFC-001"), Err(PERIOD));
        }
        let doc = b"---\nid: RFC-001\ncomment_period_days: 9\n---\nstatus: accepted\n";
        assert_eq!(frontmatter(&doc[..], "RFC-001"), Err(STATUS));
        let doc = b"---\nid: RFC-001\nstatus: accepted\n status: open\ncomment_period_days: 9\n---";
        assert_eq!(frontmatter(&doc[..], "RFC-001"), Err(STATUS));
    }
}
