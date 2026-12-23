//! Kernel acceptance tests for `GDT.FORM.CYL` (`fid_gps::form::cyl`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_fit::contract::{FitParams, FittedFeature, Method, PointsView};
use fid_gps::dmt::{AlgId, Operator, OperatorChain, OperatorKind, Param};
use fid_gps::form::cyl::{evaluate_cylindricity, evaluate_cylindricity_near};
use fid_gps::form::{FitOutcome, FitProvider, FormAssociation, FormElement, FormError, FormFlag, KrnFitProvider};
use std::collections::BTreeMap;

const FIXTURE: &str = include_str!("../../../fixtures/gdt/form/cyl_known_mz.json");

struct Case {
    name: String,
    points: Vec<[f64; 3]>,
    axis: [f64; 3],
    point_on_axis: [f64; 3],
    radius: f64,
    width: f64,
    outer: Vec<usize>,
    inner: Vec<usize>,
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(o) = v else { panic!("expected object") };
    o
}

fn arr(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!("expected array") };
    a
}

fn num(v: &CValue) -> f64 {
    let CValue::Num(x) = v else { panic!("expected number") };
    *x
}

fn xyz(v: &CValue) -> [f64; 3] {
    [0, 1, 2].map(|k| num(&arr(v)[k]))
}

fn cases() -> Vec<Case> {
    let doc = parse(FIXTURE.as_bytes()).unwrap();
    let indices = |v: &CValue| arr(v).iter().map(|i| num(i) as usize).collect();
    arr(&obj(&doc)["cases"])
        .iter()
        .map(|c| {
            let o = obj(c);
            let CValue::Str(name) = &o["name"] else { panic!("expected string") };
            Case {
                name: name.clone(),
                points: arr(&o["points"]).iter().map(xyz).collect(),
                axis: xyz(&o["axis"]),
                point_on_axis: xyz(&o["point_on_axis"]),
                radius: num(&o["radius_m"]),
                width: num(&o["width_m"]),
                outer: indices(&o["outer_contacts"]),
                inner: indices(&o["inner_contacts"]),
            }
        })
        .collect()
}

fn small() -> Case {
    cases().swap_remove(1)
}

fn step(kind: OperatorKind, alg: &str, params: &[(&str, Param)]) -> Operator {
    let params = params.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    Operator::new(kind, AlgId::parse(alg).unwrap(), params).unwrap()
}

fn assoc(alg: &str) -> Operator {
    step(OperatorKind::Association, alg, &[])
}

fn chain(steps: Vec<Operator>) -> OperatorChain {
    OperatorChain::new("default", steps).unwrap()
}

fn mz() -> OperatorChain {
    chain(vec![assoc("fit.cylinder.mz@1.0.0")])
}

/// AC-1: the planted width, proven to within 1 %, the reference, and extremes among the planted contacts.
#[test]
fn ac1_minimum_zone_cylindricity_of_planted_zones() {
    for c in cases() {
        let p = evaluate_cylindricity(&c.points, &mz(), &KrnFitProvider).unwrap();
        assert!((p.value_si - c.width).abs() <= 1e-12, "{}: {:e} against {:e}", c.name, p.value_si, c.width);
        assert_eq!((p.element, p.association), (FormElement::Cylinder, FormAssociation::MinimumZone));
        assert_eq!(p.algorithm_id, "fit.cylinder.mz@1.0.0");
        assert!(p.flags.is_empty(), "{}: {:?}", c.name, p.flags);
        let FittedFeature::Cylinder { p: on, d, r } = p.reference else { panic!("{:?}", p.reference) };
        assert!((r - c.radius).abs() <= 1e-12, "{}: {r}", c.name);
        let along = d[0] * c.axis[0] + d[1] * c.axis[1] + d[2] * c.axis[2];
        assert!((along.abs() - 1.0).abs() <= 1e-12, "{}: {d:?}", c.name);
        let w = [0, 1, 2].map(|k| on[k] - c.point_on_axis[k]);
        let t = w[0] * c.axis[0] + w[1] * c.axis[1] + w[2] * c.axis[2];
        assert!((0..3).all(|k| (w[k] - t * c.axis[k]).abs() <= 1e-11), "{}: {on:?}", c.name);
        // The contacts on one cylinder differ only by rounding, so any of them can be the extreme.
        assert!(c.outer.contains(&p.peak_index), "{}: peak {}", c.name, p.peak_index);
        assert!(c.inner.contains(&p.valley_index), "{}: valley {}", c.name, p.valley_index);
    }
}

