//! What a command does, for the client that asks its user. Spec node `AUTO.SURF.PROJ`
//! (REQ-AUTO.SURF.PROJ-010, CONSTITUTION §3 "truthful tools", D-072).
//!
//! No step waits for a person any more, so the client of an agent decides what it asks its user,
//! and it decides that from these three hints. A hint that understates an effect is the worst
//! fault there is here, so every rule falls to the stronger answer when something is unknown:
//!
//! - **`read_only`**: class R0 or R1, no declared journal event, no file written and not in
//!   [`LEAVES_A_TRACE`], the list of commands that are reads by their class and write all the same.
//! - **`destructive`**: everything that is not read-only, unless the command is in [`ADDITIVE`],
//!   the list of those that were looked at and only add something. A command that is not listed,
//!   is new or writes a file is destructive. The list never makes anything but a W1 or W2 command
//!   additive.
//! - **`open_world`**: the definition declares a network use, or the class is I1, X1, D1 or M1: data
//!   may leave the computer, or something outside it is reached.
//!
//! The hints are derived from the declared class, events, file effect and network use. The bus
//! holds a command to its class and its declared events, so what the hints are derived from is
//! not only a claim.

use fid_types::SideEffect;

/// What a command does, as the client of an agent is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hints {
    /// It changes nothing: no journal entry and no file.
    pub read_only: bool,
    /// It may change, replace, hide or take away something that is there.
    pub destructive: bool,
    /// Data may leave the computer, or something outside it is reached.
    pub open_world: bool,
}

/// Commands `name@major` that only add something new, in byte order. See the module.
pub const ADDITIVE: &[&str] = &[
    "construct.bisect_elements@1",
    "construct.build_circle@1",
    "construct.build_cone@1",
    "construct.build_cylinder@1",
    "construct.build_line@1",
    "construct.build_plane@1",
    "construct.build_point@1",
    "construct.build_rectangle@1",
    "construct.build_slot@1",
    "construct.build_sphere@1",
    "construct.fit_centres@1",
    "construct.intersect_elements@1",
    "construct.midpoint_elements@1",
    "construct.offset_element@1",
    "construct.project_element@1",
    "construct.relate_elements@1",
    "construct.symmetry_elements@1",
    "fit.ls_circle2@1",
    "fit.ls_circle3@1",
    "fit.ls_cone@1",
    "fit.ls_cylinder@1",
    "fit.ls_ellipse@1",
    "fit.ls_line2@1",
    "fit.ls_line3@1",
    "fit.ls_plane@1",
    "fit.ls_point@1",
    "fit.ls_rectangle@1",
    "fit.ls_slot@1",
    "fit.ls_sphere@1",
    "fit.mc_circle2@1",
    "fit.mc_cylinder@1",
    "fit.mc_sphere@1",
    "fit.mi_circle2@1",
    "fit.mi_cylinder@1",
    "fit.mi_sphere@1",
    "fit.mz_circle2@1",
    "fit.mz_cylinder@1",
    "fit.mz_line2@1",
    "fit.mz_line3@1",
    "fit.mz_plane@1",
    "fit.mz_sphere@1",
    "fit.tan_cylinder@1",
    "fit.tan_line2@1",
    "fit.tan_plane@1",
    "geo.combine_selection@1",
    "geo.create_frame@1",
    "geo.create_point_set@1",
    "geo.create_selection@1",
    "geo.grow_selection@1",
    "geo.resolve_selection@1",
    "journal.create_branch@1",
    "journal.request_promote_branch@1",
    "project.create_group@1",
    "project.create_part@1",
    "project.create_plan@1",
    "project.create_revision@1",
    "project.create_run@1",
    "request.file_request@1",
];

/// Commands `name@major` of a reading class that write something: opening a project notes the
/// session in its journal and the project in the list of recent ones, closing it writes a
/// checkpoint, the levels of detail go into a store on disk, and a highlight changes what the person
/// at the screen sees. They only add. In byte order.
pub const LEAVES_A_TRACE: &[&str] =
    &["geo.build_lod@1", "project.close_project@1", "project.open_project@1", "view.highlight@1"];

/// Whether `command` is in [`ADDITIVE`].
pub fn is_additive(command: &str) -> bool {
    ADDITIVE.binary_search(&command).is_ok()
}

/// The hints of one command. Pure.
pub fn hints(command: &str, class: SideEffect, effects: &[String], writes_files: bool, network: bool) -> Hints {
    let reads = matches!(class, SideEffect::R0 | SideEffect::R1);
    let trace = LEAVES_A_TRACE.contains(&command);
    let read_only = reads && effects.is_empty() && !writes_files && !trace;
    let adds = matches!(class, SideEffect::W1 | SideEffect::W2) && !writes_files && is_additive(command)
        || reads && trace && effects.is_empty() && !writes_files;
    let outside = matches!(class, SideEffect::I1 | SideEffect::X1 | SideEffect::D1 | SideEffect::M1);
    Hints { read_only, destructive: !read_only && !adds, open_world: network || outside }
}
