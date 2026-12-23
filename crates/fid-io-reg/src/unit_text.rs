//! A length unit that a file names in a comment or a title. Formats without a unit of their own often say
//! it there (`comment units mm`, `# units: inches`, `solid part units=mm`). It is never used by itself: it
//! only shows that the unit the caller gave may be the wrong one.
use fid_geo_frame::LengthUnit;

/// The most of a text that is looked at, in characters.
const MAX_TEXT: usize = 512;

fn unit(word: &str) -> Option<LengthUnit> {
    Some(match word {
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => LengthUnit::Mm,
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" | "zentimeter" => LengthUnit::Cm,
        "m" | "meter" | "meters" | "metre" | "metres" => LengthUnit::M,
        "um" | "µm" | "μm" | "micron" | "microns" | "micrometer" | "micrometers" | "micrometre" | "micrometres" => {
            LengthUnit::Um
        }
        "nm" | "nanometer" | "nanometers" | "nanometre" | "nanometres" => LengthUnit::Nm,
        "in" | "inch" | "inches" | "zoll" => LengthUnit::In,
        "ft" | "foot" | "feet" => LengthUnit::Ft,
        "thou" | "mil" | "mils" => LengthUnit::Thou,
        _ => return None,
    })
}

/// The unit that `text` names as that of its numbers: after the word `unit` or `units`, or in a form like
/// `coordinates in inches`. A unit that only stands somewhere, as in `plate 5 mm`, is not one.
pub(crate) fn named_unit(text: &str) -> Option<LengthUnit> {
    let start: String = text.chars().take(MAX_TEXT).collect::<String>().to_lowercase();
    let words: Vec<&str> = start.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let numbers = |w: &&str| {
        ["coordinate", "coordinates", "vertices", "vertex", "dimensions", "lengths", "length", "values", "points"]
            .contains(w)
    };
    words.iter().enumerate().find_map(|(i, word)| {
        let after = words.get(i + 1..).unwrap_or_default();
        if ["unit", "units", "einheit", "einheiten"].contains(word) {
            // `units are in mm`: the unit is after the small words, and `in` is one of them if a unit follows.
            let small = after.iter().take_while(|w| ["is", "are", "of", "length", "used", "all"].contains(w)).count();
            let rest = after.get(small..).unwrap_or_default();
            return match rest {
                ["in", next, ..] => unit(next).or(Some(LengthUnit::In)),
                [next, ..] => unit(next),
                [] => None,
            };
        }
        if numbers(word) {
            let rest = after.iter().position(|w| *w == "in").filter(|at| *at <= 2).and_then(|at| after.get(at + 1));
            return rest.and_then(|w| unit(w));
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_that_is_named_as_one_is_found() {
        for (text, found) in [
            ("units mm", Some(LengthUnit::Mm)),
            (" units: inches", Some(LengthUnit::In)),
            ("part units=MM", Some(LengthUnit::Mm)),
            ("Unit = Meter", Some(LengthUnit::M)),
            ("units in", Some(LengthUnit::In)),
            ("units are in millimeters", Some(LengthUnit::Mm)),
            ("length unit: µm", Some(LengthUnit::Um)),
            ("Einheit: Zoll", Some(LengthUnit::In)),
            ("all coordinates are in cm", Some(LengthUnit::Cm)),
            ("vertices in feet", Some(LengthUnit::Ft)),
            // Not a word about the numbers of the file.
            ("plate 5 mm", None),
            ("unit test", None),
            ("holding unit 7", None),
            ("made in Metre Works", None),
            ("community mm", None),
            ("units", None),
            ("", None),
        ] {
            assert_eq!(named_unit(text), found, "{text}");
        }
    }
}
