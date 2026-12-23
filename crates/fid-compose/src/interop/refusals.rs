//! What a person reads when a file cannot be read: one sentence on what is wrong with it and what to do.
//! The reason of the reader and the place in the file follow in brackets.
use fid_io_reg::env::import::size_text;
use fid_io_reg::env::import::ImportError;
use fid_io_reg::{IoError, LimitKind};

const AGAIN: &str = "Export the file again, or export it in another format";

/// What a reason of a reader means. A reason that is not in the list has no more to say than that the file
/// breaks the rules of its format.
fn meaning(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "invalid_float" | "invalid_ascii_scalar" | "not_a_number" | "expected_number" => {
            "something else stands where a number should be. A number is written with a decimal point, as in 1.5, \
             and not with a comma. Set the export to decimal points"
        }
        "non_finite_coordinate" | "non_finite_vertex" | "scaled_value_not_finite" => {
            "a coordinate is no finite number. Take out the points that have no value, then export the file again"
        }
        "index_out_of_range" | "face_index_out_of_range" | "vertex_missing" | "zero_index" | "face_index_error" => {
            "a triangle names a point that is not in the file. The file is damaged or was not written completely. \
             Export it again"
        }
        "negative_index" | "invalid_index" | "non_integer_index" => {
            "a triangle names its points with something that is no number of a point. Export the file again"
        }
        "stl_size_mismatch" => {
            "it is neither a text file nor as long as the number of triangles in it says. It may be damaged, or \
             be no STL file. Export it again"
        }
        "stl_trailing_bytes" | "ply_trailing_bytes" | "ply_extra_tokens" | "trailing_bytes" => {
            "more follows after the last element that the file names. It was changed after it was written, or its \
             count is wrong. Export it again"
        }
        "no_points" => "there is no point in the file. Check that the right thing was exported",
        "too_few_columns" => {
            "a row has fewer columns than the others or than the mapping names. Leave such rows out with \
             `skip_bad_rows`, or export the table again"
        }
        "line_too_long" => "a line is far too long for this format. The file is damaged or is something else",
        "invalid_utf8" | "not_utf8" => "a line is no text. Save the file as UTF-8, or export it again",
        "vertex_missing_xyz" | "missing_vertex_element" => {
            "the points have no x, y and z. Export the file again with its points"
        }
        "expected_solid" | "expected_ply_magic" | "signature" | "not_part21" => {
            "it does not begin as a file of this format does. It may be damaged, or be of another format"
        }
        "file_length" => {
            "the file is not as long as it says. It was cut off when it was saved or copied. Copy or export it again"
        }
        "laz_chunk_table" | "laz_record" | "checksum" => "a part of the compressed data is damaged. Export it again",
        _ => return None,
    })
}

/// `reason at place`, or the text of a reader without its code in front.
fn malformed(reason: Option<&str>, given: &str) -> String {
    let what = reason.and_then(meaning);
    match what {
        Some(what) => format!("malformed: {what} ({given})"),
        // The reader has said it in words.
        None if given.contains(' ') && !given.contains("reason: ") && reason.is_none() => format!("malformed: {given}"),
        None if given.is_empty() => format!("malformed: the file breaks the rules of its format. {AGAIN}"),
        None => format!("malformed: the file breaks the rules of its format. {AGAIN} ({given})"),
    }
}

fn cut_off(at: Option<String>) -> String {
    if at.as_deref().is_some_and(|at| at == "byte 0" || at.starts_with("byte 0 ")) {
        return "truncated_file: the file is empty. Export or copy it again".into();
    }
    let at = at.map(|at| format!(" at {at}")).unwrap_or_default();
    format!(
        "truncated_file: the file ends{at}, before its data is complete. It was cut off when it was saved or copied. \
         Copy or export it again"
    )
}

/// A file that is too large, with its size when that is known, the limit, and what to do.
fn too_large(limit: LimitKind, value: u64, file: Option<u64>) -> String {
    let of = file.map(|n| format!(" of {}", size_text(n))).unwrap_or_default();
    let less = "Export it with fewer points or triangles, or in several parts";
    let what = match limit {
        LimitKind::Bytes => format!("a file{of} is too large: an import reads at most {}. {less}", size_text(value)),
        LimitKind::Alloc => {
            format!("the file{of} takes too much memory: an import uses at most {}. {less}", size_text(value))
        }
        LimitKind::Elements => {
            format!("the file{of} holds too much: an import reads at most {value} points, triangles or parts. {less}")
        }
        LimitKind::Wall => format!(
            "the file{of} takes too long: an import ends after {} s. Try it when the computer has less to do, or \
             export the file with fewer points or triangles",
            value / 1000
        ),
        LimitKind::Depth => format!(
            "the file{of} has parts within parts, more than the {value} levels that an import reads. It may be \
             damaged. {AGAIN}"
        ),
    };
    format!("limit_exceeded: {what}")
}

