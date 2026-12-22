//! The results of a project as a list to read (VIZ.SHELL.DOCK.WINDOW): what was measured, what was
//! decided and why, and what to do next, with what needs attention on top. The whole table with every
//! column stands behind it. Nothing is computed or decided here: numbers come as texts from the
//! command, and a decision that this version does not know is no decision.
use crate::session::{lock, Session};
use crate::{names, DesktopError};
use fid_canon::CValue;
use fid_shell::{
    Args, DockArea, MessageId, PanelDecl, PanelId, PanelUi, ResultOutcome, UiNumber, UiStyleToken, UntrustedText,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const FINDINGS_PANEL_ID: &str = "viz.findings";
/// The results that the list shows at once; a button shows as many more.
const PAGE: usize = 200;

/// A text of the answer. One that is there and cannot be read is never taken for one that is missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    #[default]
    Missing,
    Unreadable,
    Text(String),
}
impl Field {
    /// The text, or the words for one that cannot be read. None when there is none.
    fn words(&self, ui: &PanelUi) -> Option<String> {
        match self {
            Field::Missing => None,
            Field::Unreadable => Some(say(ui, "unreadable", &Args::new()).as_str().to_string()),
            Field::Text(text) => Some(text.clone()),
        }
    }
}

/// Why this window does not take a decision for what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Doubt {
    Outdated,
    Unreadable,
    NoValue,
    NoDecision,
    UnknownDecision(String),
}

/// One result, in the words and numbers of the command that gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Finding {
    name: Field,
    id: Field,
    outcome: ResultOutcome,
    doubt: Option<Doubt>,
    unit: Field,
    value: Field,
    nominal: Field,
    lower: Field,
    upper: Field,
    uncertainty: Field,
    /// The uncertainty that was calculated, which can stand beside a declared one.
    calculated: Field,
    /// Whether a person declared the uncertainty; None when the answer does not say.
    declared: Option<bool>,
    reason: Field,
    next: Field,
    size_from: Field,
    /// Points that a person left out; None when their number cannot be read.
    left_out: Option<u64>,
    claimed: bool,
    provisional: bool,
}
impl Finding {
    /// Whether someone must look at it: everything but a result in tolerance that holds without a
    /// reservation.
    fn needs_attention(&self) -> bool {
        self.outcome != ResultOutcome::Conforms || self.claimed || self.provisional || self.left_out != Some(0)
    }
    /// The order of the list: outside, then without a decision, then out of date, then in tolerance,
    /// with a reservation first.
    fn rank(&self) -> u8 {
        match self.outcome {
            ResultOutcome::Nonconforms => 0,
            ResultOutcome::Indeterminate | ResultOutcome::NotDecidable => 1,
            ResultOutcome::Stale => 2,
            ResultOutcome::NotEvaluated => 3,
            ResultOutcome::Conforms if self.needs_attention() => 4,
            ResultOutcome::Conforms => 5,
        }
    }
}

/// What the window knows of the results.
#[derive(Debug, Clone, Default)]
enum Known {
    #[default]
    NotListed,
    /// An answer came and was no list of results.
    Unreadable,
    /// The project changed after they were listed.
    Changed,
    Listed(Vec<Finding>),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Findings {
    known: Known,
    everything: bool,
    /// How often more of them were asked for.
    more: usize,
}
impl Findings {
    /// The project is another one now, so what was decided about it may not hold.
    pub(crate) fn project_changed(&mut self) {
        if !matches!(self.known, Known::NotListed) {
            self.known = Known::Changed;
        }
    }
}

fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(o) => o.get(key).filter(|v| **v != CValue::Null),
        _ => None,
    }
}
fn string(v: &CValue, key: &str) -> Field {
    match member(v, key) {
        None => Field::Missing,
        Some(CValue::Str(s)) if s.trim().is_empty() => Field::Missing,
        Some(CValue::Str(s)) => Field::Text(s.clone()),
        Some(_) => Field::Unreadable,
    }
}
/// A finite decimal number, as the text it came in: nothing is rounded or written another way.
fn number(v: &CValue, key: &str) -> Field {
    let finite = |s: &str| {
        s.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) && s.parse::<f64>().is_ok_and(f64::is_finite)
    };
    match string(v, key) {
        Field::Text(s) if !finite(&s) => Field::Unreadable,
        other => other,
    }
}
/// A mark that warns. Only one that is missing or `false` is off: in another form it may still warn.
fn flag(v: &CValue, key: &str) -> bool {
    !matches!(member(v, key), None | Some(CValue::Bool(false)))
}
fn whole(v: Option<&CValue>) -> Option<u64> {
    match v {
        None => Some(0),
        Some(CValue::U64(n)) => Some(*n),
        Some(CValue::I64(n)) => u64::try_from(*n).ok(),
        // Every whole number up to 2^53 is exact.
        Some(CValue::Num(n)) if *n >= 0. && n.fract() == 0. && *n <= 9_007_199_254_740_992. => Some(*n as u64),
        Some(CValue::Str(n)) => n.parse().ok(),
        Some(_) => None,
    }
}

