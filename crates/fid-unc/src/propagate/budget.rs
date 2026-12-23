//! `unc.show_budget@1`: what each input of the bound model adds to the uncertainty of a result. Spec node
//! `UNC.UEC.BUDGET`.
//!
//! The numbers are those of linear propagation, and only where `unc.propagate_auto@1` would use it: the rule is
//! asked ([`select::judge`]), no trial is made. Where it would not, a sensitivity or a share would be one of a
//! straight line that is not good enough, so the answer has none and says why.
//!
//! `printout` is for a person or a spreadsheet; the other members have the same numbers with all their digits.

use super::select::{self, Kind, Line};
use super::{bad, lpu, only, prepare, result_of, text_of, texts, InForceRow, Prepared, PropagateCtx, PropagateError};
use crate::results::{shortest, MAX_ID_BYTES};
use fid_canon::CValue;
use fid_kunc::dist::{Params, UnitCode};
use fid_kunc::prop::lpu::comb::LpuOutput;
use fid_kunc::Method;
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema};
use fid_types::Digest;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// `unc.show_budget@1`.
pub const SHOW_BUDGET: &str = "unc.show_budget@1";

/// Parameters of `unc.show_budget@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct ShowBudgetParams {
    #[fid(description = "The ID of the result, or of a characteristic that has exactly one result. If several plans have the ID, it needs its plan: <plan>/<id>.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: String,
    #[fid(
        description = "What printout holds: table, for a person, which is the default, or csv, for a spreadsheet, with all digits and SI units. csv-semicolon is the same with a semicolon between the fields and a decimal comma, for a spreadsheet that expects those, as a German one.",
        pattern = "^(table|csv|csv-semicolon)$"
    )]
    pub format: Option<String>,
}

/// One input of the budget.
#[derive(FidSchema, Debug, Clone, PartialEq)]
pub struct BudgetRow {
    #[fid(description = "The input of the model.")]
    pub input: String,
    #[fid(description = "The value it was evaluated at: the measured one, or that of the model.")]
    pub estimate: String,
    #[fid(description = "The unit code of its value and its standard uncertainty.")]
    pub unit: String,
    #[fid(description = "Its standard uncertainty.")]
    pub u: String,
    #[fid(description = "Its distribution: normal, rectangular, triangular, arcsine, t or trapezoidal.")]
    pub distribution: String,
    #[fid(description = "The degrees of freedom of a t distribution.")]
    pub dof: Option<String>,
    #[fid(
        description = "Where the model has its uncertainty from: certificate, dcc, qualification, type_a_dataset or declared."
    )]
    pub source: Option<String>,
    #[fid(description = "The characteristic that the measured value is of. Missing if the model gives the value.")]
    pub characteristic: Option<String>,
    #[fid(
        description = "How much the result changes with it, in the unit of the result for each unit of the input. Missing if there are no shares."
    )]
    pub sensitivity: Option<String>,
    #[fid(
        description = "The size of sensitivity times standard uncertainty, in the unit of the result. Missing if there are no shares."
    )]
    pub contribution: Option<String>,
    #[fid(description = "Its part of the variance of the result, 1 for all of it.")]
    pub share: Option<String>,
}

