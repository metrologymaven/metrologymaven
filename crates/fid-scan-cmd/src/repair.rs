//! Checking, repairing and closing a mesh (spec nodes `SCAN.MESHOP.REPAIR.DETECT` and `RCMD`, and
//! `SCAN.MESHOP.HOLES.CLOSE`).
use super::*;
use fid_scan_mesh::{
    defects::{detect_defects_asking, DefectOptions, DefectReport},
    holes::flat::Shape,
    repair::{
        close::{close, CloseError},
        command::{repair, RepairOptions},
        TopoStats,
    },
};

pub const SPECS: &[Spec] = &[
    Spec {
        id: "mesh.check_defects",
        title: "Find intersecting, non-manifold and degenerate triangles",
        fields: &[("mesh", "id"), ("max_locations?", "integer"), ("degenerate_area?", "string")],
    },
    Spec {
        id: "mesh.repair",
        title: "Repair the topology and self-intersections of a mesh",
        fields: &[
            ("mesh", "id"),
            ("fix_topology?", "boolean"),
            ("fix_self_intersections?", "boolean"),
            ("rings?", "integer"),
            ("allow_partial?", "boolean"),
            ("max_locations?", "integer"),
            ("degenerate_area?", "string"),
        ],
    },
    Spec {
        id: "mesh.close",
        title: "Close a mesh into a watertight body",
        fields: &[("mesh", "id"), ("shape?", "flat|curvature"), ("max_edge_length?", "number")],
    },
];

impl From<CloseError> for Error {
    fn from(e: CloseError) -> Self {
        let code = e.code();
        match e {
            CloseError::Op(e) => e.into(),
            CloseError::Obstructed { kind, loop_id, location: [x, y, z] } => {
                let at = loop_id.map_or(String::new(), |l| format!("loop {l}, "));
                Error::with(code, format!("{}: {at}at {x}, {y}, {z} m", kind.as_str()))
            }
        }
    }
}

fn topology(s: &TopoStats) -> CValue {
    let n = |v: u64| CValue::Num(v as f64);
    let seams = s.non_orientable.iter().map(|c| {
        obj([
            ("component", n(c.component)),
            ("seam_edges", n(c.edges.len() as u64)),
            ("location", sect::numbers(&c.location)),
        ])
    });
    obj([
        ("duplicates_removed", n(s.duplicates_removed)),
        ("degenerates_removed", n(s.degenerates_removed)),
        ("fins_removed", n(s.fins_removed)),
        ("vertices_split", n(s.vertices_split)),
        ("flipped", n(s.flipped)),
        ("inward", n(s.inward)),
        ("non_orientable", CValue::Arr(seams.collect())),
    ])
}

/// Every kind with its complete count and the locations kept.
fn defects(r: &DefectReport) -> CValue {
    let kinds = r.kinds().into_iter().map(|(name, found)| {
        let rows = found.locations.iter().map(|l| {
            obj([
                ("ids", CValue::Arr(l.ids.iter().map(|&i| CValue::Num(i as f64)).collect())),
                ("point", sect::numbers(&l.point)),
            ])
        });
        let value = obj([("count", CValue::Num(found.count as f64)), ("locations", CValue::Arr(rows.collect()))]);
        (name.to_string(), value)
    });
    CValue::Obj(kinds.collect())
}

/// The options of a call; an area is an exact decimal in square metres.
fn options(a: &Args) -> Result<DefectOptions> {
    let mut o = DefectOptions::default();
    if a.has("max_locations") {
        o.max_locations = a.size("max_locations")?;
    }
    if a.has("degenerate_area") {
        o.degenerate_area =
            a.string("degenerate_area")?.parse().map_err(|_| Error::new("scan.mesh.invalid_parameter"))?;
    }
    Ok(o)
}

pub(super) fn run(p: &Project, id: &str, a: &Args) -> Result<Pending> {
    let handle = a.id("mesh")?;
    let view = p.mesh(handle)?;
    if id == "mesh.check_defects" {
        let report = detect_defects_asking(view.mesh(), &options(a)?, &|| p.cancel.is_cancelled())?;
        return Ok(Pending { inputs: vec![], outputs: vec![], report: defects(&report), effect: None });
    }
    let input = view.verified(&view.digest())?;
    let (out, report) = if id == "mesh.repair" {
        let o = RepairOptions {
            fix_topology: !a.has("fix_topology") || a.flag("fix_topology"),
            fix_self_intersections: !a.has("fix_self_intersections") || a.flag("fix_self_intersections"),
            rings: if a.has("rings") { a.int("rings")? } else { 1 },
            allow_partial: a.flag("allow_partial"),
            detect: options(a)?,
        };
        let (out, r) = repair(input, &o)?;
        let rounds = r.self_intersections.rounds.iter().map(|r| {
            obj([
                ("rings", CValue::Num(r.rings as f64)),
                ("removed", CValue::Num(r.removed as f64)),
                ("created", CValue::Num(r.created as f64)),
            ])
        });
        let report = obj([
            ("before", defects(&r.before)),
            ("after", defects(&r.after)),
            ("topology", topology(&r.topology)),
            ("rounds", CValue::Arr(rounds.collect())),
        ]);
        (out, report)
    } else {
        let shape = if a.string("shape") == Ok("curvature") {
            Shape::Curvature { max_edge_length: a.num("max_edge_length").ok() }
        } else {
            Shape::Flat
        };
        let (out, holes, stats) = close(input, shape)?;
        let rows = holes.iter().map(mesh::hole_row).collect();
        let q = out.quality_after();
        let report = obj([
            ("holes", CValue::Arr(rows)),
            ("topology", topology(&stats)),
            ("boundary_edges", CValue::Num(q.boundary_edges as f64)),
            ("nonmanifold_edges", CValue::Num(q.nonmanifold_edges as f64)),
        ]);
        (out, report)
    };
    Ok(Pending { inputs: vec![handle], outputs: vec![Element::DerivedMesh(Box::new(out))], report, effect: None })
}
