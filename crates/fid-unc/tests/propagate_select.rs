//! `UNC.PROP.SELECT` on a project in memory: which method, what the statement says, and what is attached.
//! `crates/fid-compose` runs the commands over the bus. The operator with a kink is a test operator.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::{to_canonical_bytes, CValue};
use fid_kunc::contrib::circle::{port, CircleParams, FitMethod, Output};
use fid_kunc::contrib::product::{Power, ProductParams};
use fid_kunc::dist::{Distribution, Quantity, UnitCode};
use fid_kunc::model::{CorrelationGroup, Edge, Endpoint, InPort, InputSourceKind};
use fid_kunc::{EvidenceClass, Mark, Method, PrincipalKind, SourceKind, UncertaintyStatement};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use fid_unc::propagate::select::{is_nonsmooth, COMPARE_METHODS, PROPAGATE_AUTO};
use fid_unc::propagate::{
    replay, Attached, CommitEvent, PropagateError, PROPAGATE_COMMIT, PROPAGATE_LPU, PROPAGATE_MCM,
};

const V: f64 = 0.010004;

fn sum() -> World {
    World::new(budget(&[("a", "length", normal(0.0, 3e-7, M)), ("b", "length", normal(0.0, 4e-7, M))]), &["a"])
}

fn ask(w: &World, command: &str, seed: u32) -> Result<CValue, PropagateError> {
    w.call(command, &[("result", CValue::Str("R-1".into())), ("seed", CValue::Num(f64::from(seed)))])
}

fn auto(w: &World) -> CValue {
    ask(w, PROPAGATE_AUTO, 7).unwrap()
}

fn commit(w: &World, seed: u32, kind: &str, digest: &str) -> Result<CValue, PropagateError> {
    let s = |t: &str| CValue::Str(t.to_owned());
    let params =
        [("result", s("R-1")), ("seed", CValue::Num(f64::from(seed))), ("kind", s(kind)), ("statement", s(digest))];
    w.call(PROPAGATE_COMMIT, &params)
}

/// The statement of an answer, read back as a reader of the project does.
fn statement(answer: &CValue) -> UncertaintyStatement {
    let made = UncertaintyStatement::parse_canonical(&to_canonical_bytes(get(answer, "statement")).unwrap()).unwrap();
    assert_eq!(made.digest().as_str(), text(answer, "statement_digest"));
    assert_eq!((made.selection_rule(), made.estimate_convention()), (Some("unc-select@2"), Some("est-policy@1")));
    assert_eq!((made.provenance().principal.as_ref(), made.provenance().proposal), (None, false));
    made
}

fn has(v: &CValue, key: &str) -> bool {
    matches!(v, CValue::Obj(o) if o.contains_key(key))
}

/// AC-1, the straight line: u = 0.3 um and 0.4 um give 0.5 um, with shares of 0.36 and 0.64.
#[test]
fn a_sum_is_propagated_linearly() {
    let got = auto(&sum());
    let made = statement(&got);
    assert_eq!((made.method(), made.class()), (Some(Method::Lpu), EvidenceClass::Uec1));
    assert!(texts(&got, "why").is_empty() && !has(&got, "mcm") && !has(&got, "lpu_validated_by_mc"));
    let u = made.u_std().unwrap();
    assert!((u - 5e-7).abs() < 1e-21);
    assert_eq!(made.expanded().map(|e| (e.value, e.k)), Some((2.0 * u, 2.0)));
    assert_eq!((made.interval(), made.bias(), made.lpu_validated_by_mc()), (None, None, None));
    assert!(made.nonlinearity().unwrap().lpu_reportable());
    let shares: Vec<(&str, f64)> =
        made.contributors().iter().map(|c| (c.input_id.as_str(), c.variance_share)).collect();
    assert!(shares.iter().zip([("a", 0.36), ("b", 0.64)]).all(|(g, w)| g.0 == w.0 && (g.1 - w.1).abs() < 1e-15));
    // Nothing confirms what the model says of its sources.
    let [source] = made.sources() else { panic!("{:?}", made.sources()) };
    assert!(source.unverified && source.kind == SourceKind::Declared);
    assert!(made.rests_on_uncharacterized_input() && made.rests_on_declared_input());
    assert!(made.binding().is_some());
    let kernel = text(get(&got, "lpu"), "kernel_manifest_digest");
    assert_eq!(made.kernel_manifest().map(Digest::as_str), Some(kernel.as_str()));
    assert_eq!(number(&got, "y"), V);
    // The seed changes no number here, but the statement says what it was calculated from.
    let other = ask(&sum(), PROPAGATE_AUTO, 8).unwrap();
    assert_eq!(get(&other, "uncertainty"), &{
        let CValue::Obj(mut o) = get(&got, "uncertainty").clone() else { panic!() };
        o.insert("statement_digest".into(), CValue::Str(text(&other, "statement_digest")));
        CValue::Obj(o)
    });
    assert_ne!(text(&other, "statement_digest"), text(&got, "statement_digest"));
}

