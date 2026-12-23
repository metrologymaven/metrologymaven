//! KRN.MAN.ASM: calls by ID give what the functions give, and bytes have one meaning.
//!
//! `fixtures/man/asm/calls-v1.txt` comes from `make_fixtures.py`, which encodes points and
//! parameters by itself. `golden-v1.txt` pins the answers for every target; regenerate with
//! `KRN_MAN_ASM_WRITE=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_fit::contract::{encode, Constraint, FitParams, Method, PointsView, Weights};
use fid_fit::proof::NOT_PROVEN;
use fid_kci::kci::sha256::sha256_digest;
use fid_kci::{evaluate, AlgorithmId, Digest, KernelCall, KernelError};
use fid_kernel::fits::{call, FITS};
use fid_kernel::settings::{self, Settings, SETTINGS_FITS};
use fid_kernel::{params, points, table};
use fid_solv::nlls;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/man/asm/");

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("{FIX}{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

struct Case {
    name: String,
    text: String,
    call: KernelCall,
}

/// The value of member `name`, a string without escapes.
fn member<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.split_once(&format!("\"{name}\":\"")).map(|(_, rest)| rest.split_once('"').unwrap().0)
}

fn cases() -> Vec<Case> {
    let text = read("calls-v1.txt");
    let rows = text.lines().filter(|l| !l.starts_with('#'));
    rows.map(|l| {
        let (name, text) = l.split_once('\t').unwrap();
        // One input for a fit, one for each port of an operator.
        let blobs = text.split("{\"bytes\":").skip(1).map(|rest| {
            let rest = format!("\"bytes\":{rest}");
            (unhex(member(&rest, "bytes").unwrap()), Digest::parse(member(&rest, "sha256").unwrap()).unwrap())
        });
        let call = KernelCall {
            algorithm: AlgorithmId::parse(member(text, "algorithm").unwrap()).unwrap(),
            params: unhex(member(text, "params").unwrap()),
            seed: member(text, "seed").map(|s| s.parse().unwrap()),
            inputs: blobs.collect(),
        };
        Case { name: name.to_owned(), text: text.to_owned(), call }
    })
    .collect()
}

fn case(name: &str) -> KernelCall {
    cases().into_iter().find(|c| c.name == name).unwrap().call
}

fn case_of(id: &AlgorithmId) -> KernelCall {
    cases().into_iter().find(|c| c.call.algorithm == *id).unwrap_or_else(|| panic!("{id}")).call
}

/// The same answers on every target, in the form that the WASM runner reads.
#[test]
fn golden() {
    let table = table().unwrap();
    let mut out = String::from(
        "# KRN.MAN.ASM: the calls of calls-v1.txt with the kernel's answers, for every target. Written by\n\
         # crates/fid-kernel/tests/calls.rs with KRN_MAN_ASM_WRITE=1. CC-BY-4.0. Format: that of fixtures/man/wasm.\n",
    );
    for c in cases() {
        let (code, answer) = match evaluate(&table, &c.call) {
            Ok(r) => (0, String::from_utf8(r.canonical_json()).unwrap()),
            Err(e) => (1, format!("{{\"error\":\"{}\",\"reason\":\"{}\"}}", e.code(), e.reason().unwrap())),
        };
        out += &format!("{}\tany\t{}\t{code}\t{answer}\n", c.name, c.text);
    }
    if std::env::var_os("KRN_MAN_ASM_WRITE").is_some() {
        std::fs::write(format!("{FIX}golden-v1.txt"), &out).unwrap();
    }
    let want = read("golden-v1.txt");
    for (got, want) in out.lines().zip(want.lines()) {
        assert!(got == want, "{}", got.split('\t').next().unwrap());
    }
    assert_eq!(out.len(), want.len());
}

/// Whether a fit takes about where the axis points. One that does not refuses it, and none passes over it.
fn takes_near(fit: &dyn fid_fit::contract::Fit, c: &KernelCall, method: Method) -> bool {
    let pts = points::decode(&c.inputs[0].0).unwrap();
    let mut p = FitParams::new(method);
    p.constraints.push(Constraint::NearAxisDirection([0.0, 0.0, 1.0]));
    match fit.fit(&pts.view().unwrap(), &p, c.seed) {
        Err(fid_fit::contract::FitError::InvalidParams { field }) => {
            assert_eq!(field, "constraints", "{}", c.algorithm);
            false
        }
        _ => true,
    }
}

