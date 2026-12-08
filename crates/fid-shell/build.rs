//! Build-time export of canonical `panels.json` (`fid.panels` v1) and `keymap.json` (`fid.keymap` v1)
//! into Cargo's `OUT_DIR` (`REQ-VIZ.SHELL.DOCK.HOST-005`, `REQ-VIZ.SHELL.PALETTE.KEYMAP-005`).
//!
//! Writes strictly into Cargo's `OUT_DIR` (never mutating tracked repository files during builds).

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

/// Built-in demo panel entries sorted strictly ascending by `id`.
/// Kept in exact lockstep with `fid_shell::dock::host::DEMO_PANEL_*` and
/// `DockHost::register_demo_panels`.
const BUILT_IN_PANELS: &[(&str, &str, &str)] = &[
    ("fid-shell", "viz.results", "panel.viz.results.title"),
    ("fid-shell", "viz.tree", "panel.viz.tree.title"),
    ("fid-shell", "viz.viewport", "panel.viz.viewport.title"),
];

/// Tuple specification for one built-in shell GUI action in `OUT_DIR/keymap.json`:
/// `(id, title, scope, palette, default_key, menu_segments)`.
type BuiltInKeymapSpec =
    (&'static str, &'static str, &'static str, bool, Option<&'static str>, Option<&'static [&'static str]>);

