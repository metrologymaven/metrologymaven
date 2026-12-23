//! Whether the value of a result can be compared with its limits, as they stand in the texts of its source. What is said
//! of them at the import goes first; where nothing is said, the one rule of `fid_types::kinds` judges the numbers. The
//! import, the reports, the exports, the statistics and the catalog ask here, also for results of an earlier version.

use super::Decimal;
use fid_canon::CValue;
use fid_types::kinds::{compare, Kinds, Mismatch};

/// What the limits of a result are, as far as it is known without its numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LimitsAre {
    /// A person says that value and limits are sizes. Numbers that show something else still count.
    Sizes,
    /// The file states deviations from the nominal, and the import has added them to it.
    Deviations,
    /// The name of the characteristic is that of a form or a position, whose nominal is 0.
    Form,
    /// The format of the file defines them as limits. Numbers that show something else still count.
    Format,
}

impl LimitsAre {
    pub fn as_str(self) -> &'static str {
        match self {
            LimitsAre::Sizes => "sizes",
            LimitsAre::Deviations => "deviations",
            LimitsAre::Form => "form",
            LimitsAre::Format => "format",
        }
    }

    pub fn parse(text: &str) -> Option<LimitsAre> {
        [LimitsAre::Sizes, LimitsAre::Deviations, LimitsAre::Form, LimitsAre::Format]
            .into_iter()
            .find(|l| l.as_str() == text)
    }

    /// What a person can say: `sizes` or `deviations`.
    pub fn said(text: &str) -> Option<LimitsAre> {
        LimitsAre::parse(text).filter(|l| matches!(l, LimitsAre::Sizes | LimitsAre::Deviations))
    }
}

/// The numbers of one result, as text.
#[derive(Debug, Clone, Copy, Default)]
pub struct Numbers<'a> {
    pub value: &'a str,
    pub nominal: Option<&'a str>,
    pub lower: Option<&'a str>,
    pub upper: Option<&'a str>,
    pub limits_are: Option<LimitsAre>,
    /// The import calculated the value from the nominal and a deviation of the file, so it is a size.
    pub value_calculated: bool,
}

/// What the numbers are, for a sentence about one value.
pub fn words(why: Mismatch) -> &'static str {
    match why {
        Mismatch::LimitsAreDeviations => "the limits look like deviations from the nominal, the value is a size",
        Mismatch::ValueIsDeviation => "the value looks like a deviation from the nominal, the limits are sizes",
        Mismatch::Unclear => "nothing shows whether the numbers are sizes or deviations",
    }
}

/// Whether value and limits can be compared. A limit that is no number is not judged.
pub fn judge(numbers: Numbers<'_>) -> Kinds {
    // The texts that the importers take are the ones that are read here.
    let number = |text: &str| Decimal::parse(text).and_then(|_| text.trim().parse::<f64>().ok());
    let optional = |text: Option<&str>| text.and_then(number);
    let Some(value) = number(numbers.value) else { return Kinds::Same };
    let [nominal, lower, upper] = [numbers.nominal, numbers.lower, numbers.upper].map(optional);
    let found = compare(value, nominal, lower, upper);
    match (numbers.limits_are, found) {
        // One of the two is known, so only the other one can be the wrong kind.
        (Some(LimitsAre::Deviations), Kinds::Different(Mismatch::ValueIsDeviation)) if !numbers.value_calculated => {
            found
        }
        (Some(LimitsAre::Deviations), _) => Kinds::Same,
        (_, Kinds::Different(Mismatch::ValueIsDeviation)) if numbers.value_calculated => Kinds::Same,
        // A flatness of 300.001 is a size.
        (Some(LimitsAre::Form), Kinds::Different(Mismatch::LimitsAreDeviations)) => found,
        (Some(LimitsAre::Form), _) => match compare(value, Some(0.0), lower, upper) {
            Kinds::Unsaid => Kinds::Same,
            beside_zero => beside_zero,
        },
        // What is said stands for a nominal that is missing, and not against what the numbers show: 100 for 300 with -0.01
        // fits no reading. Programs write deviations as limits against their format, so that stays unconfirmed.
        (Some(LimitsAre::Format), Kinds::Different(Mismatch::Unclear)) if nominal.is_none() => Kinds::Unsaid,
        (Some(LimitsAre::Sizes), Kinds::Different(Mismatch::Unclear)) if nominal.is_none() => Kinds::Same,
        (Some(LimitsAre::Sizes), Kinds::Unsaid) => Kinds::Same,
        _ => found,
    }
}

