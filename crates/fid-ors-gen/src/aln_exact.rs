//! Alignments whose solution is known exactly: 3-2-1, reference points and point pairs
//! (`UNC.ORS.ALN.EXACT`).
//!
//! A case starts from a transform that is chosen, and from nominal points. The measured points are
//! the nominal ones moved back by it, so moving them by the solution gives the nominal points again.
//! The points are rounded to 16 digits, as a file has to have them, and the solution is computed
//! again for the rounded points. That is the expected transform. It differs from the chosen one by
//! about the rounding.
//!
//! The input of a case (`ors-align-input/v1`) has the points and, for each, the directions in which
//! it is held:
//!
//! | Command | What fixes the transform |
//! |---|---|
//! | `align.run_321@1` | the plane through three points becomes Z = 0, with the normal by the order of the points along +Z; the line through two points becomes Y = 0, with its direction, seen along Z, along +X; one point gets X = 0 |
//! | `align.run_321_iterative@1` | three points are held along Z, two along Y, one along X |
//! | `align.run_rps@1` | the first point is held along X, Y and Z, the second along Y and Z, the third along Z |
//! | `align.run_rps_vector@1` | each of six points is held along its own direction |
//! | `align.run_point_pairs@1` | the smallest sum of squared distances of all pairs |
//!
//! **A start.** Points that are held in one direction only can fit in more than one pose, for example
//! with the part turned over. The iterative commands get a start near the solution that is meant,
//! and the expected transform is the solution next to it.
//!
//! **A free direction.** In the cases tagged `unlocked_offset` the measured points are up to 1 mm away
//! from the nominal ones, but only in directions in which they are not held. The expected transform
//! is the same as without that. A solver that looks at these directions gets another one.

use crate::common::{
    axis, canonical, dec, record, rounded, six, start_near, suite_files as files_of, text, texts, transform_components,
    write_suite_files, Component, Draw, Oracle, Origin,
};
pub use crate::common::{write_draft, Case, GenError};
use crate::rigid::{add, dot, norm, scale, solve, Equation, Rigid, V3};
use fid_canon::CValue;
use fid_rdl_gen::make::read_file;
use fid_rdl_gen::{geometry_rng, Hp, HpError, MAX_ORACLE_FILE_BYTES};
use std::collections::BTreeMap;
use std::path::Path;

/// The seed of the published cases, `ALN1`.
pub const SEED: u64 = 0x414C_4E31;
/// Version of this generator. It changes with every change of what it writes.
pub const GENERATOR_VERSION: &str = "1.0.0";
/// The generator in the records.
pub const GENERATOR_ID: &str = "fid-ors-gen.aln-exact";
/// The version of the suite `ors-aln` that has these cases only.
pub const SUITE_VERSION: &str = "0.1.0";
/// The program that solves every case again.
pub const ORACLE_ID: &str = "ors-oracle.align-decimal";
/// Tolerance of every component, in m or rad.
pub const TOLERANCE: f64 = 1e-9;
/// Largest difference between the chosen and the expected transform, in m or rad.
pub const MAX_SHIFT: &str = "1e-12";
/// Largest difference between the expected transform and that of the oracle, in m or rad.
pub const MAX_DEVIATION: &str = "1e-50";
/// `schema` of an input.
pub const INPUT_SCHEMA: &str = "ors-align-input/v1";
const COMPONENTS: &[Component] = &transform_components(TOLERANCE);
pub(crate) const ORACLE: Oracle = Oracle {
    id: ORACLE_ID,
    code: &[include_bytes!("../../../tools/rdl/align_oracle.py")],
    max_deviation: MAX_DEVIATION,
};

// ------------------------------------------------------------------ what there is

/// The commands that the cases are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aim {
    Classic,
    Iterative,
    Rps,
    Vector,
    Pairs,
}

impl Aim {
    /// All, in the order of the cases.
    pub const ALL: [Aim; 5] = [Aim::Classic, Aim::Iterative, Aim::Rps, Aim::Vector, Aim::Pairs];

