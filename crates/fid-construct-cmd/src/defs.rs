//! The registry definitions of the construction commands. What the kernel says is taken from its data
//! rows (`fid_construct::contract::CommandRow`) and its support table: the command ID, the algorithm
//! IDs, the side-effect class, the determinism class, the kinds that go together and the named
//! parameters with their choices. The rest, a title and a description among it, is here.

use std::f64::consts::PI;

use fid_canon::CValue;
use fid_construct::contract::{CommandRow, QuantityKind};
use fid_construct::ops_table::{command_rows, rows_for, Op, ParamSpec, PARAM_TOWARD, PARAM_VARIANT, SUPPORT};
use fid_fit::contract::Primitive;
use fid_fit_cmd::defs::{described, digest, id, length, limited, object, ratio, saying, strs, three};
use fid_fit_cmd::shape::feature_keys;
use fid_fit_cmd::{obj, text};
use fid_project::container::ID_PATTERN;
use fid_registry::{CommandDef, DefError};

use crate::{angular_default, named_params, runs, DISTANCE_THRESHOLD, IN_SPACE, MADE, SMALLEST_ANGLE};

pub(crate) const LIFECYCLE_SINCE: &str = "2026-12-15";

pub(crate) fn angle() -> CValue {
    obj([("type", text("number")), ("x-quantity", text("angle")), ("x-unit", text("rad"))])
}

pub(crate) fn choices(names: &[&str], d: &str) -> CValue {
    obj([("type", text("string")), ("enum", strs(names)), ("description", text(d))])
}

/// The name of the new element.
pub(crate) fn name_schema() -> CValue {
    obj([
        ("type", text("string")),
        ("x-untrusted", CValue::Bool(true)),
        (
            "description",
            text("Untrusted name, 0 to 256 characters, no control or bidi control, NFC (else validation/name). Need not be unique."),
        ),
    ])
}

/// What a command is called, and what it says about itself.
fn words(op: Op) -> (&'static str, &'static str) {
    match op {
        Op::Bisect => (
            "Bisect two features",
            "Makes the line or the plane that halves the angle between two lines or two planes.",
        ),
        Op::Intersect => {
            ("Intersect features", "Makes the point, the line or the circle that features have in common.")
        }
        Op::Midpoint => ("Midpoint of two features", "Makes the point halfway between the centres of two features."),
        Op::Offset => ("Offset a feature", "Makes a copy of a feature at a distance from it."),
        Op::Project => {
            ("Project a feature", "Projects a feature onto a line or a plane, and gives its distance from there.")
        }
        Op::Symmetry => (
            "Symmetry of two features",
            "Makes the line, the plane or the circle in the middle between two features that face each other.",
        ),
    }
}

/// The order of the inputs, where it counts.
fn order(op: Op) -> &'static str {
    match op {
        Op::Offset => "First the feature to copy. A point and a line need a second feature, a line or a plane, that gives the `direction`.",
        Op::Project => "First the feature to project, then the line or the plane onto which it goes.",
        Op::Intersect => "The order does not count, but for two circles: with `toward` it decides which point is `first`. A cylinder has no ends here: a line that is nearly parallel to its axis meets it far from the part.",
        Op::Midpoint => "`located` is anything with a centre: a point, a circle, a sphere, an ellipse, a slot, a rectangle, and the apex of a cone. The order does not count.",
        Op::Bisect | Op::Symmetry => "The order of the two does not count.",
    }
}

/// The kinds that go together, as the support table has them, but for those that no feature here has.
pub fn kinds(op: Op) -> Vec<String> {
    let rows = SUPPORT.iter().filter(|r| r.op == op && runs(r));
    let mut out: Vec<String> =
        rows.map(|r| r.kinds.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(" + ")).collect();
    out.dedup();
    out
}

/// The variants that a caller has to choose from: the algorithms that share their input kinds.
pub fn variants(op: Op) -> Vec<String> {
    let mut out = Vec::new();
    for p in IN_SPACE {
        let rows = rows_for(op, &[p]);
        if rows.len() > 1 {
            out.extend(rows.iter().filter_map(|r| r.algorithm_id().ok()).map(|a| a.variant().to_string()));
        }
    }
    out
}

