//! The file name of an export when a person gives none, or gives one without its extension (spec node
//! `RPT.OUTPUT.META`, REQ-012 and REQ-013).
use crate::{ExportError, ExportName};

/// The extensions of the files that a report can become.
pub const EXTENSIONS: [&str; 4] = ["pdf", "html", "xlsx", "csv"];
/// Most bytes of a title that become a name.
const MAX_TITLE_BYTES: usize = 100;
/// The name of a report whose title has nothing that can stand in a file name.
const NO_TITLE: &str = "report";

/// `name` without `extension`, however that is written, if it ends with it.
fn stem<'a>(name: &'a str, extension: &str) -> Option<&'a str> {
    let (stem, end) = name.rsplit_once('.')?;
    end.eq_ignore_ascii_case(extension).then_some(stem)
}

/// The name that a person gave, without its extension. The extension of another format is refused: the file
/// would not be what its name says.
pub fn given<'a>(name: &'a str, extension: &str) -> Result<&'a str, ExportError> {
    if let Some(stem) = stem(name, extension) {
        return ExportName::parse(stem).map(|_| stem);
    }
    if EXTENSIONS.iter().any(|other| stem(name, other).is_some()) {
        return Err(ExportError::NameInvalid);
    }
    ExportName::parse(name).map(|_| name)
}

/// A file name without extension from the title of a report.
pub fn from_title(title: &str) -> String {
    let mut name = String::new();
    for c in title.chars() {
        let own = [c as u8];
        let part = match c {
            'ä' => "ae",
            'ö' => "oe",
            'ü' => "ue",
            'Ä' => "Ae",
            'Ö' => "Oe",
            'Ü' => "Ue",
            'ß' | 'ẞ' => "ss",
            c if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') => std::str::from_utf8(&own).unwrap_or("-"),
            _ if name.ends_with('-') => "",
            _ => "-",
        };
        if name.len() + part.len() > MAX_TITLE_BYTES {
            break;
        }
        name.push_str(part);
    }
    let name = name.trim_matches(['.', '-']);
    if ExportName::parse(name).is_ok() {
        name.to_owned()
    } else {
        NO_TITLE.to_owned()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_title_becomes_a_valid_name() {
        for (title, name) in [
            ("Housing", "Housing"),
            ("Gehäuse 7/2", "Gehaeuse-7-2"),
            ("Größe  –  ÜBER", "Groesse-UeBER"),
            ("Part no. 7_b", "Part-no.-7_b"),
            ("../../etc/passwd", "etc-passwd"),
            (" .hidden. ", "hidden"),
            ("v1.2", "v1.2"),
            ("CON", "report"),
            ("con.txt", "report"),
            ("部品", "report"),
            ("", "report"),
            ("a\u{0}\u{202e}b", "a-b"),
            ("a - b", "a-b"),
        ] {
            assert_eq!(from_title(title), name, "{title:?}");
        }
    }

    #[test]
    fn a_long_title_is_cut_and_leaves_room_for_every_ending() {
        for title in ["x".repeat(4096), "ä".repeat(2048), "ab ".repeat(900)] {
            let name = from_title(&title);
            assert!(!name.is_empty() && name.len() <= MAX_TITLE_BYTES && !name.ends_with('-'), "{name}");
            ExportName::parse(&format!("{name}-meta.json")).unwrap();
        }
    }

    #[test]
    fn a_given_name_loses_only_its_own_extension() {
        assert_eq!(given("a", "pdf"), Ok("a"));
        assert_eq!(given("a.PDF", "pdf"), Ok("a"));
        assert_eq!(given("a.pdf.pdf", "pdf"), Ok("a.pdf"));
        assert_eq!(given("v1.2", "pdf"), Ok("v1.2"));
        for bad in ["a.html", "a.CSV", ".pdf", "", "a b", "../a", "CON", "CON.pdf", "a/b", "a."] {
            assert_eq!(given(bad, "pdf"), Err(ExportError::NameInvalid), "{bad:?}");
        }
    }
}
