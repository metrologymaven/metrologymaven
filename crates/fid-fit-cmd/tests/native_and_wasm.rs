//! D-127, condition 6: does the kernel in the verifier's sandbox give the bytes that the native kernel of the
//! application gives? Only then does another value mean that the project is wrong, and not that the machine is another one.
//!
//! Needs a module that this repository does not hold (`fid-vreplay/tests/real_kernel.rs` says how to build it):
//!
//! ```text
//! FID_KERNEL_WASM=/tmp/kernel.wasm cargo test --release -p fid-fit-cmd --test native_and_wasm -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest_bytes, parse, CValue};
use fid_fit::contract::{AlgorithmId, FitParams, Method, PointsView};
use fid_types::Digest;
use fid_vreplay::sandbox::{CallInput, CallRequest, CallResult, Limits, Sandbox};

/// SplitMix64: the same points on every machine.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From -1 to 1.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

/// Points on a shape of a random size, place and direction, with noise from nothing to a tenth of its size.
fn points(kind: &str, r: &mut Random) -> Vec<f64> {
    let n = 5 + (r.next() % 36) as usize;
    let size = 10f64.powf(r.unit() * 2.0 - 2.0);
    let noise = size * [0.0, 1e-9, 1e-5, 1e-3, 0.1][(r.next() % 5) as usize];
    let centre = [r.unit(), r.unit(), r.unit()];
    let len = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let cross =
        |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let mut unit = || loop {
        let v = [r.unit(), r.unit(), r.unit()];
        let l = len(v);
        if l > 0.1 {
            return v.map(|x| x / l);
        }
    };
    let (w, other) = (unit(), unit());
    let u = cross(w, other);
    let l = len(u).max(1e-3);
    let u = u.map(|x| x / l);
    let v = cross(w, u);
    // How much of the shape was measured.
    let arc = (r.unit() + 1.2) * std::f64::consts::PI;
    (0..n)
        .flat_map(|_| {
            let (a, h) = (r.unit() * arc, r.unit());
            let [x, y, z] = match kind {
                "plane" => [r.unit(), r.unit(), 0.0],
                "circle3" => [a.cos(), a.sin(), 0.0],
                "sphere" => [a.cos() * (1.0 - h * h).sqrt(), a.sin() * (1.0 - h * h).sqrt(), h],
                _ => [a.cos(), a.sin(), h * 2.0],
            };
            let e = [r.unit() * noise, r.unit() * noise, r.unit() * noise];
            [0, 1, 2].map(|i| centre[i] + size * (x * u[i] + y * v[i] + z * w[i]) + e[i])
        })
        .collect()
}

/// The code of a refusal.
fn code(answer: &[u8]) -> String {
    match parse(answer) {
        Ok(CValue::Obj(o)) => format!("{:?} {:?}", o.get("error"), o.get("reason")),
        _ => String::from_utf8_lossy(answer).into_owned(),
    }
}

/// Hypothesis H-1: for 100 % of 1,000 random point sets for each of the four fits, the sandbox gives the output of the
/// native kernel byte for byte, and refuses what that refuses. One other byte falsifies it.
#[test]
#[ignore = "needs FID_KERNEL_WASM, the sealed kernel module"]
fn h1_random_points_give_the_same_bytes() {
    let sets: usize = std::env::var("FID_SETS").ok().map_or(1_000, |n| n.parse().unwrap());
    let module = std::fs::read(std::env::var("FID_KERNEL_WASM").expect("FID_KERNEL_WASM")).unwrap();
    let digest = Digest::from_bytes(digest_bytes(&module).0);
    let limits = Limits { wall_clock: None, ..Limits::default() };
    let mut sandbox = Sandbox::load_with_digest(&module, &digest, limits).unwrap();
    let table = fid_kernel::table().unwrap();
    let mut random = Random(127);
    for kind in ["plane", "circle3", "sphere", "cylinder"] {
        let id = AlgorithmId::parse(&format!("fit.{kind}.ls@1.0.0")).unwrap();
        let (mut fitted, mut refused, mut other) = (0, 0, Vec::new());
        for set in 0..sets {
            let xyz = points(kind, &mut random);
            let seed = (kind == "cylinder").then(|| random.next() >> 12);
            let params = FitParams::new(Method::LeastSquares);
            let call = fid_kernel::fits::call(&id, &PointsView::new(&xyz, None).unwrap(), &params, seed).unwrap();
            let native = fid_kci::evaluate(&table, &call);
            let asked = CallRequest {
                algorithm: id.to_string(),
                params: call.params.clone(),
                seed,
                inputs: vec![CallInput::new(call.inputs[0].0.clone())],
            };
            let answer = sandbox.call(&asked).unwrap_or_else(|e| panic!("{kind} {set}: {e}"));
            let same = match (&native, &answer) {
                (Ok(n), CallResult::KernelError { bytes, .. }) => {
                    Err(format!("{} against {}", n.output().len(), code(bytes)))
                }
                (Ok(n), a) => {
                    let Ok(CValue::Obj(o)) = parse(a.bytes()) else { panic!("{kind} {set}: no envelope") };
                    let hex: String = n.output().iter().map(|b| format!("{b:02x}")).collect();
                    fitted += 1;
                    if o.get("output") == Some(&CValue::Str(hex)) {
                        Ok(())
                    } else {
                        Err("other bytes".into())
                    }
                }
                (Err(e), CallResult::KernelError { bytes, .. }) => {
                    refused += 1;
                    let why = code(bytes);
                    if why.contains(e.code()) {
                        Ok(())
                    } else {
                        Err(format!("{e} against {why}"))
                    }
                }
                (Err(e), _) => Err(format!("{e} against an output")),
            };
            other.extend(same.err().map(|why| format!("{kind} {set}: {why}")));
        }
        println!("{kind}: {sets} point sets, {fitted} fitted, {refused} refused by both, {} differ", other.len());
        assert!(other.is_empty(), "{:?}", &other[..other.len().min(5)]);
        assert!(fitted * 2 > sets, "{kind}: too few were fitted to say anything");
    }
}