/// AC-1 and AC-2, the kink: `y = |a + b|` at 0 with u = 0.5 um. The mean of the size of a normal variable is
/// `u sqrt(2/pi)`, so the trials are that much above the reported 0.
#[test]
fn a_kink_needs_trials_and_a_form_near_zero_discloses_its_bias() {
    let inputs = [("a", "length", normal(0.0, 3e-7, M)), ("b", "length", normal(0.0, 4e-7, M))];
    let got = auto(&World::new(kinked(&inputs, "form"), &[]));
    assert_eq!(texts(&got, "why"), ["nonsmooth_operator"]);
    let made = statement(&got);
    assert_eq!((made.method(), made.expanded(), number(&got, "y").to_bits()), (Some(Method::Mcm), None, 0));
    assert_eq!(get(&got, "bias_disclosed"), &CValue::Bool(true));
    let bias = made.bias().unwrap();
    assert_eq!(number(&got, "mean_minus_y"), bias);
    assert!((bias - 5e-7 * (2.0 / std::f64::consts::PI).sqrt()).abs() < 5e-9, "{bias}");
    let interval = made.interval().unwrap();
    assert!(interval.low > 0.0 && interval.p == 0.95);
    // No approximation is passed off as a share, and the surface shows the interval where U would be.
    assert!(made.contributors().is_empty() && !has(&got, "lpu"));
    let shown = get(&got, "uncertainty");
    assert_eq!(numbers(shown, "interval"), [interval.low, interval.high, 0.95]);
    assert!(!has(shown, "U"));
    // Of a length, which can be negative, no bias is disclosed.
    let length = auto(&World::new(kinked(&inputs, "length"), &[]));
    assert_eq!((get(&length, "bias_disclosed"), statement(&length).bias()), (&CValue::Bool(false), None));
}

/// REQ-004: linear propagation would do, but it does not show a bias. Far from zero it is used.
#[test]
fn a_straight_line_near_zero_is_run_as_trials() {
    let model = || of_kind(budget(&[("a", "length", normal(0.0, 3e-7, M))]), "form");
    let near = auto(&World::new(model(), &[]));
    assert_eq!((texts(&near, "why"), statement(&near).method()), (vec!["near_zero".to_owned()], Some(Method::Mcm)));
    assert!(statement(&near).bias().is_some());
    // A straight line has no bias, and the answer lets one see that this is what was found.
    let (bias, u) = (number(&near, "mean_minus_y"), number(&near, "mean_minus_y_u"));
    assert!(bias.abs() < 4.0 * u && u < 3e-9, "{bias} {u}");
    assert_eq!(statement(&auto(&World::new(model(), &["a"]))).method(), Some(Method::Lpu));
}

/// AC-3: a normal output is validated. A rectangular one has an interval of 0.95 a = 1.645 u, not 1.96 u.
#[test]
fn the_comparison_of_the_two_methods() {
    let got = ask(&sum(), COMPARE_METHODS, 7).unwrap();
    assert_eq!(get(&got, "lpu_validated_by_mc"), &CValue::Bool(true));
    assert!(has(&got, "lpu") && has(&got, "mcm"));
    let made = statement(&got);
    assert_eq!((made.method(), made.lpu_validated_by_mc()), (Some(Method::Lpu), Some(true)));
    assert!((number(get(&got, "validation"), "k") - 1.959964).abs() < 1e-6);

    let q = |value| Quantity { value, unit: M };
    let rect = Distribution::rect(q(-1e-6), q(1e-6)).unwrap();
    let w = World::new(budget(&[("a", "length", normal(0.0, 1e-9, M)), ("b", "length", rect)]), &["a"]);
    assert_eq!(statement(&auto(&w)).method(), Some(Method::Mcm), "the choice looks at the shapes");
    let got = ask(&w, COMPARE_METHODS, 7).unwrap();
    assert_eq!(get(&got, "lpu_validated_by_mc"), &CValue::Bool(false));
    assert_eq!((texts(&got, "why"), statement(&got).method()), (vec!["not_normal".into()], Some(Method::Mcm)));
    let ends = statement(&got).interval().unwrap();
    assert!((ends.high - ends.low - 1.9e-6).abs() < 2e-8, "{ends:?}");

    // With a kink there is no line to compare with, and that is said.
    let got = ask(&World::new(kinked(&[("a", "length", normal(0.0, 3e-7, M))], "length"), &[]), COMPARE_METHODS, 7);
    let got = got.unwrap();
    assert_eq!(text(get(&got, "validation"), "reason"), "no_derivative");
    assert_eq!(texts(&got, "why"), ["nonsmooth_operator", "no_derivative"]);
}

/// Random numbers with a normal distribution, from SplitMix64 and the method of Box and Muller.
struct Readings(u64);

impl Readings {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// The mean of `n` readings around 0 with a standard deviation of 1 um, and what they say its uncertainty is.
    fn mean(&mut self, n: usize) -> (f64, f64) {
        let angle = 2.0 * std::f64::consts::PI;
        let x: Vec<f64> =
            (0..n).map(|_| 1e-6 * (-2.0 * (1.0 - self.unit()).ln()).sqrt() * (angle * self.unit()).cos()).collect();
        let mean = x.iter().sum::<f64>() / n as f64;
        let s2 = x.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / (n - 1) as f64;
        (mean, (s2 / n as f64).sqrt())
    }
}

/// An input from repeated readings.
fn repeated(distribution: Distribution) -> World {
    let mut parts = budget(&[("a", "length", distribution)]);
    parts.inputs[0].source.as_mut().unwrap().kind = InputSourceKind::TypeADataset;
    World::new(parts, &["a"])
}

