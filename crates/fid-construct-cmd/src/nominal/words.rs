//! The registry definitions of the two commands. The command IDs, the algorithms and the classes come
//! from the data rows of the kernel (`fid_construct::nominal::command_rows`).

use std::f64::consts::PI;

use fid_canon::CValue;
use fid_construct::deriv_spt::{MAX_QUERIES, TOPO_TOL_M};
use fid_fit_cmd::defs::{described, digest, id, length, limited, object, ratio, saying, strs, three};
use fid_fit_cmd::{obj, text};
use fid_registry::{CommandDef, DefError};

use super::What;
use crate::defs::{angle, choices, name_schema};

const LIFECYCLE_SINCE: &str = "2026-12-22";

fn array(items: CValue, d: &str) -> CValue {
    obj([("type", text("array")), ("items", items), ("description", text(d))])
}

fn queries(items: CValue, d: &str) -> CValue {
    match array(items, d) {
        CValue::Obj(mut o) => {
            o.insert("minItems".to_string(), CValue::Num(1.0));
            o.insert("maxItems".to_string(), CValue::Num(MAX_QUERIES as f64));
            CValue::Obj(o)
        }
        other => other,
    }
}

fn above_0(schema: CValue) -> CValue {
    match schema {
        CValue::Obj(mut o) => {
            o.insert("exclusiveMinimum".to_string(), CValue::Num(0.0));
            CValue::Obj(o)
        }
        other => other,
    }
}

/// A label of the CAD file, which is the text of whoever made it, or a UUID.
fn entity(d: &str) -> CValue {
    obj([("type", text("string")), ("x-untrusted", CValue::Bool(true)), ("description", text(d))])
}

fn named(d: &str) -> CValue {
    let label = obj([
        ("type", text("string")),
        ("x-untrusted", CValue::Bool(true)),
        ("description", text("Its label in the CAD file.")),
    ]);
    saying(object(&[], vec![("label", label), ("uuid", id("Its UUID, where the file has no label."))]), d)
}

fn or_null(schema: CValue) -> CValue {
    match schema {
        CValue::Obj(mut o) => {
            if let Some(ty) = o.remove("type") {
                o.insert("type".to_string(), CValue::Arr(vec![ty, text("null")]));
            }
            CValue::Obj(o)
        }
        other => other,
    }
}

fn pair(items: CValue, d: &str) -> CValue {
    obj([
        ("type", text("array")),
        ("items", items),
        ("minItems", CValue::Num(2.0)),
        ("maxItems", CValue::Num(2.0)),
        ("description", text(d)),
    ])
}

fn params_schema(what: What) -> CValue {
    let variants: Vec<&str> = what.variants().iter().map(|v| v.name).collect();
    let mut members = vec![
        ("id", id("Imported ID of the new element, kept unchanged; omit it to get a new UUIDv7.")),
        ("name", name_schema()),
        ("parent", id("Parent group UUID; the root group if omitted.")),
    ];
    let face = "Label or UUID of the face.";
    match what {
        What::Points => members.extend([
            ("nominal", id("The element with the nominal geometry: a CAD body, or a mesh for the variant mesh.")),
            ("variant", choices(&variants, "uv: the points of a face at given surface parameters. project: the feet of the perpendiculars from locations onto a face or a whole body. mesh: the closest points of a mesh.")),
            ("face", entity(&format!("{face} Needed for uv; without it project takes the whole body."))),
            ("uv", queries(pair(ratio(), "One pair (u, v). For a plane they are metres along its axes, for a cylinder an angle in radians and metres, for a sphere and a torus two angles in radians, for a NURBS face its own parameters."), "The parameter pairs; only for uv.")),
            ("locations", queries(three(limited(length()), "One location in the coordinates of the nominal geometry."), "The locations; only for project and mesh. A plain number is in metres.")),
            ("max_distance", saying(length(), "The largest distance at which a point counts; without it, any. Not negative. Not for uv.")),
            ("topo_tol", saying(above_0(length()), &format!("The band around the boundary of a face within which a point still belongs to it; {TOPO_TOL_M:e} m if omitted. Not for mesh."))),
        ]),
        What::Edges => members.extend([
            ("nominal", id("The element with the nominal geometry: a CAD body, or a mesh for the variant mesh_edges.")),
            ("variant", choices(&variants, "brep_edge: one edge of a CAD body. face_loops: the boundary loops of a face. mesh_edges: the rim of a mesh and the edges at which it bends.")),
            ("edge", entity("Label or UUID of the edge; only for brep_edge.")),
            ("face", entity(&format!("{face} Only for face_loops."))),
            ("chord_tol", saying(above_0(length()), "The largest distance between the exact curve and the polyline. Needed for brep_edge and face_loops, and not for mesh_edges.")),
            ("dihedral_min", match saying(above_0(angle()), "The smallest angle between the normals of two neighbouring triangles at which their edge counts, at most half a turn. Needed for mesh_edges, and only there.") {
                CValue::Obj(mut o) => {
                    o.insert("maximum".to_string(), CValue::Num(PI));
                    CValue::Obj(o)
                }
                other => other,
            }),
        ]),
    }
    object(&["name", "nominal", "variant"], members)
}

