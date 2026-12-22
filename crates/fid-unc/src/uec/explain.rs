//! What an uncertainty statement means. Texts are message keys, so each surface shows them in its
//! language; numbers are the stored ones, as the shortest decimal that reads back as the same
//! binary64.

use super::{InForce, UecError};
use crate::propagate::InForceRow;
use crate::results::shortest;
use fid_canon::CValue;
use fid_kunc::{EvidenceClass, Uec0Reason};
use fid_registry::FidSchema;
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Contributors shown when the call does not say.
pub const DEFAULT_TOP: u32 = 5;
/// Most contributors a call can ask for.
pub const MAX_TOP: u32 = 100;
/// The label of a UEC-0 result.
const NOT_EVALUATED: &str = "not evaluated";

const NUMBER: &str = "SI unit, as the shortest decimal that reads back as the same binary64.";

/// One suggested fix.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct FixAction {
    #[fid(description = "The command that fixes it, name@major.")]
    pub command: String,
    #[fid(description = "Message key of the hint.")]
    pub hint: String,
}

/// One contributor.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ContributorRow {
    #[fid(description = "The input of the model.")]
    pub input: String,
    #[fid(description = "Share of the variance, 0 to 1, as the shortest decimal of the stored binary64.")]
    pub variance_share: String,
    #[fid(description = NUMBER)]
    pub u_contrib: String,
}

/// How the uncertainty was obtained.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct MethodFacts {
    #[fid(description = "The method, for example DECLARED, LPU or MCM.")]
    pub method: String,
    #[fid(description = "True for a claim, which was not evaluated here.")]
    pub claimed: bool,
    #[fid(description = "Who stated or attached it.")]
    pub by: Option<String>,
    #[fid(description = "What that author is: human, agent or script.")]
    pub author_kind: Option<String>,
    #[fid(description = "The unit code of the numbers.")]
    pub unit: String,
    #[fid(rename = "U", description = NUMBER)]
    pub u: Option<String>,
    #[fid(description = "Coverage factor of U.")]
    pub k: Option<String>,
    #[fid(description = "True when the declaration gave no k and 2 was taken.")]
    pub k_assumed: bool,
    #[fid(description = NUMBER)]
    pub u_std: Option<String>,
    #[fid(
        description = "Lower end, upper end and probability of the coverage interval.",
        min_items = 3,
        max_items = 3
    )]
    pub interval: Option<Vec<String>>,
    #[fid(description = "The model, um:<name>@<semver>#<digest>.")]
    pub model: String,
    #[fid(description = "Whether Monte Carlo confirmed the linear result.")]
    pub lpu_validated_by_mc: Option<bool>,
    #[fid(description = "The verdict on the linearity of the model.")]
    pub nonlinearity: Option<String>,
    #[fid(
        description = "The disclosed bias of a value near zero: how much the mean of the Monte Carlo trials is above the value. It is not corrected."
    )]
    pub bias: Option<String>,
    #[fid(description = "What is doubtful about the inputs. All but reaches_below_zero hold back a release.")]
    pub marks: Vec<String>,
    #[fid(
        description = "What every surface has to show in the same place as the numbers. Missing if there is nothing to say."
    )]
    pub notice: Option<String>,
}

/// The answer of `unc.explain_result@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct Explanation {
    #[fid(description = "The ID of the result.")]
    pub result: String,
    #[fid(description = "What to call it: not evaluated, declared, derived from a specification or evaluated.")]
    pub label: String,
    #[fid(description = "The evidence class, UEC-0 to UEC-3.")]
    pub class: String,
    #[fid(description = "Message key of what the class means.")]
    pub class_meaning: String,
    #[fid(description = "UEC-0: why nothing was evaluated.")]
    pub reason: Option<String>,
    #[fid(description = "UEC-0: what to do about it.")]
    pub fixes: Vec<FixAction>,
    #[fid(description = "UEC-1 and above: the method and its numbers.")]
    pub method: Option<MethodFacts>,
    #[fid(description = "UEC-1 and above: the largest contributors first.")]
    pub contributors: Vec<ContributorRow>,
    #[fid(
        description = "True when the uncertainty was evaluated and states no contributors: after a Monte Carlo run, or if the shares of correlated inputs are not between 0 and 1. unc.propagate_lpu shows the sensitivities."
    )]
    pub contributors_not_stated: bool,
    #[fid(
        description = "A calculated uncertainty that was not used, because a declared one goes before what a version that is not released calculated."
    )]
    pub calculated_not_used: Option<InForceRow>,
    #[fid(description = "A declared uncertainty that was not used, because a calculated one goes before it.")]
    pub declared_not_used: Option<InForceRow>,
    #[fid(
        description = "The largest of all other uncertainties there were for this, with who stated it: earlier ones, and the one that the results file claims. The last one before is not always it."
    )]
    pub replaced: Option<InForceRow>,
    #[fid(description = "What to look at before relying on the uncertainty, one sentence each.")]
    pub warnings: Vec<String>,
    #[fid(
        description = "The files, by SHA-256, from which the same value of this characteristic is stored for the same part as well. That can be another measurement, or a file that was changed and imported again. What is noted at the one result, such as a changed decision rule, is then not at the other."
    )]
    pub same_value_from: Vec<String>,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn put(o: &mut BTreeMap<String, CValue>, k: &str, v: &Option<String>) {
    if let Some(v) = v {
        o.insert(k.to_owned(), text(v));
    }
}