/// Every registered fit is in the fixture, and its call gives the bytes of a direct call.
#[test]
fn a_call_gives_what_the_function_gives() {
    let table = table().unwrap();
    for f in &FITS {
        let id = f.fit().algorithm_id();
        let c = case_of(&id);
        let pts = points::decode(&c.inputs[0].0).unwrap();
        let p = params::decode(&c.params, f.method()).unwrap();
        let direct = f.fit().fit(&pts.view().unwrap(), &p, c.seed).unwrap();
        let answer = evaluate(&table, &c).unwrap();
        assert!(answer.optimum().is_some(), "{id}");
        assert_eq!(answer.output(), encode(&direct).unwrap(), "{id}");
        // And the typed way to a call gives the same call as the fixture's encoder.
        assert_eq!(call(&id, &pts.view().unwrap(), &p, c.seed).unwrap(), c, "{id}");
    }
}

/// The same for the fits with settings; settings of another kind, a seed too many or none are refused, and so is
/// every other way to write the bytes.
#[test]
fn a_fit_with_settings() {
    use fid_kci::KernelAlgorithm;
    let table = table().unwrap();
    for f in &SETTINGS_FITS {
        let id = f.id();
        let c = case_of(&id);
        let pts = points::decode(&c.inputs[0].0).unwrap();
        let view = pts.view().unwrap();
        let (p, s) = settings::decode(&c.params, f.method()).unwrap();
        let (direct, flag) = f.with(&s).unwrap().fit_flagged(&view, &p, c.seed).unwrap();
        assert_eq!(direct.algorithm, id);
        let answer = evaluate(&table, &c).unwrap();
        assert_eq!(answer.output(), encode(&direct).unwrap(), "{id}");
        let (_, words) = f.with(&s).unwrap().fit_judged(&view, &p, c.seed).unwrap();
        assert_eq!(answer.optimum(), Some(words), "{id}");
        assert!(!flag || words == NOT_PROVEN, "{id}");
        assert_eq!(settings::call(&id, &view, &p, &s, c.seed).unwrap(), c, "{id}");
        assert_eq!(call(&id, &view, &p, c.seed).unwrap_err(), KernelError::UnknownAlgorithm(id.clone()));

        let seed = if f.seeded() { None } else { Some(0) };
        let want = invalid(if f.seeded() { "seed_required" } else { "seed_not_accepted" });
        assert_eq!(evaluate(&table, &KernelCall { seed, ..c.clone() }).unwrap_err(), want, "{id}");
        assert_eq!(settings::call(&id, &view, &p, &s, seed).unwrap_err(), want, "{id}");
        let other = match s {
            Settings::Trust { .. } => Settings::Outward { outward: [0.0, 0.0, 1.0], side_tol: 1e-12, rock_tol: 1e-9 },
            _ => Settings::Trust { tr_fraction: 0.2, boundary_tol: 1e-9 },
        };
        assert_eq!(settings::call(&id, &view, &p, &other, c.seed).unwrap_err(), invalid("settings"), "{id}");
        assert_eq!(
            takes_near(&*f.with(&s).unwrap(), &c, f.method()),
            id.to_string() == "fit.cylinder.mi@1.0.0",
            "{id}"
        );
        // The parameters alone are not a call of this fit, and no bytes less, more or changed are the same call.
        let plain = params::encode(&p).unwrap();
        assert_eq!(settings::decode(&plain, f.method()).unwrap_err(), invalid("malformed_params"), "{id}");
        for i in 0..c.params.len() {
            assert!(settings::decode(&c.params[..i], f.method()).is_err(), "{id} {i}");
            let (before, after) = c.params.split_at(i);
            let byte = after[0];
            for middle in [vec![byte ^ 1], vec![byte ^ 0x20], vec![], vec![byte, byte]] {
                let bytes = [before, &middle, &after[1..]].concat();
                // Refused, or what the encoder writes for the value that was read.
                if let Ok((p, s)) = settings::decode(&bytes, f.method()) {
                    assert_eq!(settings::encode(&p, &s).unwrap(), bytes, "{id} {i}");
                }
            }
        }
        let more = [&c.params[..], b"}"].concat();
        assert_eq!(settings::decode(&more, f.method()).unwrap_err(), invalid("malformed_params"), "{id}");
    }
}