/// What `toward` is for, by operation; `None` where no side can be named.
fn side(op: Op) -> Option<&'static str> {
    match op {
        Op::Offset => Some("The side that you mean, as a direction: `distance` is positive toward it. Needed for everything but the offset of a radius."),
        Op::Intersect => Some("The side that you mean, as a direction: `first` is the one that comes first on a way toward it, along the line. For two circles it is a direction out of their plane, and `second` lies to the left, seen from its tip, of the way from the first centre to the second. Needed for a line and a sphere or a cylinder, and for two circles; refused for anything else."),
        Op::Project => Some("The side that you mean, as a direction: `signed_distance` is positive toward it. Only for a projection onto a plane. If omitted, there is a `distance` without a sign instead."),
        Op::Bisect => Some("A direction along which the new line or plane runs, instead of `branch`. For two sides of a corner: from the edge into the corner that is to be halved, or away from it."),
        Op::Midpoint | Op::Symmetry => None,
    }
}

/// What a named parameter means.
fn named(op: Op, p: &ParamSpec) -> CValue {
    let names: Vec<&str> = p.choices.iter().map(|c| c.0).collect();
    match (op, p.name) {
        (Op::Bisect, "branch") => choices(&names, "Which of the two angles is halved. Name either this or `toward`. Two features within 0.01 rad of square to each other need `toward`, because noise decides which of their angles is the acute one."),
        (_, "branch") => choices(&names, "Which of two results, as `toward` orders them. Needed for a line and a sphere or a cylinder, and for two circles."),
        (_, "rule") => choices(&names, "Two lines in space hardly ever meet. `common_perpendicular_midpoint`, also when omitted, gives the point halfway between them, with `skew_distance`; `strict` refuses them."),
        (_, "allow_intersecting") => described("boolean", "Take two features that are not parallel too, and halve the acute angle between them. They are refused if this is omitted, and if they are within 0.01 rad of square to each other: bisect those."),
        (_, "distance") => saying(limited(length()), "How far the feature moves, positive toward `toward`: along its own normal or axis, or along the `direction`. A line that moves at a slant comes to lie nearer to the old one than this. For a radius the length that is added to it."),
        _ if p.choices.is_empty() && p.kind == QuantityKind::Length => length(),
        _ if p.choices.is_empty() && p.kind == QuantityKind::Angle => angle(),
        _ if p.choices.is_empty() => ratio(),
        _ => choices(&names, "One of its choices."),
    }
}

/// An angle from 0 to half a turn, which is what the kernel takes as a threshold.
pub(crate) fn angular_threshold() -> CValue {
    let mut schema = angle();
    if let CValue::Obj(o) = &mut schema {
        o.insert("minimum".to_string(), CValue::Num(0.0));
        o.insert("maximum".to_string(), CValue::Num(PI));
    }
    schema
}

/// What the two thresholds do. For a symmetry they are limits that the features may not exceed, for
/// everything else limits that they have to exceed.
fn thresholds(op: Op) -> (String, String) {
    let default = angular_default(op);
    let smallest = "Smallest angle from a case without a result, such as two parallel planes";
    match op {
        Op::Symmetry => (
            format!("Largest angle by which two features may differ from parallel, {default:e} rad if omitted. Fitted features are hardly ever that close, so name what you accept."),
            format!("Largest distance between the axes of two circles, {DISTANCE_THRESHOLD:e} m if omitted. Fitted circles are hardly ever that close, so name what you accept."),
        ),
        Op::Intersect => (
            format!("{smallest}; {default:e} rad if omitted. Nearer to it, the call is refused. For two circles the other way round: the largest angle by which their planes may differ. For a plane and a cylinder also the largest angle from square at which the cut is a circle and not an ellipse, but never more than {SMALLEST_ANGLE:e} rad: between that and a larger threshold the call is refused."),
            format!("Smallest distance from a case without a result, such as a line that only touches a sphere; {DISTANCE_THRESHOLD:e} m if omitted. Nearer to it, the call is refused. For two circles also the largest distance of the centre of the second from the plane of the first. Fitted circles are hardly ever that close, so name what you accept."),
        ),
        Op::Project => (
            format!("{smallest}; {default:e} rad if omitted. Nearer to it, the call is refused. For a circle also the largest angle from parallel to the plane at which it stays a circle and does not become an ellipse, but never more than {SMALLEST_ANGLE:e} rad: between that and a larger threshold the call is refused."),
            format!("Smallest distance from a case without a result; {DISTANCE_THRESHOLD:e} m if omitted."),
        ),
        Op::Bisect | Op::Midpoint | Op::Offset => (
            format!("{smallest}, or a line that is moved along itself; {default:e} rad if omitted. Nearer to it, the call is refused."),
            format!("Smallest distance from a case without a result; {DISTANCE_THRESHOLD:e} m if omitted."),
        ),
    }
}