/// Result of `unc.show_budget@1`.
#[derive(FidSchema, Debug, Clone, PartialEq)]
pub struct ShowBudgetResult {
    #[fid(description = "The result that was evaluated.")]
    pub result: String,
    #[fid(description = "Its characteristic.")]
    pub characteristic: String,
    #[fid(
        description = "What every surface has to show in the same place as the numbers. Missing if there is nothing to say."
    )]
    pub notice: Option<String>,
    #[fid(description = "The measured value.")]
    pub value: String,
    #[fid(description = "The value of the model at the estimates, if linear propagation was tried.")]
    pub y: Option<String>,
    #[fid(description = "The unit code of value, y, u_c, U and every contribution.")]
    pub unit: String,
    #[fid(description = "Combined standard uncertainty. Missing if linear propagation is not good enough here.")]
    pub u_c: Option<String>,
    #[fid(description = "Coverage factor.")]
    pub k: Option<String>,
    #[fid(rename = "U", description = "Expanded uncertainty k u_c.")]
    pub u: Option<String>,
    #[fid(description = "Effective degrees of freedom, or infinite. Missing for a fixed coverage factor.")]
    pub nu_eff: Option<String>,
    #[fid(
        description = "Why unc.propagate_auto@1 does not use linear propagation, for example not_normal. Empty if it does."
    )]
    pub why: Vec<String>,
    #[fid(description = "Why the inputs have no shares, in a sentence. Missing if they have.")]
    pub no_shares: Option<String>,
    #[fid(description = "The inputs, the largest contribution first.")]
    pub inputs: Vec<BudgetRow>,
    #[fid(
        description = "The inputs that are correlated with another one. Their shares include what they add or cancel together, so one can be negative."
    )]
    pub correlated: Vec<String>,
    #[fid(description = "What is doubtful about the inputs.")]
    pub marks: Vec<String>,
    #[fid(description = "What to know about the model or to change in it, one sentence each.")]
    pub advice: Vec<String>,
    #[fid(description = "Everything that keeps a release from resting on this uncertainty.")]
    pub held_back_by: Vec<String>,
    #[fid(description = "The uncertainty that the result has now.")]
    pub in_force: Option<InForceRow>,
    #[fid(
        description = "The largest of all other uncertainties there were for this, with who stated it: earlier ones, and the one that the results file claims."
    )]
    pub replaced: Option<InForceRow>,
    #[fid(
        description = "A calculated uncertainty that was not used, because a declared one goes before what a version that is not released calculated."
    )]
    pub calculated_not_used: Option<InForceRow>,
    #[fid(description = "A declared uncertainty that was not used, because a calculated one goes before it.")]
    pub declared_not_used: Option<InForceRow>,
    #[fid(
        description = "What to look at before relying on the uncertainty that the result has now, one sentence each."
    )]
    pub warnings: Vec<String>,
    #[fid(description = "True when the uncertainty that the result has now is the one of this budget.")]
    pub in_force_is_this: bool,
    #[fid(description = "The binding that connected the model.")]
    pub binding: String,
    #[fid(description = "The model, um:<name>@<semver>.")]
    pub model: String,
    #[fid(description = "SHA-256 of the model.", pattern = Digest::PATTERN)]
    pub model_digest: String,
    #[fid(description = "The budget as lines of text, as a table or as CSV.")]
    pub printout: Vec<String>,
    #[fid(
        description = "True for CSV: a terminal shows the lines of printout and nothing else, so that they can go into a file."
    )]
    pub printout_only: bool,
    #[fid(description = "provisional: no uncertainty expert has reviewed these rules.")]
    pub interpretation: String,
}

/// An input with its numbers.
struct Entry {
    row: BudgetRow,
    unit: UnitCode,
    estimate: f64,
    u: f64,
    /// Sensitivity, contribution and share.
    parts: Option<(f64, f64, Option<f64>)>,
}

#[fid_command(
    id = "unc.show_budget",
    major = 1,
    title = "Show uncertainty budget",
    description = "Shows where the uncertainty of a result comes from: each input of its bound Uncertainty Model with its value, standard uncertainty, distribution, sensitivity, contribution and share, the largest first, and the combined and the expanded uncertainty, as rows and as a table or CSV. Where linear propagation is not good enough there are no shares, and the answer says why. Nothing is stored.",
    side_effect = R1,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = ["unc.prop.lpu@1.0.0", "unc.prop.assess_nonlinearity@1.0.0", "unc.prop.rank@1.0.0"],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn show_budget(ctx: &mut PropagateCtx<'_>, params: ShowBudgetParams) -> Result<ShowBudgetResult, PropagateError> {
    fid_bus::policy::class::authorise_class(ctx.principal, &__fid_command_show_budget().def)
        .map_err(|e| PropagateError::PolicyRefused { reason: e.reason() })?;
    let csv = match params.format.as_deref() {
        None | Some("table") => None,
        Some("csv") => Some(false),
        Some("csv-semicolon") => Some(true),
        Some(_) => return bad("format is table, csv or csv-semicolon"),
    };
    let prepared = prepare(ctx, &params.result)?;
    let (line, why) = select::judge(ctx, &prepared, Kind::Auto)?;
    let budget = Budget::new(&prepared, line.as_ref(), why)?;
    let printout = csv.map_or_else(|| budget.table(), |commas| budget.csv(commas));
    Ok(ShowBudgetResult { printout, printout_only: csv.is_some(), ..budget.result })
}