fn read_one(row: &CValue) -> Finding {
    let [value, nominal, lower, upper, uncertainty, calculated] =
        ["value", "nominal", "lower", "upper", "uncertainty", "uncertainty_calculated"].map(|key| number(row, key));
    let decision = string(row, "decision");
    let told = match &decision {
        Field::Text(d) => ResultOutcome::parse(d),
        _ => None,
    };
    let unreadable = !matches!(row, CValue::Obj(_))
        || [&value, &nominal, &lower, &upper, &uncertainty, &calculated, &decision].contains(&&Field::Unreadable);
    let (outcome, doubt) = match (told, decision) {
        // An old decision is none, whatever it was.
        _ if flag(row, "outdated") => (ResultOutcome::Stale, Some(Doubt::Outdated)),
        // Bad news stays bad news, also where a part of it is missing.
        (Some(outcome), _) if outcome != ResultOutcome::Conforms => (outcome, unreadable.then_some(Doubt::Unreadable)),
        _ if unreadable => (ResultOutcome::NotEvaluated, Some(Doubt::Unreadable)),
        (Some(_), _) if value == Field::Missing => (ResultOutcome::NotEvaluated, Some(Doubt::NoValue)),
        (Some(outcome), _) => (outcome, None),
        (None, Field::Text(d)) => (ResultOutcome::NotEvaluated, Some(Doubt::UnknownDecision(d))),
        (None, _) => (ResultOutcome::NotEvaluated, Some(Doubt::NoDecision)),
    };
    Finding {
        name: string(row, "characteristic"),
        id: string(row, "id"),
        outcome,
        doubt,
        unit: string(row, "unit"),
        value,
        nominal,
        lower,
        upper,
        uncertainty,
        calculated,
        declared: match string(row, "uncertainty_kind") {
            Field::Text(kind) if kind == "declared" => Some(true),
            Field::Text(kind) if kind == "calculated" => Some(false),
            _ => None,
        },
        reason: string(row, "reason"),
        next: string(row, "next_step"),
        size_from: string(row, "size_from"),
        left_out: whole(member(row, "left_out")),
        claimed: flag(row, "claimed"),
        provisional: flag(row, "provisional"),
    }
}

/// The results of an answer, those that need attention first and otherwise in its order.
fn read(answer: &CValue) -> Option<Vec<Finding>> {
    let Some(CValue::Arr(rows)) = member(answer, "results") else { return None };
    let mut all: Vec<_> = rows.iter().map(read_one).collect();
    all.sort_by_key(Finding::rank);
    Some(all)
}

fn count(n: usize) -> UiNumber {
    UiNumber::Count(i64::try_from(n).unwrap_or(i64::MAX))
}

