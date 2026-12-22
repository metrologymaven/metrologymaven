//! `UNC.INST.PORT.EVAL`. The expected covariances are those of the independent Python references of
//! the kernel functions (`fixtures/unc/inst/port/*_cases.json` and `sph_ref.json`), bit for bit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse_with_limits, CValue};
use fid_unc_inst::observation::{
    observation_covariance, verify, ObsError, ObsResult, Observation, ObservationModel, EIG_TOL,
};
use fid_unc_inst::{BoundSide, InstrumentModel, ObservationContext, RangeVerdict, SiUnit};
use std::path::Path;
use std::time::Instant;

fn read(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unc/inst/port").join(name)).unwrap()
}

fn json(name: &str) -> CValue {
    parse_with_limits(&read(name), 64 << 20, 32).unwrap()
}

fn at<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("no {key}"))
}

fn arr<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(a) = at(v, key) else { panic!("{key}") };
    a
}

fn bits(v: &CValue) -> u64 {
    let CValue::Str(s) = v else { panic!("{v:?}") };
    u64::from_str_radix(s, 16).unwrap()
}

fn num(v: &CValue) -> f64 {
    f64::from_bits(bits(v))
}

fn three(v: &CValue, key: &str) -> [f64; 3] {
    let a = arr(v, key);
    [num(&a[0]), num(&a[1]), num(&a[2])]
}

fn cov_bits(case: &CValue) -> Vec<u64> {
    arr(case, "cov_bits").iter().map(bits).collect()
}