/// The words that an input has only when it is in doubt.
pub(crate) fn input_optimum() -> (&'static str, CValue) {
    let d = "Only there when it has to be passed on: the input is a fit that is not proven to be the best one, or was made from such a feature. A better answer can exist, and this result would move with it.";
    let older = [fid_fit_cmd::rules::OLDER, fid_fit_cmd::rules::OFF_PLANE];
    let says = [fid_fit::proof::NOT_PROVEN, crate::shape::FROM_NOT_PROVEN, older[0], older[1]];
    (crate::shape::OPTIMUM, obj([("description", text(d)), ("enum", strs(&says)), ("type", text("string"))]))
}

/// The ID of a feature, as a parameter.
pub(crate) fn feature_input() -> CValue {
    obj([("type", text("string")), ("pattern", text(ID_PATTERN)), ("x-ref", text("feature"))])
}

fn params_schema(op: Op) -> CValue {
    let rows = || SUPPORT.iter().filter(move |r| r.op == op);
    let least = rows().map(|r| r.kinds.len()).min().unwrap_or(1);
    let most = rows().map(|r| r.kinds.len()).max().unwrap_or(1);
    let what = format!(
        "The features, each with a current value in the active stage. {} What goes together: {}.",
        order(op),
        kinds(op).join("; ")
    );
    let (angular, distance) = thresholds(op);
    let mut p = vec![
        ("angular_threshold", saying(angular_threshold(), &angular)),
        ("distance_threshold", saying(length(), &distance)),
        ("id", id("Imported ID of the new feature, kept unchanged; omit it to get a new UUIDv7.")),
        (
            "inputs",
            obj([
                ("type", text("array")),
                ("items", feature_input()),
                ("minItems", CValue::Num(least as f64)),
                ("maxItems", CValue::Num(most as f64)),
                ("description", text(&what)),
            ]),
        ),
        ("name", name_schema()),
        ("parent", id("Parent group UUID; the root group if omitted.")),
    ];
    let mut required = vec!["inputs", "name"];
    for spec in named_params(op) {
        p.push((spec.name, named(op, spec)));
        // `toward` can take the place of the branch of a bisector.
        if op != Op::Bisect && rows().all(|r| r.params.iter().any(|q| q.name == spec.name && q.required)) {
            required.push(spec.name);
        }
    }
    if let Some(d) = side(op) {
        p.push((
            PARAM_TOWARD,
            three(ratio(), &format!("{d} Any length. Refused where it names no side, as within 0.1 rad of square to the stored direction.")),
        ));
    }
    let variants = variants(op);
    if !variants.is_empty() {
        let names: Vec<&str> = variants.iter().map(String::as_str).collect();
        let d =
            "How a circle is offset: along its axis, or by its radius. Needed for a circle, refused for anything else.";
        p.push((PARAM_VARIANT, choices(&names, d)));
    }
    required.sort_unstable();
    object(&required, p)
}

/// What the algorithms measure beside their feature: the name, whether it is an angle, and what it is.
const MEASURED: [(&str, bool, &str); 7] = [
    ("angle", true, "Angle between two features, at most a quarter turn; for a line and a plane the one to the plane itself, for three planes the smallest one that decides how well they meet."),
    ("angle_to_normal", true, "Angle between the normal of the plane and the line, or the normal of the circle, that was projected; for a plane and a cylinder the one between the normal and the axis."),
    ("axis_distance", false, "Distance of the centre of one circle from the axis of the other."),
    ("distance", false, "Distance of the feature from where it was projected, taken at its stored point or centre."),
    ("signed_distance", false, "The same from a plane, positive toward `toward`. Only where the call names that."),
    ("skew_distance", false, "Shortest distance between two lines."),
    ("tangency_margin", false, "Distance from the case in which the features only touch."),
];