/// Built-in shell GUI actions sorted strictly ascending by `id` UTF-8 bytes.
/// Kept in exact lockstep with `fid_shell::palette::keymap::GuiActionRegistry::built_in_shell`.
const BUILT_IN_KEYMAP_ACTIONS: &[BuiltInKeymapSpec] = &[
    (
        "shell.dep_lens.toggle",
        "action.shell.dep_lens.toggle",
        "global",
        true,
        Some("Primary+Shift+D"),
        Some(&["View", "Dependency Graph Lens"]),
    ),
    (
        "shell.dock.focus_next_panel",
        "action.shell.dock.focus_next_panel",
        "global",
        true,
        Some("F6"),
        Some(&["Window", "Next Panel"]),
    ),
    (
        "shell.dock.focus_prev_panel",
        "action.shell.dock.focus_prev_panel",
        "global",
        true,
        Some("Shift+F6"),
        Some(&["Window", "Previous Panel"]),
    ),
    (
        "shell.focus_mode.toggle",
        "action.shell.focus_mode.toggle",
        "global",
        true,
        Some("F11"),
        Some(&["View", "Toggle Focus Mode"]),
    ),
    (
        "shell.palette.open",
        "action.shell.palette.open",
        "global",
        true,
        Some("Primary+K"),
        Some(&["View", "Command Palette"]),
    ),
    (
        "shell.panel.focus_results",
        "action.shell.panel.focus_results",
        "global",
        true,
        Some("Primary+3"),
        Some(&["Window", "Focus Results Table"]),
    ),
    (
        "shell.panel.focus_tree",
        "action.shell.panel.focus_tree",
        "global",
        true,
        Some("Primary+1"),
        Some(&["Window", "Focus Element Tree"]),
    ),
    (
        "shell.panel.focus_viewport",
        "action.shell.panel.focus_viewport",
        "global",
        true,
        Some("Primary+2"),
        Some(&["Window", "Focus Viewport"]),
    ),
    (
        "shell.viewport.focus_mode_toggle",
        "action.shell.viewport.focus_mode_toggle",
        "viewport",
        true,
        Some("Tab"),
        None,
    ),
    (
        "view.nav.fit_all",
        "action.view.nav.fit_all",
        "viewport",
        true,
        Some("F"),
        Some(&["View", "Navigate", "Fit to View"]),
    ),
    (
        "view.nav.orbit_down",
        "action.view.nav.orbit_down",
        "viewport",
        true,
        Some("ArrowDown"),
        Some(&["View", "Navigate", "Orbit Down"]),
    ),
    (
        "view.nav.orbit_left",
        "action.view.nav.orbit_left",
        "viewport",
        true,
        Some("ArrowLeft"),
        Some(&["View", "Navigate", "Orbit Left"]),
    ),
    (
        "view.nav.orbit_right",
        "action.view.nav.orbit_right",
        "viewport",
        true,
        Some("ArrowRight"),
        Some(&["View", "Navigate", "Orbit Right"]),
    ),
    (
        "view.nav.orbit_up",
        "action.view.nav.orbit_up",
        "viewport",
        true,
        Some("ArrowUp"),
        Some(&["View", "Navigate", "Orbit Up"]),
    ),
    (
        "view.nav.pan_down",
        "action.view.nav.pan_down",
        "viewport",
        true,
        Some("Shift+ArrowDown"),
        Some(&["View", "Navigate", "Pan Down"]),
    ),
    (
        "view.nav.pan_left",
        "action.view.nav.pan_left",
        "viewport",
        true,
        Some("Shift+ArrowLeft"),
        Some(&["View", "Navigate", "Pan Left"]),
    ),
    (
        "view.nav.pan_right",
        "action.view.nav.pan_right",
        "viewport",
        true,
        Some("Shift+ArrowRight"),
        Some(&["View", "Navigate", "Pan Right"]),
    ),
    (
        "view.nav.pan_up",
        "action.view.nav.pan_up",
        "viewport",
        true,
        Some("Shift+ArrowUp"),
        Some(&["View", "Navigate", "Pan Up"]),
    ),
    (
        "view.nav.roll_left",
        "action.view.nav.roll_left",
        "viewport",
        true,
        Some("Alt+ArrowLeft"),
        Some(&["View", "Navigate", "Roll Left"]),
    ),
    (
        "view.nav.roll_right",
        "action.view.nav.roll_right",
        "viewport",
        true,
        Some("Alt+ArrowRight"),
        Some(&["View", "Navigate", "Roll Right"]),
    ),
    (
        "view.nav.std_back",
        "action.view.nav.std_back",
        "viewport",
        true,
        Some("Ctrl+Numpad1"),
        Some(&["View", "Standard Views", "Back View"]),
    ),
    (
        "view.nav.std_bottom",
        "action.view.nav.std_bottom",
        "viewport",
        true,
        Some("Ctrl+Numpad7"),
        Some(&["View", "Standard Views", "Bottom View"]),
    ),
    (
        "view.nav.std_front",
        "action.view.nav.std_front",
        "viewport",
        true,
        Some("Numpad1"),
        Some(&["View", "Standard Views", "Front View"]),
    ),
    (
        "view.nav.std_isometric",
        "action.view.nav.std_isometric",
        "viewport",
        true,
        Some("Numpad0"),
        Some(&["View", "Standard Views", "Isometric View"]),
    ),
    (
        "view.nav.std_left",
        "action.view.nav.std_left",
        "viewport",
        true,
        Some("Ctrl+Numpad3"),
        Some(&["View", "Standard Views", "Left View"]),
    ),
    (
        "view.nav.std_right",
        "action.view.nav.std_right",
        "viewport",
        true,
        Some("Numpad3"),
        Some(&["View", "Standard Views", "Right View"]),
    ),
    (
        "view.nav.std_top",
        "action.view.nav.std_top",
        "viewport",
        true,
        Some("Numpad7"),
        Some(&["View", "Standard Views", "Top View"]),
    ),
    (
        "view.nav.toggle_projection",
        "action.view.nav.toggle_projection",
        "viewport",
        true,
        Some("Numpad5"),
        Some(&["View", "Toggle Ortho / Perspective"]),
    ),
    (
        "view.nav.zoom_in",
        "action.view.nav.zoom_in",
        "viewport",
        true,
        Some("Equal"),
        Some(&["View", "Navigate", "Zoom In"]),
    ),
    (
        "view.nav.zoom_out",
        "action.view.nav.zoom_out",
        "viewport",
        true,
        Some("Minus"),
        Some(&["View", "Navigate", "Zoom Out"]),
    ),
    (
        "view.nav.zoom_selection",
        "action.view.nav.zoom_selection",
        "viewport",
        true,
        Some("Shift+F"),
        Some(&["View", "Navigate", "Zoom to Selection"]),
    ),
];

