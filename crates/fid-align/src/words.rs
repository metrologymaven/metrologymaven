//! What a refusal means and what to do next, in words. The codes are for programs; a person who gets one alone
//! does not know how to go on.

/// The sentence for `code`: what is wrong and what helps. `None` for a code whose detail says both already, and for
/// one that is about the inside of the program.
pub fn words(code: &str) -> Option<&'static str> {
    Some(match code {
        // What a call names.
        "not_found" => {
            "there is nothing with this ID that the parameter could mean. `fid align list-alignments` and \
             `fid align list-frames` show the IDs there are"
        }
        "element_not_found" | "element_missing" | "input_missing" => {
            "the project has no element with this ID or name, or it is of a kind that this parameter does not take. \
             `fid project list-elements` shows the elements and their kinds"
        }
        "frame_not_found" => "no named frame has this name. A frame is named here by its name and not by its ID; `fid align list-frames` shows them",
        "invalid_params" | "bad_params" => {
            "a parameter is missing, not known, or has a value that is not possible, also together with the others. The \
             command with `--help` says what each one takes"
        }
        "no_active_alignment" => {
            "no alignment is active in the project. Choose one with `fid align set-active --alignment ID`"
        }
        "frame_name_exists" | "name_exists" => "this name is taken in the project. Choose another one",
        "digest_mismatch" => {
            "what is there now is not what the digest was taken from. Look at it again with \
             `fid align list-alignments` or `fid align list-frames` and give the digest shown there"
        }
        "report_changed" | "cursor_unpinned" | "invalid_cursor" => {
            "the report is another one than when this list was begun. Read it again from the start, without a cursor"
        }
        "page_too_large" => "one page has not so many rows. Give a smaller limit and read on with the cursor",
        "input_handle_required" => "the values have to come from a file here. Give a file, or `-` for the standard input",
        "source_unavailable" => {
            "the points or the surface of this element cannot be read here. Open the project in a program that has it, \
             or import the file again"
        }

        // Parents, groups and frames.
        "hierarchy_cycle" => {
            "an alignment cannot be placed in itself or in one that is placed in it. Choose another parent"
        }
        "hierarchy_too_deep" => {
            "too many alignments are placed one in the other. Choose a parent that is nearer to the root"
        }
        "non_rigid_parent" => {
            "this method needs a parent without a scale. Choose a parent that only turns and moves, or none"
        }
        "has_dependents" => {
            "other alignments, frames or groups hang on it. Delete them first, or say with `--mode` what becomes of \
             them: `re_parent` keeps them, `cascade` deletes them too"
        }
        "empty_group" => "a group needs at least one member. Name a point cloud, or leave one in the group",
        "element_in_other_group" => {
            "the element is in another group already. Take it out there first with `fid align edit-group --remove`"
        }
        "frame_mismatch" => {
            "the elements lie in different frames, so their coordinates do not belong together. Use elements that lie \
             in the same frame"
        }
        "invalid_frame" => {
            "no frame can be made of this. The rows of `rotation` have to be of length 1 and at right angles, \
             without a mirror"
        }

        // Points, pairs and features.
        "insufficient_data" => "that is too little for a search. Take the whole scan, or a smaller `--voxel-size`",
        "too_few_pairs" | "insufficient_points" => {
            "that is too little to fix the part. Three points that are not on one line are the least; give more"
        }
        "insufficient_group_points" => {
            "this group has too few points. `primary` needs 3, `secondary` 2 and `tertiary` 1; add the missing ones"
        }
        "too_many_pairs" | "too_many_points" | "too_many_pairs_for_preset" | "input_limit" => {
            "that is more than one run takes. Give fewer, for example a part of the points"
        }
        "collinear_pairs" | "collinear_points" => {
            "all points lie on one line or in one place, so the part could still turn about it. Add a point far from \
             that line"
        }
        "ambiguous_rotation" => {
            "the points fit equally well in more than one turn. Add a point that breaks the symmetry, and check that \
             no pair is swapped"
        }
        "secondary_parallel_to_primary" => {
            "the primary and the secondary feature have the same direction, so nothing fixes the turn. Choose a \
             secondary feature that lies across the primary one"
        }
        "tertiary_on_secondary" => {
            "the third point lies on the axis through the first two, so nothing fixes the turn. Choose a point beside \
             the axis"
        }
        "invalid_axis_assignment" => "both features are given the same axis. Give `secondary_axis` another letter",
        "element_unsupported" | "unsupported_feature_type" => {
            "this method cannot use an element of this kind. Choose a plane, line, circle, cylinder, sphere, cone or \
             point, or another method"
        }
        "degenerate_feature" => {
            "the feature has no direction or no size, so nothing can be aligned to it. Fit it again to more points, or \
             use another one"
        }
        "pair_type_mismatch" => {
            "the two features of a pair are of different kinds. Pair a plane with a plane, a circle with a circle and \
             so on"
        }
        "underdetermined_feature_set" => {
            "these features leave the part free to move or to turn in the directions listed. Add a feature that holds \
             them, or lock them"
        }
        "underconstrained" => {
            "the elements leave directions open. Add an element that holds them, or leave `--unconstrained` out, and \
             the part keeps them as they are"
        }
        "reversed_feature" => {
            "a measured feature points the other way than its nominal, more than a start can be wrong. Align roughly \
             first and name that alignment as `--parent`, or turn the feature round"
        }
        "working_plane_required" => "a fit in 2D needs the plane it is made in. Give `--working-plane`",
        "invalid_vector" => {
            "a direction has to be of length 1. Divide its three numbers by its length, or take the direction from a \
             feature"
        }
        "invalid_pair_point" => {
            "this pair has a place that cannot be read. Give coordinates [x, y, z], or an element and the number of \
             one of its points"
        }
        "shared_hit" => "the same measured point is named twice. Each point can hold the part once; name another one",
        "rps_dof_mismatch" => {
            "the locks do not hold exactly the six ways in which a part can move. Lock three points across the largest \
             face, two along its longest side and one along the rest"
        }
        "all_dof_locked" => "everything is locked, so nothing is left to fit. Leave at least one direction free",
        "mixed_weights" => "some points have a weight and others have none. Give all of them one, or none",
        "bad_weight" | "invalid_weight" => "a weight has to be a finite number and not below 0",

        // Best-fit to a surface.
        "unsupported_reference" => {
            "a scan can be fitted to a mesh or to a CAD body only. Name one of those as `--reference`"
        }
        "invalid_metric" => "`metric` is `point_to_plane` or `point_to_point`. Leave it out for point_to_plane",
        "empty_local_scope" => {
            "nothing is selected, so there is nothing to fit. Select points or faces, or leave the scope out to use all"
        }
        "insufficient_correspondences" => {
            "too few points of the scan have a place on the reference near enough to them. Align roughly first, with \
             `fid align run-prealign` or `fid align run-pick-pairs`, and name that alignment as `--parent`, or give a \
             larger `--max-corr-distance`"
        }
        "unobservable_step" | "singular_step" => {
            "the points that take part leave the part free to slide or to turn, as on a plane or a cylinder. That also \
             happens when the scan lies far from its reference: then bring it near first, with `fid align run-prealign`, \
             `fid align run-pick-pairs` or a rough move, and name that alignment as `--parent`. Else scan or select places \
             that hold it, or lock the free directions with `--dof-locks`"
        }
        "stale_selection" | "index_selection" => {
            "a selection by number belongs to one state of one element. Select again on the element as it is now"
        }

        // Alignment without a start.
        "no_candidate" => {
            "no position was found in which the scan fits the reference. Check that both are the same part and in the \
             same unit, or start from picked points with `fid align run-pick-pairs`"
        }
        "no_candidate_matches_hints" => {
            "positions were found, but none that agrees with the hints. Check `up` and `allowed_axes`, or give a larger \
             `--up-tolerance`"
        }
        "candidate_out_of_range" => "the list has no candidate of this number. It begins with 0; choose a listed one",
        "invalid_hints" => {
            "a hint cannot be used. `up` is a direction and goes with `up_tolerance`, an angle; a symmetry has an order of \
             2 or more; `roi` numbers points of the scan"
        },
        "invalid_voxel_size" => {
            "the grid does not suit the size of the reference. Leave `voxel_size` out, and it is chosen from the size"
        }
        "work_budget" => "the search would take too long on so fine a grid. Give a larger `--voxel-size`, or leave it out",

        // Matrices.
        "convention_unspecified" => {
            "a matrix can be read in two ways, and nothing says which is meant. State its direction, its order and its \
             length unit"
        }
        "not_rigid" => {
            "the matrix does not only turn and move. Check the order of its numbers and that none is rounded too much, \
             or allow a scale with `--scale`"
        }
        "not_homogeneous" => {
            "the last row of the matrix has to be 0 0 0 1. If the numbers are in the last column, give \
             `--order column_major`"
        }

        // Runs.
        "cancelled" => "the run was cancelled, and nothing was stored. Run it again when you want the result",
        "method_unavailable" => {
            "this version of the program cannot calculate with that method. Use the version that the alignment was made \
             with, or make a new alignment"
        }
        "nan_input" | "non_finite" | "non_finite_query" => {
            "a coordinate is not a number. Remove such points from the element, or import the file again"
        }
        _ => return None,
    })
}

