//! The composition root of Metrology Maven. Spec node `AUTO.SURF.COMPOSE`.
//!
//! The one place that links the bus, the storage layer, every domain's handlers and the
//! surfaces, and wires them together:
//!
//! - [`HANDLER_SOURCES`], [`UNWIRED`] and the coverage check ([`coverage`]): which handler serves
//!   each major of the manifest in force, and the stub of every major nothing serves yet;
//! - [`Composition`]: the project bus of an [`OpenedProject`] and the no-project bus, as
//!   `fid_bus::port::LocalBus` values;
//! - [`InProcessHost`]: the process's OS user and session host, the presence providers
//!   ([`PRESENCE_PROVIDERS`], empty, so a confirmation fails closed), the one port of the process,
//!   opening a project by handle or raw path, and the [`HostTransport`] handed to a surface;
//! - [`presence`]: the source scan that keeps unlisted `HumanPresence` implementations out of
//!   shipped code;
//! - [`HostConnector`]: the targets of the command line (`AUTO.CLI.TARGET.HEADLESS`) over the
//!   in-process host;
//! - [`app`]: the control channel of an app over its open project (`AUTO.CTRL.EXEC`);
//! - [`mcp`]: `fid mcp`, the sessions of AI clients (`AUTO.MCP.MODES`), over the in-process host;
//! - the `fid` executable (bin target `fid`).
//!
//! Surfaces never compose a bus: `fid-cli` and `fid-mcp` link no CORE crate but the bus API
//! (REQ-CORE.BUS.LINT-004). No principal kind, identity or upgrade is read from environment
//! variables, argv, files or parameters (CONSTITUTION §3, D-012, D-035): a `cli`, `python`,
//! `control` or `mcp` port starts as `script` or `agent`, and becomes `human` only through a
//! listed presence provider and a `principal_upgrade` entry on the open project's journal.

pub mod app;
mod assets;
mod audited;
mod capture;
mod cli;
mod compose;
mod control;
mod decisions;
mod delete;
mod depend;
pub mod doctor;
pub mod folders;
mod gdt;
mod geometry;
mod host;
pub mod inspection;
mod interop;
mod jobs;
mod ledger;
pub mod leftover;
mod leftovers;
mod lifecycle;
mod managed;
pub mod mcp;
mod newer;
mod nominal;
pub mod observe;
mod package;
mod part_names;
mod pins;
mod places;
pub mod presence;
mod program_files;
mod programs;
mod proposals;
mod quality;
mod quality_io;
mod reads;
mod refdata;
mod reporting;
mod requests;
mod role;
mod room;
mod run_jobs;
mod run_results;
mod run_stage;
mod runs;
pub mod scan;
mod scan_mesh;
mod seen;
mod session;
mod settings;
mod shown;
mod sources;
pub mod suites;
pub mod uncertainty;
mod unreleased;
mod uses;
mod views;

pub use cli::{workspace_params, workspace_tree, workspace_tree_for, HostConnector};
pub use compose::{
    host_time, replay_worker, workspace_defs, ComposedProject, Composition, OpenedProject, ProjectGuard,
    SystemUpgradeClock, NO_KERNEL_MANIFEST, RECORD_STREAM, REPLAY_WORKER, UNFOLDED_EVENTS, WORKING_BRANCH,
};
pub use control::CallControl;
/// What stops a call of a port from another thread.
pub use control::CallControl as CallCanceller;
pub use fid_overlay::cmap::shade::{MAP_BACKGROUND, NEIGHBOUR_COLOUR, NO_DATA_COLOURS};
pub use fid_scan_cmd::default_number;
pub use gdt::{project_result, project_results, tolerances, ProjectResult, ProjectResults, Tolerances};
pub use host::{
    is_folder_name, open_json_input, open_params, port_kind_for, presence_provider, process_label, process_os_user,
    roots_from_settings, HostError, HostMessages, HostPort, HostTransport, InProcessHost, Platform, ProjectRef,
    PRESENCE_PROVIDERS,
};
pub use interop::TreeSnapshot;
pub use jobs::{job_owner, JobPool};
pub use ledger::Ledger;
pub use managed::{has_a_default_of_the_computer, machine_settings_findings, MACHINE_SETTINGS_ERROR};
pub use places::Places;
pub use reads::Commands;
pub use runs::RunDesk;
#[doc(hidden)]
pub use seen::compare_with_full_reads;
pub use settings::SettingsFiles;
pub use sources::{
    coverage, not_wired_detail, unwired_list, FreeParts, FreeRegister, HandlerSource, ProjectParts, ProjectRegister,
    Revision, RevisionSource, HANDLER_SOURCES, NO_PROJECT_OPEN, UNWIRED,
};
pub use views::interactive::{
    beginnings, neighbour_colour, Applied, DisplayFrame, Displays, Extreme, Fit, KeyRow, Made, MappedField, Moves,
    Rooms, BODY,
};