/// Three readings and k = 2: U holds the true value in P(|t| <= 2) = 81.6 % of the cases with 2 degrees of freedom, and
/// not in 95 %. So every such answer is held back, by both methods, and says what to do. With the scaled t distribution
/// of four readings it is P(|t| <= 2 sqrt 3) = 95.9 % with 3 degrees of freedom.
#[test]
fn few_readings_without_their_number_are_held_back() {
    let mut readings = Readings(7);
    let mut holds = |n: usize, distribution: &dyn Fn(f64) -> Distribution, marks: &[&str]| {
        let mut inside = 0;
        for _ in 0..1500 {
            let (mean, s) = readings.mean(n);
            let got = repeated(distribution(s)).call(PROPAGATE_LPU, &[("result", CValue::Str("R-1".into()))]).unwrap();
            assert_eq!(texts(&got, "marks"), marks);
            inside += u32::from(mean.abs() <= number(&got, "U"));
        }
        f64::from(inside) / 1500.0
    };
    let q = |value| Quantity { value, unit: M };
    let one = Quantity { value: 3.0, unit: UnitCode::One };
    let coverage = holds(3, &|s| normal(0.0, s, M), &["dof_unknown"]);
    assert!((coverage - 0.816).abs() < 0.03, "{coverage}");
    let coverage = holds(4, &|s| Distribution::scaled_t(q(0.0), q(s), one).unwrap(), &[]);
    assert!((coverage - 0.959).abs() < 0.02, "{coverage}");

    let w = repeated(normal(0.0, 3e-7, M));
    for got in [auto(&w), ask(&w, COMPARE_METHODS, 7).unwrap(), ask(&w, PROPAGATE_MCM, 7).unwrap()] {
        assert!(texts(&got, "held_back_by").contains(&"dof_unknown".to_owned()));
        let [advice] = texts(&got, "advice").try_into().unwrap();
        assert!(advice.starts_with("a comes from repeated readings") && advice.contains("scaled t"), "{advice}");
    }
    // What the advice asks for is not taken for a normal distribution: the trials decide.
    let four = auto(&repeated(Distribution::scaled_t(q(0.0), q(1.5e-7), one).unwrap()));
    assert_eq!((texts(&four, "why"), statement(&four).method()), (vec!["not_normal".into()], Some(Method::Mcm)));
}

/// The shares of correlated inputs: r = 0.5 gives two that add up to 1, and an input that lowers the variance has a
/// negative one, which a statement cannot hold. Then none is stated.
#[test]
fn shares_of_correlated_inputs() {
    let with = |r: f64| {
        let mut parts = budget(&[("a", "length", normal(0.0, 1e-7, M)), ("b", "length", normal(0.0, 4e-7, M))]);
        let matrix = vec![vec![1.0, r], vec![r, 1.0]];
        parts.correlations.push(CorrelationGroup { inputs: vec!["a".into(), "b".into()], matrix });
        statement(&auto(&World::new(parts, &["a"])))
    };
    let half = with(0.5);
    let shares: Vec<f64> = half.contributors().iter().map(|c| c.variance_share).collect();
    // 1 + 16 + 2 * 0.5 * 4 = 21 parts, of which a has 1 + 2 and b 16 + 2.
    assert!((shares[0] - 3.0 / 21.0).abs() < 1e-12 && (shares[1] - 18.0 / 21.0).abs() < 1e-12, "{shares:?}");
    assert!(with(-0.9).contributors().is_empty());
}

/// AC-6. The comparison has nothing to say then.
#[test]
fn without_a_model_a_result_is_not_evaluated() {
    let mut w = sum();
    w.unbind();
    let got = auto(&w);
    assert_eq!((text(&got, "class"), text(&got, "reason")), ("UEC-0".into(), "model_missing".into()));
    assert!(["uncertainty", "y", "lpu", "mcm"].iter().all(|k| !has(&got, k)));
    for refused in [ask(&w, COMPARE_METHODS, 7), commit(&w, 7, "auto", &text(&got, "statement_digest"))] {
        assert_eq!(refused.unwrap_err().code(), "model_missing");
    }
}