/// What the settings hold is checked before the points are looked at.
#[test]
fn wrong_settings_are_named() {
    let bad = |id: &str, change: fn(&mut Settings), want: &'static str| {
        let c = case_of(&AlgorithmId::parse(id).unwrap());
        let method = SETTINGS_FITS.iter().find(|f| fid_kci::KernelAlgorithm::id(*f) == c.algorithm).unwrap().method();
        let (p, mut s) = settings::decode(&c.params, method).unwrap();
        change(&mut s);
        let mut c = c;
        c.params = settings::encode(&p, &s).unwrap();
        c.inputs[0].0.push(0);
        c.inputs[0].1 = sha256_digest(&c.inputs[0].0);
        assert_eq!(reason(evaluate(&table().unwrap(), &c).unwrap_err()), want, "{id} {s:?}");
    };
    let away = |s: &mut Settings| {
        if let Settings::Outward { outward, .. } = s {
            *outward = [0.0; 3];
        }
    };
    let below = |s: &mut Settings| {
        if let Settings::Outward { side_tol, .. } | Settings::Round { side_tol, .. } = s {
            *side_tol = -1e-12;
        }
    };
    let region = |s: &mut Settings| {
        if let Settings::Trust { tr_fraction, .. } = s {
            *tr_fraction = f64::NAN;
        }
    };
    for id in ["fit.circle2.mi@1.0.0", "fit.sphere.mi@1.0.0", "fit.cylinder.mi@1.0.0"] {
        bad(id, region, "tr_fraction");
    }
    for id in ["fit.line2.tan_l2@1.0.0", "fit.plane.tan_l1@1.0.0", "fit.cylinder.tan_minimax@1.0.0"] {
        bad(id, below, "side_tol");
    }
    for id in ["fit.line2.tan_minimax@1.0.0", "fit.plane.tan_minimax@1.0.0"] {
        bad(id, away, "invalid_direction");
    }
}

/// A seed is there exactly if the fit draws random starts, and the parameters are refused for what
/// they are, whatever the points look like.
#[test]
fn seeds_and_constraints_are_checked_first() {
    let table = table().unwrap();
    let all = [
        Constraint::FixedAxisDirection([0.0, 0.0, 1.0]),
        Constraint::FixedRadius(0.0125),
        Constraint::ProjectionPlane { p: [0.0; 3], n: [0.0, 0.0, 1.0] },
    ];
    let mut taken = Vec::new();
    for f in &FITS {
        let id = f.fit().algorithm_id();
        let good = case_of(&id);
        let mut c = good.clone();
        c.seed = if f.seeded() { None } else { Some(0) };
        let want = invalid(if f.seeded() { "seed_required" } else { "seed_not_accepted" });
        assert_eq!(evaluate(&table, &c).unwrap_err(), want, "{id}");
        let pts = points::decode(&good.inputs[0].0).unwrap();
        let typed = params::decode(&c.params, f.method()).unwrap();
        assert_eq!(call(&id, &pts.view().unwrap(), &typed, c.seed).unwrap_err(), want, "{id}");

        let mut row = String::new();
        for set in 0..8 {
            let mut p = FitParams::new(f.method());
            p.constraints = (0..3).filter(|i| (set >> i) & 1 == 1).map(|i| all[i]).collect();
            let mut c = good.clone();
            c.params = params::encode(&p).unwrap();
            c.inputs[0].0.push(0);
            c.inputs[0].1 = sha256_digest(&c.inputs[0].0);
            let takes = match evaluate(&table, &c).unwrap_err() {
                KernelError::InvalidParams { reason } => {
                    assert!(reason.starts_with("constraints"), "{id} {reason}");
                    false
                }
                e => {
                    assert_eq!(reason(e), "malformed_points", "{id}");
                    true
                }
            };
            row.push(if takes { '1' } else { '0' });
            assert_eq!(call(&id, &pts.view().unwrap(), &p, good.seed).is_ok(), takes, "{id} {set}");
        }
        taken.push(format!("{id} {row}"));
        let near = takes_near(f.fit(), &good, f.method());
        assert_eq!(near, id.feature == "cylinder" && id.method != "mz", "{id}");
    }
    // Sets of constraints: none, axis, radius, both, plane, plane and axis, plane and radius, all.
    let want = [
        "fit.point.ls@1.0.0 10000000",
        "fit.line2.ls@1.0.0 10001000",
        "fit.line3.ls@1.0.0 11000000",
        "fit.plane.ls@1.0.0 11000000",
        "fit.circle2.ls@1.0.0 10101010",
        "fit.circle3.ls@1.0.0 10100000",
        "fit.sphere.ls@1.0.0 10100000",
        "fit.ellipse.ls@1.0.0 10001000",
        "fit.cylinder.ls@1.0.0 11110000",
        "fit.cone.ls@1.0.0 10000000",
        "fit.line2.mz@1.0.0 11001100",
        "fit.plane.mz@1.0.0 11000000",
        "fit.line3.mz@1.0.0 11000000",
        "fit.circle2.mz@1.0.0 10001000",
        "fit.cylinder.mz@1.0.0 10000000",
        "fit.cylinder.mc@1.0.0 11000000",
        "fit.circle2.mc@1.0.0 10001000",
        "fit.sphere.mc@1.0.0 10000000",
        "fit.sphere.mz@1.0.0 10000000",
        "fit.slot.ls@1.0.0 10001000",
        "fit.rectangle.ls@1.0.0 10001000",
        "fit.cone.mz@1.0.0 10000000",
        "fit.ellipse.mz@1.0.0 10001000",
        "fit.slot.mz@1.0.0 10001000",
        "fit.torus.ls@1.0.0 10000000",
        "fit.paraboloid.ls@1.0.0 10000000",
        "fit.rectangle.mz@1.0.0 10001000",
    ];
    assert_eq!(taken, want);
}

