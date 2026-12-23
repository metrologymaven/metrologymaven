//! What each parameter of the scan commands means, for the help of the program and for agents. A text for
//! one command goes before the common one.
use super::*;

/// `name` or `command name`, and the text.
const TEXTS: &[(&str, &str)] = &[
    (
        "accept_not_converged",
        "Keeps a registration that had not settled. Places on it are not decided. Default: false.",
    ),
    ("actual", "The scan to compare, a cloud or a mesh."),
    ("actual_selection", "A selection of points of the scan; only these are compared."),
    ("alignment", "The alignment that places the scan on the nominal."),
    ("cloud.register_pair alignment", "An alignment to start from, instead of a rotation and a translation."),
    ("allow_partial", "Keeps what was mended when some defects are left. Default: false, which is then an error."),
    ("at", "The place x, y, z of the label in the frame of the scan."),
    ("axis", "With propagate, the side where the first normal points outwards. Default: z."),
    ("bands", "The limits between the bands, rising, for example -0.1mm,0.1mm."),
    ("boundary_edge", "The hole, by one of its edges, instead of its number."),
    ("by", "What makes the parts: a selection, the scans the points came from, or cells of a grid."),
    ("cell", "With grid, the edge length of a cell."),
    ("chordal_tolerance", "How far the drawn section of the CAD may be from the exact one. Default: 0.001 mm."),
    ("cloud", "The point cloud."),
    ("mesh.polygonize_scans cloud", "One cloud merged from registered scans, instead of the scans."),
    ("clouds", "The point clouds, in their order."),
    ("corridor", "With ray, how far beside the ray a point of the other side may be; needed for a cloud."),
    ("count", "How many of each sign."),
    ("definition", "The planes, as kind:key=value,... for example single:z=10mm or parallel:x0=0mm,step=5mm,count=10."),
    ("degenerate_area", "A triangle with a smaller area counts as one without area. With its unit, such as 0.1um2; a number alone is in square metres. Default: 1e-18."),
    ("direction", "The direction x, y, z along which the line is projected onto the mesh."),
    ("mesh.select_visible direction", "With orthographic, the direction x, y, z in which the camera looks."),
    ("distance", "How far from the reference a triangle may be."),
    ("dof_locks", "Motions that are not allowed, separated by commas, from tx, ty, tz, rx, ry and rz."),
    ("edges", "The edges of the face, by their IDs, separated by commas."),
    ("epsilon", "What a ray meets nearer than this is the side it starts from. Default: 0.001 mm."),
    ("extremes", "The result of compare extreme-search."),
    ("eye", "With perspective, the place x, y, z of the camera."),
    ("face", "The CAD face, by its ID."),
    ("faces", "A selection of faces of the reference; only these count."),
    ("field", "The comparison or thickness to read."),
    ("fit", "What to fit: a circle or a line."),
    ("fix_self_intersections", "Mends triangles that cut each other. Default: true."),
    ("fix_topology", "Mends triangles that are joined wrongly. Default: true."),
    ("fixed", "The scan that stays where it is."),
    ("fixed_scan", "The scan that stays where it is, counted from 0. Default: 0."),
    ("fraction", "The share of the points to keep, 0 to 1, instead of a number of points."),
    ("gauge", "Whether one scan stays where it is, or the middle of all. Default: fixed_scan."),
    ("half_extents", "Half the edge lengths of a turned box, with its rotation and translation."),
    ("iterations", "How often the mesh is smoothed. Default: 10."),
    ("k", "How many nearest neighbours of a point are looked at."),
    ("lambda", "The step that smooths. Default: 0.5."),
    ("loop_id", "The hole, by its number, counted from 0."),
    ("max", "The largest value."),
    ("mesh.clip_box max", "The corner of the box with the largest x, y and z."),
    ("mesh.select_curvature max", "The largest mean curvature in 1/m."),
    ("max_angle", "The largest angle between the two surfaces at a point; a point beyond it has no value."),
    ("compare.thickness_wall max_angle", "The largest angle between the two sides of the wall. Default: 0.35 rad."),
    ("compare.section_compare max_angle", "The largest angle between the two sections at a place. Default: 0.5 rad."),
    ("max_corr_distance", "How far apart two points may be and still count as the same place."),
    ("max_deviation", "The most that a vertex may be moved away from the surface."),
    (
        "mesh.polygonize_cloud max_deviation",
        "The most that a vertex may be from its nearest point. Default: half the resolution.",
    ),
    (
        "mesh.polygonize_scans max_deviation",
        "The most that a vertex may be from its nearest point. Default: half the resolution.",
    ),
    ("max_dihedral", "The largest angle between two neighbouring triangles of the patch."),
    ("max_displacement", "The most that a vertex may be moved."),
    ("max_distance", "How far the other surface may be from a point; a point beyond it has no value."),
    ("max_edge", "The longest edge that may be left."),
    ("max_edge_length", "With curvature, the longest edge of the triangles that fill a hole."),
    ("max_gap", "Holes in the points up to this width are closed."),
    ("max_invalid_normal_fraction", "The share of points that may lack a normal, 0 to 1. Default: 0.05."),
    ("max_iterations", "After how many steps it gives up."),
    ("max_locations", "How many places of each kind of defect are listed."),
    ("max_perimeter", "Holes with a longer edge stay open."),
    ("max_samples", "How many points of a scan are used at most. Default: 200000."),
    ("max_samples_per_edge", "How many points of each pair of scans are used at most. Default: 20000."),
    ("max_spacing", "The distance between points where the surface is flat."),
    ("max_thickness", "Thicker walls have no value."),
    ("memory_budget_bytes", "The memory that may be used, in bytes."),
    ("mesh", "The mesh."),
    ("meshes", "The meshes, in their order."),
    ("method", "How it is measured: along the normal of the nominal, or to the nearest place."),
    ("cloud.remove_outliers method", "statistical compares distances to neighbours, radius counts neighbours."),
    ("compare.edge_trim method", "How the edge is found. Default: the one that fits a cloud or a mesh."),
    (
        "compare.thickness_wall method",
        "ray looks straight through the wall, sphere takes the largest ball that fits. Default: ray.",
    ),
    (
        "metric",
        "What is made small: the distance to the plane at the other point, or to that point. Default: point_to_plane.",
    ),
    ("min", "The smallest value."),
    ("mesh.clip_box min", "The corner of the box with the smallest x, y and z."),
    ("mesh.select_curvature min", "The smallest mean curvature in 1/m."),
    ("lower", "The smallest deviation that is within the limits, with its unit. Without it there is no lower limit."),
    ("min_area", "Pieces with less area are removed. With its unit, such as 2mm2; a number alone is in square metres."),
    ("min_count", "With radius, how many neighbours a point needs."),
    ("min_overlap", "The share of a scan that must overlap another, 0 to 1. Default: 0.1."),
    ("min_spacing", "The distance between points where the surface bends."),
    ("min_triangles", "Pieces with fewer triangles are removed."),
    ("min_valid_normal_fraction", "The share of the reference that must have a normal, 0 to 1. Default: 0.95."),
    ("mode", "keep leaves the selected triangles, remove takes them away."),
    (
        "cloud.orient_normals mode",
        "sensor_origin turns them to the scanner, propagate from neighbour to neighbour. Default: sensor_origin.",
    ),
    ("moving", "The scan that is moved."),
    ("mu", "The step that takes the shrinking back. Default: -0.53."),
    ("multiplier", "With statistical, how many standard deviations above the mean distance are allowed."),
    ("name", "The name of the group."),
    ("nominal", "The nominal, a CAD body or a mesh."),
    ("nominal_selection", "A selection of faces of the nominal; only these are compared with."),
    ("normal", "The direction x, y, z across the plane."),
    ("opposite_faces", "A selection of the CAD faces on the other side of the wall."),
    ("origin", "The position x, y, z of the scanner, if the file did not give it."),
    (
        "outward",
        "Turns the normals away from the position, for one inside the part, and not towards it. Default: false.",
    ),
    ("overlap_distance", "How far apart two scans may be and still show the same surface."),
    ("persistence", "How many steps in a row must bend for an edge."),
    ("point", "A place x, y, z on the plane."),
    ("polyline", "The closed line as x,y,z,x,y,z and so on."),
    ("projection", "The kind of camera."),
    ("radius", "How far around a point its neighbours are looked for."),
    ("rank_threshold", "Below this ratio the neighbours lie on a line and give no normal. Default: 1e-6."),
    ("reference", "The scan or part to compare with."),
    ("mesh.select_on_surface reference", "The reference, a CAD body or a mesh."),
    ("reference_direction", "The direction x/y/z that is drawn to the right in the section."),
    ("regions", "Selections of points; each gets a row of its own."),
    ("resolution", "The size of the cells, about the distance between the points."),
    ("rings", "How many rows of triangles around a cut are made anew. Default: 1."),
    ("rotation", "The rotation, as the nine numbers of its matrix, row by row."),
    ("rotation_tol", "It has settled when a step turns by less."),
    ("rule", "Which scan is better where two overlap: seen more squarely, from nearer, or with less noise."),
    ("scans", "The scans, in their order."),
    ("search", "How far from the nominal edge the measured one is looked for."),
    ("section", "The result of compare section-create with a scan and a nominal."),
    ("seed", "A number that fixes the choice: the same number chooses the same points."),
    ("seed_triangle", "The triangle to start from, by its number, counted from 0."),
    ("selection", "A selection; the rest stays as it is or is left out."),
    ("separation", "How far apart two of the same sign must be."),
    ("shape", "flat spans a hole straight, curvature follows the surface around it. Default: flat."),
    ("sharp_edges", "Keeps sharp edges. Default: true."),
    ("side", "The part to keep."),
    ("slab_half_width", "How far beside a station points are used."),
    ("slab_thickness", "The thickness of the slab around each plane; needed for a cloud."),
    ("slice", "A slice of compare section-slice-cloud."),
    ("smoothing", "Smooths the points before they are meshed. This changes measured shape. Default: false."),
    ("snap", "How far from the given place the measured point may be. Default: 1 mm."),
    ("source", "The scan, a cloud with normals or a mesh."),
    ("compare.point_add_label source", "The comparison, thickness or comparison point whose value is shown."),
    ("spacing", "The distance between two of them."),
    ("summary_only", "Leaves out the band of each single point. Default: true."),
    ("target", "How many points to keep."),
    ("target_triangles", "How many triangles may be left. By itself it does not limit how far the surface moves."),
    ("theta", "The angle that makes an edge."),
    ("thickness", "The thickness of the slab around each plane."),
    ("threshold", "How far a vertex must stand out to be pressed back."),
    ("translation", "The shift x, y, z."),
    ("translation_tol", "It has settled when a step moves by less."),
    ("upper", "The largest deviation that is within the limits, with its unit. Without it there is no upper limit."),
    ("weld_tolerance", "Vertices closer than this become one. Default: 0, only equal ones."),
];

