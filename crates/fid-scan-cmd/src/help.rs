//! What the help of each command says beyond its title: what it does, defaults, what has to be given
//! together, and which command uses its result.
use super::Spec;
use fid_canon::CValue;

const HELP: &[(&str, &str)] = &[
    (
        "cloud.register_global",
        "Moves several overlapping scans onto each other at once and makes a new version of each. They need \
         normals (cloud estimate-normals) and have to lie near each other already. Defaults: the first scan \
         stays where it is (--fixed-scan 0), --overlap-distance and --max-corr-distance 5 mm, --min-overlap \
         0.1. fit says how well they fit: rms for each pair, and how far each scan was moved; registration is \
         the same as a record for programs.",
    ),
    (
        "cloud.register_pair",
        "Moves one scan onto another and makes a new version of it. Give a start with --alignment, or with \
         --rotation and --translation, when they do not lie near each other already. --dof-locks is a list such \
         as tz,rx,ry. pose_uncertainty_at_least is a lower bound: the real error of the pose is often several times \
         larger.",
    ),
    (
        "cloud.remove_outliers",
        "Makes a new cloud without points that stand alone. statistical needs --k and --multiplier, radius \
         needs --radius and --min-count. Later comparisons name the points that were removed.",
    ),
    ("cloud.subsample_grid", "Makes a new cloud with one measured point for each cube of the size --spacing."),
    ("cloud.subsample_count", "Makes a new cloud of --target measured points, spread evenly over the part."),
    (
        "cloud.subsample_random",
        "Makes a new cloud of measured points chosen at random. Give either --target, a number of points, or \
         --fraction. The same --seed chooses the same points.",
    ),
    (
        "cloud.subsample_curvature",
        "Makes a new cloud with points --min-spacing apart where the surface bends and --max-spacing apart where \
         it is flat. Default: --k 16 neighbours.",
    ),
    (
        "cloud.estimate_normals",
        "Makes a new cloud with a normal at each point, from its --k nearest neighbours or those within \
         --radius; give one of the two. The normals may point to either side: run cloud orient-normals next.",
    ),
    (
        "cloud.orient_normals",
        "Turns the normals of a cloud to the outside of the part. sensor_origin, the default, turns them to the \
         place of the scanner; --origin gives it if the file did not. propagate carries the side from neighbour \
         to neighbour, starting at the farthest point along --axis (default z). Each separate patch starts anew, so \
         an underside can come out turned: with --nominal, and the scan aligned, the nominal chooses the side of \
         each whole patch. nominal_vote says how many it turned and for how many it could not tell.",
    ),
    ("cloud.group_clouds", "Puts clouds under one name. The clouds stay as they are."),
    (
        "cloud.split_cloud",
        "Makes several clouds out of one. selection needs --selection, grid needs --cell, the edge length of a \
         cell; scan takes neither.",
    ),
    ("cloud.merge_clouds", "Makes one cloud of several. It does not move them; register them first."),
    (
        "compare.surface_cad",
        "Measures how far each point of a scan (--actual, a cloud or a mesh) is from the nominal (--nominal, a \
         CAD body or a mesh). Positive is outside the material. normal measures along the nominal normal, \
         shortest to the nearest place. Points further away than --max-distance, or whose normal differs by \
         more than --max-angle, get no value and are counted as no_match. Usual first values: --method normal \
         --max-distance 2mm --max-angle 45deg. The scan has to be aligned: without --alignment the active \
         alignment is used (align set-active). The element under outputs is the --field that compare \
         surface-bin, compare extreme-search and the --source that compare point-add-label take.",
    ),
    (
        "compare.surface_actual",
        "Measures how far each point of a scan (--actual) is from another scan (--reference), along the normals \
         of the reference. Defaults: no alignment, any angle, and at least 0.95 of the points of the \
         reference need a normal. With --method normal a point beyond the edge of the reference or over a hole in it \
         has no deviation. For a cloud that is told from how its points lie, so uneven ones, as in a line scan or in \
         several scans put into one, can leave out good points too; a mesh as the reference avoids that. The element under outputs is the --field for compare surface-bin and compare \
         extreme-search.",
    ),
    (
        "compare.surface_bin",
        "Sorts the values of a comparison or a thickness into bands and says which share of the surface is in \
         each. --bands are the limits between them, rising, for example --bands -0.1mm,0.1mm for below, within \
         and above. summary has a row for each band. --summary-only false adds bins, the band of every \
         single point, for up to a million points.",
    ),
    (
        "compare.set_limits",
        "Gives a comparison limits and counts its points above, below and within them. Give --lower, --upper or both, \
         each with its unit, for example --lower -0.1mm --upper 0.1mm; a value on a limit is within. Set again, \
         the new ones replace both. Points without a deviation are counted apart and are never within. The \
         deviations stay as they are, and nothing is decided about the part. compare surface-cad and \
         compare surface-actual take --lower and --upper too.",
    ),
    ("compare.remove_limits", "Takes the limits of a comparison away. The comparison stays as it is."),
    (
        "compare.show_limits",
        "Says which limits a comparison has and how many of its points lie above, below and within them and how many \
         have no deviation. It changes nothing.",
    ),
    (
        "compare.extreme_search",
        "Finds the --count largest positive and the --count largest negative values of a comparison, each at \
         least --separation from the others; of a thickness the thickest and the thinnest places. For the worst place of each side: --count 1 --separation 5mm. \
         Positions are in the frame of the scan. compare point-add-labels-extremes labels them; its \
         --extremes is the element under outputs.",
    ),
    (
        "compare.point_add_label",
        "Puts a label on a value. --source is a comparison or a thickness, --at x,y,z the place in the frame of \
         the scan; the label reads the measured point nearest to it, within --snap (default 1 mm), and has no \
         value when there is none.",
    ),
    (
        "compare.point_add_labels_extremes",
        "Puts a label on every place that compare extreme-search found. --extremes is the element it made.",
    ),
    (
        "compare.edge_trim",
        "Measures where the edge of a sheet or a hole is, compared with edges of a CAD face. --edges are the \
         IDs of edges of --face, separated by commas. It looks every --spacing, up to --search away. Without \
         --method it takes the one that fits a cloud or a mesh.",
    ),
    (
        "compare.section_create",
        "Cuts a scan, a nominal or both with planes. --definition is <kind>:<key>=<value>,... For example \
         single:z=10mm for one plane across z, parallel:x0=0mm,step=5mm,count=10 for ten, \
         radial:point=0/0/0,axis=0/0/1,ref=1/0/0,step=30deg,count=6 around an axis, or \
         face:element=<CAD body>,id=<face>. It is in the frame of the nominal. Give --actual, --nominal or both, \
         --alignment when the scan is aligned to the nominal, and --slab-thickness when the scan is a cloud. \
         compare section-compare takes the element under outputs as --section.",
    ),
    (
        "compare.section_compare",
        "Measures the scan against the nominal along a section that has both, every --spacing. Points further \
         than --max-distance have no value. Default: --max-angle 0.5 rad.",
    ),
    (
        "compare.section_slice_cloud",
        "Takes the points of a cloud that lie within a slab of --thickness around each plane. --definition is \
         written as for compare section-create, for example single:z=10mm. compare section-fit-slice takes an \
         element under outputs as --slice.",
    ),
    ("compare.section_fit_slice", "Fits a circle or a line to a slice of compare section-slice-cloud."),
    (
        "compare.thickness_wall",
        "Measures the wall at each point of a closed scan (--source, a cloud with normals or a mesh). ray, the \
         default, looks straight through the wall; sphere takes the largest ball that fits. Walls thicker than \
         --max-thickness have no value. Defaults: --max-angle 0.35 rad between the two sides; only ray takes \
         --max-angle and --corridor, which it needs for a cloud. The element under outputs is the --field of compare thickness-stats.",
    ),
    (
        "compare.thickness_material",
        "Measures the thickness of a part that was scanned from one side, from the scan (--source) to the \
         opposite side in the CAD. --opposite-faces is a selection of those CAD faces. The default method is \
         normal.",
    ),
    (
        "compare.thickness_stats",
        "Says how much of a thickness is below --min, within, and above --max, and the thinnest and thickest \
         value; with --regions, a list of selections, for each of them too.",
    ),
    (
        "mesh.check_defects",
        "Looks for triangles that cut each other, that have no area or that hang together wrongly, and lists \
         where. It changes nothing; mesh repair mends them.",
    ),
    (
        "mesh.repair",
        "Makes a mended version of a mesh. By default it mends both the topology and triangles that cut each \
         other, and stops with an error if some are left; --allow-partial true keeps what was mended.",
    ),
    ("mesh.close", "Fills every hole of a mesh so that it encloses a volume. The filled places are marked and have no measured value."),
    (
        "mesh.fill_holes",
        "Fills every hole whose edge is shorter than --max-perimeter. flat, the default, spans it straight; \
         curvature follows the surface around it. The filled places are marked and have no measured value.",
    ),
    (
        "mesh.fill_hole",
        "Fills one hole, named by --loop-id or by --boundary-edge; give one of the two. flat, the default, spans \
         it straight; curvature follows the surface around it. The filled place is marked and has no measured \
         value.",
    ),
    ("mesh.invert_normals", "Turns the outside of a mesh, or of selected triangles, to the inside."),
    (
        "mesh.smooth",
        "Smooths a mesh; no vertex moves further than --max-displacement. Defaults: --iterations 10, --lambda \
         0.5, --mu -0.53. It changes measured shape, and later comparisons say so.",
    ),
    (
        "mesh.remove_spikes",
        "Presses single vertices that stick out onto the surface around them. It changes measured shape, and \
         later comparisons say so.",
    ),
    (
        "mesh.remove_noise",
        "Removes small loose pieces of a mesh: those with fewer triangles than --min-triangles or less area \
         than --min-area. Give at least one of the two.",
    ),
    (
        "mesh.thin",
        "Makes a mesh with fewer triangles. --max-deviation keeps every vertex within that distance; \
         --target-triangles says how many may be left and by itself does not limit the change. Give at least one of the two. \
         max_surface_distance says how far the surface may have moved, and later comparisons take it into \
         account.",
    ),
    ("mesh.refine", "Splits triangles until no edge is longer than --max-edge. The surface stays where it is."),
    (
        "mesh.cut_plane",
        "Cuts a mesh along the plane through --point across --normal and keeps the positive side (where the \
         normal points), the negative side, or both.",
    ),
    ("mesh.clip_halfspace", "Keeps the part of a mesh behind the plane through --point across --normal."),
    (
        "mesh.clip_box",
        "Keeps the part of a mesh inside a box: from --min to --max along the axes, or a turned box given by \
         --half-extents with --rotation and --translation.",
    ),
    (
        "mesh.cut_curve",
        "Cuts a mesh along a closed line. --polyline is x,y,z,x,y,z,... and is projected onto the mesh along \
         --direction.",
    ),
    ("mesh.cut_selection", "Keeps or removes selected triangles and reports the edge that this makes."),
    (
        "mesh.merge_meshes",
        "Makes one mesh of several. Vertices closer than --weld-tolerance become one (default 0: only equal \
         ones).",
    ),
    (
        "mesh.polygonize_cloud",
        "Makes a mesh from a cloud with normals. --resolution is the size of its cells, about the distance \
         between the points; holes up to --max-gap are closed. By default sharp edges are kept, nothing is \
         smoothed, and it fails when a point is further than half of --resolution from the mesh.",
    ),
    (
        "mesh.polygonize_scans",
        "Makes one mesh from scans that were registered with cloud register-global: --scans, or --cloud for \
         one that was merged from them. Where scans overlap within --overlap-distance the better one is taken. \
         --resolution is the size of the cells, holes up to --max-gap are closed.",
    ),
    ("mesh.select_patch", "Selects the triangles around --seed-triangle up to edges that bend more than --max-dihedral."),
    (
        "mesh.select_curvature",
        "Selects the triangles whose mean curvature is from --min to --max, in 1/m: a ball of radius 10 mm has \
         100.",
    ),
    (
        "mesh.select_on_surface",
        "Selects the triangles within --distance of a reference, a CAD body or a mesh. --faces is a selection of \
         its faces.",
    ),
    (
        "mesh.select_visible",
        "Of the selected triangles keeps those that a camera sees. perspective needs --eye, the place of the \
         camera; orthographic needs --direction, the way it looks.",
    ),
    ("mesh.delete_selection", "Makes a mesh without the selected triangles."),
    ("mesh.isolate_selection", "Makes a mesh of the selected triangles alone."),
];