impl MethodFacts {
    fn to_value(&self) -> CValue {
        let mut o = BTreeMap::from([
            ("claimed".to_owned(), CValue::Bool(self.claimed)),
            ("k_assumed".to_owned(), CValue::Bool(self.k_assumed)),
            ("marks".to_owned(), CValue::Arr(self.marks.iter().map(|m| text(m)).collect())),
            ("method".to_owned(), text(&self.method)),
            ("model".to_owned(), text(&self.model)),
            ("unit".to_owned(), text(&self.unit)),
        ]);
        put(&mut o, "U", &self.u);
        put(&mut o, "by", &self.by);
        put(&mut o, "author_kind", &self.author_kind);
        put(&mut o, "notice", &self.notice);
        put(&mut o, "k", &self.k);
        put(&mut o, "u_std", &self.u_std);
        put(&mut o, "nonlinearity", &self.nonlinearity);
        put(&mut o, "bias", &self.bias);
        if let Some(i) = &self.interval {
            o.insert("interval".to_owned(), CValue::Arr(i.iter().map(|x| text(x)).collect()));
        }
        if let Some(v) = self.lpu_validated_by_mc {
            o.insert("lpu_validated_by_mc".to_owned(), CValue::Bool(v));
        }
        CValue::Obj(o)
    }
}

impl Explanation {
    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let row = |pairs: [(&str, &str); 2]| pairs.map(|(k, v)| (k.to_owned(), text(v)));
        let fixes = self.fixes.iter().map(|f| CValue::Obj(row([("command", &f.command), ("hint", &f.hint)]).into()));
        let contributors = self.contributors.iter().map(|c| {
            let mut o = BTreeMap::from(row([("input", &c.input), ("variance_share", &c.variance_share)]));
            o.insert("u_contrib".to_owned(), text(&c.u_contrib));
            CValue::Obj(o)
        });
        let mut o = BTreeMap::from([
            ("class".to_owned(), text(&self.class)),
            ("class_meaning".to_owned(), text(&self.class_meaning)),
            ("contributors".to_owned(), CValue::Arr(contributors.collect())),
            ("contributors_not_stated".to_owned(), CValue::Bool(self.contributors_not_stated)),
            ("fixes".to_owned(), CValue::Arr(fixes.collect())),
            ("label".to_owned(), text(&self.label)),
            ("result".to_owned(), text(&self.result)),
            ("same_value_from".to_owned(), CValue::Arr(self.same_value_from.iter().map(|d| text(d)).collect())),
        ]);
        put(&mut o, "reason", &self.reason);
        if let Some(m) = &self.method {
            o.insert("method".to_owned(), m.to_value());
        }
        if let Some(c) = &self.calculated_not_used {
            o.insert("calculated_not_used".to_owned(), c.to_value());
        }
        if let Some(d) = &self.declared_not_used {
            o.insert("declared_not_used".to_owned(), d.to_value());
        }
        if let Some(r) = &self.replaced {
            o.insert("replaced".to_owned(), r.to_value());
        }
        o.insert("warnings".to_owned(), CValue::Arr(self.warnings.iter().map(|w| text(w)).collect()));
        CValue::Obj(o)
    }
}