pub(crate) fn panel(findings: Arc<Mutex<Findings>>) -> Result<PanelDecl, DesktopError> {
    let title = MessageId::parse("desktop.findings.title")?;
    let id = |id: &str| MessageId::parse(&format!("desktop.findings.{id}"));
    let (none, no_list, changed) = (id("none")?, id("no_list")?, id("changed")?);
    Ok(PanelDecl {
        id: PanelId::parse(FINDINGS_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title: title.clone(),
        default_area: DockArea::Bottom,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            let findings = lock(&findings);
            let (soft, ground) = (UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
            ui.heading("title", title.clone(), None);
            let warn = UiStyleToken::StatusStale;
            let all = match &findings.known {
                Known::NotListed => return ui.text("none", none.clone(), soft, ground),
                Known::Unreadable => return ui.text("no_list", no_list.clone(), warn, ground),
                Known::Changed => return ui.text("changed", changed.clone(), warn, ground),
                Known::Listed(all) if all.is_empty() => {
                    let line = say(ui, "empty", &Args::new());
                    return ui.text("empty", line, soft, ground);
                }
                Known::Listed(all) => all,
            };
            let open = all.iter().filter(|f| f.needs_attention()).count();
            let everything = findings.everything || open == 0;
            let filter = say(ui, "filter", &Args::new());
            ui.ax_group("filter", filter, "enabled", |ui| {
                for (id, n, on) in [("attention", open, !everything), ("all", all.len(), everything)] {
                    let label = say(ui, id, &Args::new().with_ui_number("count", count(n)));
                    let (ink, under) = if on {
                        (UiStyleToken::BrandOnAccent, UiStyleToken::BrandAccent)
                    } else {
                        (UiStyleToken::TextPrimary, ground)
                    };
                    let state = if on { "pressed" } else { "enabled" };
                    ui.ax_button_described(id, label, None, None, None, ink, under, state);
                }
            });
            let shown: Vec<_> = all.iter().filter(|f| everything || f.needs_attention()).collect();
            let most = PAGE.saturating_mul(findings.more.saturating_add(1));
            // Names that stand more than once tell nothing without the ID.
            let mut names = BTreeMap::<&Field, usize>::new();
            for f in all {
                *names.entry(&f.name).or_default() += 1;
            }
            let name = say(ui, "list", &Args::new());
            ui.ax_list("list", name, crate::paint::LINES, |ui| {
                for (i, finding) in shown.iter().take(most).enumerate() {
                    one(ui, i, finding, names.get(&finding.name).is_some_and(|n| *n > 1));
                }
                if shown.len() > most {
                    let args = Args::new().with_ui_number("count", count(shown.len() - most));
                    let line = say(ui, "more", &args);
                    ui.button("more", line, None, "enabled");
                }
            });
        }),
    })
}

fn say(ui: &PanelUi, id: &str, args: &Args) -> UntrustedText {
    UntrustedText::from_content(names::say(ui.ui_text(), &format!("desktop.findings.{id}"), args))
}