/// AC-4, AC-5 and AC-7.
#[test]
fn what_is_attached_is_what_was_shown() {
    let mut w = World::new(kinked(&[("a", "length", normal(0.0, 3e-7, M))], "length"), &["a"]);
    let shown = auto(&w);
    let digest = text(&shown, "statement_digest");
    // Another seed, another kind of call or another statement: nothing is committed, and the new one is named.
    let other = text(&ask(&w, PROPAGATE_AUTO, 8).unwrap(), "statement_digest");
    for (seed, statement) in [(8, &digest), (7, &other)] {
        let e = commit(&w, seed, "auto", statement).unwrap_err();
        assert_eq!(e.code(), "stale_statement");
        assert!(e.to_string().contains(if seed == 7 { &digest } else { &other }), "{e}");
    }
    assert_eq!(commit(&w, 7, "best", &digest).unwrap_err().code(), "bad_params");
    assert!(w.committed.borrow().0.is_empty());

    let done = commit(&w, 7, "auto", &digest).unwrap();
    let event = w.committed.borrow().0[0].clone();
    assert_eq!(event.calculated.as_str(), digest);
    assert_eq!(event.y, V);
    let (made, attached) = (statement(&shown), event.statement.clone());
    assert_eq!(text(get(&done, "attached"), "statement_digest"), attached.digest().as_str());
    assert_ne!(attached.digest().as_str(), digest, "it names who attached it");
    let mut parts = attached.to_parts();
    assert_eq!((parts.provenance.principal.as_deref(), parts.provenance.proposal), (Some("nightly"), true));
    assert_eq!(parts.provenance.principal_kind, Some(PrincipalKind::Script));
    parts.provenance = made.provenance().clone();
    assert_eq!(UncertaintyStatement::new(parts).unwrap(), made, "nothing else differs");

    // The same bytes again, from the journal alone.
    let bytes = event.to_canonical_bytes().unwrap();
    assert_eq!(CommitEvent::from_canonical_bytes(&bytes).unwrap(), event);
    assert_eq!(w.with(|ctx| replay(ctx, &bytes)), ReplayOutcome::Identical);
    let changed = String::from_utf8(bytes.clone()).unwrap().replace(r#""seed":"7""#, r#""seed":"8""#);
    assert_eq!(w.with(|ctx| replay(ctx, changed.as_bytes())), ReplayOutcome::NotReplayable);

    // Once is enough.
    w.statement = Some(attached.clone());
    // On another state something else comes out: there it would replace a statement.
    assert_eq!(w.with(|ctx| replay(ctx, &bytes)), ReplayOutcome::Divergent);
    assert_eq!(commit(&w, 7, "auto", &digest).unwrap_err().code(), "already_attached");
    // Another one replaces it and names it.
    let next = commit(&w, 8, "auto", &other).unwrap();
    assert_eq!(text(&next, "supersedes"), attached.digest().as_str());
}

/// D-072: what an agent attaches is in force at once, on its branch and on main, and the record names it. Nobody has to
/// adopt it. Whether an agent may write on a branch is for the bus to say.
#[test]
fn what_an_agent_attaches_counts_and_names_it() {
    for branch in ["main", "agent/assistant/1"] {
        attached_by_an_agent(branch);
    }
}

fn attached_by_an_agent(branch: &'static str) {
    let w = World::new(kinked(&[("a", "length", normal(0.0, 3e-7, M))], "length"), &["a"]);
    let digest = text(&auto(&w), "statement_digest");
    let who: &'static _ = Box::leak(Box::new(agent()));
    let done = w.with(|ctx| {
        (ctx.principal, ctx.branch) = (who, branch);
        let (seed, s) = (CValue::Num(7.0), |t: &str| CValue::Str(t.to_owned()));
        let params = [("result", s("R-1")), ("seed", seed), ("kind", s("auto")), ("statement", s(&digest))];
        let params = params.map(|(k, v)| (k.to_owned(), v)).into_iter().collect();
        fid_unc::propagate::dispatch(ctx, PROPAGATE_COMMIT, &CValue::Obj(params))
    });
    let done = done.unwrap();
    assert_eq!(get(&done, "in_force"), &CValue::Bool(true));
    let by_script = commit(&w, 7, "auto", &digest).unwrap();
    assert_eq!(texts(&done, "held_back_by"), texts(&by_script, "held_back_by"));
    let event = w.committed.borrow().0[0].clone();
    let from = event.statement.provenance();
    assert_eq!((from.principal.as_deref(), from.principal_kind), (Some("assistant"), Some(PrincipalKind::Agent)));
    assert_eq!((event.branch.as_str(), &from.adopted_by), (branch, &None));
}

/// An event that does not hold together is refused, whoever wrote it.
#[test]
fn a_changed_event_is_refused() {
    let w = sum();
    commit(&w, 7, "auto", &text(&auto(&w), "statement_digest")).unwrap();
    let event = w.committed.borrow().0[0].clone();
    let bytes = String::from_utf8(event.to_canonical_bytes().unwrap()).unwrap();
    for (from, to, why) in [
        (r#""by":"nightly""#, r#""by":"alice""#, "another principal"),
        (r#""author_kind":"script""#, r#""author_kind":"human""#, "another principal"),
        (r#""variance_share""#, r#""variance_shard""#, "malformed"),
        (event.calculated.as_str(), &format!("sha256:{}", "0".repeat(64)), "not the one that was calculated"),
        (r#""seed":"7""#, r#""seed":"07""#, "canonical"),
        (r#""kind":"auto""#, r#""kind":"best""#, "bad kind"),
        (r#""kind":"auto""#, r#""kind":"compared""#, "something else"),
        (r#""seed":"7""#, r#""seed":"8""#, "something else"),
        ("UEC-1", "UEC-0", ""),
    ] {
        assert!(bytes.contains(from), "{from}");
        let e = CommitEvent::from_canonical_bytes(bytes.replace(from, to).as_bytes()).unwrap_err();
        assert!(e.to_string().contains(why), "{from}: {e}");
    }
    // A claim is not what this command attaches.
    let claim = include_bytes!("../../../fixtures/unc/stmt/valid/uec1_declared.json");
    let mut forged = event;
    forged.statement = UncertaintyStatement::parse_canonical(claim).unwrap();
    let e = CommitEvent::from_canonical_bytes(&forged.to_canonical_bytes().unwrap()).unwrap_err();
    assert!(e.to_string().contains("not evaluated here"), "{e}");
}

/// A statement holds as long as every result it was made from is stored as it was.
#[test]
fn an_attached_statement_ends_with_its_results() {
    let w = sum();
    commit(&w, 7, "auto", &text(&auto(&w), "statement_digest")).unwrap();
    let mut event = w.committed.borrow().0[0].clone();
    let (own, other) = (event.result_digest, Digest::from_bytes([1; 32]));
    event.others.insert("R-2".into(), other);
    let made = event.statement.clone();
    let mut attached = Attached::default();
    attached.restore(event.clone());
    let stored = |a: Digest, b: Digest| move |id: &str, d: &Digest| *d == if id == "R-1" { a } else { b };
    assert_eq!(attached.of("R-1", "", &stored(own, other)), Ok(Some(&made)));
    assert_eq!(attached.of("R-1", "", &stored(other, other)), Ok(None));
    assert_eq!(attached.of("R-1", "", &stored(own, own)), Ok(None));
    // The same file in another stage is another measurement.
    assert_eq!(attached.of("R-1", "another", &stored(own, other)), Ok(None));
    // The last one counts, whoever attached it (D-072).
    let first = event.clone();
    event.statement = statement(&auto(&w));
    let last = event.statement.clone();
    attached.restore(event);
    assert_eq!(attached.of("R-1", "", &stored(own, other)), Ok(Some(&last)));
    attached.restore(first);
    assert_eq!(attached.of("R-1", "", &stored(own, other)), Ok(Some(&made)));
    // A decision names a statement by its digest, also after another one took its place.
    assert_eq!(attached.by_digest(&made.digest()), Some(&made));
    // What cannot be read stops its own result only.
    attached.restore_unreadable("R-1", "", "unknown_mark".into());
    assert_eq!(attached.of("R-1", "", &stored(own, other)), Err("unknown_mark"));
    assert_eq!(attached.of("R-2", "", &stored(own, other)), Ok(None));
}

/// Of the fits of this workspace, those with a kink are in the table, and the least-squares fits are not.
#[test]
fn the_table_knows_the_fits() {
    let cards = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fid-fit/cards");
    let (mut kinks, mut smooth) = (0, 0);
    for file in std::fs::read_dir(cards).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        let id = name.split('@').next().unwrap();
        let method = id.rsplit('.').next().unwrap();
        let known = method == "ls" || ["mz", "mc", "mi", "tan"].iter().any(|m| method.starts_with(m));
        assert!(known, "{id}: nobody has said whether it has a kink");
        assert_eq!(is_nonsmooth(id), method != "ls", "{id}");
        *(if method == "ls" { &mut smooth } else { &mut kinks }) += 1;
    }
    assert!(kinks > 10 && smooth > 5);
    assert!(!is_nonsmooth("unc.op.linear") && !is_nonsmooth("unc.op.stylus_radius") && is_nonsmooth("unc.op.max"));
}

/// A standard uncertainty of 0.99 um is the hardest to pin down to two digits. It still gets a statement.
#[test]
fn the_least_stable_uncertainty_has_a_statement() {
    let w = World::new(kinked(&[("a", "length", normal(0.0, 9.9e-7, M))], "length"), &["a"]);
    let stopped = w.call(PROPAGATE_MCM, &[("result", CValue::Str("R-1".into())), ("seed", CValue::Num(7.0))]).unwrap();
    assert_eq!(get(&stopped, "converged"), &CValue::Bool(false), "with the default of the other command");
    let got = auto(&w);
    assert!((statement(&got).u_std().unwrap() - 9.9e-7).abs() < 5e-9);
    assert!(number(get(&got, "mcm"), "trials") > 1e6);
}

/// Of a normal output the comparison holds for every seed. When the run stopped as soon as it was stable, about one
/// seed in seven failed at 0.3 um.
#[test]
fn a_good_straight_line_does_not_fail_by_chance() {
    let w = World::new(budget(&[("a", "length", normal(0.0, 3e-7, M))]), &["a"]);
    let failed = (0..30)
        .filter(|seed| get(&ask(&w, COMPARE_METHODS, *seed).unwrap(), "lpu_validated_by_mc") != &CValue::Bool(true));
    assert_eq!(failed.count(), 0);
}

/// AC-H2 on inputs that are not normal: whatever is propagated linearly passes the comparison. The first is the
/// counterexample that was found on 2026-12-22.
#[test]
fn what_is_propagated_linearly_passes_the_comparison() {
    let q = |value| Quantity { value, unit: M };
    let one = |value| Quantity { value, unit: UnitCode::One };
    let rect = |half: f64| Distribution::rect(q(-half), q(half)).unwrap();
    let n = |u| normal(0.0, u, M);
    let t = |s, nu| Distribution::scaled_t(q(0.0), q(s), one(nu)).unwrap();
    let v = 3f64.sqrt() * 1e-7;
    let cases: [(&str, Vec<Distribution>, Method); 12] = [
        // Their excess is zero together, and the comparison fails all the same.
        ("shapes that cancel", vec![t(1e-7 * (7.0 / 9.0_f64).sqrt(), 9.0), rect(v)], Method::Mcm),
        ("one large rectangle", vec![n(1e-9), rect(1e-6)], Method::Mcm),
        ("two equal rectangles", vec![n(1e-9), rect(5e-7), rect(5e-7)], Method::Mcm),
        ("half a rectangle", vec![n(3e-7), rect(5.2e-7)], Method::Mcm),
        ("an arcsine", vec![n(1e-7), Distribution::arcsine(q(-4e-7), q(4e-7)).unwrap()], Method::Mcm),
        ("a trapezoid", vec![n(1e-9), Distribution::trap(q(-1e-6), q(1e-6), one(0.5)).unwrap()], Method::Mcm),
        ("a leaning triangle", vec![n(1e-9), Distribution::tri(q(-1e-6), q(2e-6), q(-1e-6)).unwrap()], Method::Mcm),
        ("few readings", vec![n(1e-8), t(1e-7, 4.5)], Method::Mcm),
        ("very few readings", vec![n(1e-8), t(1e-7, 3.0)], Method::Mcm),
        ("many readings", vec![n(1e-7), t(1e-7, 200.0)], Method::Lpu),
        ("a small rectangle", vec![n(3e-7), rect(1e-7)], Method::Lpu),
        ("normal", vec![n(3e-7), n(2e-7)], Method::Lpu),
    ];
    for (name, inputs, method) in cases {
        let ids = ["a", "b", "c"];
        let inputs: Vec<_> = ids.iter().zip(inputs).map(|(id, d)| (*id, "length", d)).collect();
        let w = World::new(budget(&inputs), &["a"]);
        let got = auto(&w);
        let compared = get(&ask(&w, COMPARE_METHODS, 7).unwrap(), "lpu_validated_by_mc") == &CValue::Bool(true);
        assert!(statement(&got).method() != Some(Method::Lpu) || compared, "{name}: LPU, and the comparison fails");
        assert_eq!(statement(&got).method(), Some(method), "{name}");
        assert_eq!(texts(&got, "why") == ["not_normal"], method == Method::Mcm, "{name}");
    }
    // The Monte Carlo engine cannot draw rectangles that go together, so there the line is all there is.
    let of = |r: f64| {
        let mut parts =
            budget(&[("a", "length", n(2e-7)), ("b", "length", rect(2.4e-7)), ("c", "length", rect(2.4e-7))]);
        let matrix = vec![vec![1.0, r], vec![r, 1.0]];
        parts.correlations.push(CorrelationGroup { inputs: vec!["b".into(), "c".into()], matrix });
        World::new(parts, &["a"])
    };
    // The answer says so itself, and nothing can be released with it.
    let w = of(0.95);
    let lpu = w.call(PROPAGATE_LPU, &[("result", CValue::Str("R-1".into()))]).unwrap();
    let got = auto(&w);
    assert_eq!((statement(&got).method(), texts(&got, "why").len()), (Some(Method::Lpu), 0));
    assert_eq!(statement(&got).marks(), [Mark::ShapeNotChecked]);
    for answer in [&lpu, &got] {
        assert!(texts(answer, "held_back_by").contains(&"shape_not_checked".to_owned()));
        let [advice] = texts(answer, "advice").try_into().unwrap();
        assert!(advice.starts_with("b, c: ") && advice.contains("rest on a normal distribution"), "{advice}");
    }
    let e = ask(&w, COMPARE_METHODS, 7).unwrap_err();
    assert_eq!(e.code(), "no_trials");
    assert!(e.to_string().contains("b, c are correlated") && e.to_string().contains("nothing to compare"), "{e}");
}

/// UNC.MODEL.CONTRIB.PROD AC-5: `y = a b` has the variance `(a u_b)^2 + (b u_a)^2 + (u_a u_b)^2`. With small relative
/// uncertainties the last part is nothing and a straight line is good enough; with 20 % each it is not.
#[test]
fn a_product_is_linear_only_if_the_uncertainties_are_small() {
    // At 3 % the variance is right to 0.05 %, but the output leans and its mean is not in the middle any more.
    let cases = [
        (1e-4, Method::Lpu, vec![]),
        (0.03, Method::Mcm, vec!["not_normal"]),
        (0.2, Method::Mcm, vec!["second_order_needed", "not_normal"]),
    ];
    for (relative, method, why) in cases {
        let (ua, ub) = (V * relative, relative);
        let one = |value| Quantity { value, unit: UnitCode::One };
        let b = Distribution::normal(one(1.0), one(ub)).unwrap();
        let mut parts = budget(&[("a", "length", normal(V, ua, M)), ("b", "ratio", b)]);
        let term = |port: &str, unit| Power { port: port.into(), unit, power: 1 };
        let params = ProductParams::new(1.0, vec![term("a", M), term("b", UnitCode::One)], M).unwrap();
        let (id, version) = fid_kunc::contrib::product::ALGORITHM_ID.split_once('@').unwrap();
        let op = &mut parts.operators[0];
        (op.algorithm_id, op.algorithm_version, op.params) = (id.into(), version.into(), params.to_json());
        let got = auto(&World::new(parts, &["a"]));
        let made = statement(&got);
        assert_eq!(
            (made.method(), texts(&got, "why")),
            (Some(method), why.iter().map(|w| w.to_string()).collect()),
            "{relative}"
        );
        assert_eq!(number(&got, "y"), V);
        let want = V * relative * (2.0 + relative * relative).sqrt();
        let u = made.u_std().unwrap();
        assert!((u - want).abs() < if method == Method::Lpu { 1e-8 } else { 1e-2 } * want, "{u} {want}");
    }
}

/// UNC.MODEL.CONTRIB.CIRC AC-5: eight points with u = 1 um each. The least-squares diameter is a weighted sum, with
/// `2 u / sqrt(8)`; a roundness is not smooth and never below zero.
#[test]
fn a_fitted_circle_is_linear_only_with_least_squares() {
    let with = |points: u8, method, output, kind: &str| {
        let ports: Vec<String> = (0..points).map(usize::from).map(port).collect();
        let inputs: Vec<_> = ports.iter().map(|p| (p.as_str(), "length", normal(0.0, 1e-6, M))).collect();
        let mut parts = budget(&inputs);
        let directions = (0..points)
            .map(|i| (std::f64::consts::TAU * f64::from(i) / f64::from(points)).sin_cos())
            .map(|(y, x)| [x, y]);
        let params = CircleParams::new(directions.collect(), method, output).unwrap();
        let (id, version) = fid_kunc::contrib::circle::ALGORITHM_ID.split_once('@').unwrap();
        let op = &mut parts.operators[0];
        (op.algorithm_id, op.algorithm_version, op.params) = (id.into(), version.into(), params.to_json());
        op.ports_out[0].quantity_kind = kind.into();
        parts.outputs[0].quantity_kind = kind.into();
        World::new(parts, &[])
    };
    let model = |method, output, kind: &str| with(8, method, output, kind);
    let got = auto(&model(FitMethod::LeastSquares, Output::Diameter, "length"));
    let made = statement(&got);
    assert_eq!((texts(&got, "why").len(), made.method()), (0, Some(Method::Lpu)));
    assert!((made.u_std().unwrap() / (2e-6 / 8f64.sqrt()) - 1.0).abs() < 1e-14);

    let got = auto(&with(4, FitMethod::MinimumZone, Output::Roundness, "form"));
    let made = statement(&got);
    assert_eq!((texts(&got, "why"), made.method()), (vec!["no_derivative".into()], Some(Method::Mcm)));
    assert_eq!((get(&got, "bias_disclosed"), number(&got, "y").to_bits()), (&CValue::Bool(true), 0));
    let interval = made.interval().unwrap();
    // Four points around a square: the roundness is half of |r1 - r2 + r3 - r4|, with the mean u sqrt(2 / pi).
    let bias = 1e-6 * std::f64::consts::FRAC_2_PI.sqrt();
    assert!((made.bias().unwrap() / bias - 1.0).abs() < 0.01, "{:?}", made.bias());
    assert!(interval.low > 0.0 && made.expanded().is_none());

    // Which points carry any other circle depends on the form of the part, which no model has. Such a number holds back
    // a release and says why, by every command.
    assert!(texts(&got, "held_back_by").contains(&"form_not_in_model".to_owned()));
    for method in [FitMethod::MinimumZone, FitMethod::Circumscribed, FitMethod::Inscribed] {
        let few = [("result", CValue::Str("R-1".into())), ("seed", CValue::Num(7.0)), ("max_trials", CValue::Num(2e4))];
        let got = with(4, method, Output::Diameter, "length").call(PROPAGATE_MCM, &few).unwrap();
        for list in ["marks", "held_back_by"] {
            assert!(texts(&got, list).contains(&"form_not_in_model".to_owned()), "{method:?}: {list}");
        }
        let [advice] = texts(&got, "advice").try_into().unwrap();
        assert!(advice.contains("form of the part") && advice.contains("unc.derive_circle_model@1"), "{advice}");
    }
    let got = auto(&with(4, FitMethod::MinimumZone, Output::Diameter, "length"));
    // No input has the measured value here, which is a doubt of its own.
    assert_eq!(texts(&got, "held_back_by"), ["form_not_in_model", "value_differs"]);
    assert_eq!(statement(&got).marks(), [Mark::FormNotInModel, Mark::ValueDiffers]);
    let got = auto(&model(FitMethod::LeastSquares, Output::Diameter, "length"));
    assert_eq!(texts(&got, "held_back_by"), ["value_differs"]);
    assert_eq!(statement(&got).marks(), [Mark::ValueDiffers]);
}

/// `y = x + s x^2 / u`, with x of the standard uncertainty u around zero.
fn curved(u: f64, s: f64) -> World {
    let mut parts = budget(&[("x", "length", normal(0.0, u, M))]);
    // x x / u: the third length is a constant, written as a very narrow distribution.
    let scale = u / s;
    parts.inputs.extend(budget(&[("k", "length", normal(scale, scale * 1e-9, M))]).inputs);
    let powers = [("x", 2), ("k", -1)].map(|(port, power)| Power { port: port.into(), unit: M, power });
    let square = ProductParams::new(1.0, powers.to_vec(), M).unwrap();
    let (id, version) = fid_kunc::contrib::product::ALGORITHM_ID.split_once('@').unwrap();
    let sum = budget(&[("x", "length", normal(0.0, u, M)), ("bend", "length", normal(0.0, u, M))]);
    let mut op = parts.operators[0].clone();
    let port = |name: &str| InPort { name: name.into(), ..op.ports_in[0].clone() };
    let ports_in = vec![port("x"), port("k")];
    (op.id, op.algorithm_id, op.algorithm_version) = ("square".into(), id.into(), version.into());
    (op.params, op.ports_in) = (square.to_json(), ports_in);
    parts.operators = vec![op, sum.operators[0].clone()];
    let at = |node: &str, port: &str| Endpoint { node: node.into(), port: port.into() };
    let edge = |a: (&str, &str), b: (&str, &str)| Edge { from: at(a.0, a.1), to: at(b.0, b.1) };
    parts.edges = vec![
        edge(("x", "value"), ("square", "x")),
        edge(("k", "value"), ("square", "k")),
        edge(("x", "value"), ("sum", "x")),
        edge(("square", "y"), ("sum", "bend")),
        edge(("sum", "y"), ("out", "value")),
    ];
    World::new(parts, &[])
}

/// U = 2 u is too small on one side for an output that leans: a right triangle ends 2.157 u from its mean, and a curved
/// model at the limit of `linear_adequate` 2.231 u from the value. So neither is propagated linearly by default.
#[test]
fn a_leaning_output_is_not_propagated_linearly() {
    let q = |value| Quantity { value, unit: M };
    let right = Distribution::tri(q(0.0), q(3e-6), q(0.0)).unwrap();
    let triangle = World::new(budget(&[("a", "length", normal(0.0, 1e-9, M)), ("b", "length", right)]), &["a"]);
    for (name, w, far) in [("triangle", triangle, 2.157), ("curved", curved(1e-6, 0.069), 2.231)] {
        let lpu = w.call(PROPAGATE_LPU, &[("result", CValue::Str("R-1".into()))]).unwrap();
        assert_eq!(text(&lpu, "linearity"), "linear_adequate", "{name}: the old rule took it");
        let got = auto(&w);
        assert_eq!((texts(&got, "why"), statement(&got).method()), (vec!["not_normal".into()], Some(Method::Mcm)));
        let made = statement(&got);
        let end = (made.interval().unwrap().high - number(&got, "y")) / number(&lpu, "u_c");
        // The middle of the triangle is its mean, and the value is that.
        // The run stops at half a unit of the second digit, here 0.05 u.
        assert!((end - far).abs() < 0.05, "{name}: {end}");
    }
    assert_eq!(statement(&auto(&curved(1e-6, 1e-5))).method(), Some(Method::Lpu));
}

/// `y = a + 0.001 (x_1^2 + ... + x_60^2)` in standard uncertainties: no term shows, and together they move the mean by
/// 0.06 u, more than the tolerance of 0.05 u.
#[test]
fn many_small_curves_move_the_mean_together() {
    let names: Vec<String> = (0..60).map(|i| format!("x{i}")).collect();
    let all: Vec<_> = std::iter::once("a").chain(names.iter().map(String::as_str)).collect();
    let mut parts = budget(&all.iter().map(|n| (*n, "length", normal(0.0, 1e-6, M))).collect::<Vec<_>>());
    // x x / k: the length k = 1 mm is a constant, written as a very narrow distribution.
    parts.inputs.extend(budget(&[("k", "length", normal(1e-3, 1e-12, M))]).inputs);
    let (id, version) = fid_kunc::contrib::product::ALGORITHM_ID.split_once('@').unwrap();
    let at = |node: &str, port: &str| Endpoint { node: node.into(), port: port.into() };
    for name in &names {
        let powers = [(name.as_str(), 2), ("k", -1)].map(|(port, power)| Power { port: port.into(), unit: M, power });
        let square = ProductParams::new(1.0, powers.to_vec(), M).unwrap();
        let mut op = parts.operators[0].clone();
        op.id = format!("of-{name}");
        (op.algorithm_id, op.algorithm_version, op.params) = (id.into(), version.into(), square.to_json());
        op.ports_in.retain(|p| p.name == *name);
        op.ports_in.push(InPort { name: "k".into(), ..op.ports_in[0].clone() });
        parts.edges.push(Edge { from: at("k", "value"), to: at(&op.id, "k") });
        let old = parts.edges.iter_mut().find(|e| e.from.node == *name).unwrap();
        *old = Edge { from: at(name, "value"), to: at(&op.id, name) };
        parts.edges.push(Edge { from: at(&op.id, "y"), to: at("sum", name) });
        parts.operators.push(op);
    }
    let w = World::new(parts, &[]);
    let lpu = w.call(PROPAGATE_LPU, &[("result", CValue::Str("R-1".into()))]).unwrap();
    assert_eq!(text(&lpu, "linearity"), "linear_adequate");
    let got = auto(&w);
    assert_eq!((texts(&got, "why"), statement(&got).method()), (vec!["not_normal".into()], Some(Method::Mcm)));
}

/// A t distribution with 5 degrees of freedom has longer tails than the normal one of the same standard uncertainty.
/// At 95 % the two differ by 0.03 u only and the comparison can pass, but a "0.999" of the normal one is 0.9948. So the
/// statement is that of the trials, and gives no leave to use a normal one.
#[test]
fn degrees_of_freedom_are_not_taken_for_a_normal_distribution() {
    let q = |value| Quantity { value, unit: M };
    let t = Distribution::scaled_t(q(0.0), q(1e-7), Quantity { value: 5.0, unit: UnitCode::One }).unwrap();
    let w = World::new(budget(&[("a", "length", normal(0.0, 1e-10, M)), ("b", "length", t)]), &["a"]);
    for command in [PROPAGATE_AUTO, COMPARE_METHODS] {
        let got = ask(&w, command, 7).unwrap();
        let made = statement(&got);
        assert_eq!((texts(&got, "why"), made.method()), (vec!["not_normal".into()], Some(Method::Mcm)), "{command}");
        assert_eq!((made.lpu_validated_by_mc(), made.expanded()), (None, None));
    }
}