/// The sentence for a warning of an alignment.
pub fn warning(code: &str) -> Option<&'static str> {
    Some(match code {
        crate::FITS_ANOTHER_WAY => {
            "The part fits in another way about as well, so good distances do not show that this one is right. Compare \
             with the other positions, or name something that tells them apart"
        }
        "coarse_alignment" => "This is a rough position. Run a best-fit that starts from it before you measure",
        crate::OLD_321_ORIGIN => crate::OLD_321_ORIGIN_WORDS,
        crate::doubts::NOT_JUDGED => crate::doubts::NOT_JUDGED_WORDS,
        "poor_fit" => "The scan is far from its reference in this position. Check that both are the same part",
        "no_descriptor_matches" => {
            "The surface has too little shape for the search by features, so it went by the main directions only"
        }
        "redundant_pair" => "One of the elements holds nothing that the others do not hold already",
        "converged_above_best" => "The fit passed a position with slightly smaller distances before it settled",
        "final_state_unobservable" => {
            "In the final position the points leave a direction open, so the part could lie elsewhere along it"
        }
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::words;
    use std::collections::BTreeSet;

    /// The text between quotes behind every `mark` in `src`.
    fn quoted<'a>(src: &'a str, mark: &str) -> Vec<&'a str> {
        src.split(mark).skip(1).filter_map(|rest| rest.split('"').next()).collect()
    }

    /// Every code that this crate gives without a word beside it is explained, and what the texts tell a person to
    /// type is there.
    #[test]
    fn no_code_stands_alone_and_what_is_named_exists() {
        // What goes wrong inside of the program, where a person can do nothing with a text.
        let inside = ["dependency_error", "id_collision", "replay_mismatch"];
        for src in [
            include_str!("adopt.rs"),
            include_str!("compare.rs"),
            include_str!("library.rs"),
            include_str!("rps_run.rs"),
            include_str!("runs/mod.rs"),
            include_str!("runs/features.rs"),
            include_str!("runs/pick.rs"),
            include_str!("runs/prealign.rs"),
            include_str!("workspace.rs"),
        ] {
            for code in quoted(src, "EditError::new(\"") {
                assert!(words(code).is_some() || inside.contains(&code), "{code}");
            }
        }
        let defs = crate::command_defs().unwrap().into_iter().chain(crate::workspace::command_defs().unwrap());
        let (mut commands, mut options) = (BTreeSet::new(), BTreeSet::from(["--help".to_string()]));
        for d in defs {
            commands.insert(d.id.replacen('.', " ", 1).replace('_', "-"));
            let fid_canon::CValue::Obj(schema) = &d.params_schema else { panic!() };
            let Some(fid_canon::CValue::Obj(params)) = schema.get("properties") else { continue };
            options.extend(params.keys().map(|k| format!("--{}", k.replace('_', "-"))));
        }
        let told = include_str!("words.rs").split("mod tests").next().unwrap().replace("\\\n", " ");
        let told = told + crate::statement::NOBODY_LOOKED;
        for typed in told.split('`').skip(1).step_by(2) {
            let words: Vec<&str> = typed.split_whitespace().collect();
            if let ["fid", "align", command, ..] = words.as_slice() {
                assert!(commands.contains(&format!("align {command}")), "{typed}");
            }
            for option in words.iter().filter(|w| w.starts_with("--")) {
                assert!(options.contains(*option), "{typed}");
            }
        }
    }
}
