//! KRN.CONS.AUTO.INFER on seeded probe hits (`fixtures/cons/infer-hits-v1`, whose generator knows which
//! feature each set was made from).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_construct::contract::ConstructError;
use fid_construct::infer::*;
use fid_fit::contract::{FitError, PointsView, Primitive};

const HITS: &str = include_str!("../../../fixtures/cons/infer-hits-v1/hits.tsv");
const GATE: f64 = 0.261_799_387_799_149_4; // 15 degrees
const FORM: f64 = 2e-5;

struct Set {
    made: Primitive,
    xyz: Vec<f64>,
    normals: Vec<f64>,
}

fn sets() -> Vec<Set> {
    let one = |block: &str| {
        let mut lines = block.lines();
        let head: Vec<&str> = lines.next().unwrap().split(' ').collect();
        let rows: Vec<Vec<f64>> = lines.map(|l| l.split('\t').map(|x| x.parse().unwrap()).collect()).collect();
        assert_eq!(rows.len().to_string(), head[1]);
        Set {
            made: Primitive::parse(head[0]).unwrap(),
            xyz: rows.iter().flat_map(|r| r[..3].to_vec()).collect(),
            normals: rows.iter().flat_map(|r| r[3..].to_vec()).collect(),
        }
    };
    HITS.split("# ").skip(1).map(one).collect()
}

fn least() -> [u32; 6] {
    CANDIDATES.map(|(p, _)| p.requirement().min_points as u32)
}

fn ranked(xyz: &[f64], normals: Option<&[f64]>, form: f64, gate: f64) -> Ranking {
    infer(&PointsView::new(xyz, normals).unwrap(), &InferParams::new(form, gate, least()).unwrap()).unwrap()
}

/// AC-1, REQ-001 to REQ-004: the feature that the hits were made from, in all 60 cases. And the order of
/// the result is the documented one in each.
#[test]
fn the_generating_type_is_selected_with_normals() {
    let sets = sets();
    assert_eq!(sets.len(), 60);
    for (i, s) in sets.iter().enumerate() {
        let r = ranked(&s.xyz, Some(&s.normals), FORM, GATE);
        assert_eq!(r.selected, Some(s.made), "{i}: {:?}", r.entries);
        in_order(&r);
        let r = ranked(&s.xyz, None, FORM, GATE);
        in_order(&r);
    }
}

fn in_order(r: &Ranking) {
    let place = |p: Primitive| CANDIDATES.iter().position(|c| c.0 == p).unwrap();
    let good: Vec<&Entry> = r.entries.iter().filter(|e| e.ineligible.is_none()).collect();
    let mut all: Vec<usize> = r.entries.iter().map(|e| place(e.primitive)).collect();
    // The eligible ones are the first ones, and the rest stands in the fixed order.
    assert!(r.entries[..good.len()].iter().all(|e| e.ineligible.is_none()));
    assert!(all[good.len()..].is_sorted());
    all.sort_unstable();
    assert_eq!(all, [0, 1, 2, 3, 4, 5]);
    let key = |e: &Entry| match &e.outcome {
        Outcome::Fitted { rms, max_abs, .. } => {
            assert!(*max_abs <= FORM);
            (e.parameters, *rms)
        }
        Outcome::Failed(_) => panic!("eligible without a fit"),
    };
    assert!(good.windows(2).all(|w| key(w[0]) <= key(w[1])));
    assert_eq!(r.selected, good.first().map(|e| e.primitive));
    assert_eq!(r.ambiguous, good.len() > 1);
    assert!(r.entries.iter().all(|e| CANDIDATES.contains(&(e.primitive, e.parameters))));
}

/// AC-2: without normals nothing tells a circle from the plane that it lies in.
#[test]
fn a_circle_without_normals_is_ambiguous() {
    let circles: Vec<Set> = sets().into_iter().filter(|s| s.made == Primitive::Circle3).collect();
    assert_eq!(circles.len(), 10);
    for s in circles {
        let r = ranked(&s.xyz, None, FORM, GATE);
        let good: Vec<_> = r.entries.iter().filter(|e| e.ineligible.is_none()).map(|e| e.primitive).collect();
        assert_eq!(good, [Primitive::Plane, Primitive::Circle3]);
        assert_eq!((r.selected, r.ambiguous), (Some(Primitive::Plane), true));
    }
}

/// AC-3: three points are too few for a sphere and a cylinder, and all six candidates are listed.
#[test]
fn too_few_points_are_an_outcome() {
    let r = ranked(&[0.0, 0.0, 0.0, 0.01, 0.0, 0.0, 0.0, 0.01, 0.0], None, FORM, GATE);
    assert_eq!(r.entries.len(), 6);
    for (p, need) in [(Primitive::Sphere, 4), (Primitive::Cylinder, 5)] {
        let e = r.entries.iter().find(|e| e.primitive == p).unwrap();
        assert_eq!(e.outcome, Outcome::Failed(FitError::TooFewPoints { n: 3, need }));
        assert_eq!(e.ineligible, Some(Ineligible::NoFit));
    }
    // A plane and a circle go through any three points.
    assert_eq!((r.selected, r.ambiguous), (Some(Primitive::Plane), true));
    // The caller can ask for more.
    let mut least = least();
    least[2] = 4;
    least[3] = 4;
    let p = InferParams::new(FORM, GATE, least).unwrap();
    let r = infer(&PointsView::new(&[0.0, 0.0, 0.0, 0.01, 0.0, 0.0, 0.0, 0.01, 0.0], None).unwrap(), &p).unwrap();
    assert_eq!((r.selected, r.ambiguous), (None, false));
}