/// The commands that help against each reason. `uec-fix@1` (REQ-UNC.UEC.EXPL-004) names more, which do
/// not help yet: `unc.list_profile@1` is not built.
pub fn fix_commands(reason: Uec0Reason) -> &'static [&'static str] {
    match reason {
        Uec0Reason::ModelMissing => &["unc.bind_model@1", "unc.declare_uncertainty@1"],
        Uec0Reason::UMissing => &["unc.propagate_auto@1", "unc.declare_uncertainty@1"],
        Uec0Reason::InstrumentMissing => &["unc.bind_instrument_model@1"],
    }
}

fn fixes(reason: Uec0Reason) -> Vec<FixAction> {
    let commands = fix_commands(reason);
    let hint = |c: &str| {
        let name = c.split('@').next().and_then(|n| n.split('.').nth(1)).unwrap_or(c);
        format!("fix.unc.{}.{name}", reason.wire())
    };
    commands.iter().map(|c| FixAction { command: (*c).to_owned(), hint: hint(c) }).collect()
}

/// Explains `statement` of `result` with at most `top` contributors.
pub(super) fn explain(result: &str, in_force: &InForce, top: u32) -> Result<Explanation, UecError> {
    if !(1..=MAX_TOP).contains(&top) {
        return Err(UecError::TopOutOfRange);
    }
    let statement = &in_force.statement;
    let class = statement.class();
    let mut out = Explanation {
        result: result.to_owned(),
        label: NOT_EVALUATED.to_owned(),
        class: class.wire().to_owned(),
        class_meaning: format!("unc.class.{}", class.wire().to_ascii_lowercase().replace('-', "")),
        reason: None,
        fixes: Vec::new(),
        method: None,
        contributors: Vec::new(),
        contributors_not_stated: class != EvidenceClass::Uec0
            && !statement.is_claimed()
            && statement.contributors().is_empty(),
        calculated_not_used: in_force.not_used.as_ref().map(InForceRow::of),
        declared_not_used: in_force.declared_not_used.as_ref().map(InForceRow::of),
        replaced: in_force.replaced.as_ref().map(InForceRow::of),
        warnings: in_force.warnings(),
        same_value_from: Vec::new(),
    };
    if class == EvidenceClass::Uec0 {
        let reason = statement.uec0_reason().ok_or(UecError::Internal("UEC-0 without a reason"))?;
        out.reason = Some(reason.wire().to_owned());
        out.fixes = fixes(reason);
        return Ok(out);
    }
    let incomplete = UecError::Internal("a statement above UEC-0 without method, unit or model");
    let (Some(method), Some(unit), Some(model)) = (statement.method(), statement.unit(), statement.model()) else {
        return Err(incomplete);
    };
    out.label = match method {
        fid_kunc::Method::Declared => "declared",
        fid_kunc::Method::SpecDerived => "derived from a specification",
        _ => "evaluated",
    }
    .to_owned();
    out.method = Some(MethodFacts {
        method: method.wire().to_owned(),
        claimed: statement.is_claimed(),
        by: statement.provenance().principal.clone(),
        author_kind: statement.provenance().principal_kind.map(|k| k.wire().to_owned()),
        unit: unit.to_owned(),
        u: statement.expanded().map(|e| shortest(e.value)),
        k: statement.expanded().map(|e| shortest(e.k)),
        k_assumed: in_force.k_assumed,
        u_std: statement.u_std().map(shortest),
        interval: statement.interval().map(|i| vec![shortest(i.low), shortest(i.high), shortest(i.p)]),
        model: format!("{}@{}#{}", model.id, model.semver, model.digest),
        lpu_validated_by_mc: statement.lpu_validated_by_mc(),
        nonlinearity: statement.nonlinearity().map(|n| n.verdict.wire().to_owned()),
        bias: statement.bias().map(shortest),
        marks: statement.marks().iter().map(|m| m.wire().to_owned()).collect(),
        notice: crate::propagate::notice_of(statement),
    });
    let mut rows: Vec<_> = statement.contributors().iter().collect();
    // Shares are finite and not below zero, so every pair has an order.
    rows.sort_by(|a, b| {
        let share = b.variance_share.partial_cmp(&a.variance_share).unwrap_or(Ordering::Equal);
        share.then_with(|| a.input_id.cmp(&b.input_id))
    });
    out.contributors = rows
        .into_iter()
        .take(top as usize)
        .map(|c| ContributorRow {
            input: c.input_id.clone(),
            variance_share: shortest(c.variance_share),
            u_contrib: shortest(c.u_contrib),
        })
        .collect();
    Ok(out)
}
