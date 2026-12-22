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
use std::sync::{Arc, Mutex};

pub const FINDINGS_PANEL_ID: &str = "viz.findings";
/// The results that the list holds; the table has all of them.
const MAX_SHOWN: usize = 200;

/// One result, in the words and numbers of the command that gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Finding {
    name: String,
    outcome: ResultOutcome,
    unit: String,
    value: Option<String>,
    nominal: Option<String>,
    lower: Option<String>,
    upper: Option<String>,
    uncertainty: Option<String>,
    /// The uncertainty that was calculated, where another one was declared.
    calculated: Option<String>,
    declared: bool,
    reason: Option<String>,
    next: Option<String>,
    size_from: Option<String>,
    /// Points that a person left out.
    left_out: u64,
    claimed: bool,
    provisional: bool,
}
impl Finding {
    /// Whether someone must look at it: everything but a result in tolerance that still holds.
    fn needs_attention(&self) -> bool {
        self.outcome != ResultOutcome::Conforms
    }
    /// The order of the list: outside, then without a decision, then out of date, then the rest.
    fn rank(&self) -> u8 {
        match self.outcome {
            ResultOutcome::Nonconforms => 0,
            ResultOutcome::Indeterminate | ResultOutcome::NotDecidable => 1,
            ResultOutcome::Stale => 2,
            ResultOutcome::NotEvaluated => 3,
            ResultOutcome::Conforms => 4,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Findings {
    /// None while nothing has listed the results.
    all: Option<Vec<Finding>>,
    everything: bool,
}

fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(o) => o.get(key),
        _ => None,
    }
}
fn string(v: &CValue, key: &str) -> Option<String> {
    match member(v, key) {
        Some(CValue::Str(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}
fn flag(v: &CValue, key: &str) -> bool {
    member(v, key) == Some(&CValue::Bool(true))
}

fn read_one(row: &CValue) -> Finding {
    let value = string(row, "value");
    let told = string(row, "decision").and_then(|d| ResultOutcome::parse(&d));
    let outcome = match told {
        // An old decision is none, whatever it was.
        _ if flag(row, "outdated") => ResultOutcome::Stale,
        // Nothing is in or out of tolerance without a value.
        Some(ResultOutcome::Conforms | ResultOutcome::Nonconforms) if value.is_none() => ResultOutcome::NotEvaluated,
        Some(outcome) => outcome,
        None => ResultOutcome::NotEvaluated,
    };
    let left_out = match member(row, "left_out") {
        Some(CValue::Num(n)) if *n > 0. => *n as u64,
        _ => 0,
    };
    Finding {
        name: string(row, "characteristic").or_else(|| string(row, "id")).unwrap_or_default(),
        outcome,
        unit: string(row, "unit").unwrap_or_default(),
        value,
        nominal: string(row, "nominal"),
        lower: string(row, "lower"),
        upper: string(row, "upper"),
        uncertainty: string(row, "uncertainty"),
        calculated: string(row, "uncertainty_calculated"),
        declared: string(row, "uncertainty_kind").as_deref() == Some("declared"),
        reason: string(row, "reason"),
        next: string(row, "next_step"),
        size_from: string(row, "size_from"),
        left_out,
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
    let none = MessageId::parse("results.none")?;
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
            let Some(all) = findings.all.as_ref().filter(|all| !all.is_empty()) else {
                return ui.text("none", none.clone(), soft, ground);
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
            let name = say(ui, "list", &Args::new());
            ui.ax_list("list", name, crate::paint::LINES, |ui| {
                for (i, finding) in shown.iter().take(MAX_SHOWN).enumerate() {
                    one(ui, i, finding);
                }
                if shown.len() > MAX_SHOWN {
                    let args = Args::new().with_ui_number("count", count(shown.len() - MAX_SHOWN));
                    let line = say(ui, "more", &args);
                    ui.text("more", line, soft, ground);
                }
            });
        }),
    })
}

fn say(ui: &PanelUi, id: &str, args: &Args) -> UntrustedText {
    UntrustedText::from_content(names::say(ui.ui_text(), &format!("desktop.findings.{id}"), args))
}

/// The name with the decision, the numbers, and then in words why and what next.
fn one(ui: &mut PanelUi, i: usize, f: &Finding) {
    let (ink, soft, ground) = (UiStyleToken::TextPrimary, UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
    let status = names::say(ui.ui_text(), f.outcome.message_key(), &Args::new());
    let colour = match f.outcome {
        ResultOutcome::Conforms => UiStyleToken::StatusConforms,
        ResultOutcome::Nonconforms => UiStyleToken::StatusNonconforms,
        ResultOutcome::Stale => UiStyleToken::StatusStale,
        _ => UiStyleToken::StatusIndeterminate,
    };
    let name = UntrustedText::from_content(&f.name);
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
    let limits = match (&f.lower, &f.upper) {
        (None, None) => say(ui, "no_limits", &Args::new()),
        (Some(l), None) => say(ui, "limit_lower", &Args::new().with_text("lower", l)),
        (None, Some(u)) => say(ui, "limit_upper", &Args::new().with_text("upper", u)),
        (Some(l), Some(u)) => say(ui, "limits", &Args::new().with_text("lower", l).with_text("upper", u)),
    };
    let args = |v: &str| Args::new().with_text("u", v).with_text("unit", &f.unit);
    let uncertainty = match (&f.uncertainty, f.declared, &f.calculated) {
        (None, _, None) => say(ui, "no_u", &Args::new()),
        // Whoever reads a declared one must see what the calculation gives.
        (Some(u), true, Some(c)) => say(ui, "u_declared_and", &args(u).with_text("calculated", c)),
        (Some(u), true, None) => say(ui, "u_declared", &args(u)),
        (Some(u), false, _) | (None, _, Some(u)) => say(ui, "u", &args(u)),
    };
    let value = match &f.value {
        Some(v) => say(ui, "value", &Args::new().with_text("value", v).with_text("unit", &f.unit)),
        None => say(ui, "no_value", &Args::new()),
    };
    let mut parts = vec![value];
    if let Some(nominal) = &f.nominal {
        parts.push(say(ui, "nominal", &Args::new().with_text("nominal", nominal)));
    }
    parts.extend([limits, uncertainty]);
    let numbers = parts.iter().map(|p| p.as_str().to_string()).collect::<Vec<_>>().join("; ");
    ui.text(&format!("r{i}_numbers"), UntrustedText::from_content(numbers), ink, ground);
    let mut line = |id: &str, args: Args, colour| {
        let words = say(ui, id, &args);
        ui.text(&format!("r{i}_{id}"), words, colour, ground);
    };
    if f.needs_attention() {
        // A missing reason is a gap in the answer, and the person learns of it.
        match &f.reason {
            Some(reason) => line("reason", Args::new().with_text("reason", reason), ink),
            None if f.outcome == ResultOutcome::Nonconforms => {}
            None => line("no_reason", Args::new(), ink),
        }
        if let Some(next) = &f.next {
            line("next", Args::new().with_text("next", next), ink);
        }
    }
    if f.left_out > 0 {
        let n = count(usize::try_from(f.left_out).unwrap_or(usize::MAX));
        line("left_out", Args::new().with_ui_number("count", n), UiStyleToken::StatusStale);
    }
    if let Some(from) = &f.size_from {
        line("size_from", Args::new().with_text("from", from), soft);
    }
}

impl Session {
    /// Shows the results of an answer of `gdt.list_results@1`. Returns whether it was one.
    pub fn show_findings(&mut self, answer: &CValue) -> bool {
        let all = read(answer);
        let known = all.is_some();
        lock(&self.findings).all = all;
        known
    }

    pub(crate) fn press_findings(&mut self, widget: &str) {
        if widget != "all" && widget != "attention" {
            return;
        }
        lock(&self.findings).everything = widget == "all";
        // Another list begins at its top.
        self.scroll_panel(FINDINGS_PANEL_ID, [0., f32::MAX]);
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
            {"characteristic":"empty","decision":"CONFORMS"},
            {"characteristic":"strange","value":"1","decision":"PROBABLY"},
            {"characteristic":"open","value":"1","decision":"NOT_DECIDABLE"},
            {"characteristic":"bad","value":"9","decision":"NONCONFORMS"}]}"#;
        let all = read(&fid_canon::parse(answer).unwrap()).unwrap();
        let seen: Vec<_> = all.iter().map(|f| (f.name.as_str(), f.outcome.as_str())).collect();
        let expected = [
            ("bad", "NONCONFORMS"),
            ("open", "NOT_DECIDABLE"),
            ("old", "STALE"),
            ("empty", "NOT_EVALUATED"),
            ("strange", "NOT_EVALUATED"),
            ("good", "CONFORMS"),
        ];
        assert_eq!(seen, expected);
        assert_eq!(all.iter().filter(|f| f.needs_attention()).count(), 5);
        assert!(read(&CValue::Null).is_none());
    }
}