    /// The registry command.
    pub fn command(self) -> &'static str {
        match self {
            Aim::Classic => "align.run_321@1",
            Aim::Iterative => "align.run_321_iterative@1",
            Aim::Rps => "align.run_rps@1",
            Aim::Vector => "align.run_rps_vector@1",
            Aim::Pairs => "align.run_point_pairs@1",
        }
    }

    /// `run_321` of `align.run_321@1`.
    fn name(self) -> &'static str {
        self.command().trim_start_matches("align.").trim_end_matches("@1")
    }

    /// Used to check an implementation of transforms as well (REQ-003).
    fn is_transform_reference(self) -> bool {
        matches!(self, Aim::Classic | Aim::Pairs)
    }

    /// Whether the command searches from a start.
    fn has_start(self) -> bool {
        matches!(self, Aim::Iterative | Aim::Rps | Aim::Vector)
    }
}

/// How the chosen transform is drawn, and what is special about the points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pose {
    Generic,
    NearIdentity,
    LargeRotation,
    /// A generic pose, with points that are off in free directions.
    UnlockedOffset,
}

impl Pose {
    fn name(self) -> &'static str {
        match self {
            Pose::Generic => "generic",
            Pose::NearIdentity => "near_identity",
            Pose::LargeRotation => "large_rotation",
            Pose::UnlockedOffset => "unlocked_offset",
        }
    }

    /// The poses for an aim. Point pairs have no free direction.
    fn of(aim: Aim) -> &'static [Pose] {
        let all = &[Pose::Generic, Pose::NearIdentity, Pose::LargeRotation, Pose::UnlockedOffset];
        if aim == Aim::Pairs {
            &all[..3]
        } else {
            all
        }
    }
}

/// A point of a case before it is measured.
struct Nominal {
    group: Option<&'static str>,
    at: V3,
    held: Vec<V3>,
}

const X: usize = 0;
const Y: usize = 1;
const Z: usize = 2;

/// The nominal points of an aim, moved a little by `draw` so that no two cases have the same.
fn nominal_points(aim: Aim, draw: &mut Draw) -> Result<Vec<Nominal>, HpError> {
    let some = ["0.02", "0.02", "0.02"];
    let mut at = |p: [&str; 3], by: [&str; 3]| draw.near(p, by);
    let one = |group, at, held: &[usize]| Nominal { group, at, held: held.iter().map(|&i| axis(i)).collect() };
    Ok(match aim {
        Aim::Classic => {
            let (on_z, on_y, on_x) = (["0.02", "0.02", "0"], ["0.02", "0", "0.02"], ["0", "0.02", "0.02"]);
            vec![
                one(Some("primary"), at(["0.05", "0.05", "0"], on_z)?, &[Z]),
                one(Some("primary"), at(["0.45", "0.08", "0"], on_z)?, &[Z]),
                one(Some("primary"), at(["0.2", "0.35", "0"], on_z)?, &[Z]),
                one(Some("secondary"), at(["0.08", "0", "0.05"], on_y)?, &[Y]),
                one(Some("secondary"), at(["0.42", "0", "0.12"], on_y)?, &[Y]),
                one(Some("tertiary"), at(["0", "0.2", "0.07"], on_x)?, &[X]),
            ]
        }
        Aim::Iterative => vec![
            one(Some("primary"), at(["0.06", "0.05", "0.1"], some)?, &[Z]),
            one(Some("primary"), at(["0.46", "0.09", "0.12"], some)?, &[Z]),
            one(Some("primary"), at(["0.22", "0.36", "0.08"], some)?, &[Z]),
            one(Some("secondary"), at(["0.09", "0.03", "0.05"], some)?, &[Y]),
            one(Some("secondary"), at(["0.41", "0.04", "0.06"], some)?, &[Y]),
            one(Some("tertiary"), at(["0.03", "0.21", "0.07"], some)?, &[X]),
        ],
        Aim::Rps => vec![
            one(None, at(["0.05", "0.06", "0.1"], some)?, &[X, Y, Z]),
            one(None, at(["0.85", "0.1", "0.14"], some)?, &[Y, Z]),
            one(None, at(["0.4", "0.55", "0.08"], some)?, &[Z]),
        ],
        Aim::Vector => {
            let places = [
                (["0.08", "0.07", "0.1"], Z),
                (["0.75", "0.1", "0.13"], Z),
                (["0.35", "0.5", "0.06"], Z),
                (["0.12", "0.02", "0.05"], Y),
                (["0.7", "0.03", "0.07"], Y),
                (["0.02", "0.3", "0.04"], X),
            ];
            let mut out = Vec::new();
            for (place, main) in places {
                let point = at(place, some)?;
                // Up to about 20 degrees away from the axis.
                let tilt = at(["0", "0", "0"], ["0.25", "0.25", "0.25"])?;
                let direction = add(axis(main), tilt);
                let n = norm(direction)?;
                out.push(Nominal { group: None, at: point, held: vec![scale(direction, (Hp::ONE / n)?)] });
            }
            out
        }
        Aim::Pairs => vec![
            one(None, at(["0.05", "0.06", "0.02"], some)?, &[X, Y, Z]),
            one(None, at(["0.6", "0.08", "0.05"], some)?, &[X, Y, Z]),
            one(None, at(["0.3", "0.45", "0.04"], some)?, &[X, Y, Z]),
            one(None, at(["0.25", "0.2", "0.3"], some)?, &[X, Y, Z]),
            one(None, at(["0.5", "0.4", "0.22"], some)?, &[X, Y, Z]),
        ],
    })
}