/// The least-squares range is taken when the chain asks for it, and is not below the minimum zone.
#[test]
fn least_squares_is_used_when_the_chain_names_it() {
    for c in cases() {
        for alg in ["fit.cylinder.ls@1.0.0", "syn.assoc.least_squares@0.1.0"] {
            let p = evaluate_cylindricity(&c.points, &chain(vec![assoc(alg)]), &KrnFitProvider).unwrap();
            assert_eq!(
                (p.association, p.algorithm_id.as_str()),
                (FormAssociation::LeastSquares, "fit.cylinder.ls@1.0.0")
            );
            assert!(p.flags.is_empty());
            assert!(p.value_si > c.width && p.value_si < 2.0 * c.width, "{}: {:e}", c.name, p.value_si);
        }
    }
}

/// What a provider other than the kernel's says about its minimum zone.
struct Stub {
    available: bool,
    local_optimum_only: bool,
    version: &'static str,
}

const STUB: Stub = Stub { available: true, local_optimum_only: false, version: "fit.cylinder.mz@1.0.0" };

impl FitProvider for Stub {
    fn mz_available(&self, _: FormElement) -> bool {
        self.available
    }

    fn fit_minimum_zone(&self, element: FormElement, points: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        let mut out = KrnFitProvider.fit_least_squares(element, points)?;
        out.algorithm_id = self.version.to_owned();
        out.local_optimum_only = self.local_optimum_only;
        Ok(out)
    }

    fn fit_least_squares(&self, element: FormElement, points: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        KrnFitProvider.fit_least_squares(element, points)
    }
}

/// AC-2: the fit's flag is the result's. That the kernel's fit passes on its own is a unit test of the
/// form core.
#[test]
fn ac2_an_unproven_minimum_is_flagged() {
    let flag = |points: &[[f64; 3]], krn: &dyn FitProvider| {
        let p = evaluate_cylindricity(points, &mz(), krn).unwrap();
        assert_eq!(p.association, FormAssociation::MinimumZone);
        p.flags.contains(&FormFlag::LocalOptimumOnly)
    };
    let c = small();
    assert!(flag(&c.points, &Stub { local_optimum_only: true, ..STUB }));
    assert!(!flag(&c.points, &STUB));
}

/// REQ-GDT.FORM.FCORE-003: without a minimum-zone fit the value is an upper bound and says so.
#[test]
fn fallback_is_flagged_and_not_below_the_minimum_zone() {
    let c = small();
    let p = evaluate_cylindricity(&c.points, &mz(), &Stub { available: false, ..STUB }).unwrap();
    assert_eq!(p.association, FormAssociation::LeastSquares);
    assert!(p.flags.contains(&FormFlag::ConservativeUpperBound));
    assert!(p.value_si >= c.width);
}

/// AC-3: too few points, whether by geometry or by the row.
#[test]
fn ac3_too_few_points() {
    let c = small();
    let min = |n| [("min_points", Param::Int(n))];
    let all = |n| step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &min(n));
    let fit = |n| step(OperatorKind::Association, "fit.cylinder.mz@1.0.0", &min(n));
    for (given, steps, required) in [
        // A cylinder has five parameters: most sets of five points lie on one exactly.
        (5, vec![assoc("fit.cylinder.mz@1.0.0")], 6),
        (5, vec![fit(6)], 6),
        // A row cannot lower the geometric minimum.
        (5, vec![fit(3)], 6),
        (200, vec![fit(201)], 201),
        (200, vec![all(201), fit(5)], 201),
    ] {
        let e = evaluate_cylindricity(&c.points[..given], &chain(steps), &KrnFitProvider).unwrap_err();
        assert_eq!(e, FormError::TooFewPoints { required, given });
    }
    // Six are enough, and here they lie on several cylinders.
    let six = evaluate_cylindricity(&c.points[..6], &chain(vec![assoc("fit.cylinder.ls@1.0.0")]), &KrnFitProvider);
    assert!(matches!(six, Err(FormError::OtherCylinders(_))), "{six:?}");
}