/// A feature of one of these kinds, as a result names it, with the members that they have.
pub(crate) fn feature_schema(kinds: &[Primitive]) -> CValue {
    let has = |key: &str| kinds.iter().any(|p| feature_keys(*p).contains(&key));
    let sign = "The last component of a size of at least 0.4375 is positive, so the sign says nothing about the order or the side of the inputs, and noise can turn it round.";
    let direction = match kinds {
        [Primitive::Cylinder] => format!("Unit direction of the axis. {sign}"),
        [Primitive::Cone] => "Unit direction of the axis, from the apex into the cone.".to_string(),
        [Primitive::Slot | Primitive::Rectangle] => format!("Unit direction of the long sides. {sign}"),
        _ => format!("Unit direction of a line, or of the long axis of an ellipse. {sign}"),
    };
    let place = match kinds {
        [Primitive::Cylinder] => "A point of the axis. The cylinder has no ends.",
        _ => "A point of the line or of the plane.",
    };
    let (long, short) = match kinds {
        [Primitive::Slot] => (
            "The distance between the centres of the two round ends. The whole slot is longer by `width`.",
            "The distance between the two straight sides.",
        ),
        _ => ("The long side.", "The short side."),
    };
    let kinds: Vec<&str> = kinds.iter().map(|p| p.slug()).collect();
    let mut members = vec![
        ("a", saying(length(), "Long half axis of an ellipse.")),
        ("apex", three(length(), "The apex of the cone.")),
        ("b", saying(length(), "Short half axis of an ellipse.")),
        ("c", three(length(), "The point, or the centre.")),
        ("d", three(ratio(), &direction)),
        ("half_angle", saying(angle(), "The angle between the axis and the surface of the cone.")),
        ("kind", choices(&kinds, "The kind of feature. It decides which other members are there.")),
        ("length", saying(length(), long)),
        ("n", three(ratio(), &format!("Unit normal. {sign}"))),
        ("p", three(length(), place)),
        ("r", saying(length(), "Radius.")),
        ("width", saying(length(), short)),
    ];
    members.retain(|(key, _)| has(key));
    object(&["kind"], members)
}

fn result_schema() -> CValue {
    let feature = feature_schema(&MADE);
    let diagnostics =
        MEASURED.iter().map(|(k, is_angle, d)| (*k, saying(if *is_angle { angle() } else { length() }, d))).collect();
    let input = object(
        &["digest", "element", "role"],
        vec![
            ("digest", digest("The digest of the value that was used.")),
            ("element", id("The feature.")),
            crate::defs::input_optimum(),
            ("role", described("string", "What it was to the algorithm.")),
        ],
    );
    let measured = "What was measured on the features as they were given. Only what this algorithm measures is there.";
    let mut members = vec![
        ("algorithm", described("string", "The algorithm ID.")),
        ("diagnostics", saying(object(&[], diagnostics), measured)),
        ("digest", digest("The digest of the stored value, parameters included.")),
        ("element", id("The new feature's ID.")),
        ("feature", feature),
        (
            "inputs",
            obj([
                ("type", text("array")),
                ("items", input),
                ("description", text("The features in the order in which the algorithm took them.")),
            ]),
        ),
        ("output_digest", digest("The digest of the exact result of the kernel.")),
        ("reversed", described("boolean", "Whether the stored direction points away from `toward`, so that the algorithm got the other sign of `distance` or the other `branch`, or the distance of a projection was given the other sign.")),
        ("swapped", described("boolean", "Whether that is the other order than in the call.")),
    ];
    let required: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
    members.push(fid_fit_cmd::proof::warnings_schema());
    object(&required, members)
}

fn def(op: Op, row: &CommandRow) -> Result<CommandDef, DefError> {
    let (title, description) = words(op);
    let algorithms: Vec<String> = row.algorithms().iter().map(ToString::to_string).collect();
    let algorithms: Vec<&str> = algorithms.iter().map(String::as_str).collect();
    CommandDef::from_value(obj([
        ("id", text(row.command().name())),
        ("major", CValue::Num(f64::from(row.command().major()))),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params_schema(op)),
        ("result_schema", result_schema()),
        ("side_effect", text(row.side_effect().as_str())),
        ("mcp_projection", text("exposed")),
        ("determinism", text(row.determinism().as_str())),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[op.command()])),
        ("algorithms", strs(&algorithms)),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

/// The definitions of the six operations, in the order of [`Op::ALL`], of the relationships, of the fit
/// through centres, of the builds, of the two on nominal geometry, and of the inference.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let rows = command_rows().map_err(|e| DefError::BadAlgorithm(format!("{e:?}")))?;
    let operations = Op::ALL.into_iter().zip(&rows).map(|(op, row)| def(op, row));
    let others = [crate::relate::command_def(), crate::centres::command_def()];
    operations
        .chain(others)
        .chain(crate::build::command_defs()?.into_iter().map(Ok))
        .chain(crate::nominal::command_defs()?.into_iter().map(Ok))
        .chain([crate::infer::command_def()])
        .collect()
}