/// The chosen transform.
fn chosen(pose: Pose, draw: &mut Draw) -> Result<Rigid, HpError> {
    let direction = draw.direction()?;
    let (angle, shift) = match pose {
        Pose::Generic | Pose::UnlockedOffset => (draw.between(dec("0.3")?, dec("2.5")?), "0.8"),
        Pose::NearIdentity => (draw.between(dec("1e-6")?, dec("1e-4")?), "1e-4"),
        Pose::LargeRotation => ((Hp::pi() * dec("170")? / dec("180")?)?, "0.8"),
    };
    Rigid::new(scale(direction, angle), draw.near(["0", "0", "0"], [shift; 3])?)
}

/// Up to 1 mm in each direction in which the point is not held.
fn free_offset(held: &[V3], draw: &mut Draw) -> Result<V3, HpError> {
    let mut v = draw.near(["0", "0", "0"], ["0.001", "0.001", "0.001"])?;
    // The held directions of a point here are one unit vector, or axes, so they are orthogonal.
    for d in held {
        v = add(v, scale(*d, -dot(v, *d)));
    }
    Ok(v)
}

// ------------------------------------------------------------------ one case

fn make(aim: Aim, pose: Pose, seed: u64, stream: u64) -> Result<Case, GenError> {
    let name = format!("{}.{}", aim.name(), pose.name());
    let mut draw = Draw(geometry_rng(seed, stream));
    let truth = chosen(pose, &mut draw)?;
    let mut points = Vec::new();
    let mut equations = Vec::new();
    for (i, p) in nominal_points(aim, &mut draw)?.into_iter().enumerate() {
        let (nominal_text, nominal) = rounded(p.at)?;
        let mut held_text = Vec::new();
        let mut held = Vec::new();
        for d in p.held {
            let (t, d) = rounded(d)?;
            held_text.push(texts(&t));
            held.push(d);
        }
        let target = match pose {
            Pose::UnlockedOffset => add(nominal, free_offset(&held, &mut draw)?),
            Pose::Generic | Pose::NearIdentity | Pose::LargeRotation => nominal,
        };
        let (measured_text, measured) = rounded(truth.undo(target))?;
        equations.extend(held.iter().map(|&direction| Equation { measured, nominal, direction }));
        let mut o = BTreeMap::from([
            ("held".to_owned(), CValue::Arr(held_text)),
            ("label".to_owned(), CValue::Str(format!("P{}", i + 1))),
            ("measured".to_owned(), texts(&measured_text)),
            ("nominal".to_owned(), texts(&nominal_text)),
        ]);
        if let Some(group) = p.group {
            o.insert("group".to_owned(), text(group));
        }
        points.push(CValue::Obj(o));
    }

    // The solution for the points as they are in the file.
    let expected = solve(&equations, truth).map_err(|error| GenError::Solve { case: name.clone(), error })?;
    let (found, wanted) = (six(&expected)?, six(&truth)?);
    let limit = dec(MAX_SHIFT)?;
    let shifts: Vec<Hp> = found.iter().zip(&wanted).map(|(a, b)| (*a - *b).abs()).collect();
    if shifts.iter().any(|s| *s > limit) {
        return Err(GenError::NotExact { case: name });
    }

    let mut input = BTreeMap::from([
        ("command".to_owned(), text(aim.command())),
        ("points".to_owned(), CValue::Arr(points)),
        ("schema".to_owned(), text(INPUT_SCHEMA)),
        ("transform".to_owned(), text("measured_to_nominal")),
        ("unit".to_owned(), text("m")),
    ]);
    if aim == Aim::Classic {
        input.insert("primary_axis".to_owned(), text("+Z"));
        input.insert("secondary_axis".to_owned(), text("+X"));
    }
    if aim.has_start() {
        // Turned by up to 5 degrees about the origin and then shifted by up to 5 mm. The turn moves the
        // points and the translation by up to a few centimetres.
        input.insert("start".to_owned(), start_near(&truth, &mut draw, ["0.02", "0.08"], "0.005")?);
    }
    let input = canonical(&CValue::Obj(input))?;

    let method = format!(
        "{} {}: nominal points moved back by a chosen transform and rounded to 16 digits; solution for the rounded points in 256-bit arithmetic",
        aim.name(),
        pose.name()
    );
    let origin = Origin {
        aim: &format!("align.{}.exact", aim.name()),
        case: pose.name(),
        generator: (GENERATOR_ID, GENERATOR_VERSION),
        seed,
        method,
        source: "Metrology Maven fid-ors-gen, exact alignment cases (UNC.ORS.ALN.EXACT)",
    };
    let values: Vec<(Hp, Hp)> = found.iter().copied().zip(shifts).collect();
    let record = record(&origin, &input, COMPONENTS, &values)?;
    let mut tags = Vec::new();
    if pose != Pose::Generic {
        tags.push(pose.name());
    }
    if aim.is_transform_reference() {
        tags.push("xfm_reference");
    }
    let note = match (aim.has_start(), pose) {
        (false, Pose::UnlockedOffset) => {
            "The measured points are off by up to 1 mm in the directions in which they are not held. There is only one solution."
        }
        (true, Pose::UnlockedOffset) => {
            "The measured points are off by up to 1 mm in the directions in which they are not held. The solution is the one next to the start."
        }
        (true, _) => "The solution is the one next to the start.",
        (false, _) => "There is only one solution.",
    };
    Ok(Case { name, tags, note: note.to_owned(), input, components: COMPONENTS.to_vec(), record })
}

/// All cases for a seed.
pub fn generate(seed: u64) -> Result<Vec<Case>, GenError> {
    let mut out = Vec::new();
    for (i, aim) in (0_u64..).zip(Aim::ALL) {
        for (j, pose) in (0_u64..).zip(Pose::of(aim)) {
            out.push(make(aim, *pose, seed, 16 * i + j)?);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ files

/// The version of the oracle: the start of the digest of its code.
pub fn oracle_version() -> String {
    ORACLE.version()
}

/// The files of the suite: the cases with the results of the oracle in `oracle` entered, the inputs,
/// and `suite.json`, by path. The suite has passed `check_suite` without a finding.
pub fn suite_files(cases: &[Case], oracle: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, GenError> {
    let records = ORACLE.enter(cases, oracle)?;
    files_of(SUITE_VERSION, &cases.iter().zip(records).collect::<Vec<_>>())
}

/// Writes the suite to `dir`, which must be empty or missing.
pub fn write_suite(dir: &Path, cases: &[Case], oracle: &Path) -> Result<usize, GenError> {
    write_suite_files(dir, &suite_files(cases, &read_file(oracle, MAX_ORACLE_FILE_BYTES)?)?)?;
    Ok(cases.len())
}