fid_commands![show_budget];

pub(super) fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

/// The parameters of a call.
pub(super) fn params(o: &BTreeMap<String, CValue>) -> Result<ShowBudgetParams, PropagateError> {
    only(o, &["format", "result"])?;
    Ok(ShowBudgetParams { result: result_of(o)?, format: text_of(o, "format")? })
}

struct Budget {
    /// Without its printout.
    result: ShowBudgetResult,
    entries: Vec<Entry>,
    unit: UnitCode,
    value: f64,
    y: Option<f64>,
    /// `u_c`, `k` and `U`.
    total: Option<[f64; 3]>,
}

impl Budget {
    fn new(prepared: &Prepared, line: Option<&Line>, why: Vec<String>) -> Result<Budget, PropagateError> {
        let model = prepared.model.model();
        let node = model.outputs().get(prepared.output).ok_or(PropagateError::Internal("output"))?;
        let tried = line.map(|(_, _, out)| out);
        let used = tried.filter(|_| why.is_empty());
        let (entries, no_shares) = entries(prepared, used, &why)?;
        // Without a line the value of the model is not known, and there are no numbers that could differ from it.
        let y = tried.map(|out| out.y);
        let at = y.unwrap_or(prepared.value);
        let correlated = correlated(prepared);
        let marks = prepared.marks(at);
        let reference = model.model_ref();
        let digest = reference.digest;
        let shown = prepared.shown.clone();
        let result = ShowBudgetResult {
            result: prepared.inputs.result.clone(),
            characteristic: prepared.inputs.characteristic.clone(),
            notice: prepared.notice(),
            value: shortest(prepared.value),
            y: y.map(shortest),
            unit: node.unit.as_str().to_owned(),
            u_c: used.map(|o| shortest(o.u_c)),
            k: used.map(|o| shortest(o.k)),
            u: used.map(|o| shortest(o.u_expanded)),
            nu_eff: used.and_then(|o| o.nu_eff).map(lpu::dof),
            why,
            no_shares,
            inputs: entries.iter().map(|e| e.row.clone()).collect(),
            correlated,
            marks: marks.iter().map(|m| m.wire().to_owned()).collect(),
            advice: match used {
                Some(o) => prepared.advice(o.y, o.u_expanded),
                None => prepared.inputs.advice(),
            },
            held_back_by: prepared.held_back_by(at, None),
            in_force: shown.in_force,
            replaced: shown.replaced,
            calculated_not_used: shown.calculated_not_used,
            declared_not_used: shown.declared_not_used,
            warnings: shown.warnings,
            in_force_is_this: used.is_some_and(|o| is_in_force(prepared, o)),
            binding: prepared.inputs.binding.clone(),
            model: format!("{}@{}", reference.id, reference.semver),
            model_digest: digest.as_str().to_owned(),
            printout: Vec::new(),
            printout_only: false,
            interpretation: "provisional".to_owned(),
        };
        let total = used.map(|o| [o.u_c, o.k, o.u_expanded]);
        Ok(Budget { result, entries, unit: node.unit, value: prepared.value, y, total })
    }
}

/// Whether the uncertainty in force is the attached one, made by the same calculation.
fn is_in_force(prepared: &Prepared, out: &LpuOutput) -> bool {
    let (Some(attached), Some(now)) = (&prepared.attached, &prepared.shown.in_force) else { return false };
    attached.digest().as_str() == now.statement_digest
        && attached.method() == Some(Method::Lpu)
        && attached.model().is_some_and(|m| m.digest == prepared.inputs.model)
        && attached.binding() == Some(prepared.inputs.binding.as_str())
        && attached.kernel_manifest() == Some(&prepared.released.manifest_digest())
        && attached.u_std().map(f64::to_bits) == Some(out.u_c.to_bits())
}