/// An observation model of `class` with the parameters of a kernel case, given by their bits.
fn model(class: &str, params: &CValue, units: &[(&str, &str)], range: &str) -> InstrumentModel {
    let CValue::Obj(o) = params else { panic!() };
    let rows: Vec<String> = units
        .iter()
        .filter_map(|(name, unit)| {
            let CValue::Str(hex) = o.get(*name)? else { return None };
            Some(format!(r#"{{"name":"{name}","unit":"{unit}","value":"0x{hex}"}}"#))
        })
        .collect();
    let doc = format!(
        r#"{{"schema":"instrument-model/v1","id":"im:case@1.0.0","kind":"observation","device_class":"{class}","params":[{}],"range":[{range}],"source":"test"}}"#,
        rows.join(",")
    );
    InstrumentModel::parse(doc.as_bytes()).unwrap_or_else(|e| panic!("{e} {doc}"))
}

const SPH: [(&str, &str); 7] = [
    ("sigma_r0", "m"),
    ("sigma_r1", "1"),
    ("sigma_az", "rad"),
    ("sigma_el", "rad"),
    ("rho_r_az", "1"),
    ("rho_r_el", "1"),
    ("rho_az_el", "1"),
];
const ARM: [(&str, &str); 3] = [("sigma_p", "m"), ("sigma_d1", "1"), ("axial_factor", "1")];
const OPT: [(&str, &str); 6] =
    [("beam_c0", "m"), ("beam_c1", "1"), ("inc_power", "1"), ("inc_max", "rad"), ("lat_c0", "m"), ("lat_c1", "1")];
const WIDE: &str = r#"{"axis":"range","min":"0","max":"1000","unit":"m"}"#;

fn eval(m: &InstrumentModel, obs: Observation) -> Result<ObsResult, ObsError> {
    observation_covariance(m, &obs, &ObservationContext::new())
}

fn tracker() -> InstrumentModel {
    InstrumentModel::parse(&read("tracker_model.json")).unwrap()
}

const NEAR: Observation = Observation::Spherical { r: 5.0, az: 0.3, el: 0.1 };

#[test]
fn ac1_the_covariance_is_the_reference_bit_for_bit() {
    let m = tracker();
    let result = eval(&m, NEAR).unwrap();
    let c = result.covariance().unwrap();
    assert_eq!(c.cov().to_bits().to_vec(), cov_bits(&json("sph_ref.json")));
    assert_eq!((c.model(), c.range()), (m.digest(), &RangeVerdict::InRange));
    assert!(c.notes().is_empty());
}

/// REQ-001 on each sub-kind: every seeded case of the kernel references, read from a model file.
#[test]
fn every_kernel_reference_comes_through_the_model() {
    let mut seen = [0; 3];
    for c in arr(&json("sph_cases.json"), "cases") {
        let m = model("total_station", at(c, "params"), &SPH, WIDE);
        let o = at(c, "obs");
        let obs = Observation::Spherical { r: num(at(o, "r")), az: num(at(o, "az")), el: num(at(o, "el")) };
        let r = eval(&m, obs).unwrap();
        assert_eq!(r.covariance().unwrap().cov().to_bits().to_vec(), cov_bits(c));
        seen[0] += 1;
    }
    let reach = r#"{"axis":"reach","min":"0","max":"1000","unit":"m"}"#;
    for c in arr(&json("arm_cases.json"), "cases") {
        let m = model("arm", at(c, "params"), &ARM, reach);
        let CValue::Obj(o) = c else { panic!() };
        let probe_dir = o.get("u").filter(|u| **u != CValue::Null).map(|_| three(c, "u"));
        let r = eval(&m, Observation::ArmPoint { p: three(c, "p"), probe_dir }).unwrap();
        assert_eq!(r.covariance().unwrap().cov().to_bits().to_vec(), cov_bits(c));
        seen[1] += 1;
    }
    // The seeded optical cases without the part with the range squared, which a model cannot say,
    // with covariances the Python reference computed for them.
    let mut refused = 0;
    for c in arr(&json("opt_ref.json"), "cases") {
        let m = model("scanner", at(c, "params"), &OPT, r#"{"axis":"standoff","min":"0","max":"1000","unit":"m"}"#);
        let obs = Observation::OpticalPoint { p: three(c, "p"), beam_dir: three(c, "b"), normal: three(c, "n") };
        let r = eval(&m, obs).unwrap();
        if at(c, "cov_bits") == &CValue::Null {
            assert!(r.covariance().is_none());
            refused += 1;
        } else {
            assert_eq!(r.covariance().unwrap().cov().to_bits().to_vec(), cov_bits(c));
        }
        seen[2] += 1;
    }
    assert!(seen[0] == 200 && seen[1] == 100 && seen[2] > 100 && seen[2] - refused > 80, "{seen:?} {refused}");
}

#[test]
fn ac2_outside_the_range_there_is_no_covariance() {
    let r = eval(&tracker(), Observation::Spherical { r: 52.0, az: 0.3, el: 0.1 }).unwrap();
    assert!(r.covariance().is_none());
    let ObsResult::OutOfModelRange { axis, bound } = r else { panic!() };
    assert_eq!((axis.as_str(), bound.side, bound.value, bound.unit), ("range", BoundSide::Upper, 40.0, SiUnit::Metre));
}

/// By hand: a beam along -z onto a surface tilted by 0.5 rad has the incidence 0.5 rad.
#[test]
fn the_incidence_is_checked_against_the_model_and_its_axis() {
    let params = parse_with_limits(
        format!(
            r#"{{"beam_c0":"{:016x}","beam_c1":"{:016x}","inc_power":"{:016x}","inc_max":"{:016x}","lat_c0":"{:016x}","lat_c1":"{:016x}"}}"#,
            1e-5_f64.to_bits(), 0_u64, 1_f64.to_bits(), 1.2_f64.to_bits(), 2e-5_f64.to_bits(), 0_u64
        )
        .as_bytes(),
        4096,
        4,
    )
    .unwrap();
    let tilted = |t: f64| Observation::OpticalPoint {
        p: [0.0, 0.0, -0.2],
        beam_dir: [0.0, 0.0, -1.0],
        normal: [t.sin(), 0.0, t.cos()],
    };
    let axis = |max: &str| format!(r#"{{"axis":"incidence","min":"0","max":"{max}","unit":"rad"}}"#);
    let out = |max: &str, t: f64| match eval(&model("scanner", &params, &OPT, &axis(max)), tilted(t)).unwrap() {
        ObsResult::OutOfModelRange { axis, bound } => Some((axis, bound.value)),
        ObsResult::Covariance(_) => None,
    };
    assert_eq!(out("1", 0.5), None);
    // The axis of the model, then the parameter of the kernel function.
    assert_eq!(out("0.4", 0.5), Some(("incidence".into(), 0.4)));
    assert_eq!(out("1.5", 1.3), Some(("incidence".into(), 1.2)));
}

#[test]
fn an_axis_nobody_observed_is_reported_and_one_that_is_out_stops() {
    let doc = String::from_utf8(read("tracker_model.json")).unwrap();
    let with_t = doc.replace(
        "\"range\": [\n",
        "\"range\": [\n{\"axis\":\"temperature\",\"min\":\"283.15\",\"max\":\"313.15\",\"unit\":\"K\"},",
    );
    let m = InstrumentModel::parse(with_t.as_bytes()).unwrap();
    let r = eval(&m, NEAR).unwrap();
    assert_eq!(r.covariance().unwrap().range().code(), "not_checked");
    let at_t = |k: f64| {
        let around = ObservationContext::new().with("temperature", k, SiUnit::Kelvin).unwrap();
        observation_covariance(&m, &NEAR, &around).unwrap()
    };
    assert_eq!(at_t(293.15).covariance().unwrap().range(), &RangeVerdict::InRange);
    assert!(at_t(320.0).covariance().is_none());
    // The range is what was observed, not what the caller says.
    let around = ObservationContext::new().with("range", 1.0, SiUnit::Metre).unwrap();
    assert_eq!(observation_covariance(&m, &NEAR, &around).unwrap_err().code(), "bad_context");
}

#[test]
fn ac3_a_missing_parameter_a_wrong_kind_and_impossible_correlations() {
    let doc = String::from_utf8(read("tracker_model.json")).unwrap();
    let with = |from: &str, to: &str| {
        assert!(doc.contains(from), "{from}");
        eval(&InstrumentModel::parse(doc.replace(from, to).as_bytes()).unwrap(), NEAR).unwrap_err()
    };
    assert_eq!(with("sigma_az", "sigma_zz"), ObsError::ParamMissing { name: "sigma_az" });
    // A name that is not in the table, also beside all that are needed, and a distribution nobody
    // reads: what they stand for must not count as zero.
    let more = |row: &str| with("\"params\": [", &format!("\"params\": [{row},"));
    let unread = |n: &str| ObsError::ParamUnread { name: n.into() };
    assert_eq!(more(r#"{"name":"sigma_ez","unit":"rad","value":"0.1"}"#), unread("sigma_ez"));
    assert_eq!(more(r#"{"name":"rho_az_r","unit":"1","value":"0.5"}"#), unread("rho_az_r"));
    let spread = r#"{"name":"rho_r_az","unit":"1","value":"0","dist":{"kind":"rect","params":{"a":"-1","b":"1"}}}"#;
    assert_eq!(more(spread), unread("rho_r_az.dist"));
    assert_eq!(with("\"urad\"", "\"um\"").code(), "param_unit");
    assert_eq!(with("\"observation\"", "\"spec_derived\"").code(), "kind_mismatch");
    assert_eq!(with("\"tracker\"", "\"level\"").code(), "kind_mismatch");
    assert_eq!(with("\"tracker\"", "\"scanner\"").code(), "param_missing");
    let point = Observation::ArmPoint { p: [1.0; 3], probe_dir: None };
    assert_eq!(eval(&tracker(), point).unwrap_err().code(), "kind_mismatch");
    let nan = Observation::Spherical { r: f64::NAN, az: 0.0, el: 0.0 };
    assert_eq!(eval(&tracker(), nan).unwrap_err().code(), "bad_context");

    let rho = |rows: &[(&str, &str)]| {
        let rows: String =
            rows.iter().map(|(n, v)| format!("{{\"name\":\"{n}\",\"unit\":\"1\",\"value\":\"{v}\"}},")).collect();
        with("\"params\": [", &format!("\"params\": [{rows}"))
    };
    assert_eq!(rho(&[("rho_r_az", "1.5")]).code(), "invalid_covariance");
    // Each is possible, all three together are not: the determinant is 1 - 3 * 0.81 - 2 * 0.729 < 0.
    let three = [("rho_r_az", "-0.9"), ("rho_r_el", "-0.9"), ("rho_az_el", "-0.9")];
    assert_eq!(rho(&three).code(), "invalid_covariance");
}

/// Matrices with known eigenvalues: `[[1, c, 0], [c, 1, 0], [0, 0, 1]]` has `1 - c`, 1 and `1 + c`.
#[test]
fn a_covariance_needs_symmetry_and_no_negative_eigenvalue() {
    let m = |c: f64| [[1.0, c, 0.0], [c, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let scaled = |c: f64, s: f64| m(c).map(|r| r.map(|x| x * s));
    for s in [1.0, 1e-12, 1e-300, 1e300] {
        for c in [0.0, 0.5, 1.0, 1.0 + 0.4 * EIG_TOL, 1.0 + 1.5 * EIG_TOL] {
            assert_eq!(verify(scaled(c, s)), Ok(()), "{c} {s}");
        }
        // The norm is sqrt(5), so the bound is -2.236e-12.
        for c in [1.0 + 4.0 * EIG_TOL, 1.5, 3.0] {
            assert_eq!(verify(scaled(c, s)).unwrap_err().code(), "invalid_covariance", "{c} {s}");
        }
    }
    assert_eq!(verify([[0.0; 3]; 3]), Ok(()));
    let mut bent = m(0.5);
    bent[0][1] = 0.5_f64.next_up();
    assert_eq!(verify(bent), Err(ObsError::InvalidCovariance { detail: "not_symmetric" }));
    let mut nan = m(0.5);
    nan[2][2] = f64::NAN;
    assert_eq!(verify(nan), Err(ObsError::InvalidCovariance { detail: "not_finite" }));
    assert!(verify([[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]).is_err());
}

/// SplitMix64, for the seeded observations.
struct Seeded(u64);

impl Seeded {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// AC-4. The range goes to 44 m, beyond the 40 m of the model, so both results occur.
#[test]
fn ac4_a_batch_is_the_single_calls_in_order() {
    let mut s = Seeded(0x504F_5254);
    let obs: Vec<Observation> = (0..1_000_000)
        .map(|_| Observation::Spherical {
            r: 0.5 + 43.5 * s.unit(),
            az: 6.0 * s.unit() - 3.0,
            el: 2.8 * s.unit() - 1.4,
        })
        .collect();
    let m = tracker();
    let none = ObservationContext::new();
    let start = Instant::now();
    let batch = ObservationModel::new(&m).unwrap().batch(&obs, &none);
    println!("1000000 spherical observations in {:?} (budget 1 s [unverified])", start.elapsed());
    assert_eq!(batch.len(), obs.len());
    let bits = |r: &Result<ObsResult, ObsError>| r.as_ref().unwrap().covariance().map(|c| c.cov().to_bits());
    let mut out = 0;
    for (o, b) in obs.iter().zip(&batch) {
        let single = observation_covariance(&m, o, &none);
        assert_eq!(bits(&single), bits(b));
        out += usize::from(bits(b).is_none());
    }
    assert!((50_000..150_000).contains(&out), "{out}");
}