/// The name with the decision, the numbers, and then in words why and what next.
fn one(ui: &mut PanelUi, i: usize, f: &Finding, same_name: bool) {
    let (ink, soft, ground) = (UiStyleToken::TextPrimary, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
    let status = names::say(ui.ui_text(), f.outcome.message_key(), &Args::new());
    let colour = match f.outcome {
        ResultOutcome::Conforms => UiStyleToken::StatusConforms,
        ResultOutcome::Nonconforms => UiStyleToken::StatusNonconforms,
        ResultOutcome::Stale => UiStyleToken::StatusStale,
        _ => UiStyleToken::StatusIndeterminate,
    };
    let id = f.id.words(ui);
    let name = match (f.name.words(ui), &id) {
        (Some(name), Some(id)) if same_name => format!("{name} ({id})"),
        (Some(name), _) => name,
        (None, Some(id)) => id.clone(),
        (None, None) => say(ui, "no_name", &Args::new()).as_str().to_string(),
    };
    let name = UntrustedText::from_content(name);
    ui.ax_group(&format!("r{i}"), name.clone(), "result", |ui| {
        let status = UntrustedText::from_content(status);
        ui.ax_status_chip(&format!("r{i}_status"), f.outcome.glyph(), status, colour, ground, None, None);
        ui.text(&format!("r{i}_name"), name, ink, ground);
        for (id, on) in [("provisional", f.provisional), ("claimed", f.claimed)] {
            if on {
                let label = say(ui, id, &Args::new());
                ui.ax_status_chip(
                    &format!("r{i}_{id}"),
                    "[!]",
                    label,
                    UiStyleToken::StatusIndeterminate,
                    ground,
                    None,
                    None,
                );
            }
        }
    });
    let limits = match (f.lower.words(ui), f.upper.words(ui)) {
        (None, None) => say(ui, "no_limits", &Args::new()),
        (Some(l), None) => say(ui, "limit_lower", &Args::new().with_text("lower", l)),
        (None, Some(u)) => say(ui, "limit_upper", &Args::new().with_text("upper", u)),
        (Some(l), Some(u)) => say(ui, "limits", &Args::new().with_text("lower", l).with_text("upper", u)),
    };
    let unit = f.unit.words(ui).unwrap_or_default();
    let with_unit = |v: &str| if unit.is_empty() { v.to_string() } else { format!("{v} {unit}") };
    let args = |v: String| Args::new().with_text("u", with_unit(&v));
    // Whoever reads one that was not calculated must see what the calculation gives.
    let uncertainty = match (f.uncertainty.words(ui), f.declared, f.calculated.words(ui)) {
        (None, _, None) => say(ui, "no_u", &Args::new()),
        (None, _, Some(c)) => say(ui, "u", &args(c)),
        (Some(u), Some(false), None) => say(ui, "u", &args(u)),
        (Some(u), Some(false), Some(c)) if c == u => say(ui, "u", &args(u)),
        (Some(u), Some(true), Some(c)) => say(ui, "u_declared_and", &args(u).with_text("calculated", with_unit(&c))),
        (Some(u), Some(true), None) => say(ui, "u_declared", &args(u)),
        (Some(u), _, Some(c)) => say(ui, "u_unsaid_and", &args(u).with_text("calculated", with_unit(&c))),
        (Some(u), None, None) => say(ui, "u_unsaid", &args(u)),
    };
    let value = match f.value.words(ui) {
        Some(v) if unit.is_empty() => say(ui, "value_no_unit", &Args::new().with_text("value", v)),
        Some(v) => say(ui, "value", &Args::new().with_text("value", v).with_text("unit", &unit)),
        None => say(ui, "no_value", &Args::new()),
    };
    let mut parts = vec![value];
    if let Some(nominal) = f.nominal.words(ui) {
        parts.push(say(ui, "nominal", &Args::new().with_text("nominal", nominal)));
    }
    parts.extend([limits, uncertainty]);
    let numbers = parts.iter().map(|p| p.as_str().to_string()).collect::<Vec<_>>().join("; ");
    ui.text(&format!("r{i}_numbers"), UntrustedText::from_content(numbers), ink, ground);
    let (reason, next, size_from) = (f.reason.words(ui), f.next.words(ui), f.size_from.words(ui));
    let mut line = |id: &str, args: Args, colour| {
        let words = say(ui, id, &args);
        ui.text(&format!("r{i}_{id}"), words, colour, ground);
    };
    match &f.doubt {
        Some(Doubt::Outdated) => line("doubt_outdated", Args::new(), ink),
        Some(Doubt::Unreadable) => line("doubt_unreadable", Args::new(), ink),
        Some(Doubt::NoValue) => line("doubt_no_value", Args::new(), ink),
        Some(Doubt::NoDecision) => line("doubt_no_decision", Args::new(), ink),
        Some(Doubt::UnknownDecision(d)) => line("doubt_unknown", Args::new().with_text("decision", d), ink),
        None => {}
    }
    match reason {
        Some(reason) => line("reason", Args::new().with_text("reason", reason), ink),
        // A missing reason is a gap in the answer, and the person learns of it.
        None if f.doubt.is_none() && !matches!(f.outcome, ResultOutcome::Conforms | ResultOutcome::Nonconforms) => {
            line("no_reason", Args::new(), ink);
        }
        None => {}
    }
    if let Some(next) = next {
        line("next", Args::new().with_text("next", next), ink);
    }
    match f.left_out {
        Some(0) => {}
        Some(n) => {
            let n = count(usize::try_from(n).unwrap_or(usize::MAX));
            line("left_out", Args::new().with_ui_number("count", n), UiStyleToken::StatusStale);
        }
        None => line("left_out_unknown", Args::new(), UiStyleToken::StatusStale),
    }
    if let Some(from) = size_from {
        line("size_from", Args::new().with_text("from", from), soft);
    }
}

impl Session {
    /// Shows the results of an answer of `gdt.list_results@1`. Returns whether it was one.
    pub fn show_findings(&mut self, answer: &CValue) -> bool {
        let all = read(answer);
        let known = all.is_some();
        let mut findings = lock(&self.findings);
        findings.known = all.map_or(Known::Unreadable, Known::Listed);
        findings.more = 0;
        known
    }

    pub(crate) fn press_findings(&mut self, widget: &str) {
        let mut findings = lock(&self.findings);
        match widget {
            "more" => findings.more = findings.more.saturating_add(1),
            "all" | "attention" => {
                (findings.everything, findings.more) = (widget == "all", 0);
                drop(findings);
                // Another list begins at its top.
                self.scroll_panel(FINDINGS_PANEL_ID, [0., f32::MAX]);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_good_result_needs_a_value_a_known_decision_and_to_be_current() {
        let answer = br#"{"results":[
            {"characteristic":"good","value":"1","decision":"CONFORMS","new_field":7},
            {"characteristic":"old","value":"1","decision":"CONFORMS","outdated":true},
            {"characteristic":"old in words","value":"1","decision":"CONFORMS","outdated":"true"},
            {"characteristic":"old by elements","value":"1","decision":"CONFORMS","outdated":["a"]},
            {"characteristic":"empty","decision":"CONFORMS"},
            {"characteristic":"dash","value":"-","decision":"CONFORMS"},
            {"characteristic":"no number","value":"NaN","decision":"CONFORMS"},
            {"characteristic":"number","value":1,"decision":"CONFORMS"},
            {"characteristic":"odd limit","value":"1","lower":"0","upper":2,"decision":"CONFORMS"},
            {"characteristic":"claimed","value":"1","decision":"CONFORMS","claimed":"yes"},
            {"characteristic":"points","value":"1","decision":"CONFORMS","left_out":"3"},
            {"characteristic":"points unread","value":"1","decision":"CONFORMS","left_out":["a"]},
            {"characteristic":"bad gauge","decision":"NONCONFORMS"},
            {"characteristic":"bad unread","value":9,"decision":"NONCONFORMS"},
            {"characteristic":"strange","value":"1","decision":"PROBABLY"},
            {"characteristic":"open","value":"1","decision":"NOT_DECIDABLE"},
            {"characteristic":"bad","value":"9","decision":"NONCONFORMS"}]}"#;
        let text = |f: &Field| if let Field::Text(t) = f { t.clone() } else { String::new() };
        let all = read(&fid_canon::parse(answer).unwrap()).unwrap();
        let seen: Vec<_> = all.iter().map(|f| (text(&f.name), f.outcome.as_str())).collect();
        let expected = [
            ("bad gauge", "NONCONFORMS"),
            ("bad unread", "NONCONFORMS"),
            ("bad", "NONCONFORMS"),
            ("open", "NOT_DECIDABLE"),
            ("old", "STALE"),
            ("old in words", "STALE"),
            ("old by elements", "STALE"),
            ("empty", "NOT_EVALUATED"),
            ("dash", "NOT_EVALUATED"),
            ("no number", "NOT_EVALUATED"),
            ("number", "NOT_EVALUATED"),
            ("odd limit", "NOT_EVALUATED"),
            ("strange", "NOT_EVALUATED"),
            ("claimed", "CONFORMS"),
            ("points", "CONFORMS"),
            ("points unread", "CONFORMS"),
            ("good", "CONFORMS"),
        ];
        assert_eq!(seen, expected.map(|(name, outcome)| (name.to_string(), outcome)));
        assert_eq!(all.iter().filter(|f| f.needs_attention()).count(), all.len() - 1);
        let of = |name: &str| all.iter().find(|f| text(&f.name) == name).unwrap();
        assert_eq!((of("points").left_out, of("points unread").left_out), (Some(3), None));
        assert_eq!(whole(Some(&CValue::U64(3))), Some(3));
        assert_eq!(of("odd limit").upper, Field::Unreadable);
        assert_eq!(of("strange").doubt, Some(Doubt::UnknownDecision("PROBABLY".into())));
        assert!(read(&CValue::Null).is_none());
    }
}