fn canonical_panels_json() -> String {
    let mut out = String::from(r#"{"format":"fid.panels","panels":["#);
    for (idx, (krate, id, title)) in BUILT_IN_PANELS.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(r#"{"crate":""#);
        out.push_str(krate);
        out.push_str(r#"","id":""#);
        out.push_str(id);
        out.push_str(r#"","title":""#);
        out.push_str(title);
        out.push_str(r#""}"#);
    }
    out.push_str(r#"],"version":1}"#);
    out
}

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn canonical_keymap_json() -> String {
    let mut out = String::from(r#"{"actions":["#);
    for (idx, (id, title, scope, palette, default_key, menu)) in BUILT_IN_KEYMAP_ACTIONS.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(r#"{"default_key":"#);
        match default_key {
            Some(k) => push_json_str(&mut out, k),
            None => out.push_str("null"),
        }
        out.push_str(r#","id":"#);
        push_json_str(&mut out, id);
        out.push_str(r#","kind":"gui_action","menu":"#);
        match menu {
            Some(segs) => {
                out.push('[');
                for (si, seg) in segs.iter().enumerate() {
                    if si > 0 {
                        out.push(',');
                    }
                    push_json_str(&mut out, seg);
                }
                out.push(']');
            }
            None => out.push_str("null"),
        }
        out.push_str(r#","palette":"#);
        out.push_str(if *palette { "true" } else { "false" });
        out.push_str(r#","scope":"#);
        push_json_str(&mut out, scope);
        out.push_str(r#","title":"#);
        push_json_str(&mut out, title);
        out.push('}');
    }
    out.push_str(r#"],"format":"fid.keymap","version":1}"#);
    out
}

/// Built-in role layout catalogue entries sorted strictly ascending by `id`.
/// Kept in exact lockstep with `fid_shell::dock::layout::built_in_layouts` (`REQ-VIZ.SHELL.DOCK.LAYOUT-007`).
const BUILT_IN_LAYOUTS: &[(&str, &str, &[&str])] = &[
    ("inspect.default", "Inspector", &["viz.results", "viz.tree", "viz.viewport"]),
    ("probe.default", "Programmer", &["viz.results", "viz.tree", "viz.viewport"]),
    ("report.default", "Reviewer", &["viz.results", "viz.tree", "viz.viewport"]),
];

fn canonical_layouts_json() -> String {
    let mut out = String::from(r#"{"format":"fid.layouts","layouts":["#);
    for (idx, (id, name, panels)) in BUILT_IN_LAYOUTS.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(r#"{"id":"#);
        push_json_str(&mut out, id);
        out.push_str(r#","name":"#);
        push_json_str(&mut out, name);
        out.push_str(r#","panels":["#);
        for (pi, panel) in panels.iter().enumerate() {
            if pi > 0 {
                out.push(',');
            }
            push_json_str(&mut out, panel);
        }
        out.push_str("]}");
    }
    out.push_str(r#"],"version":1}"#);
    out
}

fn main() -> ExitCode {
    println!("cargo:rerun-if-changed=build.rs");
    let Some(out_dir) = env::var_os("OUT_DIR") else {
        eprintln!("fid-shell build.rs: OUT_DIR is not set");
        return ExitCode::FAILURE;
    };
    let out_dir = PathBuf::from(out_dir);

    let panels_dest = out_dir.join("panels.json");
    let panels_payload = canonical_panels_json();
    if let Err(err) = fs::write(&panels_dest, panels_payload.as_bytes()) {
        eprintln!("fid-shell build.rs: failed writing {}: {err}", panels_dest.display());
        return ExitCode::FAILURE;
    }

    let keymap_dest = out_dir.join("keymap.json");
    let keymap_payload = canonical_keymap_json();
    if let Err(err) = fs::write(&keymap_dest, keymap_payload.as_bytes()) {
        eprintln!("fid-shell build.rs: failed writing {}: {err}", keymap_dest.display());
        return ExitCode::FAILURE;
    }

    let layouts_dest = out_dir.join("layouts.json");
    let layouts_payload = canonical_layouts_json();
    if let Err(err) = fs::write(&layouts_dest, layouts_payload.as_bytes()) {
        eprintln!("fid-shell build.rs: failed writing {}: {err}", layouts_dest.display());
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