/// The text of a refused import. It begins with the code.
pub(crate) fn text(e: &ImportError, file: Option<u64>) -> String {
    let (code, plain) = (e.code(), e.to_string());
    match e {
        ImportError::Io(IoError::LimitExceeded { limit, value, .. })
        | ImportError::Reader(IoError::LimitExceeded { limit, value, .. }) => too_large(*limit, *value, file),
        ImportError::Io(IoError::TruncatedFile { at }) | ImportError::Reader(IoError::TruncatedFile { at }) => {
            cut_off(Some(at.to_string()))
        }
        ImportError::Io(IoError::Malformed { at, reason }) | ImportError::Reader(IoError::Malformed { at, reason }) => {
            // The refusal of a setting is a sentence of its own.
            if reason.contains(' ') {
                format!("malformed: {reason}")
            } else {
                malformed(Some(reason), &format!("{reason} at {at}"))
            }
        }
        ImportError::Diagnostic { code: "truncated_file", at, .. } => cut_off(at.map(|at| at.to_string())),
        ImportError::Diagnostic { code: "checksum_mismatch", at, .. } => format!(
            "checksum_mismatch: a part of the file is damaged{}. Copy it again, or export it again",
            at.map(|at| format!(" at {at}")).unwrap_or_default()
        ),
        ImportError::Diagnostic { code: "malformed", at, details } => {
            let details: Vec<String> = details.iter().map(|d| d.text().as_display().to_string()).collect();
            // `reason: x`, `header field x` or `#12: x` names it, and so does a word that stands alone.
            let reason = details.iter().find_map(|d| d.strip_prefix("reason: ")).or_else(|| {
                let one = details.first()?;
                let one = one.rsplit(": ").next().unwrap_or(one);
                Some(one.trim_start_matches("header ").trim_start_matches("field ")).filter(|r| !r.contains(' '))
            });
            let mut given = details.join("; ");
            given = given.strip_prefix("malformed: ").unwrap_or(&given).to_string();
            if let Some(at) = at {
                given = format!("{given} at {at}");
            }
            malformed(reason, given.trim())
        }
        // Some texts begin with the code, others are a sentence.
        _ if plain.starts_with(code) => plain,
        _ => format!("{code}: {plain}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_io_reg::{Position, ReportText, UntrustedText};

    #[test]
    fn a_refusal_says_what_to_do_and_its_code_once() {
        let at = Position::byte(664);
        let bad = |reason| ImportError::Reader(IoError::Malformed { at, reason });
        let said = |details: &[&str]| ImportError::Diagnostic {
            code: "malformed",
            at: None,
            details: details.iter().map(|d| ReportText::new(&UntrustedText::new(d))).collect(),
        };
        for (e, begins, holds) in [
            (ImportError::Reader(IoError::TruncatedFile { at }), "truncated_file: ", "byte 664, before"),
            (bad("invalid_float"), "malformed: ", "decimal point"),
            (bad("never_heard_of"), "malformed: ", "Export the file again"),
            (bad("columns: names such as x,y,z"), "malformed: columns", "names such as"),
            (said(&["scan: 2", "reason: no_points"]), "malformed: there is no point", "scan: 2"),
            (said(&["object 3 holds itself. Repair it"]), "malformed: object 3", "Repair it"),
            (said(&["malformed: field signature"]), "malformed: it does not begin", "(field signature)"),
            (said(&["header field file_length"]), "malformed: the file is not as long", "file_length"),
            (said(&["not_part21"]), "malformed: it does not begin", "(not_part21)"),
            (said(&["#12: odd_thing"]), "malformed: the file breaks", "(#12: odd_thing)"),
            (said(&[]), "malformed: ", "Export the file again"),
        ] {
            let text = text(&e, None);
            assert!(text.starts_with(begins) && text.contains(holds), "{text}");
            assert_eq!(text.matches(e.code()).count(), 1, "{text}");
        }
        for (limit, value, says) in [
            (LimitKind::Bytes, 64 << 30, "at most 68.7 GB"),
            (LimitKind::Alloc, 8 << 30, "at most 8.5 GB"),
            (LimitKind::Elements, 100_000, "at most 100000 points"),
            (LimitKind::Wall, 600_000, "ends after 600 s"),
            (LimitKind::Depth, 64, "the 64 levels"),
        ] {
            let e = ImportError::Reader(IoError::LimitExceeded { limit, value, at });
            let text = super::text(&e, Some(71_200_000_000));
            assert!(text.contains("of 71.2 GB ") && text.contains(says) && text.contains("xport"), "{text}");
        }
    }
}