/// The inputs that are correlated with another one.
fn correlated(prepared: &Prepared) -> Vec<String> {
    let mut found = BTreeSet::new();
    for group in prepared.model.model().correlations() {
        for (i, (id, row)) in group.inputs.iter().zip(&group.matrix).enumerate() {
            if row.iter().enumerate().any(|(j, r)| i != j && *r != 0.0) {
                found.insert(id.clone());
            }
        }
    }
    found.into_iter().collect()
}

/// The inputs in their order, and why they have no shares if they have none.
fn entries(
    prepared: &Prepared,
    used: Option<&LpuOutput>,
    why: &[String],
) -> Result<(Vec<Entry>, Option<String>), PropagateError> {
    let model = prepared.model.model();
    let ranked = used.and_then(|o| select::ranked(model, prepared, &o.sensitivities));
    let shares: BTreeMap<&str, f64> =
        ranked.iter().flat_map(|r| r.contributors()).filter_map(|c| Some((c.input_id(), c.share()?))).collect();
    let nodes = model.inputs().iter().zip(&prepared.inputs.inputs).zip(prepared.estimates.values());
    let mut out = Vec::new();
    for (i, ((node, input), estimate)) in nodes.enumerate() {
        let parts = match used {
            Some(o) => {
                let c = *o.sensitivities.get(i).ok_or(PropagateError::Internal("an input without a number"))?;
                Some((c, (c * input.u).abs(), shares.get(input.id.as_str()).copied()))
            }
            None => None,
        };
        let (distribution, dof) = match node.distribution.params() {
            Params::Normal { .. } => ("normal", None),
            Params::Rect { .. } => ("rectangular", None),
            Params::Tri { .. } => ("triangular", None),
            Params::Arcsine { .. } => ("arcsine", None),
            Params::ScaledT { nu, .. } => ("t", Some(plain(nu))),
            Params::Trap { .. } => ("trapezoidal", None),
        };
        let row = BudgetRow {
            input: input.id.clone(),
            estimate: shortest(*estimate),
            unit: node.unit.as_str().to_owned(),
            u: shortest(input.u),
            distribution: distribution.to_owned(),
            dof,
            source: node.source.as_ref().map(|s| s.kind.wire().to_owned()),
            characteristic: input.measured.as_ref().map(|m| m.characteristic.clone()),
            sensitivity: parts.map(|p| shortest(p.0)),
            contribution: parts.map(|p| shortest(p.1)),
            share: parts.and_then(|p| p.2).map(shortest),
        };
        out.push(Entry { row, unit: node.unit, estimate: *estimate, u: input.u, parts });
    }
    if out.len() != model.inputs().len() {
        return Err(PropagateError::Internal("an input without a number"));
    }
    // By the share where there is one: of two inputs that cancel each other neither is what matters.
    let shared = !shares.is_empty();
    let size = |e: &Entry| e.parts.map_or(0.0, |p| if shared { p.2.unwrap_or(0.0).abs() } else { p.1 });
    out.sort_by(|a, b| {
        size(b).partial_cmp(&size(a)).unwrap_or(Ordering::Equal).then_with(|| a.row.input.cmp(&b.row.input))
    });
    let no_shares = if !why.is_empty() {
        let codes = why.join(", ");
        Some(if prepared.inputs.correlated_shapes.is_empty() {
            format!("linear propagation is not good enough here ({codes}), so no input has a share of its own; {} calculates the uncertainty with random trials", select::PROPAGATE_AUTO)
        } else {
            format!("linear propagation is not good enough here ({codes}), and the Monte Carlo method cannot draw correlated inputs that are not normal, so there is no uncertainty from this model")
        })
    } else if out.len() > select::MAX_RANKED {
        Some(format!("shares are worked out for up to {} inputs", select::MAX_RANKED))
    } else if shares.is_empty() {
        Some("the contributions are zero or cancel each other, so there is nothing to share".to_owned())
    } else {
        None
    };
    Ok((out, no_shares))
}