fn invalid(reason: &'static str) -> KernelError {
    KernelError::InvalidParams { reason }
}

fn reason(e: KernelError) -> &'static str {
    match e {
        KernelError::InvalidParams { reason } => reason,
        KernelError::Algorithm(f) => f.code,
        e => panic!("{e}"),
    }
}

// ------------------------------------------------------------------ parameters

/// Every combination of constraints comes back, and so does every setting.
#[test]
fn parameters_round_trip() {
    let all = [
        Constraint::FixedAxisDirection([0.0, -0.6, 0.8]),
        Constraint::FixedRadius(0.0125),
        Constraint::NearAxisDirection([0.0, 0.5, 0.75]),
        Constraint::ProjectionPlane { p: [1.0, 2.0, -3.0], n: [0.0, 0.0, 1.0] },
    ];
    for set in 0..16 {
        // An axis that is held and one that is only near do not go together.
        if set & 5 == 5 {
            continue;
        }
        let mut p = FitParams::new(Method::MinimumZone);
        p.constraints = (0..4).filter(|i| (set >> i) & 1 == 1).map(|i| all[i]).collect();
        p.nlls.method = nlls::Method::GaussNewton;
        (p.nlls.max_iter, p.nlls.tol_grad, p.nlls.tol_step, p.nlls.tol_cost) = (0, 1e-3, 2e-3, 3e-3);
        (p.nlls.cond_limit, p.nlls.rank_tol, p.nlls.lm_tau) = (4e3, 5e-3, 6e-3);
        let t = &mut p.thresholds;
        (t.rank_tol, t.min_coverage, t.eig_ratio_max, t.planarity_ratio_min, t.cond_max) = (0.1, 0.2, 0.3, 4.0, 5.0);
        let bytes = params::encode(&p).unwrap();
        assert_eq!(params::decode(&bytes, Method::MinimumZone).unwrap(), p, "{set}");
        // The order in which the caller names constraints does not matter.
        p.constraints.reverse();
        assert_eq!(params::encode(&p).unwrap(), bytes, "{set}");
    }
}

/// Bytes are either refused or exactly what the encoder writes for their meaning: every byte of
/// two encodings replaced, left out and doubled, and every cut.
#[test]
fn parameters_have_one_encoding() {
    let mut accepted = 0;
    let mut try_one = |b: &[u8]| {
        if let Ok(p) = params::decode(b, Method::LeastSquares) {
            assert_eq!(params::encode(&p).unwrap(), b, "{}", String::from_utf8_lossy(b));
            accepted += 1;
        }
    };
    for bytes in [case("circle2").params, case("cylinder-axis").params] {
        for i in 0..bytes.len() {
            try_one(&bytes[..i]);
            let mut b = bytes.clone();
            b.remove(i);
            try_one(&b);
            b.insert(i, bytes[i]);
            b.insert(i, bytes[i]);
            try_one(&b);
            for c in *b"0159afAF\"{},: \n\0" {
                let mut b = bytes.clone();
                b[i] = c;
                try_one(&b);
            }
        }
        try_one(&[bytes.as_slice(), b" "].concat());
    }
    // Other digits of the numbers are other values and not errors.
    assert!(accepted > 1000, "{accepted}");
}

