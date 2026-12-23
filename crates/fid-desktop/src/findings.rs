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

/// Where an uncertainty comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Unsaid,
    /// Something is said, and this version does not know it.
    Unreadable,
    Declared,
    Calculated,
}

/// Why this window does not take a decision for what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Doubt {
    Outdated,
    Unreadable,
    NoValue,
    NoLimits,
    /// The value is not within the limits that it is said to keep.
    AgainstLimits,
    NoDecision,
    UnknownDecision(String),
    /// Its uncertainty was calculated by a version that has not been released (D-108).
    Unreleased,
    /// It is said to be good, with a mark that this version does not know and that can forbid it.
    UnknownMark,
    /// It is said to be good, and at the same time that nobody has decided it.
    Undecided,
}

/// The mark, and the reason, of what a version calculated that has not been released.
const UNRELEASED: &str = "kernel_unreleased";

/// Marks that this version knows and that forbid nothing, with the message for each.
const DECIDED_BEFORE: &str = "decided_before";
const RULE_CHANGED: &str = "rule_changed_after_measurement";
/// Reasons that come as codes, with the message for each.
const REASONS: [(&str, &str); 2] =
    [("not_decided_yet", "reason_not_decided"), ("only_proposed_by_agent", "reason_only_proposed")];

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
    origin: Origin,
    reason: Field,
    next: Field,
    size_from: Field,
    /// Points that a person left out; None when their number cannot be read.
    left_out: Option<u64>,
    claimed: bool,
    provisional: bool,
    /// The calculated uncertainty comes from a version that has not been released.
    unreleased: bool,
    /// It has a mark that this version does not know. Its numbers are shown, and never a good decision.
    unknown_mark: bool,
    decided_before: bool,
    rule_changed: bool,
}
impl Finding {
    /// Whether a person gave the uncertainty.
    fn is_declared(&self) -> bool {
        self.origin == Origin::Declared && self.uncertainty != Field::Missing
    }
    /// Whether someone must look at it: everything but a result in tolerance that holds without a
    /// reservation.
    fn needs_attention(&self) -> bool {
        let no_u = self.uncertainty == Field::Missing && self.calculated == Field::Missing;
        self.outcome != ResultOutcome::Conforms
            || self.claimed
            || self.provisional
            || self.unreleased
            || self.unknown_mark
            || self.rule_changed
            || self.left_out != Some(0)
            || self.unit == Field::Missing
            || no_u
    }
    /// How far the value lies beyond a limit, in its unit; negative within the limits. None without
    /// numbers to tell by.
    fn excess(&self) -> Option<f64> {
        let number = |f: &Field| if let Field::Text(t) = f { t.parse::<f64>().ok() } else { None };
        let value = number(&self.value)?;
        let over = number(&self.upper).map(|u| value - u);
        let under = number(&self.lower).map(|l| l - value);
        over.into_iter().chain(under).reduce(f64::max)
    }
    /// The same to compare results by: lengths in millimetres, whatever their unit. What has another
    /// unit has no place among them and comes after.
    fn excess_in_order(&self) -> (u8, f64) {
        let Field::Text(unit) = &self.unit else { return (2, 0.) };
        let scale = match unit.as_str() {
            "mm" => Some(1.),
            "m" => Some(1000.),
            "cm" => Some(10.),
            "um" | "\u{b5}m" | "\u{3bc}m" => Some(0.001),
            "nm" => Some(0.000_001),
            "in" | "inch" => Some(25.4),
            _ => None,
        };
        match (self.excess(), scale) {
            (Some(e), Some(scale)) => (0, e * scale),
            (Some(e), None) => (1, e),
            (None, _) => (2, 0.),
        }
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
    Listed {
        all: Vec<Finding>,
        /// The answer is not all of them.
        cut: bool,
    },
}

/// A comparison of the project, in the words of the window. Its numbers are those of its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Compared {
    /// The scan, which a press selects and shows.
    pub element: String,
    pub title: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Findings {
    /// The comparisons, the first ones first.
    pub(crate) compared: Vec<Compared>,
    known: Known,
    /// The project could not be asked whether it is still the same.
    unsure: bool,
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
    /// Whether the project could be asked for its state. Returns whether that changed.
    pub(crate) fn project_checked(&mut self, could: bool) -> bool {
        std::mem::replace(&mut self.unsure, !could) == could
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
/// A whole number that is not negative, 0 when there is none; None when it cannot be read.
pub(crate) fn whole(v: Option<&CValue>) -> Option<u64> {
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
    let [name, id, unit, reason, next, size_from, kind] =
        ["characteristic", "id", "unit", "reason", "next_step", "size_from", "uncertainty_kind"]
            .map(|k| string(row, k));
    let origin = match &kind {
        Field::Missing => Origin::Unsaid,
        Field::Text(kind) if kind == "declared" => Origin::Declared,
        Field::Text(kind) if kind == "calculated" => Origin::Calculated,
        Field::Text(_) | Field::Unreadable => Origin::Unreadable,
    };
    let reason_is_code = reason == Field::Text(UNRELEASED.into());
    let marks = match member(row, "marks") {
        None => Some(Vec::new()),
        Some(CValue::Arr(all)) => {
            all.iter().map(|m| if let CValue::Str(m) = m { Some(m.as_str()) } else { None }).collect()
        }
        Some(_) => None,
    };
    let unreleased = reason_is_code || flag(row, UNRELEASED) || marks.iter().flatten().any(|m| *m == UNRELEASED);
    let has = |mark: &str| marks.iter().flatten().any(|m| *m == mark);
    let (decided_before, rule_changed) = (has(DECIDED_BEFORE), has(RULE_CHANGED));
    let known = [UNRELEASED, DECIDED_BEFORE, RULE_CHANGED];
    let unknown_mark = marks.is_none_or(|all| all.iter().any(|m| !known.contains(m)));
    // Only a number that is there can be a declared one.
    let declared = origin == Origin::Declared && uncertainty != Field::Missing;
    let has_calculated = calculated != Field::Missing || !declared;
    let fields = [&value, &nominal, &lower, &upper, &uncertainty, &calculated, &decision];
    let words = [&name, &id, &unit, &reason, &next, &size_from];
    let unreadable = !matches!(row, CValue::Obj(_))
        || origin == Origin::Unreadable
        || fields.into_iter().chain(words).any(|f| *f == Field::Unreadable);
    let (outcome, doubt) = match (told, decision) {
        // An old decision is none, whatever it was.
        _ if flag(row, "outdated") => (ResultOutcome::Stale, Some(Doubt::Outdated)),
        // Neither good nor bad news comes from such a number. One that was declared is not touched.
        (told, _) if unreleased && (!declared || reason_is_code && told == Some(ResultOutcome::NotDecidable)) => {
            (ResultOutcome::NotDecidable, Some(Doubt::Unreleased))
        }
        // Bad news stays bad news, also where a part of it is missing.
        (Some(outcome), _) if outcome != ResultOutcome::Conforms => (outcome, unreadable.then_some(Doubt::Unreadable)),
        _ if unreadable => (ResultOutcome::NotEvaluated, Some(Doubt::Unreadable)),
        (Some(_), _) if value == Field::Missing => (ResultOutcome::NotEvaluated, Some(Doubt::NoValue)),
        (Some(_), _) if lower == Field::Missing && upper == Field::Missing => {
            (ResultOutcome::NotEvaluated, Some(Doubt::NoLimits))
        }
        (Some(_), _) if REASONS.iter().any(|(code, _)| reason == Field::Text(code.to_string())) => {
            (ResultOutcome::NotDecidable, Some(Doubt::Undecided))
        }
        (Some(_), _) if unknown_mark => (ResultOutcome::NotDecidable, Some(Doubt::UnknownMark)),
        (Some(outcome), _) => (outcome, None),
        (None, Field::Text(d)) => (ResultOutcome::NotEvaluated, Some(Doubt::UnknownDecision(d))),
        (None, _) => (ResultOutcome::NotEvaluated, Some(Doubt::NoDecision)),
    };
    let mut finding = Finding {
        name,
        id,
        outcome,
        doubt,
        unit,
        value,
        nominal,
        lower,
        upper,
        uncertainty,
        calculated,
        origin,
        // The code is said in words.
        reason: if reason_is_code { Field::Missing } else { reason },
        next,
        size_from,
        left_out: whole(member(row, "left_out")),
        claimed: flag(row, "claimed"),
        provisional: flag(row, "provisional"),
        unreleased: unreleased && has_calculated,
        unknown_mark,
        decided_before,
        rule_changed,
    };
    // The window decides nothing, but it does not show a decision as good that its own numbers deny.
    if finding.outcome == ResultOutcome::Conforms && finding.excess().is_some_and(|e| e > 0.) {
        (finding.outcome, finding.doubt) = (ResultOutcome::NotEvaluated, Some(Doubt::AgainstLimits));
    }
    finding
}

/// The results of an answer, those that need attention first. Of those outside their limits the one that
/// is furthest out is on top; otherwise they keep the order of the answer.
fn read(answer: &CValue) -> Option<(Vec<Finding>, bool)> {
    let Some(CValue::Arr(rows)) = member(answer, "results") else { return None };
    let mut all: Vec<_> = rows.iter().map(read_one).collect();
    all.sort_by(|a, b| {
        let further = || {
            let ((x, a), (y, b)) = (a.excess_in_order(), b.excess_in_order());
            x.cmp(&y).then(b.total_cmp(&a))
        };
        let out = a.outcome == ResultOutcome::Nonconforms;
        a.rank().cmp(&b.rank()).then_with(|| if out { further() } else { std::cmp::Ordering::Equal })
    });
    // `null` here is no yes: whoever sent it did not know.
    let CValue::Obj(told) = answer else { return None };
    let more = told
        .get("results_total")
        .is_some_and(|n| *n == CValue::Null || whole(Some(n)).is_none_or(|n| n > rows.len() as u64));
    let cut = more || !matches!(told.get("complete"), None | Some(CValue::Bool(true)));
    Some((all, cut))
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
            for (i, one) in findings.compared.iter().enumerate() {
                ui.button(&format!("compared_{i}"), UntrustedText::from_content(&one.title), None, "enabled");
                for (k, line) in one.lines.iter().enumerate() {
                    ui.text(
                        &format!("compared_{i}_{k}"),
                        UntrustedText::from_content(line),
                        UiStyleToken::TextPrimary,
                        ground,
                    );
                }
            }
            let (all, cut) = match &findings.known {
                // The comparisons are the results that there are.
                Known::NotListed if !findings.compared.is_empty() => return,
                Known::NotListed => return ui.text("none", none.clone(), soft, ground),
                Known::Unreadable => return ui.text("no_list", no_list.clone(), warn, ground),
                Known::Changed => return ui.text("changed", changed.clone(), warn, ground),
                Known::Listed { all, cut: false } if all.is_empty() => {
                    if findings.unsure {
                        let line = say(ui, "unsure", &Args::new());
                        ui.text("unsure", line, warn, ground);
                    }
                    let line = say(ui, "empty", &Args::new());
                    return ui.text("empty", line, soft, ground);
                }
                Known::Listed { all, cut } => (all, *cut),
            };
            for (id, _) in [("unsure", findings.unsure), ("not_all", cut)].into_iter().filter(|(_, on)| *on) {
                let line = say(ui, id, &Args::new());
                ui.text(id, line, warn, ground);
            }
            let open = all.iter().filter(|f| f.needs_attention()).count();
            let everything = findings.everything || open == 0;
            let filter = say(ui, "filter", &Args::new());
            ui.ax_group("filter", filter, "enabled", |ui| {
                let buttons = [("attention", open, !everything), ("all", all.len(), everything)];
                // Without anything to look at there is one list.
                for (id, n, on) in buttons.into_iter().filter(|(id, n, _)| *id == "all" || *n > 0) {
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
    let uncertainty = match (f.uncertainty.words(ui), f.origin, f.calculated.words(ui)) {
        (None, _, None) => say(ui, "no_u", &Args::new()),
        (None, _, Some(c)) => say(ui, "u", &args(c)),
        (Some(u), Origin::Calculated, None) => say(ui, "u", &args(u)),
        (Some(u), Origin::Calculated, Some(c)) if c == u => say(ui, "u", &args(u)),
        (Some(u), Origin::Declared, Some(c)) => {
            say(ui, "u_declared_and", &args(u).with_text("calculated", with_unit(&c)))
        }
        (Some(u), Origin::Declared, None) => say(ui, "u_declared", &args(u)),
        (Some(u), Origin::Calculated, Some(c)) => {
            say(ui, "u_calculated_twice", &args(u).with_text("calculated", with_unit(&c)))
        }
        (Some(u), Origin::Unsaid, Some(c)) => say(ui, "u_unsaid_and", &args(u).with_text("calculated", with_unit(&c))),
        (Some(u), Origin::Unreadable, Some(c)) => {
            say(ui, "u_unreadable_and", &args(u).with_text("calculated", with_unit(&c)))
        }
        (Some(u), Origin::Unreadable, None) => say(ui, "u_unreadable", &args(u)),
        (Some(u), Origin::Unsaid, None) => say(ui, "u_unsaid", &args(u)),
    };
    // In the same line as the number, whatever form it has.
    let has_number = f.uncertainty != Field::Missing || f.calculated != Field::Missing;
    let uncertainty = if f.unreleased && has_number {
        let id = if f.is_declared() { "u_unreleased_beside" } else { "u_unreleased" };
        say(ui, id, &Args::new().with_text("uncertainty", uncertainty.as_str()))
    } else {
        uncertainty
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
    let coded = REASONS.iter().find(|(code, _)| f.reason == Field::Text(code.to_string()));
    let reason = coded.map_or_else(|| f.reason.words(ui), |(_, id)| Some(say(ui, id, &Args::new()).as_str().into()));
    let (next, size_from) = (f.next.words(ui), f.size_from.words(ui));
    let mut line = |id: &str, args: Args, colour| {
        let words = say(ui, id, &args);
        ui.text(&format!("r{i}_{id}"), words, colour, ground);
    };
    match &f.doubt {
        Some(Doubt::Outdated) => line("doubt_outdated", Args::new(), ink),
        Some(Doubt::Unreadable) => line("doubt_unreadable", Args::new(), ink),
        Some(Doubt::NoValue) => line("doubt_no_value", Args::new(), ink),
        Some(Doubt::NoLimits) => line("doubt_no_limits", Args::new(), ink),
        Some(Doubt::AgainstLimits) => line("doubt_against_limits", Args::new(), ink),
        Some(Doubt::Unreleased) => line("doubt_unreleased", Args::new(), ink),
        // Said below, for a result that is out of date too.
        Some(Doubt::UnknownMark | Doubt::Undecided) => {}
        Some(Doubt::NoDecision) => line("doubt_no_decision", Args::new(), ink),
        Some(Doubt::UnknownDecision(d)) => line("doubt_unknown", Args::new().with_text("decision", d), ink),
        None => {}
    }
    let marks = [
        ("doubt_unknown_mark", f.unknown_mark),
        ("mark_rule_changed", f.rule_changed),
        ("mark_decided_before", f.decided_before),
    ];
    for (id, _) in marks.into_iter().filter(|(_, on)| *on) {
        line(id, Args::new(), ink);
    }
    // What the project says about a decision that is not shown does not explain what is shown.
    let refused = matches!(f.doubt, Some(Doubt::Unreleased | Doubt::UnknownMark | Doubt::Undecided))
        || !matches!(f.doubt, None | Some(Doubt::NoDecision))
            && matches!(f.outcome, ResultOutcome::Stale | ResultOutcome::NotEvaluated);
    match reason {
        Some(reason) if refused => line("reason_before", Args::new().with_text("reason", reason), soft),
        Some(reason) => line("reason", Args::new().with_text("reason", reason), ink),
        // A missing reason is a gap in the answer, and the person learns of it.
        None if f.doubt.is_none() && !matches!(f.outcome, ResultOutcome::Conforms | ResultOutcome::Nonconforms) => {
            line("no_reason", Args::new(), ink);
        }
        None => {}
    }
    if let Some(next) = next {
        line(if refused { "next_before" } else { "next" }, Args::new().with_text("next", next), ink);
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
        findings.known = all.map_or(Known::Unreadable, |(all, cut)| Known::Listed { all, cut });
        findings.more = 0;
        drop(findings);
        self.scroll_panel(FINDINGS_PANEL_ID, [0., f32::MAX]);
        known
    }

    /// Lists the comparisons of the project with their numbers.
    pub(crate) fn list_compared(&self) {
        let say = |id: &str, args: &Args| names::say(self.words(), id, args);
        let tree = lock(&self.tree);
        let frame = self.frame.as_deref();
        let one = |f: &fid_compose::MappedField| {
            let frame = frame?;
            let end = |highest: bool| {
                let values = f.extremes.iter().map(|e| e.value);
                let value = values.reduce(|a, b| if (b > a) == highest { b } else { a })?;
                Some(crate::place::signed(&f.text(value).ok()?))
            };
            let judged = i64::try_from(f.samples.saturating_sub(f.no_data)).unwrap_or(i64::MAX);
            let args = Args::new().with_ui_number("count", UiNumber::Count(judged)).with_text("unit", f.unit());
            let mut lines = vec![match (end(true), end(false)) {
                (Some(highest), Some(lowest)) => {
                    let args = args.with_text("highest", highest).with_text("lowest", lowest);
                    say("desktop.findings.compared_ends", &args)
                }
                _ => say("desktop.findings.compared_nothing", &Args::new()),
            }];
            if self.is_inside_out(&f.element.to_string()) {
                lines.insert(0, say("desktop.findings.inside_out", &Args::new()));
            }
            if f.no_data > 0 {
                let count = UiNumber::Count(i64::try_from(f.no_data).unwrap_or(i64::MAX));
                lines.push(say("desktop.findings.compared_no_value", &Args::new().with_ui_number("count", count)));
            }
            lines.push(match f.limits() {
                Ok(Some([lower, upper])) => {
                    let or = |side: Option<String>| side.unwrap_or_else(|| "...".into());
                    let args = Args::new().with_text("lower", or(lower)).with_text("upper", or(upper));
                    say("desktop.key.limits", &args)
                }
                _ => say("desktop.key.no_limits", &Args::new()),
            });
            let made = frame.made.iter().rfind(|m| m.element == f.field);
            let by = made.and_then(|m| m.alignment.as_ref()).map(|a| a.id.clone());
            let fit = by.as_ref().and_then(|id| frame.fits.iter().find(|fit| fit.id.to_string() == *id));
            if made.is_some_and(|m| m.alignment.is_none()) {
                lines.push(say("desktop.findings.compared_no_fit", &Args::new()));
            } else if let Some(rms) = fit.and_then(|fit| fit.rms_m) {
                let args = Args::new().with_text("rms", f.text(rms).ok()?).with_text("unit", f.unit());
                lines.push(say("desktop.findings.compared_fit", &args));
            }
            if frame.fits.iter().any(|fit| crate::fits::is_newer(frame, f, fit)) {
                lines.push(say("desktop.findings.compared_older", &Args::new()));
            }
            Some(Compared { element: f.element.to_string(), title: names::path(&tree, &f.field.to_string())?, lines })
        };
        let all = frame.iter().flat_map(|f| f.fields.iter()).filter_map(one).collect();
        lock(&self.findings).compared = all;
    }

    pub(crate) fn press_findings(&mut self, widget: &str) {
        if let Some(at) = widget.strip_prefix("compared_").and_then(|n| n.parse::<usize>().ok()) {
            let element = lock(&self.findings).compared.get(at).map(|c| c.element.clone());
            return element.iter().for_each(|id| self.show_element(id));
        }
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
        // Whole but for what is named, which each time makes it something to look at.
        let row = |name: &str, change: &[(&str, &str)]| {
            let whole = [("value", "\"1\""), ("unit", "\"mm\""), ("upper", "\"2\""), ("uncertainty", "\"0.1\"")];
            let mut all = BTreeMap::from(whole);
            all.extend([("uncertainty_kind", "\"calculated\""), ("decision", "\"CONFORMS\"")]);
            all.extend(change.iter().copied());
            let pairs = all.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect::<Vec<_>>().join(",");
            read_one(&fid_canon::parse(format!("{{\"characteristic\":\"{name}\",{pairs}}}").as_bytes()).unwrap())
        };
        let good = row("good", &[("new_field", "7"), ("outdated", "false"), ("left_out", "0")]);
        assert!(good.outcome == ResultOutcome::Conforms && !good.needs_attention());
        let cases: [(&str, &str, &str); 32] = [
            ("outdated", "true", "STALE"),
            ("outdated", "\"true\"", "STALE"),
            ("outdated", "[\"a\"]", "STALE"),
            ("value", "null", "NOT_EVALUATED"),
            ("value", "\"-\"", "NOT_EVALUATED"),
            ("value", "\"NaN\"", "NOT_EVALUATED"),
            ("value", "1", "NOT_EVALUATED"),
            ("lower", "0", "NOT_EVALUATED"),
            ("nominal", "0", "NOT_EVALUATED"),
            ("upper", "null", "NOT_EVALUATED"),
            ("value", "\"5\"", "NOT_EVALUATED"),
            ("upper", "\"0.999\"", "NOT_EVALUATED"),
            ("lower", "\"1.5\"", "NOT_EVALUATED"),
            ("lower", "\"3\"", "NOT_EVALUATED"),
            ("uncertainty", "0.1", "NOT_EVALUATED"),
            ("uncertainty_calculated", "0.1", "NOT_EVALUATED"),
            ("uncertainty_kind", "\"DECLARED\"", "NOT_EVALUATED"),
            ("unit", "7", "NOT_EVALUATED"),
            ("reason", "7", "NOT_EVALUATED"),
            ("next_step", "7", "NOT_EVALUATED"),
            ("size_from", "7", "NOT_EVALUATED"),
            ("id", "7", "NOT_EVALUATED"),
            ("decision", "null", "NOT_EVALUATED"),
            ("decision", "\"PROBABLY\"", "NOT_EVALUATED"),
            ("decision", "\"NOT_DECIDABLE\"", "NOT_DECIDABLE"),
            ("decision", "\"NONCONFORMS\"", "NONCONFORMS"),
            ("claimed", "\"yes\"", "CONFORMS"),
            ("provisional", "true", "CONFORMS"),
            ("left_out", "\"3\"", "CONFORMS"),
            ("left_out", "[\"a\"]", "CONFORMS"),
            ("unit", "null", "CONFORMS"),
            ("uncertainty", "null", "CONFORMS"),
        ];
        for (key, v, outcome) in cases {
            let f = row("case", &[(key, v)]);
            assert_eq!((f.outcome.as_str(), f.needs_attention()), (outcome, true), "{key}: {v}");
        }
        // Bad news stays bad news with a part missing or unreadable.
        for (key, v) in [("value", "null"), ("value", "9"), ("unit", "7"), ("upper", "null")] {
            assert_eq!(row("bad", &[("decision", "\"NONCONFORMS\""), (key, v)]).outcome, ResultOutcome::Nonconforms);
        }
        assert_eq!(row("points", &[("left_out", "\"3\"")]).left_out, Some(3));
        assert_eq!((whole(Some(&CValue::U64(3))), whole(Some(&CValue::Num(0.5)))), (Some(3), None));

        // What needs attention is on top, and an answer that is not whole says so.
        let list = |more: &str| {
            let answer = format!(
                r#"{{"results":[{{"id":"a","decision":"PROBABLY"}},{{"id":"b","outdated":true}},
                {{"id":"c","decision":"NOT_DECIDABLE"}},{{"id":"d","decision":"NONCONFORMS"}}]{more}}}"#
            );
            read(&fid_canon::parse(answer.as_bytes()).unwrap()).unwrap()
        };
        let ids: Vec<_> = list("").0.into_iter().map(|f| f.id).collect();
        assert_eq!(ids, ["d", "c", "b", "a"].map(|id| Field::Text(id.into())));
        let cut = [
            ("", false),
            (r#","complete":true,"results_total":4"#, false),
            (r#","complete":false"#, true),
            (r#","results_total":"5""#, true),
            (r#","complete":null"#, true),
            (r#","complete":true,"results_total":null"#, true),
        ];
        for (more, cut) in cut {
            assert_eq!(list(more).1, cut, "{more}");
        }
        assert!(read(&CValue::Null).is_none());
        // On a limit is within it, and what is said to be in tolerance and is not says so.
        assert_eq!(row("on", &[("value", "\"2\"")]).outcome, ResultOutcome::Conforms);
        assert_eq!(row("against", &[("value", "\"5\"")]).doubt, Some(Doubt::AgainstLimits));
    }

    #[test]
    fn a_calculation_that_is_not_released_decides_nothing() {
        let row = |more: &str| {
            let row = format!(
                r#"{{"id":"a","value":"1","unit":"mm","upper":"2","uncertainty":"0.1","uncertainty_kind":"calculated",{more}}}"#
            );
            read_one(&fid_canon::parse(row.as_bytes()).unwrap())
        };
        let forms = [
            r#""decision":"CONFORMS","marks":["kernel_unreleased"]"#,
            r#""decision":"NONCONFORMS","marks":["kernel_unreleased"]"#,
            r#""decision":"CONFORMS","kernel_unreleased":true"#,
            r#""decision":"NOT_DECIDABLE","reason":"kernel_unreleased""#,
        ];
        for form in forms {
            let f = row(form);
            assert_eq!((f.outcome, &f.doubt), (ResultOutcome::NotDecidable, &Some(Doubt::Unreleased)), "{form}");
            assert!(f.unreleased && f.needs_attention() && f.reason == Field::Missing, "{form}");
        }
        for form in [r#""marks":["kernel_unreleased","new"]"#, r#""marks":[7]"#, r#""marks":"new""#] {
            let f = row(&format!(r#""decision":"CONFORMS",{form}"#));
            assert!(f.outcome == ResultOutcome::NotDecidable && f.unknown_mark && f.needs_attention(), "{form}");
        }
        assert_eq!(row(r#""decision":"CONFORMS","marks":[]"#).doubt, None);
        // A declared uncertainty decides as before; the calculated one beside it is still marked.
        let declared = |more: &str| {
            let row = format!(
                r#"{{"id":"a","value":"1","unit":"mm","upper":"2","uncertainty":"0.1","uncertainty_kind":"declared",{more}"decision":"CONFORMS","marks":["kernel_unreleased"]}}"#
            );
            read_one(&fid_canon::parse(row.as_bytes()).unwrap())
        };
        let (alone, beside) = (declared(""), declared(r#""uncertainty_calculated":"0.2","#));
        assert_eq!((alone.outcome, alone.unreleased), (ResultOutcome::Conforms, false));
        assert_eq!((beside.outcome, beside.unreleased), (ResultOutcome::Conforms, true));
        // What is called declared and is not there is none.
        let empty = br#"{"id":"a","value":"1","unit":"mm","upper":"2","uncertainty_kind":"declared",
            "uncertainty_calculated":"0.2","decision":"CONFORMS","marks":["kernel_unreleased"]}"#;
        let empty = read_one(&fid_canon::parse(empty).unwrap());
        assert_eq!((empty.outcome, empty.doubt.as_ref()), (ResultOutcome::NotDecidable, Some(&Doubt::Unreleased)));
        assert!(!empty.is_declared() && empty.unreleased);
        let old = row(r#""decision":"CONFORMS","outdated":true,"marks":["new"]"#);
        assert!(old.outcome == ResultOutcome::Stale && old.unknown_mark);
    }

    #[test]
    fn what_nobody_has_decided_is_not_shown_as_good() {
        let row = |decision: &str, reason: &str| {
            let row = format!(
                r#"{{"id":"a","value":"1","unit":"mm","upper":"2","uncertainty":"0.1","uncertainty_kind":"declared","decision":"{decision}","reason":"{reason}"}}"#
            );
            read_one(&fid_canon::parse(row.as_bytes()).unwrap()).outcome
        };
        for (reason, _) in REASONS {
            assert_eq!(row("CONFORMS", reason), ResultOutcome::NotDecidable, "{reason}");
            assert_eq!(row("NONCONFORMS", reason), ResultOutcome::Nonconforms, "{reason}");
        }
        assert_eq!(row("CONFORMS", "with a guard band"), ResultOutcome::Conforms);
    }

    /// Whatever else is said with it, what this version does not know never stands beside a good decision,
    /// and takes no bad one away.
    #[test]
    fn a_mark_that_is_not_known_forbids_only_good_news() {
        let row = |decision: &str, marks: &str| {
            let row = format!(
                r#"{{"id":"a","value":"1","unit":"mm","upper":"2","uncertainty":"0.1","uncertainty_kind":"calculated","decision":"{decision}","marks":{marks}}}"#
            );
            read_one(&fid_canon::parse(row.as_bytes()).unwrap())
        };
        for (decision, marks, outcome) in [
            ("CONFORMS", r#"["new"]"#, "NOT_DECIDABLE"),
            ("CONFORMS", r#"["decided_before","new"]"#, "NOT_DECIDABLE"),
            ("NONCONFORMS", r#"["new"]"#, "NONCONFORMS"),
            ("INDETERMINATE", r#"["new"]"#, "INDETERMINATE"),
            ("NOT_EVALUATED", r#"["new"]"#, "NOT_EVALUATED"),
            ("STALE", r#"["new"]"#, "STALE"),
            ("PROBABLY", r#"["new"]"#, "NOT_EVALUATED"),
            ("PROBABLY", "[]", "NOT_EVALUATED"),
        ] {
            let f = row(decision, marks);
            assert_eq!((f.outcome.as_str(), f.needs_attention()), (outcome, true), "{decision} {marks}");
        }
        let before = row("CONFORMS", r#"["decided_before"]"#);
        assert!(before.outcome == ResultOutcome::Conforms && before.decided_before && !before.needs_attention());
        let changed = row("CONFORMS", r#"["rule_changed_after_measurement"]"#);
        assert!(changed.outcome == ResultOutcome::Conforms && changed.rule_changed && changed.needs_attention());
    }

    #[test]
    fn what_is_furthest_out_is_on_top() {
        let rows = [
            ("slightly", "10.1", "mm"),
            ("no value", "-", "mm"),
            ("angle", "10.5", "deg"),
            ("most", "0.6", "in"),
            ("below", "-30", "um"),
            ("more", "10.2", "mm"),
        ];
        let rows = rows.map(|(id, value, unit)| {
            let limit = if unit == "in" { 0.5 } else { 10. };
            let row = format!(
                r#"{{"id":"{id}","decision":"NONCONFORMS","value":"{value}","unit":"{unit}","lower":"0","upper":"{limit}"}}"#
            );
            fid_canon::parse(row.as_bytes()).unwrap()
        });
        let (all, _) = read(&CValue::Obj(BTreeMap::from([("results".into(), CValue::Arr(rows.into()))]))).unwrap();
        let order: Vec<_> = all.into_iter().map(|f| f.id).collect();
        let expected = ["most", "more", "slightly", "below", "angle", "no value"];
        assert_eq!(order, expected.map(|id| Field::Text(id.into())));
    }
}