fn text_of(command: &str, name: &str) -> Option<&'static str> {
    let own = format!("{command} {name}");
    [own.as_str(), name].iter().find_map(|k| TEXTS.iter().find(|(known, _)| known == k).map(|(_, t)| *t))
}

/// Gives every parameter of `command` its text, unless its schema has one.
pub(crate) fn describe(command: &str, schema: &mut CValue) {
    let CValue::Obj(root) = schema else { return };
    let Some(CValue::Obj(properties)) = root.get_mut("properties") else { return };
    for (name, property) in properties {
        if let (CValue::Obj(p), Some(t)) = (property, text_of(command, name)) {
            p.entry("description".into()).or_insert_with(|| text(t));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_parameter_has_a_text_and_every_text_a_parameter() {
        let mut used = std::collections::BTreeSet::new();
        for s in specs() {
            for (name, _) in s.fields {
                let name = name.trim_end_matches('?');
                assert!(text_of(s.id, name).is_some(), "{}: {name}", s.id);
                let own = format!("{} {name}", s.id);
                used.insert(if TEXTS.iter().any(|(k, _)| *k == own) { own } else { name.to_owned() });
            }
        }
        for (name, t) in TEXTS {
            assert!(used.contains(*name), "{name} is of no command");
            assert!(t.ends_with('.') && t.len() < 160, "{name}: {t}");
        }
    }
}