#[test]
fn parameters_out_of_range() {
    let text = String::from_utf8(case("circle2").params).unwrap();
    let hex = |x: f64| format!("{:016x}", x.to_bits());
    let with = |from: &str, to: &str| {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        params::decode(text.replace(from, to).as_bytes(), Method::LeastSquares).map(|_| ()).map_err(reason)
    };
    let number = |name: &str, old: f64, new: f64| {
        with(&format!("\"{name}\":\"{}\"", hex(old)), &format!("\"{name}\":\"{}\"", hex(new)))
    };
    assert_eq!(number("cond_max", 1e8, 2e8), Ok(()));
    assert_eq!(number("cond_max", 1e8, 0.5), Err("thresholds.cond_max"));
    assert_eq!(number("cond_max", 1e8, f64::NAN), Err("thresholds.cond_max"));
    assert_eq!(number("lm_tau", 1e-3, f64::INFINITY), Err("nlls.lm_tau"));
    assert_eq!(number("tol_cost", 1e-14, -0.0), Err("negative_zero"));
    assert_eq!(number("tol_cost", 1e-14, 0.0), Ok(()));
    assert_eq!(number("fixed_radius", 0.0125, -0.0125), Err("constraints.fixed_radius"));
    assert_eq!(with("\"200\"", "\"1000001\""), Err("nlls.max_iter"));
    for bad in ["\"0200\"", "\"\"", "\"+200\"", "200", "\"99999999999999999999999\""] {
        assert_eq!(with("\"200\"", bad), Err("malformed_params"), "{bad}");
    }
    assert_eq!(with("fit-params@1", "fit-params@2"), Err("malformed_params"));
    assert_eq!(with("\"uniform\"", "[]"), Err("malformed_params"));

    let mut weighted = FitParams::new(Method::LeastSquares);
    // An empty list too: it must not become the word for equal weights.
    for weights in [vec![1.0], vec![]] {
        weighted.weights = Weights::PerPoint(weights);
        assert_eq!(params::encode(&weighted).map_err(reason), Err("weights"));
    }
    let mut twice = FitParams::new(Method::LeastSquares);
    twice.constraints = vec![Constraint::FixedRadius(1.0), Constraint::FixedRadius(2.0)];
    assert_eq!(params::encode(&twice).map_err(reason), Err("constraints"));
    // The encoder writes the one zero there is.
    let mut zero = FitParams::new(Method::LeastSquares);
    zero.constraints = vec![Constraint::FixedAxisDirection([-0.0, 0.0, 1.0])];
    let bytes = params::encode(&zero).unwrap();
    let back = params::decode(&bytes, Method::LeastSquares).unwrap();
    assert_eq!(back.fixed_axis_direction().unwrap()[0].to_bits(), 0);
}

// ------------------------------------------------------------------ points

#[test]
fn points_round_trip() {
    let xyz = [1.0, -0.0, 3.0, 4.0, 5.5, -6.0];
    let normals = [0.0, 0.0, 1.0, -0.0, -1.0, 0.0];
    for n in [None, Some(&normals[..])] {
        let bytes = points::encode(&PointsView::new(&xyz, n).unwrap()).unwrap();
        assert_eq!(bytes.len(), 16 + 48 * (1 + usize::from(n.is_some())));
        let back = points::decode(&bytes).unwrap();
        let view = back.view().unwrap();
        assert_eq!((view.xyz(), view.normals()), (&xyz[..], n));
        assert!(view.xyz().iter().chain(view.normals().unwrap_or(&[])).all(|x| x.to_bits() != 1 << 63));
        assert_eq!(points::encode(&view).unwrap(), bytes);
    }
    let none = points::encode(&PointsView::new(&[], None).unwrap()).unwrap();
    assert_eq!(none, b"FIDPTS\x01\x00\0\0\0\0\0\0\0\0");
    assert_eq!(points::decode(&none).unwrap().view().unwrap().len(), 0);
}