/// REQ-004: a chain is carried out as written or refused.
#[test]
fn steps_that_are_not_carried_out_are_refused() {
    let c = small();
    let fit = || assoc("fit.cylinder.mz@1.0.0");
    let full = vec![
        step(OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", &[]),
        step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[]),
        assoc("syn.assoc.min_zone@0.1.0"),
        step(OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", &[]),
    ];
    evaluate_cylindricity(&c.points, &chain(full), &STUB).unwrap();
    for steps in [
        vec![step(OperatorKind::Filtration, "filter.gaussian.linear@1.0.0", &[]), fit()],
        vec![step(OperatorKind::Extraction, "syn.extract.sections@0.1.0", &[]), fit()],
        vec![step(OperatorKind::Partition, "syn.partition.exclude_border@0.1.0", &[]), fit()],
        vec![fit(), step(OperatorKind::Evaluation, "syn.eval.rms@0.1.0", &[])],
        vec![fit(), step(OperatorKind::Evaluation, "syn.eval.max_deviation@0.1.0", &[])],
        vec![step(OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", &[]), fit()],
        vec![assoc("fit.plane.mz@1.0.0")],
        vec![assoc("fit.cylinder.mz@2.0.0")],
        vec![assoc("fit.cylinder.mcc@1.0.0")],
        vec![step(OperatorKind::Association, "fit.cylinder.mz@1.0.0", &[("constrained", Param::Bool(true))])],
        vec![step(OperatorKind::Association, "fit.cylinder.mz@1.0.0", &[("axis", Param::Int(1))])],
    ] {
        let names: Vec<_> = steps.iter().map(|s| s.alg().as_str().to_owned()).collect();
        let e = evaluate_cylindricity(&c.points, &chain(steps), &STUB).unwrap_err();
        assert_eq!(e.code(), "unsupported_step", "{names:?}: {e}");
    }
    // A criterion that is not the one of the fit named.
    for (alg, own, other) in [
        ("fit.cylinder.ls@1.0.0", "least_squares", "minimum_zone"),
        ("syn.assoc.least_squares@0.1.0", "least_squares", "minimum_zone"),
        ("fit.cylinder.mz@1.0.0", "minimum_zone", "least_squares"),
        ("syn.assoc.min_zone@0.1.0", "minimum_zone", "least_squares"),
    ] {
        let with = |token: &str| {
            let criterion = [("criterion", Param::Token(token.to_owned()))];
            let steps = vec![step(OperatorKind::Association, alg, &criterion)];
            evaluate_cylindricity(&c.points, &chain(steps), &STUB)
        };
        assert_eq!(with(own).unwrap().association.as_str(), own, "{alg}");
        assert_eq!(with(other).unwrap_err().code(), "unsupported_step", "{alg}");
    }
    let other = Stub { version: "fit.cylinder.mz@1.0.1", ..STUB };
    assert_eq!(evaluate_cylindricity(&c.points, &mz(), &other).unwrap_err().code(), "unsupported_step");
}

#[test]
fn degenerate_and_exact_sets() {
    let code = |points: &[[f64; 3]]| evaluate_cylindricity(points, &mz(), &KrnFitProvider).unwrap_err().code();
    // A circle has no extent along an axis.
    let ring = |z: f64| (0..12).map(move |i| f64::from(i) * 0.5).map(move |t| [t.cos(), t.sin(), z]);
    assert_eq!(code(&ring(0.0).collect::<Vec<_>>()), "fit_refused");
    let exact: Vec<[f64; 3]> = ring(0.0).chain(ring(1.0)).chain(ring(2.0)).collect();
    let p = evaluate_cylindricity(&exact, &mz(), &KrnFitProvider).unwrap();
    assert!(p.value_si <= 1e-15 && p.flags.is_empty(), "{:e}", p.value_si);
    let mut bad = exact;
    bad[4][1] = f64::NAN;
    assert_eq!(code(&bad), "nan_input");
}

/// What the least-squares fit says about itself is kept: on short noisy arcs the points allow other
/// diameters.
#[test]
fn the_flag_of_the_least_squares_fit_is_kept() {
    let fit = chain(vec![assoc("fit.cylinder.ls@1.0.0")]);
    let mut flagged = 0;
    for seed in 0..8_u32 {
        // Spread evenly by three irrational steps.
        let part = |i: u32, step: f64| (f64::from(i) * step + 0.1 * f64::from(seed)).fract();
        let points: Vec<[f64; 3]> = (0..100)
            .map(|i| {
                let arc = (30.0 + 10.0 * f64::from(seed)).to_radians();
                let (a, r) = (part(i, 0.618_034) * arc, 0.02 + (part(i, 0.732_051) - 0.5) * 1e-5);
                [r * a.cos(), r * a.sin(), part(i, 0.414_214) * 0.03]
            })
            .collect();
        let flat = points.concat();
        let view = PointsView::new(&flat, None).unwrap();
        let of_fit = fid_fit::ls_cyl::fit_cylinder(&view, &FitParams::new(Method::LeastSquares), Some(0)).unwrap();
        if of_fit.suspect_axis {
            continue;
        }
        let p = evaluate_cylindricity(&points, &fit, &KrnFitProvider).unwrap();
        let open = of_fit.local_optimum_only || of_fit.doubt.is_some();
        assert_eq!(p.flags.contains(&FormFlag::LocalOptimumOnly), open, "{seed}");
        flagged += u32::from(open);
    }
    // The short arcs, and not the long ones.
    assert!((1..8).contains(&flagged), "{flagged}");
}

/// With few scattered points the least-squares fit needs the search of `KRN.LSQ.AXIS.CYL`: before it
/// these two sets, which are within 3 µm of a cylinder of 20 mm radius, read 12.9 mm and 6.0 mm.
#[test]
fn few_scattered_points_give_the_right_least_squares_cylinder() {
    let ls = |points: &[[f64; 3]]| {
        let fit = chain(vec![assoc("fit.cylinder.ls@1.0.0")]);
        evaluate_cylindricity(points, &fit, &KrnFitProvider)
    };
    let first = [
        [-0.03188637622875124, -0.05551978240417027, -0.05618494919071436],
        [-0.016903892405517026, -0.0844139523644371, -0.05465048888841473],
        [-0.07698719879960332, -0.07443562806326078, -0.03904968293133707],
        [-0.056793274744479566, -0.06787879695192182, -0.02986200986948422],
        [-0.022285297545478398, -0.08759520853309101, -0.03285984324230782],
        [-0.02856804849337807, -0.051425728237716614, -0.03509983076004536],
        [-0.028489197727615385, -0.054731355021385264, -0.030651099025046306],
        [-0.07482550962581928, -0.08025675988297003, -0.024951235251750296],
    ];
    let second = [
        [0.04285563, 0.06260756, 0.06409388],
        [0.04695497, 0.08994477, 0.03718073],
        [0.03905049, 0.07015064, 0.05296301],
        [0.06547657, 0.05987409, 0.02566102],
        [0.06711239, 0.04624256, 0.05965423],
        [0.06173929, 0.05364103, 0.06595444],
        [0.06974323, 0.08613135, 0.05611326],
        [0.05340401, 0.06367871, 0.02386074],
    ];
    for points in [first, second] {
        let (ls, mz) = (ls(&points).unwrap(), evaluate_cylindricity(&points, &mz(), &KrnFitProvider).unwrap());
        for p in [&ls, &mz] {
            assert!(p.value_si < 4e-6 && p.flags.is_empty(), "{:e} {:?}", p.value_si, p.flags);
        }
        assert!(ls.value_si >= mz.value_si);
    }
    // Eight points on two rings (review of the search): they lie on another cylinder too, where the fit ended with a value
    // above 0.1 mm and a flag. Now both evaluations say that the points do not show which one it is.
    let third = [
        [0.00177095847840284, -0.02113312672280766, -0.010559330971490935],
        [0.0024506329040085003, -0.02314071015982493, -0.007324459004930502],
        [0.0033492586003586854, -0.02455422952125959, -0.0034939377677991454],
        [0.0030313771388278065, -0.024175344304715272, -0.004805368523990245],
        [0.0017197760553831608, -0.020928524708124847, -0.01082215219331363],
        [0.011181069938570265, -0.008709227127862618, 0.019756760440857238],
        [0.018437499312806166, -0.014607846020218947, 0.01608938110679793],
        [0.0043531340543468576, -0.02512527932259906, 0.00042253762116349055],
    ];
    // About the direction of the part another one is still near enough, and the right one is among those named.
    let near = [0.9, -0.2, -0.3];
    for e in [ls(&third).unwrap_err(), evaluate_cylindricity(&third, &mz(), &KrnFitProvider).unwrap_err()] {
        let says = e.to_string();
        assert!(says.starts_with("fit_refused{axis_ambiguous}: ") && says.contains("diameter 39.9"), "{says}");
        assert!(says.contains("--near 0,0,1"), "{says}");
    }
    for chain in [chain(vec![assoc("fit.cylinder.ls@1.0.0")]), mz()] {
        let says = evaluate_cylindricity_near(&third, near, &chain, &KrnFitProvider).unwrap_err().to_string();
        assert!(says.contains("near the given direction") && says.contains("diameter 39.99"), "{says}");
    }
    // A block is no cylinder, and the fit says that its axis means nothing.
    let block: Vec<[f64; 3]> = (0..27_i32)
        .filter(|i| *i != 13)
        .map(|i| [f64::from(i / 9) * 0.01, f64::from(i / 3 % 3) * 0.013, f64::from(i % 3) * 0.017])
        .collect();
    assert_eq!(ls(&block).unwrap_err(), FormError::FitRefused { code: "suspect_axis" });
}

/// The canonical payload is pinned; CI runs this on Linux, Windows and macOS.
#[test]
fn the_payload_is_the_same_everywhere() {
    const OUTPUT_PIN: &str = "sha256:0f052fd2cd47fe3e5e52658a8d8633075d8b9da76fbb1a6ef12887a1fd46cd15";
    let p = evaluate_cylindricity(&small().points, &mz(), &KrnFitProvider).unwrap();
    assert_eq!(p.digest().unwrap().to_string(), OUTPUT_PIN);
}