fn result_schema(what: What) -> CValue {
    let input = object(
        &["digest", "element", "role"],
        vec![
            ("digest", digest("The digest of the geometry that was used.")),
            ("element", id("The element with the nominal geometry.")),
            ("role", described("string", "`nominal`.")),
        ],
    );
    let mut members = vec![
        ("algorithm", described("string", "The algorithm ID.")),
        ("digest", digest("The digest of the stored value, parameters included.")),
        ("element", id("The new element's ID.")),
        ("frame", or_null(id("The frame in whose coordinates the nominal geometry, the locations and the result are; null for those of the project."))),
        ("inputs", array(input, "The nominal geometry.")),
        ("output_digest", digest("The digest of the exact result of the kernel.")),
    ];
    match what {
        What::Points => {
            let point = object(
                &[],
                vec![
                    ("c", three(length(), "The point.")),
                    ("detail", or_null(described("string", "For not_computed, the step that failed."))),
                    ("face", or_null(named("The face; null for a mesh."))),
                    ("n", three(ratio(), "The outward unit normal.")),
                    ("reason", choices(&["no_normal", "no_projection", "not_computed", "not_unique", "outside_trim"], "Why this query has no point. outside_trim: the parameters or the foot of the perpendicular are outside the face, in a hole or past its rim. no_projection: nothing within max_distance. not_unique: several points are equally close. no_normal: the surface has no normal there, as on a sharp edge. not_computed: the computation did not succeed.")),
                    ("triangle", or_null(described("integer", "The triangle; null for a face."))),
                    ("uv", or_null(pair(ratio(), "The surface parameters; null for a mesh."))),
                ],
            );
            members.extend([
                ("points", array(point, "One entry for each query, in their order: a point with c and n, or a reason. Two equally close points within one NURBS face or on a mesh are not looked for.")),
                ("undefined", described("integer", "How many queries have no point.")),
            ]);
        }
        What::Edges => {
            let source = object(
                &["kind"],
                vec![
                    ("curve", choices(&["circle", "ellipse", "line", "nurbs"], "The kind of the exact curve.")),
                    ("edge", named("The edge.")),
                    ("edges", array(named("An edge."), "The edges of the loop in the order of the polyline.")),
                    ("kind", choices(&["boundary", "edge", "feature", "loop", "non_manifold"], "What it was made from: an edge or a loop of a CAD body; mesh edges of one triangle (boundary), of two that meet at dihedral_min or more (feature), or of more than two (non_manifold).")),
                    ("loop", named("The loop.")),
                    ("outer", described("boolean", "Whether the body marks it as the outer loop.")),
                    ("params", array(ratio(), "The parameter of each point on the exact curve.")),
                    ("range", pair(ratio(), "The parameter range of the edge.")),
                    ("vertices", array(described("integer", "A vertex of the mesh."), "The vertex of each point.")),
                ],
            );
            let curve = object(
                &["chord_error", "closed", "left_checked", "points", "source"],
                vec![
                    ("chord_error", saying(length(), "No point of the exact curve is farther than this from the polyline; 0 for a mesh.")),
                    ("closed", described("boolean", "Whether the last point is joined to the first, which is not repeated.")),
                    ("left_checked", described("boolean", "Whether it was measured that the face lies on the left of the loop. If false, the direction is the stored one: on a cylinder, a cone, a sphere and the like it is always false.")),
                    ("points", array(three(length(), "A point."), "The polyline.")),
                    ("source", source),
                ],
            );
            members.extend([
                ("curves", array(curve, "The curves: the outer loop first, then the others by their IDs; for a mesh boundary, feature and non_manifold, each by its smallest edge.")),
                ("undecided", described("integer", "Mesh edges beside a triangle without area, whose angle is not known and which are not in the list.")),
            ]);
        }
    }
    let required: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
    object(&required, members)
}

/// The definitions of `construct.sample_surface_points@1` and `construct.extract_edge@1`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let rows = fid_construct::nominal::command_rows().map_err(|e| DefError::BadAlgorithm(e.to_string()))?;
    let words = [
        (r#"{"locations":[[0.01,0.02,0.005]],"max_distance":{"unit":"mm","value":"1"},"name":"Nominal points","nominal":"CAD_ID","variant":"project"}"#, "Nominal surface points", "Makes points of a nominal surface with their outward normals, from surface parameters or as the feet of perpendiculars from given locations. A query without such a point says why."),
        (r#"{"chord_tol":{"unit":"mm","value":"0.001"},"edge":"EDGE_ID","name":"Rim","nominal":"CAD_ID","variant":"brep_edge"}"#, "Nominal edges", "Takes an edge, the boundary loops of a face, or the rim and the sharp edges of a mesh from nominal geometry, as polylines within a proven distance of the exact curves."),
    ];
    What::ALL
        .into_iter()
        .zip(&rows)
        .zip(words)
        .map(|((what, row), (example, title, description))| {
            let algorithms: Vec<String> = row.algorithms().iter().map(ToString::to_string).collect();
            let algorithms: Vec<&str> = algorithms.iter().map(String::as_str).collect();
            CommandDef::from_value(obj([
                ("id", text(row.command().name())),
                ("major", CValue::Num(f64::from(row.command().major()))),
                ("title", text(title)),
                ("description", text(description)),
                ("params_schema", params_schema(what)),
                ("result_schema", result_schema(what)),
                ("side_effect", text(row.side_effect().as_str())),
                ("mcp_projection", text("exposed")),
                ("determinism", text(row.determinism().as_str())),
                ("idempotency", text("none")),
                ("fs_effect", text("none")),
                ("undo", text("head_move")),
                ("preconditions", CValue::Arr(Vec::new())),
                ("effects", strs(&[what.event()])),
                ("algorithms", strs(&algorithms)),
                ("exposure", strs(&["cli", "mcp"])),
                ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
                ("human_only", CValue::Bool(false)),
                ("network", text("none")),
                ("web", text("available")),
                ("cli_bare", CValue::Bool(false)),
            ]))?
            .with_example(example)
        })
        .collect()
}