#[test]
fn points_are_refused() {
    let good = points::encode(&PointsView::new(&[1.0, 2.0, 3.0], None).unwrap()).unwrap();
    let code = |b: &[u8]| points::decode(b).and_then(|p| p.view().map(|_| ())).map_err(reason);
    assert_eq!(code(&good), Ok(()));
    for i in 0..good.len() {
        assert_eq!(code(&good[..i]), Err("malformed_points"), "{i}");
    }
    assert_eq!(code(&[good.as_slice(), b"\0"].concat()), Err("malformed_points"));
    let with = |i: usize, b: &[u8]| {
        let mut v = good.clone();
        v[i..i + b.len()].copy_from_slice(b);
        code(&v)
    };
    // Every bit of the header counts. A count whose size overflows is refused and not allocated.
    for (i, byte) in good.iter().enumerate().take(16) {
        for bit in 0..8 {
            assert_eq!(with(i, &[byte ^ (1 << bit)]), Err("malformed_points"), "{i} {bit}");
        }
    }
    for n in [u64::MAX, u64::MAX / 24 + 1, u64::MAX / 24 + 2, u64::MAX / 48 + 1] {
        assert_eq!(with(8, &n.to_le_bytes()), Err("malformed_points"), "{n}");
    }
    for (x, want) in [
        (-0.0, "negative_zero"),
        (f64::NAN, "non_finite"),
        (f64::NEG_INFINITY, "non_finite"),
        (f64::MIN_POSITIVE / 2.0, "subnormal"),
    ] {
        assert_eq!(with(24, &x.to_le_bytes()), Err(want), "{x}");
    }
    // A normal that is not one.
    let mut v = points::encode(&PointsView::new(&[1.0, 2.0, 3.0], Some(&[0.0, 0.0, 1.0])).unwrap()).unwrap();
    assert_eq!(code(&v), Ok(()));
    for (i, x, want) in [(56, 2.0, "non_unit_normal"), (40, -0.0, "negative_zero"), (48, f64::NAN, "non_finite_normal")]
    {
        let mut v = v.clone();
        v[i..i + 8].copy_from_slice(&f64::to_le_bytes(x));
        assert_eq!(code(&v), Err(want), "{x}");
    }
    // The flag says that there are normals, and they have to be there.
    v[7] = 0;
    assert_eq!(code(&v), Err("malformed_points"));
}

// ------------------------------------------------------------------ refused calls

#[test]
fn refused_calls() {
    let table = table().unwrap();
    let code = |c: &KernelCall| evaluate(&table, c).unwrap_err();
    assert_eq!(reason(code(&case("plane-two-points"))), "too_few_points");
    assert_eq!(code(&case("plane-seed")), invalid("seed_not_accepted"));
    assert_eq!(code(&case("cone-no-seed")), invalid("seed_required"));

    let mut c = case("plane");
    c.inputs.push(c.inputs[0].clone());
    assert_eq!(code(&c).code(), "input_arity_mismatch");
    c.inputs.clear();
    assert_eq!(code(&c).code(), "input_arity_mismatch");
    let mut c = case("plane");
    c.inputs[0].0.push(0);
    assert_eq!(code(&c).code(), "digest_mismatch");
    c.inputs[0].1 = sha256_digest(&c.inputs[0].0);
    assert_eq!(reason(code(&c)), "malformed_points");
    let mut c = case("plane");
    c.params.pop();
    assert_eq!(code(&c), invalid("malformed_params"));
    // A constraint that the fit has no use for is refused by the fit.
    let mut c = case("plane");
    c.params = case("circle2").params;
    assert_eq!(code(&c), invalid("constraints"));
    let mut c = case("plane");
    c.algorithm = AlgorithmId::parse("fit.plane.ls@1.0.1").unwrap();
    assert_eq!(code(&c).code(), "unknown_algorithm");
}

#[test]
fn refused_before_a_call_is_made() {
    let pts = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0];
    let pts = PointsView::new(&pts, None).unwrap();
    let id = |s: &str| AlgorithmId::parse(s).unwrap();
    let ls = FitParams::new(Method::LeastSquares);
    assert!(call(&id("fit.plane.ls@1.0.0"), &pts, &ls, None).is_ok());
    let of = |s: &str, p: &FitParams, seed| call(&id(s), &pts, p, seed).unwrap_err();
    assert_eq!(of("fit.plane.mz@1.0.0", &ls, None), invalid("method"));
    assert_eq!(of("fit.plane.ls@1.0.0", &ls, Some(1)), invalid("seed_not_accepted"));
    assert_eq!(of("fit.plane.tan_l2@1.0.0", &ls, None).code(), "unknown_algorithm");
    let mut bad = ls.clone();
    bad.thresholds.rank_tol = 2.0;
    assert_eq!(of("fit.plane.ls@1.0.0", &bad, None), invalid("thresholds.rank_tol"));
}