/// Why the value is not compared, if it is not.
pub fn mismatch(numbers: Numbers<'_>) -> Option<Mismatch> {
    match judge(numbers) {
        Kinds::Different(why) => Some(why),
        _ => None,
    }
}

/// [`judge`] for a stored result (`transcribed-result@1`), whatever an earlier version made of it.
pub fn stored(result: &CValue) -> Kinds {
    let text = |of: &str, key: &str| match result {
        CValue::Obj(o) => match o.get(of)? {
            CValue::Obj(o) => match o.get(key)? {
                CValue::Str(s) => Some(s.as_str()),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    let reported = |key| text("as_reported", key);
    judge(Numbers {
        value: text("value", "text").unwrap_or_default(),
        nominal: reported("nominal"),
        lower: reported("lower_limit"),
        upper: reported("upper_limit"),
        limits_are: reported("limits_are").and_then(LimitsAre::parse),
        value_calculated: reported("value_deviation").is_some(),
    })
}

/// [`mismatch`] for a stored result.
pub fn stored_mismatch(result: &CValue) -> Option<Mismatch> {
    match stored(result) {
        Kinds::Different(why) => Some(why),
        _ => None,
    }
}

/// The outcome of a stored result as this version has it. An earlier one let a value conform whose unit nobody knows, or
/// that cannot be compared with its limits.
pub fn stored_outcome(result: &CValue) -> Option<&str> {
    let member = |of: &str, key: &str| match result {
        CValue::Obj(o) => match o.get(of)? {
            CValue::Obj(o) => match o.get(key)? {
                CValue::Str(s) => Some(s.as_str()),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    let outcome = member("decision", "outcome")?;
    let known = member("value", "unit").is_none_or(crate::csv::units::is_known_unit);
    Some(if outcome == "CONFORMS" && (!known || stored_mismatch(result).is_some()) { "NOT_DECIDABLE" } else { outcome })
}

/// The names of `found`, each once with its number, and how many there are.
fn named(found: &[&str]) -> String {
    const NAMED: usize = 5;
    let mut names: Vec<(&str, usize)> = Vec::new();
    for name in found {
        let full = names.len() > NAMED;
        match names.iter_mut().find(|(known, _)| known == name) {
            Some((_, n)) => *n += 1,
            None if full => {}
            None => names.push((name, 1)),
        }
    }
    let some = names.iter().take(NAMED);
    let some = some.map(|(name, n)| if *n > 1 { format!("{name} ({n})") } else { (*name).to_owned() });
    let more = if names.len() > NAMED { ", ..." } else { "" };
    format!("{}{more}", some.collect::<Vec<_>>().join(", "))
}

/// What the answer to an import says of how the limits were taken. `table`: a person says which column is what.
pub(crate) fn warnings(rows: &[super::SourceRow], table: bool) -> Vec<(&'static str, String)> {
    let name = |row: &super::SourceRow| {
        let name = row.measurand.as_deref().filter(|n| !n.trim().is_empty()).or(row.characteristic.as_deref());
        name.unwrap_or_default().trim().chars().take(40).collect::<String>()
    };
    let (mut apart, mut unsaid, mut forms) = (Vec::new(), Vec::new(), Vec::new());
    for row in rows {
        match judge(row.numbers()) {
            Kinds::Different(why) => apart.push((name(row), why)),
            Kinds::Unsaid => unsaid.push(name(row)),
            Kinds::Same if row.limits_are == Some(LimitsAre::Form) => forms.push(name(row)),
            Kinds::Same => {}
        }
    }
    let results = |n: usize| if n == 1 { "1 result is".to_owned() } else { format!("{n} results are") };
    let all = |names: &[String]| named(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let mut said = Vec::new();
    if let Some((first, why)) = apart.first() {
        let what = if table {
            "If the limits are deviations, or the values, import the table again with its nominals and those columns as \
             lower_deviation and upper_deviation, or deviation. If all are sizes and the file has no nominals, say so with \
             limits_are=sizes in the reading or \"limits_are\": \"sizes\" in the map. Undo this import first"
        } else {
            "Look into the file, and compare them by hand"
        };
        let names: Vec<String> = apart.iter().map(|(name, _)| name.clone()).collect();
        said.push((
            "limits_not_comparable",
            format!(
                "{} not compared with the limits of the file: {}. For {first}, {}. They are neither inside nor outside, and no \
                 statistics use them. {what}",
                results(apart.len()),
                all(&names),
                words(*why)
            ),
        ));
    }
    if !unsaid.is_empty() {
        said.push((
            "limits_not_confirmed",
            format!(
                "{} compared with limits as they stand, and nothing in the file confirms that these are of the kind of \
                 the values, sizes or deviations: {}",
                results(unsaid.len()),
                all(&unsaid)
            ),
        ));
    }
    if !forms.is_empty() {
        let n = results(forms.len());
        said.push(("read_as_form", format!("{n} taken for a form with the nominal 0, by the name: {}", all(&forms))));
    }
    said
}

/// The names of forms and positions, in English, German, French, Spanish and Italian.
const FORMS: &str = "flatness|straightness|roundness|circularity|cylindricity|true position|positional tolerance|\
    concentricity|coaxiality|symmetry|parallelism|perpendicularity|squareness|angularity|runout|run out|circular runout|\
    total runout|line profile|surface profile|profile of a line|profile of a surface|ebenheit|geradheit|rundheit|\
    kreisform|zylinderform|zylindrizit\u{e4}t|positionstoleranz|konzentrizit\u{e4}t|koaxialit\u{e4}t|symmetrie|\
    parallelit\u{e4}t|rechtwinkligkeit|rundlauf|planlauf|gesamtlauf|linienform|fl\u{e4}chenform|plan\u{e9}it\u{e9}|\
    rectitude|circularit\u{e9}|cylindricit\u{e9}|concentricit\u{e9}|coaxialit\u{e9}|parall\u{e9}lisme|perpendicularit\u{e9}|\
    battement|planitud|rectitud|redondez|cilindricidad|concentricidad|coaxialidad|paralelismo|perpendicularidad|\
    planarit\u{e0}|rettilineit\u{e0}|circolarit\u{e0}|cilindricit\u{e0}|concentricit\u{e0}|coassialit\u{e0}|parallelismo|\
    perpendicolarit\u{e0}|oscillazione";

/// Whether the name of a characteristic says that it is a form or a position with a zone from 0 on, such as `Flatness A`
/// or `CIR1 roundness`. `Position X` is a coordinate.
pub(crate) fn is_form(name: &str) -> bool {
    let words: Vec<String> = name
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    // What names a size or a coordinate beside it leaves it open.
    const OTHER: &str =
        "x|y|z|r|d|dia|diameter|durchmesser|radius|length|width|height|depth|distance|angle|l\u{e4}nge|\
        breite|h\u{f6}he|tiefe|abstand|winkel|axis|achse|coordinate|koordinate";
    if words.iter().any(|w| OTHER.split('|').any(|o| o == w)) {
        return false;
    }
    let text = format!(" {} ", words.join(" "));
    FORMS.split('|').any(|form| text.contains(&format!(" {form} ")))
}

impl super::SourceRow {
    /// Takes the row for a form if its name says so and its numbers can be those of one: a zone from 0 on, and no nominal
    /// but the zone itself or the size of the feature.
    pub(crate) fn into_form(mut self) -> super::SourceRow {
        let number = |t: &Option<String>| t.as_deref().and_then(|t| t.trim().parse::<f64>().ok());
        let (nominal, lower, upper) = (number(&self.nominal), number(&self.lower_limit), number(&self.upper_limit));
        let named = [&self.measurand, &self.characteristic].into_iter().flatten().any(|name| is_form(name));
        // Beside a nominal of its own size a limit is that of a size.
        let zone = nominal.is_none_or(|n| n == 0.0 || Some(n) == upper || upper.is_some_and(|u| u <= n / 10.0));
        // No zone is wider than 10 mm, and no angle is one.
        let widest = match self.unit.as_deref().map(str::trim) {
            Some("mm") | None => 10.0,
            Some("um" | "\u{b5}m" | "\u{3bc}m") => 10_000.0,
            Some("in" | "inch" | "\"") => 0.4,
            Some("cm") => 1.0,
            Some("m") => 0.01,
            Some(_) => 0.0,
        };
        let zone = zone && upper.is_some_and(|u| u <= widest) && number(&self.value).is_some_and(|v| v >= 0.0);
        if named
            && self.limits_are.is_none()
            && upper.is_some_and(|u| u > 0.0)
            && lower.is_none_or(|l| l == 0.0)
            && zone
        {
            self.limits_are = Some(LimitsAre::Form);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_goes_before_the_rule() {
        use Mismatch::{LimitsAreDeviations, Unclear, ValueIsDeviation};
        let judged = |value, nominal, lower, upper, limits_are, value_calculated| {
            mismatch(Numbers { value, nominal, lower, upper, limits_are, value_calculated })
        };
        let three = Some("300");
        assert_eq!(judged("299.5", three, Some("-0.01"), None, None, false), Some(LimitsAreDeviations));
        assert_eq!(judged("+0.5", three, None, Some("300.01"), None, false), Some(ValueIsDeviation));
        assert_eq!(judged("300.001", three, Some("299.99"), Some("300.01"), None, false), None);
        // A limit that is no number is told elsewhere.
        assert_eq!(judged("300.001", three, Some("none"), None, None, false), None);
        let (sizes, form) = (Some(LimitsAre::Sizes), Some(LimitsAre::Form));
        let (deviations, format) = (Some(LimitsAre::Deviations), Some(LimitsAre::Format));
        assert_eq!(judged("9.5", None, Some("9"), None, None, false), Some(Unclear));
        assert_eq!(judged("9.5", None, Some("9"), None, sizes, false), None);
        assert_eq!(judged("9.5", None, Some("9"), None, format, false), None);
        assert_eq!(judged("299.5", three, Some("-0.01"), None, sizes, false), Some(LimitsAreDeviations));
        assert_eq!(judged("300.001", three, None, Some("0.02"), form, false), Some(LimitsAreDeviations));
        assert_eq!(judged("299.5", three, Some("-0.01"), None, format, false), Some(LimitsAreDeviations));
        assert_eq!(judged("100", three, Some("-0.01"), None, format, false), Some(Unclear));
        assert_eq!(judged("299.5", Some("0"), Some("-0.01"), None, format, false), Some(Unclear));
        assert_eq!(judged("0.01", None, None, Some("0.02"), None, false), Some(Unclear));
        assert_eq!(judged("0.01", None, None, Some("0.02"), form, false), None);
        assert_eq!(judged("0.005", Some("0.1"), None, Some("0.1"), form, false), None);
        // Of a thin wall, 0.5 less 0.3 is a size, as nothing in the numbers shows.
        assert_eq!(judged("0.5", Some("0.5"), Some("0.2"), None, None, false), Some(LimitsAreDeviations));
        assert_eq!(judged("0.5", Some("0.5"), Some("0.2"), None, deviations, false), None);
        assert_eq!(judged("0.005", three, None, Some("300.01"), deviations, false), Some(ValueIsDeviation));
        assert_eq!(judged("0.05", Some("1"), Some("0.9"), Some("1.1"), deviations, true), None);
        assert_eq!(judged("0.05", Some("1"), Some("0.9"), Some("1.1"), None, true), None);
    }

    #[test]
    fn a_form_is_known_by_its_name_and_its_numbers() {
        for name in ["Flatness", "Flatness A", "CIR1_Roundness", "True position 3", "Ebenheit", "Plan\u{e9}it\u{e9} 2"]
        {
            assert!(is_form(name), "{name}");
        }
        for name in [
            "Position 5",
            "Neigung 1",
            "Position X",
            "Bore",
            "Flatnesses",
            "Composition",
            "Profile height",
            "Diameter position",
            "",
        ] {
            assert!(!is_form(name), "{name}");
        }
        let taken = |nominal: Option<&str>, lower: Option<&str>, upper: Option<&str>| {
            let own = |t: Option<&str>| t.map(str::to_owned);
            let row = super::super::SourceRow {
                measurand: own(Some("Flatness")),
                nominal: own(nominal),
                lower_limit: own(lower),
                upper_limit: own(upper),
                value: own(Some("0.01")),
                ..Default::default()
            };
            row.into_form().limits_are == Some(LimitsAre::Form)
        };
        assert!(taken(None, None, Some("0.02")) && taken(Some("0"), Some("0"), Some("0.02")));
        assert!(taken(Some("0.02"), None, Some("0.02")) && taken(Some("300"), None, Some("0.02")));
        assert!(!taken(Some("300"), None, Some("300.01")) && !taken(None, Some("-0.01"), Some("0.01")));
        assert!(!taken(None, Some("0.01"), None) && !taken(None, None, Some("300.01")));
    }

    /// The side and the outcome that an earlier version stored are not asked.
    #[test]
    fn a_stored_size_is_not_compared_with_deviations() {
        let judged = |value: &str, unit: &str, reported: &str, outcome: &str| {
            let text = format!(
                r#"{{"value":{{"text":"{value}","unit":"{unit}"}},"side":"INSIDE","decision":{{"outcome":"{outcome}"}},"as_reported":{{{reported}}}}}"#
            );
            let result = fid_canon::parse(text.as_bytes()).unwrap_or(CValue::Null);
            (stored_mismatch(&result), stored_outcome(&result).unwrap_or_default().to_owned())
        };
        let left = |why| (Some(why), "NOT_DECIDABLE".to_owned());
        let conforms = (None, "CONFORMS".to_owned());
        let deviations = r#""nominal":"300","lower_limit":"-0.01","upper_limit":null"#;
        assert_eq!(judged("299.5", "mm", deviations, "CONFORMS"), left(Mismatch::LimitsAreDeviations));
        assert_eq!(judged("299.5", "mm", deviations, "NONCONFORMS").1, "NONCONFORMS");
        assert_eq!(judged("0.004", "mm", deviations, "CONFORMS"), conforms);
        let limits = r#""nominal":"300","lower_limit":null,"upper_limit":"300.01""#;
        assert_eq!(judged("0.5", "mm", limits, "CONFORMS"), left(Mismatch::ValueIsDeviation));
        assert_eq!(judged("300", "mm", limits, "CONFORMS"), conforms);
        assert_eq!(judged("300", "Hundertstel", limits, "CONFORMS"), (None, "NOT_DECIDABLE".to_owned()));
        let one = r#""lower_limit":null,"upper_limit":"300.01""#;
        assert_eq!(judged("0.5", "mm", one, "CONFORMS"), left(Mismatch::Unclear));
        assert_eq!(judged("0.5", "mm", &format!(r#"{one},"limits_are":"sizes""#), "CONFORMS"), conforms);
        let thin = r#""nominal":"1","lower_limit":"0.9","upper_limit":"1.1""#;
        assert_eq!(judged("0.05", "mm", &format!(r#"{thin},"value_deviation":"-0.95""#), "FAIL").0, None);
    }
}
