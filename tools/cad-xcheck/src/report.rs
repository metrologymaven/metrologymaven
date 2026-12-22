//! Tolerances, the result table and the pinned list of known disagreements.

use std::collections::BTreeMap;

use crate::parts::P3;

/// Point evaluation, mm. Both kernels only add, multiply and call sin and cos;
/// coordinates stay under 200 mm, where one ulp is 2.8e-14 mm. 1e-11 mm is about 350 ulps: room
/// for degree-5 rational evaluation and the mm to metre conversion, a hundredth of a
/// picometre.
pub const T_EVAL: f64 = 1e-11;
/// Distances, positions after a search, boxes, mm: springrep's own linear tolerance
/// (`tol::LINEAR`). Our projection contract is looser (1e-9 m = 1e-6 mm), so passing here is
/// stricter than what we promise.
pub const T_LIN: f64 = 1e-7;
/// Distances to a trimmed face or a whole body, mm: our own contract, 1e-9 m.
/// springrep's (1e-7 mm) is tighter, but its bodies carry `T_LIN` of slack in their edges too.
pub const T_FACE: f64 = 1e-6;
/// Directions, radians: springrep's angular tolerance (`tol::ANGULAR`).
pub const T_ANG: f64 = 1e-10;
/// Relative tolerance of volumes and areas. springrep integrates to about the last digits;
/// moving a 10 mm part's skin by `T_LIN` changes its volume by about 1e-8 of itself, so 1e-9 is a
/// tenth of what its own geometric tolerance would allow.
pub const T_REL: f64 = 1e-9;

/// Which side a value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Who {
    Ours,
    Springrep,
    /// The two against each other, where neither is truth.
    Between,
}

#[derive(Debug, Clone, Default)]
struct Row {
    n: BTreeMap<Who, u64>,
    max: BTreeMap<Who, f64>,
    tol: f64,
    unit: &'static str,
    fails: u64,
    refused: u64,
    first: Vec<String>,
}

/// Disagreements that were traced and explained, by the tag that ends the check's name. A run
/// passes only when each still fails somewhere and nothing untagged does, so a fix on either side
/// shows up as a stale entry.
pub const KNOWN: &[(&str, &str)] = &[
    ("O1", "ours: TRIM decides the far end of a periodic face from rounding noise"),
    ("O2", "ours: a cone face that ends in its apex is classified inside out"),
    ("O3", "ours: a unitless parameter-space context is refused as unit_required"),
    ("O4", "ours: a normal is made up from rounding noise at a rational pole"),
    ("O5", "ours: validate reports SelfIntersectingLoop on sound turned bodies"),
    ("O6", "ours: up to 1e-8 m of error beside a corner (trim band)"),
    ("O7", "ours: torus closed both ways is refused (documented gap)"),
    ("O8", "ours: refused beside a corner that is a sphere's pole (Trim Budget)"),
    ("O9", "ours: a B-spline face search that does not converge refuses the body, even when it cannot win"),
    ("S1", "springrep: nearest point on an ellipse beside its major axis"),
    ("S2", "springrep: mesh leaves the promised chord"),
];

#[derive(Debug, Default)]
pub struct Report {
    rows: Vec<(String, Row)>,
    pub notes: Vec<String>,
}

impl Report {
    fn row(&mut self, id: &str, unit: &'static str, tol: f64) -> Option<&mut Row> {
        if !self.rows.iter().any(|(k, _)| k == id) {
            self.rows.push((id.to_string(), Row { tol, unit, ..Row::default() }));
        }
        self.rows.iter_mut().find(|(k, _)| k == id).map(|(_, r)| r)
    }