/// A number without a needless `.0`.
fn plain(x: f64) -> String {
    let s = shortest(x);
    s.strip_suffix(".0").map_or(s.clone(), str::to_owned)
}

/// A probability in percent with up to four decimals, and never 100 for one that is less.
fn percent(p: f64) -> String {
    let s = format!("{:.4}", p * 100.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "100" && p < 1.0 {
        "more than 99.9999".to_owned()
    } else {
        s.to_owned()
    }
}

/// The power of ten of the first digit of `x` after it was rounded to three digits. Read from the digits, because a
/// logarithm need not be the same on every machine.
fn magnitude(x: f64) -> i32 {
    format!("{x:.2e}").split_once('e').and_then(|(_, e)| e.parse().ok()).unwrap_or(0)
}

/// Three significant digits.
fn three(x: f64) -> String {
    match magnitude(x) {
        _ if x == 0.0 => "0".to_owned(),
        m @ -4..=5 => format!("{x:.*}", usize::try_from(2 - m).unwrap_or(0)),
        _ => format!("{x:.2e}"),
    }
}

/// `x` down to the third digit of `u`.
fn beside(x: f64, u: f64) -> String {
    if x == 0.0 {
        return "0".to_owned();
    }
    let digits = if u == 0.0 { 6 } else { (2 - magnitude(u)).clamp(0, 12) };
    format!("{x:.*}", usize::try_from(digits).unwrap_or(0))
}

/// The unit in which a person reads a value, and that of an uncertainty, each with its factor from SI.
fn readable(unit: UnitCode) -> [(&'static str, f64); 2] {
    match unit {
        UnitCode::Metre => [("mm", 1e3), ("um", 1e6)],
        UnitCode::Radian => [("rad", 1.0), ("urad", 1e6)],
        UnitCode::One => [("", 1.0); 2],
        UnitCode::Kelvin => [("K", 1.0); 2],
        UnitCode::PerKelvin => [("1e-6/K", 1e6); 2],
    }
}

fn with_unit(number: String, unit: &str) -> String {
    if unit.is_empty() {
        number
    } else {
        format!("{number} {unit}")
    }
}

fn value_text(x: f64, u: f64, unit: UnitCode) -> String {
    let [(name, factor), _] = readable(unit);
    with_unit(beside(x * factor, u * factor), name)
}

fn u_text(u: f64, unit: UnitCode) -> String {
    let [_, (name, factor)] = readable(unit);
    with_unit(three(u * factor), name)
}

/// The unit of a sensitivity.
fn per(out: &str, input: &str) -> String {
    match (out, input) {
        (a, b) if a == b => String::new(),
        (a, "") => a.to_owned(),
        ("", b) => format!("1/({b})"),
        (a, b) if b.contains('/') => format!("{a}/({b})"),
        (a, b) => format!("{a}/{b}"),
    }
}

const SHARED: &str = "correlated: their shares include what they add or cancel together, so one can be negative";

impl Budget {
    /// Where the number of an input comes from.
    fn from(row: &BudgetRow) -> &str {
        row.characteristic.as_deref().or(row.source.as_deref()).unwrap_or_default()
    }

    /// The sentences below the numbers: a kind and a text.
    fn remarks(&self) -> Vec<(&'static str, String)> {
        let r = &self.result;
        let mut out = Vec::new();
        out.extend(r.no_shares.iter().map(|t| ("no shares", t.clone())));
        if !r.correlated.is_empty() && self.entries.iter().any(|e| e.row.share.is_some()) {
            out.push(("note", format!("{} are {SHARED}", r.correlated.join(", "))));
        }
        out.extend(r.marks.iter().map(|t| ("doubtful", t.clone())));
        out.extend(r.held_back_by.iter().map(|t| ("held back by", t.clone())));
        out.extend(r.advice.iter().map(|t| ("advice", t.clone())));
        out
    }

    fn table(&self) -> Vec<String> {
        let r = &self.result;
        let mut lines = vec![format!("Uncertainty budget of {}, result {}", r.characteristic, r.result)];
        lines.extend(r.notice.clone());
        let head = ["input", "value", "u", "distribution", "from", "sensitivity", "contribution", "share"];
        let mut cells = vec![head.map(str::to_owned).to_vec()];
        let [_, (out_name, out_factor)] = readable(self.unit);
        for e in &self.entries {
            let [_, (name, factor)] = readable(e.unit);
            let shape = match &e.row.dof {
                Some(nu) => format!("{} ({nu} dof)", e.row.distribution),
                None => e.row.distribution.clone(),
            };
            let mut row = vec![
                e.row.input.clone(),
                value_text(e.estimate, e.u, e.unit),
                u_text(e.u, e.unit),
                shape,
                Budget::from(&e.row).to_owned(),
            ];
            if let Some((c, contribution, share)) = e.parts {
                row.push(with_unit(three(c * (out_factor / factor)), &per(out_name, name)));
                row.push(u_text(contribution, self.unit));
                row.push(share.map_or("-".to_owned(), |s| format!("{:.1} %", s * 100.0)));
            }
            cells.push(row);
        }
        // Without a line there is no such column.
        if self.total.is_none() {
            cells.iter_mut().for_each(|row| row.truncate(5));
        }
        lines.extend(aligned(&cells));
        let u = self.total.map_or(0.0, |[u_c, ..]| u_c);
        lines.push(format!("measured value {}", value_text(self.value, u, self.unit)));
        if let Some(y) = self.y.filter(|y| *y != self.value) {
            lines.push(format!("value of the model {}", value_text(y, u, self.unit)));
        }
        if let Some([u_c, k, u]) = self.total {
            let dof = r.nu_eff.as_ref().map(|nu| format!(", {nu} degrees of freedom")).unwrap_or_default();
            lines.push(format!(
                "u_c = {}, k = {}{dof}, U = {}",
                u_text(u_c, self.unit),
                plain(k),
                u_text(u, self.unit)
            ));
        }
        lines.extend(self.remarks().into_iter().map(|(kind, text)| format!("{kind}: {text}")));
        lines.extend(self.now().into_iter().map(|(kind, text)| format!("{kind}: {text}")));
        lines
    }

    /// The uncertainty in force and what belongs beside it, in words: a kind and a text.
    fn now(&self) -> Vec<(&'static str, String)> {
        let r = &self.result;
        let now = match &r.in_force {
            None => "none".to_owned(),
            Some(_) if r.in_force_is_this => "this one".to_owned(),
            Some(now) => self.words(now),
        };
        let mut out = vec![("in force now", now)];
        for (kind, other) in [
            ("largest other one", &r.replaced),
            ("calculated and not used", &r.calculated_not_used),
            ("declared and not used", &r.declared_not_used),
        ] {
            out.extend(other.iter().map(|o| (kind, self.words(o))));
        }
        out.extend(r.warnings.iter().map(|w| ("look at", w.clone())));
        out
    }

    /// An uncertainty with who stated it.
    fn words(&self, now: &InForceRow) -> String {
        let read = |t: &String| t.parse::<f64>().ok();
        let number = match (&now.u, &now.k, now.interval.as_deref(), &now.u_std) {
            (Some(u), Some(k), ..) => {
                let k = read(k).map_or(k.clone(), plain);
                read(u).map(|u| format!("U = {}, k = {k}", u_text(u, self.unit)))
            }
            (_, _, Some([low, high, p]), u) => {
                let u = u.as_ref().and_then(read).unwrap_or(0.0);
                let ends = read(low).zip(read(high));
                ends.zip(read(p)).map(|((low, high), p)| {
                    let end = |x| value_text(x, u, self.unit);
                    format!("{} to {} with {} %", end(low), end(high), percent(p))
                })
            }
            _ => None,
        };
        // That it was no person has to stand wherever the uncertainty does (REQ-UNC.UEC-008).
        let kind = match now.author_kind.as_deref() {
            None | Some("human") => "",
            Some("agent") => ", an agent",
            Some(_) => ", a script",
        };
        let by = now.by.as_ref().map(|b| format!(", by {b}{kind}")).unwrap_or_default();
        let method = now.method.as_deref().unwrap_or(&now.class);
        let notice = now.notice.as_ref().map(|n| format!("; {n}")).unwrap_or_default();
        format!("{} ({method}{by}){notice}", number.unwrap_or_else(|| now.class.clone()))
    }

    /// With semicolons and a decimal comma, or with commas and a point.
    fn csv(&self, commas: bool) -> Vec<String> {
        let r = &self.result;
        let head = ["row", "name", "value", "unit", "u", "distribution", "dof", "from"];
        let head = head.into_iter().chain(["sensitivity", "contribution", "share"]);
        let between = if commas { ";" } else { "," };
        let mut lines = vec![head.collect::<Vec<_>>().join(between)];
        // The numbers are ours and need no quotes. A text may be anything.
        let mut line = |kind: &str, name: &str, numbers: [&str; 6], from: &str, parts: [&Option<String>; 3]| {
            let [value, unit, u, shape, dof, _] = numbers;
            let [c, contribution, share] = parts.map(|p| p.as_deref().unwrap_or_default());
            let (name, from) = (cell(name), cell(from));
            let [value, u, dof, c, contribution, share] =
                [value, u, dof, c, contribution, share]
                    .map(|x| if commas { x.replace('.', ",") } else { x.to_owned() });
            let all = [kind, &name, &value, unit, &u, shape, &dof, &from, &c, &contribution, &share];
            lines.push(all.join(between));
        };
        for e in &self.entries {
            let i = &e.row;
            let dof = i.dof.as_deref().unwrap_or_default();
            let numbers = [&i.estimate, i.unit.as_str(), &i.u, &i.distribution, dof, ""];
            line("input", &i.input, numbers, Budget::from(i), [&i.sensitivity, &i.contribution, &i.share]);
        }
        let none = [&None; 3];
        let unit = r.unit.as_str();
        line("result", "measured value", [&r.value, unit, "", "", "", ""], &r.result, none);
        let totals = [("model value", &r.y, unit), ("u_c", &r.u_c, unit), ("k", &r.k, "si:1"), ("U", &r.u, unit)];
        for (name, number, unit) in totals {
            if let Some(number) = number {
                line("result", name, [number, unit, "", "", "", ""], &r.model, none);
            }
        }
        let notice = r.notice.iter().map(|n| ("notice", n.clone()));
        for (kind, text) in notice.chain(self.remarks()).chain(self.now()) {
            line(kind, &text, [""; 6], "", none);
        }
        lines
    }
}

/// A text as one field of RFC 4180. A text that a spreadsheet would take for a formula gets an apostrophe, also one that
/// starts after a character that the spreadsheet may take for the end of a field, whatever the quotes say.
fn cell(text: &str) -> String {
    let (mut safe, mut starts) = (String::with_capacity(text.len()), true);
    for c in text.chars() {
        let blank = safe.is_empty() && matches!(c, '\t' | '\r' | '\n');
        if blank || (starts && matches!(c, '=' | '+' | '-' | '@')) {
            safe.push('\'');
        }
        starts = matches!(c, ';' | ',' | '\t' | '\r' | '\n' | '|') || (starts && matches!(c, ' ' | '"' | '\''));
        safe.push(c);
    }
    let text = safe;
    if text.contains([',', '"', '\r', '\n', ';']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

/// The cells as columns.
fn aligned(cells: &[Vec<String>]) -> Vec<String> {
    let columns = cells.iter().map(Vec::len).max().unwrap_or(0);
    let width = |c: usize| cells.iter().filter_map(|r| r.get(c)).map(|t| t.chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns).map(width).collect();
    let line = |row: &Vec<String>| {
        let padded = row.iter().zip(&widths).map(|(t, w)| format!("{t:<w$}"));
        padded.collect::<Vec<_>>().join("  ").trim_end().to_owned()
    };
    cells.iter().map(line).collect()
}

impl BudgetRow {
    fn to_value(&self) -> CValue {
        CValue::Obj(super::object(
            &[
                ("input", &self.input),
                ("estimate", &self.estimate),
                ("unit", &self.unit),
                ("u", &self.u),
                ("distribution", &self.distribution),
            ],
            &[
                ("dof", &self.dof),
                ("source", &self.source),
                ("characteristic", &self.characteristic),
                ("sensitivity", &self.sensitivity),
                ("contribution", &self.contribution),
                ("share", &self.share),
            ],
        ))
    }
}

impl ShowBudgetResult {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let mut out = super::object(
            &[
                ("result", &self.result),
                ("characteristic", &self.characteristic),
                ("value", &self.value),
                ("unit", &self.unit),
                ("binding", &self.binding),
                ("model", &self.model),
                ("model_digest", &self.model_digest),
                ("interpretation", &self.interpretation),
            ],
            &[
                ("notice", &self.notice),
                ("y", &self.y),
                ("u_c", &self.u_c),
                ("k", &self.k),
                ("U", &self.u),
                ("nu_eff", &self.nu_eff),
                ("no_shares", &self.no_shares),
            ],
        );
        out.extend([
            ("why".to_owned(), texts(&self.why)),
            ("inputs".to_owned(), CValue::Arr(self.inputs.iter().map(BudgetRow::to_value).collect())),
            ("correlated".to_owned(), texts(&self.correlated)),
            ("marks".to_owned(), texts(&self.marks)),
            ("advice".to_owned(), texts(&self.advice)),
            ("held_back_by".to_owned(), texts(&self.held_back_by)),
            ("in_force_is_this".to_owned(), CValue::Bool(self.in_force_is_this)),
            ("printout".to_owned(), texts(&self.printout)),
            ("printout_only".to_owned(), CValue::Bool(self.printout_only)),
            ("warnings".to_owned(), texts(&self.warnings)),
        ]);
        for (key, row) in [
            ("in_force", &self.in_force),
            ("replaced", &self.replaced),
            ("calculated_not_used", &self.calculated_not_used),
            ("declared_not_used", &self.declared_not_used),
        ] {
            out.extend(row.as_ref().map(|r| (key.to_owned(), r.to_value())));
        }
        CValue::Obj(out)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// AC-6.
    #[test]
    fn a_text_is_no_formula_wherever_a_field_may_start() {
        for (text, safe) in [
            ("a;=1+1;", "\"a;'=1+1;\""),
            ("a, \"=1+1", "\"a, \"\"'=1+1\""),
            ("=1", "'=1"),
            ("a-b", "a-b"),
            ("x;y", "\"x;y\""),
        ] {
            assert_eq!(cell(text), safe);
        }
    }

    #[test]
    fn a_text_is_one_field_and_no_formula() {
        for (text, want) in [
            ("C01", "C01"),
            ("a,b", "\"a,b\""),
            ("a \"b\"", "\"a \"\"b\"\"\""),
            ("=1+1", "'=1+1"),
            ("@x,\n", "\"'@x,\n\""),
            ("-5", "'-5"),
        ] {
            assert_eq!(cell(text), want);
        }
    }

    #[test]
    fn numbers_for_a_person() {
        for (x, want) in [
            (0.0, "0"),
            (0.5, "0.500"),
            (9.996, "10.0"),
            (99.96, "100"),
            (-0.2875, "-0.287"),
            (1234.0, "1234"),
            (1.5e-7, "1.50e-7"),
            (2.5e7, "2.50e7"),
        ] {
            assert_eq!(three(x), want, "{x}");
        }
        assert_eq!(beside(10.004, 0.0005), "10.004000");
        assert_eq!(beside(10.004, 123.0), "10");
        assert_eq!((plain(2.0), plain(2.5)), ("2".to_owned(), "2.5".to_owned()));
        let said = [0.95, 0.9973, 0.99999, 0.999_999_99, 1.0].map(percent);
        assert_eq!(said, ["95", "99.73", "99.999", "more than 99.9999", "100"]);
    }
}