/// The gates are inclusive limits of what they say, and a side counts for all normals together.
#[test]
fn the_gates() {
    // Four corners of a square whose normals lean by 0.1 rad.
    let xyz = [0.0, 0.0, 0.0, 0.01, 0.0, 0.0, 0.01, 0.01, 0.0, 0.0, 0.01, 1e-6];
    let lean = |t: f64| [t.sin(), 0.0, t.cos()];
    let normals: Vec<f64> = (0..4).flat_map(|_| lean(0.1)).collect();
    let plane = |r: &Ranking| r.entries.iter().find(|e| e.primitive == Primitive::Plane).unwrap().ineligible;
    assert_eq!(plane(&ranked(&xyz, Some(&normals), FORM, 0.101)), None);
    assert_eq!(plane(&ranked(&xyz, Some(&normals), FORM, 0.099)), Some(Ineligible::Normals));
    // The square is out of flat by 1 um at one corner, a quarter of it at each.
    assert_eq!(plane(&ranked(&xyz, None, 2.6e-7, GATE)), None);
    assert_eq!(plane(&ranked(&xyz, None, 2.4e-7, GATE)), Some(Ineligible::Form));
    // From below all together is as good as from above, but not one of them.
    let below: Vec<f64> = normals.iter().map(|x| -x).collect();
    assert_eq!(plane(&ranked(&xyz, Some(&below), FORM, 0.101)), None);
    let mut mixed = normals.clone();
    mixed[..3].copy_from_slice(&below[..3]);
    assert_eq!(plane(&ranked(&xyz, Some(&mixed), FORM, 0.101)), Some(Ineligible::Normals));
}

/// AC-4: every bit of the 60 rankings, with and without normals, on every target.
///
/// Re-recorded for the search of `fid_fit::ls_cyl::rivals`: 20 of the 120 rankings have another reason or other last
/// digits for a cylinder that is not eligible; none selects another shape.
#[test]
fn the_result_is_the_same_on_every_target() {
    let mut all = String::new();
    for s in sets() {
        for normals in [Some(&s.normals[..]), None] {
            let r = ranked(&s.xyz, normals, FORM, GATE);
            assert_eq!(r, ranked(&s.xyz, normals, FORM, GATE));
            all.push_str(r.digest().as_str());
        }
    }
    let digest = fid_kci::kci::sha256_digest(all.as_bytes());
    assert_eq!(digest.as_str(), "sha256:c26cb5fb5703f597a9772683f563a5dd2a4a63b611194e7fd5cdc5dfa315be0c");
}

/// AC-5 and what else is refused.
#[test]
fn a_faulty_call_gives_nothing() {
    assert_eq!(PointsView::new(&[0.0, f64::NAN, 0.0], None).unwrap_err(), FitError::NonFinite { index: 0 });
    let field = |r: Result<InferParams, ConstructError>| match r.unwrap_err() {
        ConstructError::InvalidParams { field } => field,
        e => panic!("{e:?}"),
    };
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(field(InferParams::new(bad, GATE, [1; 6])), "form_limit");
        assert_eq!(field(InferParams::new(FORM, bad, [1; 6])), "normal_angle_gate");
    }
    assert_eq!(field(InferParams::new(FORM, 1.6, [1; 6])), "normal_angle_gate");
    assert_eq!(field(InferParams::new(FORM, GATE, [1, 1, 1, 1, 0, 1])), "min_points");
    let p = InferParams::new(FORM, GATE, [1; 6]).unwrap();
    let none = infer(&PointsView::new(&[], None).unwrap(), &p);
    assert_eq!(none.unwrap_err().code(), "invalid_params");
    let many = vec![0.0; 3 * (MAX_POINTS + 1)];
    assert_eq!(infer(&PointsView::new(&many, None).unwrap(), &p).unwrap_err().code(), "invalid_params");
}

#[test]
fn the_row_is_a_read_and_has_a_card() {
    let row = command_row().unwrap();
    assert_eq!((row.command().to_string().as_str(), row.side_effect().as_str()), (COMMAND, "R1"));
    let card = include_str!("../cards/construct.infer_feature_type.rank@1.0.0.toml");
    assert!(card.contains(ALGORITHM) && row.algorithms()[0].to_string() == ALGORITHM);
}

/// Eight hits on a hole of 20 mm lie on two cylinders of 17.32 mm and on a sphere too. The ranking does not lose the
/// cylinder, and says that it does not decide.
#[test]
fn eight_hits_of_a_hole_stay_ambiguous() {
    let xyz: Vec<f64> = (0..8_u32)
        .flat_map(|i| {
            let t = core::f64::consts::FRAC_PI_2 * f64::from(i % 4);
            [0.01 * t.cos(), 0.01 * t.sin(), 0.01 * f64::from(i / 4)]
        })
        .collect();
    let r = ranked(&xyz, None, FORM, GATE);
    let good: Vec<Primitive> = r.entries.iter().filter(|e| e.ineligible.is_none()).map(|e| e.primitive).collect();
    assert_eq!((good, r.ambiguous), (vec![Primitive::Sphere, Primitive::Cylinder], true));
}