    /// Records one difference. NaN fails.
    pub fn diff(&mut self, id: &str, who: Who, d: f64, tol: f64, unit: &'static str, at: impl Fn() -> String) {
        let Some(r) = self.row(id, unit, tol) else { return };
        *r.n.entry(who).or_default() += 1;
        let m = r.max.entry(who).or_default();
        if d.abs() > *m || d.is_nan() {
            *m = d.abs();
        }
        if d.abs() <= tol {
            return;
        }
        r.fails += 1;
        if r.fails - r.refused <= 4 {
            r.first.push(format!("{who:?} off by {d:.3e} {unit}: {}", at()));
        }
    }

    /// Records an answer that never came: a failure, but not a wrong number.
    pub fn refused(&mut self, id: &str, who: Who, tol: f64, unit: &'static str, at: impl Fn() -> String) {
        let Some(r) = self.row(id, unit, tol) else { return };
        *r.n.entry(who).or_default() += 1;
        r.max.entry(who).or_default();
        r.fails += 1;
        r.refused += 1;
        if r.refused <= 2 {
            r.first.push(format!("{who:?} refused: {}", at()));
        }
    }

    /// Records a yes-or-no check.
    pub fn yes(&mut self, id: &str, who: Who, ok: bool, at: impl Fn() -> String) {
        self.diff(id, who, if ok { 0.0 } else { 1.0 }, 0.0, "", at);
    }

    pub fn note(&mut self, s: impl Into<String>) {
        self.notes.push(s.into());
    }

    /// Prints everything; true when the only failures are the known ones and they all still fail.
    pub fn finish(&self) -> bool {
        let cell = |r: &Row, w: Who| match (r.n.get(&w), r.max.get(&w)) {
            (Some(n), Some(m)) => format!("{n:>7} {m:>9.2e}"),
            _ => format!("{:>17}", "-"),
        };
        println!("{:<74} {:>17} {:>17} {:>17}  tol", "check  (n, max |difference|)", "ours", "springrep", "each other");
        let mut good = true;
        for (id, r) in &self.rows {
            let known = KNOWN.iter().any(|(k, _)| tagged(id, k));
            let split = format!("{} wrong, {} refused", r.fails - r.refused, r.refused);
            let verdict = match (r.fails, known) {
                (0, _) => "ok".to_string(),
                (_, true) => format!("known ({split})"),
                (_, false) => format!("FAIL ({split})"),
            };
            good &= r.fails == 0 || known;
            println!(
                "{id:<74} {} {} {}  {:.0e} {} {verdict}",
                cell(r, Who::Ours),
                cell(r, Who::Springrep),
                cell(r, Who::Between),
                r.tol,
                r.unit
            );
            for f in &r.first {
                println!("      {f}");
            }
        }
        for n in &self.notes {
            println!("note: {n}");
        }
        for (k, why) in KNOWN {
            let fails: u64 = self.rows.iter().filter(|(id, _)| tagged(id, k)).map(|(_, r)| r.fails).sum();
            println!("known {k}: {why}: {}", if fails > 0 { "reproduced" } else { "STALE, no longer fails" });
            good &= fails > 0;
        }
        good
    }
}

fn tagged(id: &str, tag: &str) -> bool {
    id.ends_with(&format!("[{tag}]"))
}

pub fn dist(a: P3, b: P3) -> f64 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0].hypot(d[1]).hypot(d[2])
}

/// Angle between two unit vectors, accurate when it is small.
pub fn angle(a: P3, b: P3) -> f64 {
    2.0 * (dist(a, b) / 2.0).min(1.0).asin()
}

/// SplitMix64, seeded per check so checks do not depend on each other's order.
pub struct Rng(u64);

impl Rng {
    pub fn new(tag: &str) -> Rng {
        Rng(tag.bytes().fold(0x9e37_79b9_7f4a_7c15, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)))
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn within(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * ((self.next() >> 11) as f64 / (1u64 << 53) as f64)
    }
    pub fn point(&mut self, b: [P3; 2], margin: f64) -> P3 {
        [0, 1, 2].map(|k| self.within(b[0][k] - margin, b[1][k] + margin))
    }
}
