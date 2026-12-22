//! Reader of the case files that `fixtures/fit/synth.py` helps to make: the points are made again
//! from the case's lines by the rules pinned there and checked against the case's digest, so a drift
//! of the generator fails before any fit runs.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use fid_testkit::Sha256Hasher;
use std::collections::BTreeMap;

pub struct Case {
    pub id: String,
    pub xyz: Vec<f64>,
    /// The words of the other lines, by their first word.
    words: BTreeMap<String, Vec<String>>,
}

impl Case {
    pub fn has(&self, key: &str) -> bool {
        self.words.contains_key(key)
    }

    pub fn word(&self, key: &str) -> &str {
        &self.words.get(key).unwrap_or_else(|| panic!("{}: no {key}", self.id))[0]
    }

    pub fn nums(&self, key: &str) -> Vec<f64> {
        self.words.get(key).unwrap_or_else(|| panic!("{}: no {key}", self.id)).iter().map(|s| hex(s)).collect()
    }

    pub fn num(&self, key: &str) -> f64 {
        self.nums(key)[0]
    }

    pub fn ids(&self, key: &str) -> Vec<u32> {
        self.words[key].iter().map(|s| s.parse().unwrap()).collect()
    }

    pub fn n(&self) -> usize {
        self.xyz.len() / 3
    }
}

fn hex(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn uniform(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    fn direction(&mut self, dim: usize) -> [f64; 3] {
        loop {
            let mut x = [0.0; 3];
            for xj in x.iter_mut().take(dim) {
                *xj = 2.0 * self.uniform() - 1.0;
            }
            let mut n2 = x[0] * x[0] + x[1] * x[1];
            if dim == 3 {
                n2 += x[2] * x[2];
            }
            if (0.0625..=1.0).contains(&n2) {
                let s = n2.sqrt();
                return x.map(|xj| xj / s);
            }
        }
    }
}

fn points(gen: &[String], plants: &BTreeMap<usize, [f64; 3]>) -> Vec<f64> {
    let n: usize = gen[1].parse().unwrap();
    let mut rng = SplitMix64(gen[2].parse().unwrap());
    let ball = gen[0] == "ball";
    let dim = if ball { gen[3].parse().unwrap() } else { 2 };
    let p: Vec<f64> = gen[if ball { 4 } else { 3 }..].iter().map(|s| hex(s)).collect();
    let mut out = Vec::with_capacity(3 * n);
    for i in 0..n {
        if let Some(x) = plants.get(&i) {
            out.extend_from_slice(x);
            continue;
        }
        let (m, cut) = if ball { ([p[5], p[6], p[7]], p[8]) } else { ([p[16], p[17], 0.0], p[18]) };
        let u = loop {
            let u = rng.direction(dim);
            if (u[0] * m[0] + u[1] * m[1]) + u[2] * m[2] >= cut {
                break u;
            }
        };
        if ball {
            let rho = p[3] + p[4] * rng.uniform();
            out.extend((0..3).map(|j| p[j] + rho * u[j]));
        } else {
            let z = p[12] * (rng.uniform() - 0.5);
            let rho = (p[13] + p[14] * z) + p[15] * rng.uniform();
            let (x, y) = (rho * u[0], rho * u[1]);
            out.extend((0..3).map(|j| p[j] + ((x * p[6 + j] + y * p[9 + j]) + z * p[3 + j])));
        }
    }
    out
}

pub fn digest(xs: &[f64]) -> String {
    let mut h = Sha256Hasher::new();
    for x in xs {
        h.update(&x.to_bits().to_le_bytes());
    }
    h.finish()
}

pub fn load(text: &str) -> Vec<Case> {
    let mut out = Vec::new();
    let (mut id, mut gen, mut plants) = (String::new(), Vec::new(), BTreeMap::new());
    let mut words = BTreeMap::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let t: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        match t[0].as_str() {
            "case" => id.clone_from(&t[1]),
            "ball" | "axial" => gen = t,
            "plant" => {
                plants.insert(t[1].parse().unwrap(), [hex(&t[2]), hex(&t[3]), hex(&t[4])]);
            }
            "end" => {
                let xyz = points(&gen, &plants);
                let words: BTreeMap<String, Vec<String>> = std::mem::take(&mut words);
                assert_eq!(digest(&xyz), format!("sha256:{}", words["digest"][0]), "{id}: generator drift");
                out.push(Case { id: id.clone(), xyz, words });
                plants.clear();
            }
            _ => {
                words.insert(t[0].clone(), t[1..].to_vec());
            }
        }
    }
    out
}