/// A first call of each command, as the parameters of the registry. The words in capitals stand for IDs.
const EXAMPLES: &[(&str, &str)] = &[
    ("cloud.group_clouds", r#"{"clouds":["CLOUD_ID","OTHER_CLOUD_ID"],"name":"Housing"}"#),
    ("cloud.merge_clouds", r#"{"clouds":["CLOUD_ID","OTHER_CLOUD_ID"]}"#),
    ("cloud.register_pair", r#"{"fixed":"CLOUD_ID","moving":"OTHER_CLOUD_ID"}"#),
    ("cloud.split_cloud", r#"{"by":"grid","cell":{"unit":"mm","value":"50"},"cloud":"CLOUD_ID"}"#),
    (
        "compare.edge_trim",
        r#"{"actual":"SCAN_ID","edges":"EDGE_ID","face":"FACE_ID","nominal":"CAD_ID","search":{"unit":"mm","value":"2"},"spacing":{"unit":"mm","value":"5"}}"#,
    ),
    (
        "compare.set_limits",
        r#"{"field":"COMPARISON_ID","lower":{"unit":"mm","value":"-0.1"},"upper":{"unit":"mm","value":"0.1"}}"#,
    ),
    ("compare.remove_limits", r#"{"field":"COMPARISON_ID"}"#),
    ("compare.show_limits", r#"{"field":"COMPARISON_ID"}"#),
    ("compare.extreme_search", r#"{"count":1,"field":"COMPARISON_ID","separation":{"unit":"mm","value":"5"}}"#),
    (
        "compare.point_add_label",
        r#"{"at":[{"unit":"mm","value":"10"},{"unit":"mm","value":"20"},{"unit":"mm","value":"0"}],"source":"COMPARISON_ID"}"#,
    ),
    ("compare.point_add_labels_extremes", r#"{"extremes":"EXTREMES_ID"}"#),
    (
        "compare.section_compare",
        r#"{"max_distance":{"unit":"mm","value":"2"},"section":"SECTION_ID","spacing":{"unit":"mm","value":"1"}}"#,
    ),
    ("compare.section_create", r#"{"actual":"MESH_ID","definition":"single:z=10mm","nominal":"CAD_ID"}"#),
    ("compare.section_fit_slice", r#"{"fit":"fit.ls_circle2","slice":"SLICE_ID"}"#),
    (
        "compare.section_slice_cloud",
        r#"{"cloud":"CLOUD_ID","definition":"single:z=10mm","thickness":{"unit":"mm","value":"0.5"}}"#,
    ),
    (
        "compare.thickness_material",
        r#"{"alignment":"ALIGNMENT_ID","max_thickness":{"unit":"mm","value":"5"},"opposite_faces":"SELECTION_ID","source":"MESH_ID"}"#,
    ),
    (
        "compare.thickness_stats",
        r#"{"field":"THICKNESS_ID","max":{"unit":"mm","value":"2.2"},"min":{"unit":"mm","value":"1.8"}}"#,
    ),
    ("compare.thickness_wall", r#"{"max_thickness":{"unit":"mm","value":"5"},"source":"MESH_ID"}"#),
    ("mesh.check_defects", r#"{"mesh":"MESH_ID"}"#),
    (
        "mesh.clip_box",
        r#"{"max":[{"unit":"mm","value":"50"},{"unit":"mm","value":"50"},{"unit":"mm","value":"20"}],"mesh":"MESH_ID","min":[{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"0"}]}"#,
    ),
    (
        "mesh.clip_halfspace",
        r#"{"mesh":"MESH_ID","normal":[0,0,1],"point":[{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"10"}]}"#,
    ),
    ("mesh.close", r#"{"mesh":"MESH_ID"}"#),
    (
        "mesh.cut_curve",
        r#"{"direction":[0,0,-1],"mesh":"MESH_ID","polyline":[{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"20"},{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"20"},{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"0"}],"side":"inside"}"#,
    ),
    (
        "mesh.cut_plane",
        r#"{"mesh":"MESH_ID","normal":[0,0,1],"point":[{"unit":"mm","value":"0"},{"unit":"mm","value":"0"},{"unit":"mm","value":"10"}],"side":"positive"}"#,
    ),
    ("mesh.cut_selection", r#"{"mesh":"MESH_ID","mode":"remove","selection":"SELECTION_ID"}"#),
    ("mesh.delete_selection", r#"{"mesh":"MESH_ID","selection":"SELECTION_ID"}"#),
    ("mesh.invert_normals", r#"{"mesh":"MESH_ID"}"#),
    ("mesh.isolate_selection", r#"{"mesh":"MESH_ID","selection":"SELECTION_ID"}"#),
    ("mesh.merge_meshes", r#"{"meshes":["MESH_ID","OTHER_MESH_ID"]}"#),
    (
        "mesh.polygonize_scans",
        r#"{"max_gap":{"unit":"mm","value":"2"},"overlap_distance":{"unit":"mm","value":"0.5"},"resolution":{"unit":"mm","value":"0.5"},"rule":"incidence_angle","scans":["CLOUD_ID","OTHER_CLOUD_ID"]}"#,
    ),
    ("mesh.refine", r#"{"max_edge":{"unit":"mm","value":"1"},"mesh":"MESH_ID"}"#),
    ("mesh.repair", r#"{"mesh":"MESH_ID"}"#),
    ("mesh.select_curvature", r#"{"max":"110","mesh":"MESH_ID","min":"90"}"#),
    ("mesh.select_on_surface", r#"{"distance":{"unit":"mm","value":"0.5"},"mesh":"MESH_ID","reference":"CAD_ID"}"#),
    ("mesh.select_patch", r#"{"max_dihedral":{"unit":"deg","value":"20"},"mesh":"MESH_ID","seed_triangle":0}"#),
    (
        "mesh.select_visible",
        r#"{"direction":[0,0,-1],"mesh":"MESH_ID","projection":"orthographic","selection":"SELECTION_ID"}"#,
    ),
    ("mesh.thin", r#"{"max_deviation":{"unit":"mm","value":"0.01"},"mesh":"MESH_ID"}"#),
];

/// The example of a command, if it has one.
pub(crate) fn example(spec: &Spec) -> Option<CValue> {
    let (_, text) = EXAMPLES.iter().find(|(id, _)| *id == spec.id)?;
    fid_canon::parse(text.as_bytes()).ok()
}

/// The help of a command.
pub(crate) fn help(spec: &Spec) -> &'static str {
    HELP.iter().find(|(id, _)| *id == spec.id).map_or(spec.title, |(_, h)| h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every example can be read and is of a command.
    #[test]
    fn every_example_is_of_a_command() {
        let shown = crate::specs().filter(|s| example(s).is_some()).count();
        assert_eq!(shown, EXAMPLES.len());
    }

    /// Every command has a text, every text a command, and every flag it names is one of a command.
    #[test]
    fn every_command_says_how_it_is_used() {
        let specs: Vec<&Spec> = crate::specs().collect();
        for spec in &specs {
            assert!(HELP.iter().any(|(id, _)| *id == spec.id), "{}", spec.id);
        }
        let known = |flag: &str| {
            let name = flag.replace('-', "_");
            specs.iter().any(|s| s.fields.iter().any(|(k, _)| k.trim_end_matches('?') == name))
        };
        for (id, words) in HELP {
            let Some(spec) = specs.iter().find(|s| s.id == *id) else {
                assert!(id.is_empty(), "no command {id}");
                continue;
            };
            for flag in words.split_whitespace().filter_map(|w| w.trim_start_matches('(').strip_prefix("--")) {
                let flag = flag.trim_end_matches([',', '.', ';', ':', ')']);
                assert!(known(flag), "{id}: {flag}");
            }
            // Every other command it names exists.
            for (group, rest) in ["align", "cloud", "compare", "mesh"].iter().flat_map(|g| {
                words.match_indices(&format!("{g} ")).map(move |(i, m)| (g, &words[i + m.len()..])).collect::<Vec<_>>()
            }) {
                let verb: String = rest.chars().take_while(|c| c.is_ascii_lowercase() || *c == '-').collect();
                if verb.contains('-') && *group != "align" {
                    let name = format!("{group}.{}", verb.replace('-', "_"));
                    assert!(specs.iter().any(|s| s.id == name), "{id}: {name}");
                }
            }
            assert!(help(spec) == *words && words.len() < 1400, "{id}");
        }
    }
}
