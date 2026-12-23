//! Acceptance tests of `VIZ.SHELL.DOCK.WINDOW` that need no display.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_canon::CValue as V;
use fid_desktop::a11y::tree_update;
use fid_desktop::input::{Key, Mods};
use fid_desktop::session::{pixels, Drag};
use fid_desktop::view3d::View3d;
use fid_render::frame::graph::WgpuSource;
use fid_shell::{ElementState, SelectMode, ThemeId, UiStyleToken};
use fid_store::OpenMode;

#[test]
fn ac1_a_project_with_two_point_sets_is_shown_and_not_changed() {
    let project = Project::new("two-sets");
    let mut writer = project.open(OpenMode::Write);
    let flat = points(&mut writer, "Reference sheet", sheet(20, |_, _| 0.));
    let wave = points(&mut writer, "Measured sheet", sheet(20, |x, y| 5. + (x * 0.5).sin() + (y * 0.4).cos()));
    drop(writer);
    let before = project.entries();
    let mut session = project.open(OpenMode::Read);
    let mut view = View3d::new(&WgpuSource::new());
    println!("adapter: {}", view.adapter());
    let still = still(&mut session, &mut view, [1280, 800]);
    keep("two-sets", &still);
    let ax = session.ax_tree(&still.frame).unwrap();
    for (id, name) in [(&flat, "Reference sheet"), (&wave, "Measured sheet")] {
        assert_eq!(ax.get_str(&format!("viz.tree/{id}")).unwrap().name, name);
    }
    // The selection colour shows which pixels of the 3D view belong to which set.
    let slot = pixels_of(&still);
    let [a, b] = [&flat, &wave].map(|id| {
        session.activate(&format!("viz.tree/{id}"));
        let marked = common::still(&mut session, &mut view, [1280, 800]);
        let marked = pixels_of(&marked);
        (0..slot.len()).filter(|i| slot[*i] != marked[*i]).collect::<std::collections::BTreeSet<_>>()
    });
    let (only_a, only_b) = (a.difference(&b).count(), b.difference(&a).count());
    assert!(only_a > 200 && only_b > 200, "{only_a} and {only_b} pixels");
    assert_eq!(project.entries(), before);
}

/// The pixels of the 3D view.
fn pixels_of(still: &fid_desktop::still::Still) -> Vec<[u8; 4]> {
    let slot = still.frame.viewports[0].rect;
    let row = |y: usize| (slot.x as usize..slot.right() as usize).map(move |x| (y * 1280 + x) * 4);
    let at = (slot.y as usize..slot.bottom() as usize).flat_map(row);
    at.map(|i| still.rgba[i..i + 4].try_into().unwrap()).collect()
}

#[test]
fn ac7_the_measured_surface_shows_the_bins_of_its_colour_map() {
    let (_project, mut session) = project_with_map("map");
    let mut view = View3d::new(&WgpuSource::new());
    keep("deviation", &still(&mut session, &mut view, [1280, 800]));
    // Seen from above, the light falls straight on the sheet and leaves the colours as they are.
    session.key(Key::Char('5'), Mods::default());
    let still = still(&mut session, &mut view, [1280, 800]);
    keep("deviation-top", &still);
    let slot = still.frame.viewports[0].rect;
    let mut colours = std::collections::BTreeMap::new();
    for y in slot.y as usize..slot.bottom() as usize {
        for x in slot.x as usize..slot.right() as usize {
            let at = (y * 1280 + x) * 4;
            *colours.entry(still.rgba[at..at + 3].to_vec()).or_insert(0) += 1;
        }
    }
    let shown = |hex: &str| {
        let rgb: Vec<u8> = (1..6).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        colours.iter().any(|(c, n)| *n > 20 && c.iter().zip(&rgb).all(|(a, b)| a.abs_diff(*b) <= 2))
    };
    let palette = fid_canon::parse(include_bytes!("../../../design/tokens/palettes/pal.step.cvd@1.json")).unwrap();
    let V::Obj(palette) = palette else { panic!() };
    let V::Arr(swatches) = &palette["colors"] else { panic!() };
    let seen = swatches.iter().filter(|c| matches!(c, V::Str(c) if shown(c))).count();
    assert!(seen >= 2, "{seen} of {swatches:?}");
}

fn project_with_map(name: &str) -> (Project, fid_desktop::Session) {
    let project = Project::new(name);
    let mut session = project.open(OpenMode::Write);
    let (_, field) = compared(&mut session);
    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec)]);
    (project, session)
}

#[test]
fn ac2_a_project_that_is_not_there_is_an_error_with_its_code() {
    let project = Project::new("none");
    let e = project.try_open("root:work/nothing", OpenMode::Read).unwrap_err();
    assert!(!e.code().is_empty() && !e.to_string().is_empty(), "{e:?}");
    // The executable: a refused project fails with the code, and wrong arguments are told apart.
    let run =
        |args: &[&str]| std::process::Command::new(env!("CARGO_BIN_EXE_fid-desktop")).args(args).output().unwrap();
    let image = project.0.join("frame.png");
    let refused = run(&["root:nowhere/p", "--headless", image.to_str().unwrap()]);
    assert_eq!(refused.status.code(), Some(1));
    let said = String::from_utf8(refused.stderr).unwrap();
    assert!(said.starts_with("fid-desktop: bad_"), "{said}");
    assert!(!image.exists());
    for wrong in [&["root:a/b", "--size", "0x0"][..], &["root:a/b", "--wat"], &["root:a/b", "--scale", "20"]] {
        assert_eq!(run(wrong).status.code(), Some(2), "{wrong:?}");
    }
}

#[test]
fn ac4_panel_frames_run_no_3d_pass_and_copy_nothing_back() {
    let (_project, mut session) = project_with_map("passes");
    let Some(mut view) = gpu("VIZ.SHELL.DOCK.WINDOW AC-4") else { return };
    let mut fonts = fid_desktop::paint::Fonts::bundled().unwrap();
    let mut draw = |session: &mut fid_desktop::Session, view: &mut View3d| {
        let frame = session.paint(&mut fonts, [1280, 800], 1.).unwrap();
        let size = pixels(frame.viewports[0].rect);
        let clear = session.theme().active_tokens().unwrap().color_of(UiStyleToken::SurfaceSunken);
        let state = session.view_state(size);
        assert!(view.texture(session.scene(), &state, size, clear).unwrap().is_some());
        frame
    };
    draw(&mut session, &mut view);
    session.drag(Drag::Orbit, 40., 10.);
    let frame = draw(&mut session, &mut view);
    let passes = view.metrics().passes;
    assert!(passes >= 2);
    for i in 0..50 {
        let hit = frame.hits[i % frame.hits.len()].clone();
        session.set_hover(Some(&hit));
        session.scroll(&frame, 700., 700., [0., -1.], 1.);
        draw(&mut session, &mut view);
    }
    assert_eq!(view.metrics().passes, passes);
    assert_eq!(view.metrics().readbacks, 0);
}

#[test]
fn ac5_without_an_adapter_the_cpu_draws_the_same_scene_and_says_so() {
    let (_project, mut session) = project_with_map("cpu");
    let mut view = View3d::cpu();
    let cpu = still(&mut session, &mut view, [1280, 800]);
    keep("cpu", &cpu);
    let ax = session.ax_tree(&cpu.frame).unwrap();
    assert!(ax.get_str("viz.viewport/cpu").unwrap().name.contains("CPU"));
    let Some(mut gpu) = gpu("VIZ.SHELL.DOCK.WINDOW AC-5, the comparison with an adapter") else { return };
    let other = still(&mut session, &mut gpu, [1280, 800]);
    assert!(session.ax_tree(&other.frame).unwrap().get_str("viz.viewport/cpu").is_none());
    let slot = cpu.frame.viewports[0].rect;
    let (mut same, mut all) = (0, 0);
    for y in slot.y as usize..slot.bottom() as usize {
        for x in slot.x as usize..slot.right() as usize {
            let at = (y * 1280 + x) * 4;
            all += 1;
            same += usize::from((0..3).all(|k| cpu.rgba[at + k].abs_diff(other.rgba[at + k]) <= 3));
        }
    }
    assert!(same * 100 >= all * 98, "{same} of {all}");
}

#[test]
fn ac6_navigation_changes_the_camera_and_not_the_journal() {
    let (project, mut session) = project_with_map("camera");
    let mut view = View3d::new(&WgpuSource::new());
    still(&mut session, &mut view, [1280, 800]);
    let before = project.entries();
    let mut last = session.camera().live;
    let mut moved = |session: &mut fid_desktop::Session, what: &str| {
        session.settle();
        assert_ne!(session.camera().live, last, "{what}");
        last = session.camera().live;
    };
    session.drag(Drag::Orbit, 60., 20.);
    moved(&mut session, "orbit");
    session.drag(Drag::Pan, 30., -10.);
    moved(&mut session, "pan");
    session.zoom(3., Some([100., 100.]));
    moved(&mut session, "zoom");
    for key in ['1', '5', '0', '+', 'f'] {
        session.key(Key::Char(key), Mods::default());
        moved(&mut session, &key.to_string());
    }
    assert!(session.activate("viz.viewport/front"));
    moved(&mut session, "front");
    // The view range follows a deep zoom: the surface is not cut away.
    session.key(Key::Char('f'), Mods::default());
    session.settle();
    session.zoom(10., None);
    let state = session.view_state([900, 400]);
    assert!(state.camera.near_m > 0. && state.camera.near_m < state.camera.far_m);
    state.validate().unwrap();
    assert_eq!(project.entries(), before);
}

#[test]
fn ac8_every_accessible_node_reaches_the_platform_tree() {
    let (_project, mut session) = project_with_map("ax");
    let mut view = View3d::cpu();
    let still = still(&mut session, &mut view, [1280, 800]);
    session.key(Key::Tab, Mods::default());
    let tree = session.ax_tree(&still.frame).unwrap();
    let update = tree_update(&tree);
    assert_eq!(update.nodes.len(), tree.len());
    let wire = tree.to_accesskit_update();
    let mut focus = 0;
    for ((id, node), (_, sent)) in update.nodes.iter().zip(&wire.nodes) {
        let source = tree.get_by_accesskit_id(fid_shell::AxNodeId::new(id.0).unwrap()).unwrap();
        assert_eq!(node.author_id(), Some(source.id.as_str()));
        assert_eq!(node.label(), Some(source.name.as_str()));
        let b = node.bounds().unwrap();
        assert_eq!([b.x0, b.y0], [source.bounds.x(), source.bounds.y()]);
        assert!(
            (b.x1 - b.x0 - source.bounds.width()).abs() < 1e-9 && (b.y1 - b.y0 - source.bounds.height()).abs() < 1e-9
        );
        let role = format!("{:?}", node.role()).to_lowercase();
        assert_eq!(role, sent.role.as_camel_str().to_lowercase());
        focus += usize::from(*id == update.focus);
    }
    assert_eq!(focus, 1);
    // What is drawn has a place in the tree.
    for id in still.frame.bounds.keys() {
        assert!(tree.get_str(id).is_some(), "{id}");
    }
}

#[test]
fn a_rename_is_one_entry_and_undo_takes_it_back() {
    let project = Project::new("rename");
    let mut session = project.open(OpenMode::Write);
    let id = points(&mut session, "Scan", sheet(4, |_, _| 0.));
    let before = project.entries();
    session.activate(&format!("viz.tree/{id}"));
    session.key(Key::F2, Mods::default());
    for _ in 0..4 {
        session.key(Key::Backspace, Mods::default());
    }
    for c in "Plate".chars() {
        session.key(Key::Char(c), Mods::default());
    }
    session.key(Key::Enter, Mods::default());
    assert_eq!(project.entries(), before + 1);
    assert_eq!(session.tree().row(&id).unwrap().name, "Plate");
    session.key(Key::Char('z'), Mods { command: true, shift: false });
    assert_eq!(session.tree().row(&id).unwrap().name, "Scan");
}

#[test]
fn a_refused_command_is_a_row_in_the_problems_panel() {
    let project = Project::new("refused");
    let mut writer = project.open(OpenMode::Write);
    let id = points(&mut writer, "Scan", sheet(4, |_, _| 0.));
    drop(writer);
    let mut session = project.open(OpenMode::Read);
    assert!(session.problems().is_empty());
    assert!(session.activate(&format!("viz.tree/{id}/visibility")));
    assert_eq!(session.problems().len(), 1);
}

#[test]
fn the_hidden_element_leaves_the_view() {
    let project = Project::new("hide");
    let mut session = project.open(OpenMode::Write);
    let id = points(&mut session, "Scan", sheet(4, |_, _| 0.));
    let shown = |s: &fid_desktop::Session| s.scene().0.points.len();
    let eye = |s: &mut fid_desktop::Session, id: &str| assert!(s.activate(&format!("viz.tree/{id}/visibility")));
    assert_eq!(shown(&session), 1);
    eye(&mut session, &id);
    assert_eq!(shown(&session), 0);
    assert!(!session.tree().row(&id).unwrap().visible);
    let count = project.entries();
    eye(&mut session, &id);
    assert_eq!((shown(&session), project.entries()), (1, count + 1));
    // A flag saved with the element hides it in every view; its eye clears the flag.
    let ids = V::Arr(vec![s(&id)]);
    session.submit("project.set_visibility@1", obj(&[("ids", ids), ("visible", V::Bool(false))])).unwrap();
    assert_eq!(shown(&session), 0);
    eye(&mut session, &id);
    assert_eq!(shown(&session), 1);
}

#[test]
fn a_hidden_scan_result_keeps_its_row_and_can_come_back() {
    let (project, mut session) = project_with_map("hidden-mesh");
    let mesh = session.scene().0.meshes[0].entity.to_string();
    assert!(session.activate(&format!("viz.tree/{mesh}/visibility")));
    assert!(session.scene().0.meshes.is_empty());
    assert!(!session.tree().row(&mesh).unwrap().visible);
    // The view is part of the project: opened again, the mesh is still hidden and still listed.
    drop(session);
    let mut session = project.open(OpenMode::Write);
    assert!(session.scene().0.meshes.is_empty());
    assert!(session.activate(&format!("viz.tree/{mesh}/visibility")));
    assert_eq!(session.scene().0.meshes[0].entity.to_string(), mesh);
}

/// VIZ.VIEW.VISIB.CMD AC-2: the call that `fid-compose` sends from the command line and as a script,
/// sent from the application and from a command-line port, gives one digest.
#[test]
fn a_view_command_of_the_application_gives_the_digest_of_the_other_surfaces() {
    let project = Project::new("digests");
    let mut session = project.open(OpenMode::Write);
    let id = points(&mut session, "Scan", sheet(4, |_, _| 0.));
    points(&mut session, "Other", sheet(3, |_, _| 1.));
    let params = [("viewport", s("main")), ("op", s("isolate")), ("entities", V::Arr(vec![s(&id)]))];
    let gui = session.submit("view.set_visibility@1", obj(&params)).unwrap();
    session.submit("journal.undo@1", obj(&[])).unwrap();
    drop(session);
    let mut host = project.host();
    host.open_project(fid_compose::ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut port = fid_shell::ShellBus::new(Box::new(host.into_port()));
    let command = fid_types::CommandId::parse("view.set_visibility@1").unwrap();
    let cli = port.submit(command, obj(&params));
    assert_eq!(gui.outcome, fid_surface::Outcome::Committed, "{gui:?}");
    assert_eq!(gui.result, cli.result);
}

#[test]
fn every_theme_and_scale_paints() {
    let (_project, mut session) = project_with_map("themes");
    let mut view = View3d::cpu();
    for theme in ThemeId::ALL {
        session.set_theme(theme);
        let frame = still(&mut session, &mut view, [1280, 800]);
        keep(&format!("theme-{}", theme.as_str()), &frame);
        assert!(frame.rgba.chunks_exact(4).all(|p| p[3] == 255));
    }
}

#[test]
fn a_click_in_the_view_selects_what_is_under_it_on_the_gpu_and_the_cpu() {
    let (project, mut session) = project_with_map("pick");
    let entries = project.entries();
    let views = [gpu("a click in the 3D view"), Some(View3d::cpu())];
    for mut view in views.into_iter().flatten() {
        session.key(Key::Char('0'), Mods::default());
        session.settle();
        let shown = still(&mut session, &mut view, [1280, 800]);
        session.key(Key::Char('5'), Mods::default());
        session.settle();
        let slot = pixels(shown.frame.viewports[0].rect);
        let middle = slot.map(|v| f64::from(v) / 2.);
        let passes = view.metrics().passes;
        let hit = session.element_at(&mut view, middle).unwrap().expect("something in the middle");
        assert!(session.tree().row(&hit).is_some(), "what is picked is listed");
        assert_eq!(view.metrics().passes, passes + 1, "the turned view is drawn once");
        session.element_at(&mut view, middle).unwrap();
        assert_eq!(view.metrics().passes, passes + 1, "a second question draws nothing");
        session.pick(&mut view, middle, SelectMode::Replace).unwrap();
        assert_eq!(session.selection().into_iter().collect::<Vec<_>>(), std::slice::from_ref(&hit));
        // Beside everything: Control keeps the selection, a plain click clears it.
        let corner = [1., 1.];
        assert_eq!(session.element_at(&mut view, corner).unwrap(), None);
        session.pick(&mut view, corner, SelectMode::Toggle).unwrap();
        assert_eq!(session.selection().len(), 1);
        session.pick(&mut view, corner, SelectMode::Replace).unwrap();
        assert!(session.selection().is_empty());
        assert_eq!(session.element_at(&mut view, [1e9, 1e9]).unwrap(), None);
    }
    assert_eq!(project.entries(), entries, "a selection is not journaled");
}

#[test]
fn a_clip_and_an_opacity_change_the_picture_and_undo_restores_it() {
    let (_project, mut session) = project_with_map("clip");
    let mut view = View3d::cpu();
    let mut shot = |session: &mut fid_desktop::Session, name: &str| {
        let shown = still(session, &mut view, [1280, 800]);
        keep(name, &shown);
        shown.rgba
    };
    let whole = shot(&mut session, "clip-none");
    let mesh = session.scene().0.meshes[0].entity.to_string();
    let plane = [("viewport", s("main")), ("op", s("add")), ("shape", s("plane"))];
    let plane = [&plane[..], &[("point", s("0.012,0,0")), ("normal", s("-1,0,0"))]].concat();
    session.submit("view.set_clip@1", obj(&plane)).unwrap();
    let cut = shot(&mut session, "clip-plane");
    let differs = |a: &[u8], b: &[u8]| a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(differs(&whole, &cut) > 5000, "{}", differs(&whole, &cut));
    session.submit("journal.undo@1", obj(&[])).unwrap();
    let faint = [("viewport", s("main")), ("entities", V::Arr(vec![s(&mesh)])), ("opacity", s("0.3"))];
    session.submit("view.set_transparency@1", obj(&faint)).unwrap();
    let seen = shot(&mut session, "clip-faint");
    assert!(differs(&whole, &seen) > 5000);
    // The background shows through, on the CPU as on the GPU.
    if let Some(mut gpu) = gpu("a transparent body") {
        let other = still(&mut session, &mut gpu, [1280, 800]);
        keep("clip-faint-gpu", &other);
        let slot = other.frame.viewports[0].rect;
        let inside = |rgba: &[u8]| {
            let row =
                |y: usize| rgba[(y * 1280 + slot.x as usize) * 4..(y * 1280 + slot.right() as usize) * 4].to_vec();
            (slot.y as usize..slot.bottom() as usize).flat_map(row).collect::<Vec<u8>>()
        };
        let (a, b) = (inside(&seen), inside(&other.rgba));
        let near = a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| (0..3).all(|k| a[k].abs_diff(b[k]) <= 4)).count();
        assert!(near * 100 >= a.len() / 4 * 98, "{near} of {}", a.len() / 4);
    }
    session.submit("journal.undo@1", obj(&[])).unwrap();
    // The message about the undo lies over the picture until a key ends it.
    session.key(Key::Escape, Mods::default());
    // The details below the tree and the bar at the bottom show the journal head, which has moved.
    let undone = shot(&mut session, "clip-undone");
    let left = still(&mut session, &mut View3d::cpu(), [1280, 800]).frame.viewports[0].rect.x as usize;
    let view_only = |rgba: &[u8]| -> Vec<u8> {
        let rows = rgba.chunks(1280 * 4).take(700).enumerate();
        rows.flat_map(|(y, row)| if y < 380 { row } else { &row[left * 4..] }).copied().collect()
    };
    assert!(view_only(&whole) == view_only(&undone), "the picture is not as it was");
}

#[test]
fn the_colour_key_shows_the_edges_and_counts_of_the_kernel_bins() {
    let (_project, mut session) = project_with_map("key");
    let mut view = View3d::cpu();
    let shown = still(&mut session, &mut view, [1280, 800]);
    keep("key", &shown);
    let ax = session.ax_tree(&shown.frame).unwrap();
    let name = |id: &str| ax.get_str(&format!("viz.viewport/{id}")).unwrap().name.clone();
    assert_eq!(name("key"), "Scan: Deviation from Nominal (mm)");
    assert_eq!(name("key_limits"), "No fit was used, no tolerance given: no decision");
    assert_eq!(name("key_sign"), "Plus: outside the other scan. Minus: inside");
    assert_eq!(name("key_worst"), "A triangle shows its worst corner");
    // cmap-5bin has its edges at -0.5, -0.2, 0.2 and 0.5 mm.
    let texts: Vec<String> = (0..5).map(|i| name(&format!("key_bin_{i}"))).collect();
    let ranges: Vec<&str> = texts.iter().map(|t| t.split(':').next().unwrap()).collect();
    assert_eq!(
        ranges,
        ["Up to -0.5000", "-0.5000 to -0.2000", "-0.2000 to 0.2000", "0.2000 to 0.5000", "Above 0.5000"]
    );
    let count =
        |t: &str| -> u64 { t.split(": ").nth(1).unwrap().split(' ').next().unwrap().replace(',', "").parse().unwrap() };
    let vertices: u64 = texts.iter().map(|t| count(t)).sum();
    assert!(vertices > 400 && count(&texts[2]) > 0 && count(&texts[4]) > 0, "{texts:?}");
    // Each sample is the colour of its bin, and the surface has that colour from above.
    let bounds = shown.frame.bounds["viz.viewport/key_bin_2"];
    let at = ((bounds.y + bounds.h / 2.) as usize * 1280 + bounds.x as usize + 8) * 4;
    let sample = &shown.rgba[at..at + 3];
    session.key(Key::Char('5'), Mods::default());
    session.settle();
    let above = still(&mut session, &mut view, [1280, 800]);
    let slot = above.frame.viewports[0].rect;
    let same = above.rgba.chunks(4).filter(|p| (0..3).all(|k| p[k].abs_diff(sample[k]) <= 2)).count();
    assert!(same > 500, "{same} pixels like {sample:?} in {slot:?}");
    // Without the measured surface there is nothing for a key to explain.
    let mesh = session.scene().0.meshes[0].entity.to_string();
    session.activate(&format!("viz.tree/{mesh}/visibility"));
    let bare = still(&mut session, &mut view, [1280, 800]);
    assert!(session.ax_tree(&bare.frame).unwrap().get_str("viz.viewport/key").is_none());
}

/// Names, places and views of what scan commands make (D-069).
#[test]
fn derived_elements_have_names_and_places_and_do_not_cover_the_colours() {
    let (_project, mut session) = project_with_map("names");
    let ids: Vec<String> = session.tree().shown().map(str::to_string).collect();
    let mut tree = Vec::new();
    for id in &ids {
        let row = session.tree().row(id).unwrap().clone();
        let parent = row.parent.and_then(|p| Some(session.tree().label(&p)?.to_string()));
        let label = session.tree().label(id).unwrap().to_string();
        tree.push((parent, label, row.visible));
    }
    let row = |parent: Option<&str>, name: &str, visible| (parent.map(str::to_string), name.to_string(), visible);
    let want = [
        row(None, "Nominal", false),
        row(Some("Nominal"), "With normals", false),
        row(Some("Nominal"), "With oriented normals", false),
        row(None, "Scan", false),
        row(Some("Scan"), "With normals", false),
        row(Some("Scan"), "With oriented normals", false),
        row(Some("Scan"), "Surface", true),
        row(Some("Scan"), "Deviation from Nominal", true),
    ];
    assert_eq!(tree, want);
    let steps: Vec<_> = session.rail().statuses().iter().map(|s| s.state).collect();
    let (done, todo) = (fid_shell::StepState::Done, fid_shell::StepState::Todo);
    assert_eq!(steps, [done, done, todo, done, todo], "nothing was fitted");

    // Only the coloured surface is drawn, until the reference is asked for: all of it, or one.
    let drawn = |s: &fid_desktop::Session| (s.scene().0.meshes.len(), s.scene().0.points.len());
    assert_eq!(drawn(&session), (1, 0));
    let mut view = View3d::cpu();
    let first = still(&mut session, &mut view, [1280, 800]);
    keep("names", &first);
    let ax = session.ax_tree(&first.frame).unwrap();
    assert_eq!(ax.get_str("viz.viewport/key").unwrap().name, "Scan: Deviation from Nominal (mm)");
    assert!(session.activate("viz.viewport/reference"));
    assert_eq!(drawn(&session), (1, 6));
    assert!(session.tree().row(&ids[0]).unwrap().visible);
    assert!(session.activate("viz.viewport/reference"));
    let entries = _project.entries();
    assert!(session.activate(&format!("viz.tree/{}/visibility", ids[0])));
    assert_eq!(drawn(&session), (1, 1));
    assert_eq!(session.tree().row(&ids[0]).map(|r| r.visible), Some(true));
    assert!(session.activate(&format!("viz.tree/{}/visibility", ids[0])));
    assert_eq!((drawn(&session), _project.entries()), ((1, 0), entries));

    // The details of the field, with the IDs and digests that the other panels leave out.
    let field = ids.last().unwrap();
    session.activate(&format!("viz.tree/{field}"));
    // They are for whoever helps, so a person has to ask for them.
    let shown = still(&mut session, &mut view, [1280, 800]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert_eq!(ax.get_str("viz.details/made_by").unwrap().name, "Made by: Compare two scans");
    assert!(["id", "command", "journal_head"].iter().all(|id| ax.get_str(&format!("viz.details/{id}")).is_none()));
    session.activate("viz.details/support");
    let shown = still(&mut session, &mut view, [1280, 800]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    let line = |id: &str| ax.get_str(&format!("viz.details/{id}")).unwrap().name.clone();
    assert_eq!(line("shown_as"), "Shown as: Deviation from Nominal");
    assert_eq!(line("command"), "Command: compare.surface_actual@1");
    assert_eq!(line("from"), "Made from: Scan / Surface, Nominal / With oriented normals");
    assert_eq!(line("id"), format!("ID: {field}"));
    assert!(line("journal_head").starts_with("Journal: "));
    assert!(ax.get_str("shell.status_bar/journal_head").is_none());
    // Without a characteristic there is no empty table to look at.
    assert!(ax.iter().all(|n| n.id.panel_id() != "viz.results"));
    assert!(session.problems().is_empty());
}

#[test]
fn a_fit_fills_the_view_beside_the_colour_key() {
    let (_project, mut session) = project_with_map("fit");
    let mut view = View3d::cpu();
    for button in ["iso", "top", "fit"] {
        session.activate(&format!("viz.viewport/{button}"));
        session.settle();
        let still = still(&mut session, &mut view, [1280, 800]);
        keep(&format!("fit-{button}"), &still);
        let slot = still.frame.viewports[0].rect;
        let key = still.frame.bounds["viz.viewport/key"].right() - slot.x;
        // What is not background, beside the key and left of the axes.
        let shown = pixels_of(&still);
        let (width, empty) = (slot.right() as usize - slot.x as usize, shown[2]);
        let mut reach = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
        for (i, _) in shown.iter().enumerate().filter(|(_, c)| **c != empty) {
            let at = [i % width, i / width];
            let axes = at[0] + 80 >= width && at[1] + 80 >= slot.h as usize;
            if at[0] > key as usize && !axes {
                for (r, x) in reach.iter_mut().zip(at) {
                    *r = [r[0].min(x as f64), r[1].max(x as f64)];
                }
            }
        }
        let [[left, right], [top, bottom]] = reach;
        let room = [f64::from(slot.w - key), f64::from(slot.h)];
        let share = ((right - left) / room[0]).max((bottom - top) / room[1]);
        assert!((0.85..=0.95).contains(&share), "{button}: {share} {reach:?}");
        assert!(left >= f64::from(key) && right <= f64::from(slot.w) && top >= 0. && bottom <= f64::from(slot.h));
    }
}

/// Two scans with different maps: each has its own key, through hiding, undo and a new comparison.
#[test]
fn every_coloured_scan_has_its_own_key() {
    let project = Project::new("two-keys");
    let mut session = project.open(OpenMode::Write);
    let oriented = |session: &mut fid_desktop::Session, name: &str, z: &dyn Fn(f64, f64) -> f64| {
        let made = points(session, name, sheet(14, z));
        let normals = commit(session, "cloud.estimate_normals@1", &[("cloud", s(&made)), ("k", V::Num(8.))]);
        let toward = [("cloud", s(&normals)), ("mode", s("propagate")), ("axis", s("z"))];
        commit(session, "cloud.orient_normals@1", &toward)
    };
    let nominal = oriented(&mut session, "Nominal", &|_, _| 0.);
    let compare = |session: &mut fid_desktop::Session, scan: &str, reach: f64| {
        let of = [("actual", s(scan)), ("reference", s(&nominal)), ("method", s("normal"))];
        commit(session, "compare.surface_actual@1", &[&of[..], &[("max_distance", V::Num(reach))]].concat())
    };
    let map = |session: &mut fid_desktop::Session, field: &str, edge: &str| {
        let spec = format!(
            r#"{{"mode":"stepped","edges_m":["-0.0005","-{edge}","{edge}","0.0005"],"display_unit":"mm",
            "palette":{{"id":"pal.step.cvd","version":1}},"out_of_range":"clamp_hatch"}}"#
        );
        let spec = fid_canon::parse(spec.as_bytes()).unwrap();
        commit(session, "view.set_colormap@1", &[("field", s(field)), ("spec", spec)]);
    };
    let first = oriented(&mut session, "Left", &|x, _| x * 0.04 - 0.25);
    let second = oriented(&mut session, "Right", &|_, y| 1.5 - y * 0.05);
    let (a, b) = (compare(&mut session, &first, 0.002), compare(&mut session, &second, 0.002));
    map(&mut session, &a, "0.0001");
    map(&mut session, &b, "0.0003");
    let mut view = View3d::cpu();
    let mut keys = |session: &mut fid_desktop::Session, name: &str| {
        let shown = still(session, &mut view, [1280, 800]);
        keep(name, &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let text = |id: &str| ax.get_str(&format!("viz.viewport/{id}")).map(|n| n.name.clone());
        // The middle of the scale, which every key has.
        let middle = |id: &str| text(&format!("{id}_bin_8")).and(text(&format!("{id}_bin_4")));
        let middle = |id: &str| middle(id).or_else(|| text(&format!("{id}_bin_2")));
        let line = |id: &str| Some((text(id)?, middle(id)?.split(':').next()?.to_string()));
        assert!(text("key_missing").is_none());
        assert_eq!(text("key_sign").as_deref(), Some("Plus: outside the other scan. Minus: inside"));
        // Each key lies over the view, beside the others.
        let slot = shown.frame.viewports[0].rect;
        let boxes = ["key", "key_2"].map(|id| shown.frame.bounds.get(&format!("viz.viewport/{id}")).copied());
        for at in boxes.iter().flatten() {
            assert!(at.x >= slot.x && at.y >= slot.y && at.right() <= slot.right() && at.bottom() <= slot.bottom());
        }
        if let [Some(a), Some(b)] = boxes {
            assert!(a.right() < b.x);
        }
        ["key", "key_2"].into_iter().filter_map(line).collect::<Vec<_>>()
    };
    let of = |scan: &str, range: &str| (format!("{scan}: Deviation from Nominal (mm)"), range.to_string());
    let (left, right) = (of("Left", "-0.1000 to 0.1000"), of("Right", "-0.3000 to 0.3000"));
    // Two scales in one picture: the titles say so.
    let own = |(title, range): &(String, String)| (format!("{title}, own scale"), range.clone());
    assert_eq!(keys(&mut session, "two-keys"), [own(&left), own(&right)]);
    // Without its key a colour can be misread, so a small view says that one is missing.
    let small = still(&mut session, &mut View3d::cpu(), [620, 330]);
    let ax = session.ax_tree(&small.frame).unwrap();
    assert!(ax.get_str("viz.viewport/key_missing").is_some());

    assert!(session.activate(&format!("viz.tree/{second}/visibility")));
    assert_eq!(keys(&mut session, "two-keys-hidden"), vec![left.clone()]);
    assert!(session.activate(&format!("viz.tree/{second}/visibility")));
    // Undo takes back showing, hiding and the second map, one after the other. Without its map the second scan has
    // that of the first, which was compared with the same.
    let same = of("Right", "-0.1000 to 0.1000");
    for want in [vec![left.clone()], vec![own(&left), own(&right)], vec![same.clone(), left.clone()]] {
        session.submit("journal.undo@1", obj(&[])).unwrap();
        assert_eq!(keys(&mut session, "two-keys-undone"), want);
    }
    // The first scan is compared again, with another map: its key follows, and it has only one.
    let again = compare(&mut session, &first, 0.0015);
    map(&mut session, &again, "0.0002");
    let shown = keys(&mut session, "two-keys-again");
    assert_eq!((shown.len(), &shown[0]), (2, &of("Right", "-0.2000 to 0.2000")));
    assert_eq!(shown[1].1, "-0.2000 to 0.2000");
    assert!(shown[1].0.starts_with("Left: Deviation from Nominal"), "{shown:?}");
}

/// A part within tolerance is almost as light as a light background; its outline shows it, in
/// every theme.
#[test]
fn a_part_within_tolerance_stands_out_from_the_background() {
    for theme in [ThemeId::Light, ThemeId::Dark] {
        let project = Project::new("in-tolerance");
        let mut session = project.open(OpenMode::Write);
        // A dome: smooth, so only its outline and its border can show it.
        let height = |x: f64, y: f64| {
            let r = (x - 12.).hypot(y - 12.) / 6.;
            7. * (-r * r).exp()
        };
        let oriented = |session: &mut fid_desktop::Session, name: &str| {
            let made = points(session, name, sheet(25, height));
            let normals = commit(session, "cloud.estimate_normals@1", &[("cloud", s(&made)), ("k", V::Num(8.))]);
            let toward = [("cloud", s(&normals)), ("mode", s("propagate")), ("axis", s("z"))];
            commit(session, "cloud.orient_normals@1", &toward)
        };
        let (nominal, scan) = (oriented(&mut session, "Nominal"), oriented(&mut session, "Scan"));
        let made = [("cloud", s(&scan)), ("resolution", V::Num(0.0005)), ("max_gap", V::Num(0.003))];
        let mesh = commit(&mut session, "mesh.polygonize_cloud@1", &made);
        let of = [("actual", s(&mesh)), ("reference", s(&nominal)), ("method", s("normal"))];
        let field =
            commit(&mut session, "compare.surface_actual@1", &[&of[..], &[("max_distance", V::Num(0.002))]].concat());
        let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
        commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec)]);
        session.set_theme(theme);
        let mut view = View3d::new(&WgpuSource::new());
        still(&mut session, &mut view, [1280, 800]);
        session.activate("viz.viewport/front");
        session.settle();
        let shown = still(&mut session, &mut view, [1280, 800]);
        keep(&format!("in-tolerance-{theme:?}"), &shown);
        // The same background in every theme.
        assert_eq!(pixels_of(&shown)[2], [0xc8, 0xc8, 0xc8, 255]);
        // From the background down onto the dome, the first other pixel is much darker than both.
        let slot = shown.frame.viewports[0].rect;
        let (width, pixels) = (slot.right() as usize - slot.x as usize, pixels_of(&shown));
        let empty = pixels[2];
        let key = shown.frame.bounds["viz.viewport/key"].right() - slot.x;
        let columns = (key as usize + 60..width - 120).step_by(10);
        let mut lines = 0;
        let mut seen = 0;
        for x in columns {
            let column: Vec<[u8; 4]> = pixels.iter().skip(x).step_by(width).copied().collect();
            let Some(top) = column.iter().position(|c| *c != empty) else { continue };
            // The skirt of the dome is seen edge-on, thinner than its lines.
            if column[top..].iter().take_while(|c| **c != empty).count() < 20 {
                continue;
            }
            seen += 1;
            lines +=
                usize::from(column[top..(top + 4).min(column.len())].iter().any(|c| c[..3].iter().all(|v| *v < 110)));
        }
        assert!(seen > 15 && lines * 20 >= seen * 19, "{theme:?}: {lines} of {seen}");
    }
}

/// The group of an element comes from the bus of a real project, which names groups without IDs.
#[test]
fn a_project_with_groups_can_be_read() {
    let project = Project::new("groups");
    let mut session = project.open(OpenMode::Write);
    let cloud = points(&mut session, "Scan", sheet(4, |_, _| 0.));
    let group = |session: &mut fid_desktop::Session, name: &str, within: Option<&str>| {
        let mut params = vec![("name", s(name))];
        params.extend(within.map(|w| ("parent", s(w))));
        let reply = session.submit("project.create_group@1", obj(&params)).unwrap();
        let V::Obj(o) = reply.result.clone().unwrap_or_else(|| panic!("{reply:?}")) else { panic!("{reply:?}") };
        let V::Str(id) = &o["group"] else { panic!("{o:?}") };
        id.clone()
    };
    let outer = group(&mut session, "Datums", None);
    let inner = group(&mut session, "Bores", Some(&outer));
    commit(&mut session, "project.move_element@1", &[("ids", V::Arr(vec![s(&cloud)])), ("to", s(&inner))]);
    drop(session);
    let mut session = project.open(OpenMode::Write);
    assert!(session.problems().is_empty());
    let shown = |s: &fid_desktop::Session| -> Vec<String> {
        let tree = s.tree();
        tree.shown().map(|id| tree.label(id).unwrap()).collect()
    };
    assert_eq!(shown(&session), ["Datums / Bores", "Scan"]);
    // A rename of the inner group starts from its own name and stores just that.
    session.activate(&format!("viz.tree/{inner}"));
    session.key(Key::F2, Mods::default());
    assert_eq!(session.tree().renaming().map(|(_, t)| t.to_string()), Some("Bores".into()));
    // All of it is marked, so what is typed takes its place; after another key it stays.
    session.key(Key::Char('H'), Mods::default());
    session.key(Key::Enter, Mods::default());
    assert_eq!(shown(&session), ["Datums / H", "Scan"]);
    session.submit("journal.undo@1", obj(&[])).unwrap();
    session.activate(&format!("viz.tree/{inner}"));
    session.key(Key::F2, Mods::default());
    session.key(Key::Right, Mods::default());
    session.key(Key::Char('2'), Mods::default());
    session.key(Key::Enter, Mods::default());
    assert_eq!(shown(&session), ["Datums / Bores2", "Scan"]);
    session.submit("journal.undo@1", obj(&[])).unwrap();
    // The eye of the group hides what is in it and shows it again.
    for left in [0, 1, 0, 1] {
        session.activate(&format!("viz.tree/{inner}/visibility"));
        assert_eq!(session.scene().0.points.len(), left);
        assert_eq!(session.tree().row(&inner).unwrap().visible, left == 1);
    }
    assert_eq!(session.scene().0.points.len(), 1);
    // With an element of its own the outer group is known, and holds the inner one.
    let other = points(&mut session, "Other", sheet(3, |_, _| 1.));
    commit(&mut session, "project.move_element@1", &[("ids", V::Arr(vec![s(&other)])), ("to", s(&outer))]);
    assert_eq!(shown(&session).iter().filter(|n| *n == "Datums" || *n == "Bores").count(), 2);
    assert_eq!(session.tree().row(&inner).unwrap().parent.as_deref(), Some(outer.as_str()));
}

#[test]
fn no_two_rows_look_alike_and_a_stored_name_stays_what_it_is() {
    let project = Project::new("same-names");
    let mut session = project.open(OpenMode::Write);
    let ids = ["Plane", "Plane", "Plane 1"].map(|name| points(&mut session, name, sheet(3, |_, _| 0.)));
    let labels: std::collections::BTreeSet<String> =
        ids.iter().map(|id| session.tree().label(id).unwrap().to_string()).collect();
    assert_eq!(labels.len(), 3, "{labels:?}");
    assert!(labels.contains("Plane 1"));
    assert_eq!(session.tree().label(&ids[2]).as_deref(), Some("Plane 1"));
    // A rename starts from the stored name, and the details show it.
    session.activate(&format!("viz.tree/{}", ids[0]));
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert_eq!(ax.get_str("viz.details/name").unwrap().name, "Name: Plane");
    assert!(ax.get_str("viz.details/shown_as").is_some());
    session.key(Key::F2, Mods::default());
    assert_eq!(session.tree().renaming().map(|(_, text)| text.to_string()), Some("Plane".into()));
    session.key(Key::Escape, Mods::default());
    // What a command made has no stored name to change.
    let normals = commit(&mut session, "cloud.estimate_normals@1", &[("cloud", s(&ids[0])), ("k", V::Num(4.))]);
    session.activate(&format!("viz.tree/{normals}"));
    session.key(Key::F2, Mods::default());
    assert!(session.tree().renaming().is_none());
    assert_eq!(session.problems().len(), 1);
    drop(session);
    // A name that is refused stays to be corrected, at once or in the background.
    for background in [false, true] {
        let mut session = project.open(OpenMode::Read);
        if background {
            session.run_in_background(|| {});
        }
        session.activate(&format!("viz.tree/{}", ids[0]));
        session.finish();
        session.key(Key::F2, Mods::default());
        session.key(Key::Right, Mods::default());
        session.key(Key::Char('s'), Mods::default());
        session.key(Key::Enter, Mods::default());
        session.finish();
        assert_eq!(session.problems().len(), 1, "{background}");
        assert_eq!(session.tree().renaming().map(|(_, text)| text.to_string()), Some("Planes".into()));
    }
}

#[test]
fn hiding_a_coloured_surface_shows_what_it_covered_and_one_press_shows_a_hidden_source() {
    let (_project, mut session) = project_with_map("covered");
    let shown = |s: &fid_desktop::Session| (s.scene().0.meshes.len(), s.scene().0.points.len());
    let mesh = session.scene().0.meshes[0].entity.to_string();
    session.activate(&format!("viz.tree/{mesh}/visibility"));
    assert_eq!(shown(&session), (0, 6));
    // No map is shown, so nothing has the colour of a neighbour of one.
    assert!(session.scene().0.points.iter().all(|(_, p)| p.iter().all(|s| s.colour == [0.3, 0.65, 0.9])));
    // One of its sources is hidden while it can be seen; with the colours back one press shows it.
    let source = session.scene().0.points[0].0.to_string();
    session.activate(&format!("viz.tree/{source}/visibility"));
    session.activate(&format!("viz.tree/{mesh}/visibility"));
    assert_eq!(shown(&session), (1, 0));
    session.activate(&format!("viz.tree/{source}/visibility"));
    assert_eq!(shown(&session), (1, 1));
    assert!(session.tree().row(&source).unwrap().visible);
}

#[test]
fn a_command_that_only_answers_says_what() {
    let project = Project::new("answers");
    let mut session = project.open(OpenMode::Write);
    points(&mut session, "Scan", sheet(3, |_, _| 0.));
    session.submit("project.list_elements@1", obj(&[])).unwrap();
    assert_eq!(session.problems().len(), 1);
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert!(ax.iter().any(|n| n.name.contains("elements") && n.name.contains("whole answer in Details")));
    // The whole of it, line by line.
    let lines: Vec<_> = ax.iter().filter(|n| n.id.as_str().starts_with("viz.details/answer_")).collect();
    assert!(lines.len() > 5 && lines.iter().any(|n| n.name.contains("text: Scan")), "{}", lines.len());
}

/// Two scans of one name in two groups, both coloured: their keys cannot be mixed up.
#[test]
fn keys_of_scans_with_one_name_say_which_scan() {
    let project = Project::new("same-scans");
    let mut session = project.open(OpenMode::Write);
    let oriented = |session: &mut fid_desktop::Session, name: &str| {
        let made = points(session, name, sheet(8, |x, _| x * 0.04));
        let normals = commit(session, "cloud.estimate_normals@1", &[("cloud", s(&made)), ("k", V::Num(8.))]);
        let toward = [("cloud", s(&normals)), ("mode", s("propagate")), ("axis", s("z"))];
        (made, commit(session, "cloud.orient_normals@1", &toward))
    };
    let (reference, nominal) = oriented(&mut session, "Nominal");
    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    let mut scans = Vec::new();
    for place in ["Line 1", "Line 2"] {
        let (scan, cloud) = oriented(&mut session, "Scan");
        let reply = session.submit("project.create_group@1", obj(&[("name", s(place))])).unwrap();
        let V::Obj(o) = reply.result.unwrap() else { panic!() };
        commit(&mut session, "project.move_element@1", &[("ids", V::Arr(vec![s(&scan)])), ("to", o["group"].clone())]);
        let of = [("actual", s(&cloud)), ("reference", s(&nominal)), ("method", s("normal"))];
        let of = [&of[..], &[("max_distance", V::Num(0.002))]].concat();
        let field = commit(&mut session, "compare.surface_actual@1", &of);
        // The selected cloud gets a map: its colours are those of the map, not of the selection.
        session.activate(&format!("viz.tree/{cloud}"));
        commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec.clone())]);
        let (_, sprites) = session.scene().0.points.iter().find(|(id, _)| id.to_string() == cloud).unwrap();
        assert!(sprites.iter().all(|p| p.colour != [1.0, 0.62, 0.04]), "the selection covers the map");
        // Before it has a map, a deviation says just as much, and what it cannot say.
        if scans.is_empty() {
            let other = commit(&mut session, "compare.surface_actual@1", &of);
            session.activate(&format!("viz.tree/{other}"));
            let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
            let ax = session.ax_tree(&shown.frame).unwrap();
            let line = |id: &str| ax.get_str(&format!("viz.details/{id}")).map(|n| n.name.clone());
            for id in ["unit", "tolerance", "missing", "alignment", "decision"] {
                assert!(line(id).is_some(), "{id}");
            }
            // What it was made from has the same label twice, so the whole path is given.
            let from = "Made from: Line 1 / Scan / With oriented normals, Nominal / With oriented normals";
            assert_eq!(line("from").as_deref(), Some(from));
            commit(&mut session, "journal.undo@1", &[]);
        }
        scans.push((cloud, field));
    }
    // The eye of a group acts on all in it, with what was made from its scan: it hides it all, and
    // then shows what was shown before, so that nothing covers the colours. Scans in one place change
    // places (REQ-036).
    let group = session.tree().row(&scans[0].0).and_then(|r| r.parent.clone());
    let group = session.tree().row(&group.unwrap()).and_then(|r| r.parent.clone()).unwrap();
    let all = |session: &fid_desktop::Session| session.scene().0.points.len();
    // The second scan took the place of the first. The group of the first brings it back in the place of the second.
    let one = all(&session);
    session.activate(&format!("viz.tree/{group}/visibility"));
    let before = all(&session);
    assert_eq!(before, one);
    let shown = |session: &fid_desktop::Session, id: &str| session.tree().row(id).unwrap().visible;
    assert_eq!((shown(&session, &scans[0].0), shown(&session, &scans[1].0)), (true, false));
    let mut seen = Vec::new();
    for _ in 0..3 {
        session.activate(&format!("viz.tree/{group}/visibility"));
        let second = shown(&session, &scans[1].0);
        seen.push((all(&session) == before, session.tree().row(&group).unwrap().visible, second));
    }
    // With the first hidden, nothing lies where the second is.
    assert_eq!(seen, [(true, false, true), (true, true, false), (true, false, true)]);
    session.activate(&format!("viz.tree/{group}/visibility"));
    // In a group of its own the nominal is kept back too, and there the eye does show it.
    let reply = session.submit("project.create_group@1", obj(&[("name", s("Nominals"))])).unwrap();
    let V::Obj(o) = reply.result.unwrap() else { panic!() };
    let to = [("ids", V::Arr(vec![s(&reference)])), ("to", o["group"].clone())];
    commit(&mut session, "project.move_element@1", &to);
    let V::Str(group) = &o["group"] else { panic!() };
    assert!(!session.tree().row(group).unwrap().visible);
    session.activate(&format!("viz.tree/{group}/visibility"));
    assert!(session.tree().row(group).unwrap().visible);
    assert!(all(&session) > before, "the nominal is shown");
    session.activate(&format!("viz.tree/{group}/visibility"));
    assert_eq!((all(&session), session.tree().row(group).unwrap().visible), (before, false));
    // They lie in one place, so one is on show at a time, and its key says whose it is.
    for ((cloud, _), line) in scans.iter().zip(["Line 1", "Line 2"]) {
        if !shown(&session, cloud) {
            session.activate(&format!("viz.tree/{cloud}/visibility"));
        }
        let picture = still(&mut session, &mut View3d::cpu(), [1280, 800]);
        let ax = session.ax_tree(&picture.frame).unwrap();
        let title = |id: &str| ax.get_str(&format!("viz.viewport/{id}")).map(|n| n.name.clone());
        assert_eq!(title("key"), Some(format!("{line} / Scan: Deviation from Nominal (mm)")));
        assert_eq!(title("key_2"), None);
    }

    // The caveats of a deviation stand in the details without a click, for the field and its cloud.
    for (id, size) in [(&scans[0].0, [1280, 800]), (&scans[0].1, [900, 600])] {
        let last = still(&mut session, &mut View3d::cpu(), size);
        let details = last.frame.panels.iter().find(|(p, _)| p.as_str() == "viz.details").unwrap().1.body;
        session.scroll(&last.frame, details.x + 5., details.y + 5., [0., -50.], 1.);
        session.activate(&format!("viz.tree/{id}"));
        let shown = still(&mut session, &mut View3d::cpu(), size);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let line = |id: &str| ax.get_str(&format!("viz.details/{id}")).unwrap().name.clone();
        assert_eq!(line("unit"), "Unit: mm");
        assert_eq!(line("tolerance"), "Tolerance: not given");
        assert_eq!(line("missing"), "Without a value: 0 of 64 points");
        assert_eq!(line("alignment"), "Alignment: none, compared where the parts lie");
        assert!(line("decision").starts_with("Decision: none"));
        // They are really in the picture: in the part of the panel that is seen, not in a tab behind.
        let details = shown.frame.panels.iter().find(|(p, _)| p.as_str() == "viz.details").map(|(_, p)| p.body);
        let body = details.expect("the details are seen");
        for id in ["unit", "tolerance", "missing", "alignment", "decision"] {
            let name = format!("viz.details/{id}");
            // Each stands at the top again, however far the panel was scrolled for another element.
            let at = shown.frame.bounds.iter().find(|(w, _)| w.as_str() == name).unwrap().1;
            assert!(at.y >= body.y && at.bottom() <= body.bottom(), "{id}: {at:?} in {body:?}");
        }
    }
}

/// A window that only reads follows what someone else writes, and marks what it cannot follow.
#[test]
fn a_reader_follows_a_writer() {
    let project = Project::new("reader");
    let mut writer = project.open(OpenMode::Write);
    points(&mut writer, "First", sheet(3, |_, _| 0.));
    let mut reader = project.open(OpenMode::Read);
    assert_eq!(reader.scene().0.points.len(), 1);
    points(&mut writer, "Second", sheet(3, |_, _| 1.));
    // It looks by itself after a moment, as the window lets it.
    let start = std::time::Instant::now();
    while reader.scene().0.points.len() < 2 {
        assert!(start.elapsed().as_secs() < 30, "the reader never saw the second element");
        reader.look_for_changes();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(reader.tree().len(), 2);
    assert!(reader.problems().is_empty());
}

/// The worst places of a deviation are named in the key; a click turns the view to them and marks
/// them, also when they are on the far side.
#[test]
fn the_key_leads_to_the_worst_places() {
    let (project, mut session) = project_with_map("worst");
    let entries = project.entries();
    let mut view = View3d::cpu();
    let shown = still(&mut session, &mut view, [1280, 800]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    let name = |id: &str| ax.get_str(&format!("viz.viewport/key_{id}")).unwrap().name.clone();
    assert!(name("highest").starts_with("Highest "), "{}", name("highest"));
    assert!(name("lowest").starts_with("Lowest "), "{}", name("lowest"));
    // No command gives limits yet, so nothing is counted against them.
    assert!(ax.get_str("viz.viewport/key_outside").is_none());
    let slot = shown.frame.viewports[0].rect;
    let middle = |s: &fid_desktop::still::Still| {
        let (x, y) = ((slot.x + slot.w / 2.) as usize, (slot.y + slot.h / 2.) as usize);
        (y - 25..y + 25).flat_map(|y| s.rgba[(y * 1280 + x - 25) * 4..(y * 1280 + x + 25) * 4].to_vec()).collect()
    };
    // From below, where no coloured side is seen.
    session.drag(Drag::Orbit, 0., -400.);
    session.settle();
    for button in ["key_highest", "key_lowest"] {
        // A real click: what the painter put there is what is hit.
        let id = format!("viz.viewport/{button}");
        let shown = still(&mut session, &mut view, [1280, 800]);
        let at = shown.frame.bounds.iter().find(|(w, _)| w.as_str() == id).unwrap().1;
        let hit = shown.frame.hit(at.x + at.w / 2., at.y + at.h / 2.).unwrap().clone();
        let before: Vec<u8> = middle(&shown);
        session.press(&hit, SelectMode::Replace).unwrap();
        let shown = still(&mut session, &mut view, [1280, 800]);
        keep(button, &shown);
        let after: Vec<u8> = middle(&shown);
        assert!(before != after);
        // The ring in both its tones, around the middle of the view.
        for tone in [[0, 0, 0, 255], [255; 4]] {
            assert!(after.chunks(4).filter(|p| **p == tone).count() > 20, "{button}: {tone:?}");
        }
    }
    // It goes with the next look at the whole part, and nothing was written.
    session.activate("viz.viewport/fit");
    let shown = still(&mut session, &mut view, [1280, 800]);
    let after: Vec<u8> = middle(&shown);
    assert_eq!(after.chunks(4).filter(|p| **p == [0, 0, 0, 255]).count(), 0);
    assert_eq!(project.entries(), entries);
}

/// Details holds the whole of an answer, or says that it does not.
#[test]
fn an_answer_that_is_too_long_is_not_called_whole() {
    let project = Project::new("long-answer");
    let mut session = project.open(OpenMode::Write);
    let said = |session: &mut fid_desktop::Session, more: i32| {
        (0..more).for_each(|i| drop(points(session, &format!("Set {i}"), sheet(1, |_, _| 0.))));
        session.submit("project.list_elements@1", obj(&[])).unwrap();
        let shown = still(session, &mut View3d::cpu(), [1280, 800]);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let has = |t: &str| ax.iter().any(|n| n.name.contains(t));
        let lines = ax.iter().filter(|n| n.id.as_str().starts_with("viz.details/answer_")).count();
        (has("whole answer in Details"), has("the beginning of the answer is in Details"), lines)
    };
    let few = said(&mut session, 5);
    assert_eq!((few.0, few.1), (true, false));
    let many = said(&mut session, 55);
    assert_eq!((many.1, many.2), (true, 501));
}

/// A deviation that was measured in an alignment which has changed since is not shown as a good one.
#[test]
fn a_deviation_in_an_outdated_alignment_says_so() {
    let project = Project::new("outdated");
    let parts = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/bfit/icp");
    let mut session = project.with_part(parts);
    let before: Vec<String> = session.tree().shown().map(str::to_string).collect();
    commit(&mut session, "import.mesh_3mf@1", &[("source", s("root:part/wedge.3mf"))]);
    let nominal = session.tree().shown().find(|id| !before.iter().any(|b| b == id)).unwrap().to_string();
    let scan = points(&mut session, "Scan", sheet(8, |_, _| 0.));
    let matrix = |session: &mut fid_desktop::Session, rows: [&str; 16]| {
        let more = [("order", s("row_major")), ("length_unit", s("mm")), ("direction", s("data_to_reference"))];
        let args = [&[("form", s("matrix4")), ("matrix", V::Arr(rows.map(s).to_vec()))][..], &more].concat();
        commit(session, "align.set_matrix@1", &args)
    };
    // A quarter turn, which leaves the shape as it is and not the way that it was moved.
    let turned = ["0", "-1", "0", "0", "1", "0", "0", "0.05", "0", "0", "1", "0", "0", "0", "0", "1"];
    let far = ["1", "0", "0", "5", "0", "1", "0", "0", "0", "0", "1", "0", "0", "0", "0", "1"];
    let [first, second] = [turned, far].map(|rows| matrix(&mut session, rows));
    let of = [("actual", s(&scan)), ("nominal", s(&nominal)), ("alignment", s(&first)), ("method", s("shortest"))];
    let of = [&of[..], &[("max_distance", V::Num(0.1)), ("max_angle", V::Num(3.))]].concat();
    let field = commit(&mut session, "compare.surface_cad@1", &of);
    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec)]);
    session.activate(&format!("viz.tree/{field}"));
    let said = |session: &mut fid_desktop::Session| {
        let shown = still(session, &mut View3d::cpu(), [1280, 800]);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let name = |id: &str| ax.get_str(id).map(|n| n.name.clone()).unwrap_or_default();
        let state = session.tree().row(&field).unwrap().state;
        let step = ax.iter().filter(|n| n.name.contains("Out of date") || n.name.contains("Outdated")).count();
        let key = [name("viz.viewport/key_outdated"), name("viz.viewport/key_doubtful")];
        (state, key, name("viz.details/alignment"), name("viz.details/doubts"), step)
    };
    let (state, key, alignment, doubts, _) = said(&mut session);
    assert_eq!(state, ElementState::Current);
    assert_eq!(key, ["", "Doubtful alignment, see Details"]);
    assert_eq!(alignment, "Alignment: Alignment 1, and it still holds");
    assert!(doubts.contains("it was typed in"), "{doubts}");

    commit(&mut session, "align.set_parent@1", &[("alignment", s(&first)), ("parent", s(&second))]);
    let (state, key, alignment, _, step) = said(&mut session);
    assert_eq!(state, ElementState::Outdated);
    assert_eq!(key[0], "Out of date: compare again");
    assert_eq!(alignment, "Alignment: Alignment 1, but it has changed since. Compare again");
    assert!(step >= 2, "the row, the key and the step of the workflow: {step}");
    // Undone, it holds again.
    commit(&mut session, "journal.undo@1", &[]);
    assert_eq!(said(&mut session).0, ElementState::Current);
}

/// Where a rounding of the nominal shape begins and ends is drawn on the scan, where the comparison put
/// it, and said to be nominal. Without the colours of a comparison there is nothing.
#[test]
fn the_roundings_of_the_nominal_shape_are_drawn_where_the_comparison_put_them() {
    let project = Project::new("nominal");
    let mut session = project.with_part(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/viz/nominal-lines"));
    let import = |session: &mut fid_desktop::Session, file: &str| {
        let before: Vec<String> = session.tree().shown().map(str::to_string).collect();
        commit(session, "import.mesh_3mf@1", &[("source", s(&format!("root:part/{file}.3mf")))]);
        let new = session.tree().shown().find(|id| !before.iter().any(|b| b == id)).unwrap().to_string();
        new
    };
    let (nominal, scan) = (import(&mut session, "hub"), import(&mut session, "scan"));
    let matrix = |session: &mut fid_desktop::Session, x: &str| {
        let rows = ["1", "0", "0", x, "0", "1", "0", "0", "0", "0", "1", "0", "0", "0", "0", "1"];
        let more = [("order", s("row_major")), ("length_unit", s("mm")), ("direction", s("data_to_reference"))];
        let args = [&[("form", s("matrix4")), ("matrix", V::Arr(rows.map(s).to_vec()))][..], &more].concat();
        commit(session, "align.set_matrix@1", &args)
    };
    let [first, second] = ["0.05", "5"].map(|x| matrix(&mut session, x));
    let of = [("actual", s(&scan)), ("nominal", s(&nominal)), ("alignment", s(&first)), ("method", s("shortest"))];
    let of = [&of[..], &[("max_distance", V::Num(0.1)), ("max_angle", V::Num(3.))]].concat();
    let field = commit(&mut session, "compare.surface_cad@1", &of);
    let shown = |session: &mut fid_desktop::Session| {
        let shown = still(session, &mut View3d::cpu(), [1600, 1000]);
        keep("nominal", &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        let said = ax.get_str("viz.viewport/key_nominal").map(|n| n.name.clone());
        let lines = &session.scene().0.lines;
        (lines.iter().map(|l| (l.entity.to_string(), l.segments.clone())).collect::<Vec<_>>(), said)
    };
    // The comparison has colours without another command, and so it has lines.
    assert_eq!(shown(&mut session).0.len(), 1);
    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec)]);
    let (lines, said) = shown(&mut session);
    assert_eq!(said.as_deref(), Some("Pale lines: roundings of the nominal shape, as far as found"));
    let [(on, segments)] = &lines[..] else { panic!("{}", lines.len()) };
    assert_eq!((on, segments.len()), (&scan, 96));
    // The scan stands where the alignment puts it, and the lines where the nominal shape has them.
    for [x, y, z] in segments.iter().flat_map(|s| s.ends).map(|p| p.map(|v| v * 1e3)) {
        let r = x.hypot(y);
        let near = |a: f64, b: f64| (r - a).abs() < 1e-4 && (z - b).abs() < 1e-4;
        assert!(near(32., 12.) || near(28., 16.), "{r} {z}");
    }
    assert!(segments.iter().filter(|l| l.ends[0][2] < 0.013).all(|l| l.normal[2] > 0.9), "they face up");
    // Those of the wall face away from its axis, which a wrong turn of them would not keep.
    for l in segments.iter().filter(|l| l.ends[0][2] > 0.013) {
        let [x, y] = [l.ends[0][0], l.ends[0][1]];
        assert!((x * l.normal[0] + y * l.normal[1]) / x.hypot(y) > 0.9, "{l:?}");
    }
    // On a body that is seen through they are not drawn, and the key does not speak of them.
    let look = |session: &mut fid_desktop::Session, opacity: &str| {
        let set = obj(&[("viewport", s("main")), ("entities", V::Arr(vec![s(&scan)])), ("opacity", s(opacity))]);
        let reply = session.submit("view.set_transparency@1", set).unwrap();
        assert_eq!(reply.outcome, fid_surface::Outcome::Committed, "{:?}", reply.error);
    };
    look(&mut session, "0.5");
    assert!(shown(&mut session) == (vec![], None), "seen through");
    look(&mut session, "1");
    assert!(shown(&mut session).0 == lines);
    // When the alignment changes, they stay where this comparison had them, and the key says that it is old.
    commit(&mut session, "align.set_parent@1", &[("alignment", s(&first)), ("parent", s(&second))]);
    assert!(shown(&mut session).0 == lines, "a later alignment moves nothing");
    let ax = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    assert!(session.ax_tree(&ax.frame).unwrap().get_str("viz.viewport/key_outdated").is_some());
}

/// In a window the search for a free view runs beside it, and what it finds is shown when it comes.
#[test]
fn the_search_for_a_free_view_does_not_stop_the_window() {
    let (_project, mut session) = project_with_map("search");
    session.run_in_background(|| {});
    session.finish();
    // The first picture sets the camera.
    still(&mut session, &mut View3d::cpu(), [1280, 800]);
    let before = session.camera().live;
    session.activate("viz.viewport/key_highest");
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    let ax = session.ax_tree(&shown.frame).unwrap();
    assert!(ax.get_str("viz.viewport/searching").is_some());
    assert_eq!(session.camera().live, before, "nothing moves until something is found");
    session.finish();
    session.settle();
    assert_ne!(session.camera().live, before);
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    assert!(session.ax_tree(&shown.frame).unwrap().get_str("viz.viewport/searching").is_none());
    // Other colours or lines on the same bodies do not end a search, and the ring stays.
    session.activate("viz.viewport/key_lowest");
    session.activate("viz.viewport/shaded");
    let shown = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    assert!(session.ax_tree(&shown.frame).unwrap().get_str("viz.viewport/searching").is_some());
    let before = session.camera().live;
    session.finish();
    session.settle();
    assert_ne!(session.camera().live, before);
    // Who turns the view, or looks at the whole part, looks at something else: no answer comes after.
    session.activate("viz.viewport/key_highest");
    session.drag(Drag::Orbit, 30., 0.);
    let turned = session.camera().live;
    std::thread::sleep(std::time::Duration::from_millis(300));
    session.poll();
    session.settle();
    assert_eq!(session.camera().live, turned);
    session.activate("viz.viewport/key_lowest");
    session.activate("viz.viewport/fit");
    session.finish();
    let ax = still(&mut session, &mut View3d::cpu(), [1280, 800]);
    assert!(session.ax_tree(&ax.frame).unwrap().get_str("viz.viewport/searching").is_none());
}

/// What does not fit into a panel is read with the keys.
#[test]
fn the_details_scroll_by_keys() {
    let (_project, mut session) = project_with_map("keys-scroll");
    let mut view = View3d::cpu();
    let size = [640, 400];
    let row = session.tree().shown().next().unwrap().to_string();
    session.activate(&format!("viz.tree/{row}"));
    session.activate("viz.details/support");
    let shown = still(&mut session, &mut view, size);
    let button = "viz.details/element".to_string();
    assert!(session.ax_tree(&shown.frame).unwrap().focusable_order().iter().any(|w| w.as_str() == button));
    let mut top = |session: &mut fid_desktop::Session| {
        let shown = still(session, &mut view, size);
        // Scrolled away, it has no place any more.
        shown.frame.bounds.iter().find(|(w, _)| w.as_str() == button).map_or(f32::MIN, |(_, r)| r.y)
    };
    let start = top(&mut session);
    // Tab leads into the panel.
    for _ in 0..200 {
        if session.focused_widget() == Some(button.as_str()) {
            break;
        }
        session.key(Key::Tab, Mods::default());
    }
    assert_eq!(session.focused_widget(), Some(button.as_str()));
    assert!(session.key(Key::Down, Mods::default()));
    let one = top(&mut session);
    session.key(Key::End, Mods::default());
    let end = top(&mut session);
    assert!(start > one && one > end, "{start} {one} {end}");
    session.key(Key::Home, Mods::default());
    assert_eq!(top(&mut session), start);
}

/// The results to read: what needs attention is on top and alone, with why and what next.
#[test]
fn results_say_what_was_decided_why_and_what_next() {
    let project = Project::new("findings");
    let mut session = project.with_part(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/bfit/icp"));
    let row = |pairs: &[(&str, &str)], more: &[(&str, V)]| {
        let texts = pairs.iter().map(|(k, v)| (*k, s(v)));
        obj(&texts.chain(more.iter().cloned()).collect::<Vec<_>>())
    };
    let rows = vec![
        row(
            &[
                ("characteristic", "Bore 12, diameter"),
                ("value", "12.0112"),
                ("unit", "mm"),
                ("nominal", "12"),
                ("lower", "12.0000"),
                ("upper", "12.0180"),
                ("uncertainty", "0.0021"),
                ("uncertainty_kind", "calculated"),
                ("decision", "CONFORMS"),
                ("reason", "The limits leave room."),
            ],
            &[],
        ),
        row(
            &[
                ("characteristic", "Position of bore 12"),
                ("value", "0.0480"),
                ("unit", "mm"),
                ("upper", "0.0500"),
                ("uncertainty", "0.0010"),
                ("uncertainty_kind", "declared"),
                ("uncertainty_calculated", "0.0046"),
                ("decision", "NOT_DECIDABLE"),
                ("reason", "The value is nearer to the limit than its uncertainty."),
                ("next_step", "Measure the bore again with more points."),
                ("size_from", "drawing A-117"),
            ],
            &[("provisional", V::Bool(true)), ("left_out", V::Num(3.))],
        ),
        row(
            &[
                ("characteristic", "Flatness of face A"),
                ("value", "0.0810"),
                ("unit", "mm"),
                ("upper", "0.0500"),
                ("uncertainty", "0.0030"),
                ("decision", "NONCONFORMS"),
            ],
            &[],
        ),
    ];
    assert!(!session.show_findings(&V::Null));
    assert!(session.show_findings(&obj(&[("results", V::Arr(rows))])));
    let seen = |session: &mut fid_desktop::Session, name: &str| {
        let shown = still(session, &mut View3d::cpu(), [1280, 800]);
        keep(name, &shown);
        let ax = session.ax_tree(&shown.frame).unwrap();
        // Only what is really painted.
        let painted = |n: &&fid_shell::AxNode| shown.frame.bounds.contains_key(n.id.as_str());
        ax.iter()
            .filter(painted)
            .filter(|n| n.id.panel_id() == "viz.findings")
            .map(|n| n.name.clone())
            .collect::<Vec<_>>()
    };
    let lines = seen(&mut session, "findings");
    let at = |lines: &[String], text: &str| lines.iter().position(|l| l.contains(text));
    let place = |text: &str| at(&lines, text).unwrap_or_else(|| panic!("{text} in {lines:?}"));
    assert!(place("Flatness of face A") < place("Position of bore 12"), "outside comes first");
    // The whole list, and not only the part of it that fits.
    let all_lines = |session: &mut fid_desktop::Session| {
        let shown = still(session, &mut View3d::cpu(), [1280, 800]);
        let ax = session.ax_tree(&shown.frame).unwrap();
        ax.iter().filter(|n| n.id.panel_id() == "viz.findings").map(|n| n.name.clone()).collect::<Vec<_>>()
    };
    let whole = all_lines(&mut session);
    assert!(at(&whole, "Position of bore 12").is_some());
    assert_eq!(at(&whole, "Bore 12, diameter"), None, "in tolerance is not in this list");
    place("To look at (2)");
    place("uncertainty U 0.0010 mm (declared; calculated 0.0046 mm)");
    place("Why: The value is nearer to the limit than its uncertainty.");
    place("No decision");
    place("Provisional");
    place("0.0480 mm; at most 0.0500;");
    // The rest of it is reached with the keys.
    session.activate("viz.findings/attention");
    session.key(Key::End, Mods::default());
    let lines = seen(&mut session, "findings-more");
    for text in ["Next: Measure the bore again", "Points left out by hand: 3", "Size stated by: drawing A-117"] {
        assert!(at(&lines, text).is_some(), "{text} in {lines:?}");
    }
    session.activate("viz.findings/all");
    let lines = seen(&mut session, "findings-all");
    assert!(lines.iter().any(|l| l == "All (3)"));
    session.key(Key::End, Mods::default());
    let lines = seen(&mut session, "findings-end");
    assert!(at(&lines, "Bore 12, diameter").is_some(), "{lines:?}");
    assert!(at(&lines, "12.0112 mm; nominal 12; limits 12.0000 to 12.0180; uncertainty U 0.0021 mm").is_some());
    assert!(at(&all_lines(&mut session), "Why: The limits leave room.").is_some());

    // An answer that is no list is not the same as no results, and nothing old stays.
    assert!(!session.show_findings(&V::Null));
    let lines = all_lines(&mut session);
    assert!(at(&lines, "The results could not be read.").is_some() && at(&lines, "Flatness").is_none(), "{lines:?}");

    // What cannot be read is said, and never taken for missing.
    let odd = row(
        &[
            ("characteristic", "Bore 3"),
            ("id", "c-1"),
            ("value", "1.5"),
            ("lower", "1.0"),
            ("uncertainty", "0.0010"),
            ("uncertainty_kind", "DECLARED"),
            ("uncertainty_calculated", "0.0046"),
            ("decision", "CONFORMS"),
        ],
        &[("upper", V::Num(2.)), ("left_out", V::Bool(true))],
    );
    let gauge = row(&[("characteristic", "Bore 3"), ("id", "c-2"), ("decision", "NONCONFORMS")], &[]);
    let strange = row(&[("value", "1"), ("unit", "mm"), ("decision", "PROBABLY")], &[]);
    assert!(session.show_findings(&obj(&[("results", V::Arr(vec![odd, gauge, strange]))])));
    let lines = all_lines(&mut session);
    for text in [
        "Bore 3 (c-1)",
        "1.5 (no unit given); limits 1.0 to (cannot be read); uncertainty U 0.0010 (where it comes from cannot be read; calculated 0.0046)",
        "A part of this result cannot be read",
        "their number cannot be read",
        "Bore 3 (c-2)",
        "Out of tolerance",
        "A result without a name",
        "This version does not know the decision PROBABLY.",
    ] {
        assert!(at(&lines, text).is_some(), "{text} in {lines:?}");
    }
    assert_eq!(at(&lines, "In tolerance"), None);
    seen(&mut session, "findings-odd");

    // A sentence without spaces goes on in the next lines, and nothing of it is cut.
    let long = "x".repeat(600);
    let one = |reason: &str| {
        let texts = [("characteristic", "Bore 1"), ("decision", "NOT_DECIDABLE"), ("reason", reason)];
        obj(&[("results", V::Arr(vec![row(&texts, &[])]))])
    };
    let mut fonts = fid_desktop::paint::Fonts::bundled().unwrap();
    let mut height = |reason: &str| {
        session.show_findings(&one(reason));
        let frame = session.paint(&mut fonts, [1280, 2400], 1.).unwrap();
        frame.bounds.get("viz.findings/r0_reason").unwrap().h
    };
    assert!(height(&long) >= 2. * height("short"));

    // A name too long for its line goes on too, so the ID after it is seen.
    let name = "Position of the bore in the left bracket ".repeat(6);
    let named = |id: &str| row(&[("characteristic", &name), ("id", id), ("decision", "NOT_DECIDABLE")], &[]);
    session.show_findings(&obj(&[("results", V::Arr(vec![named("c-1"), named("c-2")]))]));
    let frame = session.paint(&mut fonts, [1280, 2400], 1.).unwrap();
    let line = |id: &str| frame.bounds.get(&format!("viz.findings/{id}")).unwrap().h;
    assert!(line("r0_name") > line("r0_status"), "the name takes more than one line");

    // A decision that is not shown is not explained as if it were.
    let old = row(
        &[("characteristic", "Bore 5"), ("value", "1"), ("decision", "CONFORMS"), ("reason", "There is room.")],
        &[("outdated", V::Bool(true))],
    );
    let answer = [("results", V::Arr(vec![old])), ("complete", V::Bool(false))];
    session.show_findings(&obj(&answer));
    let lines = all_lines(&mut session);
    assert!(at(&lines, "The project said about that decision: There is room.").is_some(), "{lines:?}");
    assert!(at(&lines, "Why:").is_none() && at(&lines, "These are not all results").is_some());
    // Without a decision the reason says why there is none.
    let open = row(&[("characteristic", "Bore 6"), ("reason", "Too few points.")], &[]);
    session.show_findings(&obj(&[("results", V::Arr(vec![open]))]));
    assert!(at(&all_lines(&mut session), "Why: Too few points.").is_some());
    session.show_findings(&obj(&[("results", V::Arr(vec![])), ("results_total", V::U64(2))]));
    let lines = all_lines(&mut session);
    assert!(at(&lines, "These are not all results").is_some() && at(&lines, "The project has no results").is_none());

    // More than one page of them is reached with a button, and none is out of reach.
    let bad = |i: usize| row(&[("characteristic", &format!("Hole {i}")), ("decision", "NONCONFORMS")], &[]);
    session.show_findings(&obj(&[("results", V::Arr((0..203).map(bad).collect()))]));
    let lines = all_lines(&mut session);
    assert!(at(&lines, "Hole 202").is_none() && at(&lines, "Show more results (3 left)").is_some());
    session.activate("viz.findings/more");
    let lines = all_lines(&mut session);
    assert!(at(&lines, "Hole 202").is_some() && at(&lines, "Show more").is_none());

    // The window paints once for a key. The end of the list is there at once, and a shorter list after
    // it begins at its top.
    let mut painted = |session: &mut fid_desktop::Session, line: &str| {
        let frame = session.paint(&mut fonts, [1280, 800], 1.).unwrap();
        frame.bounds.contains_key(&format!("viz.findings/{line}"))
    };
    session.key(Key::End, Mods::default());
    assert!(painted(&mut session, "r202_numbers"));
    session.show_findings(&obj(&[("results", V::Arr((0..203).map(bad).collect()))]));
    assert!(painted(&mut session, "r0_name"));
    session.activate("viz.findings/more");
    session.key(Key::End, Mods::default());
    painted(&mut session, "");

    seen(&mut session, "findings-203");
    // When the project changes, what was decided about it is shown no longer.
    session.refresh();
    assert!(at(&all_lines(&mut session), "Hole 0").is_some(), "nothing has changed");
    let tree_before = session.tree().len();
    commit(&mut session, "import.mesh_3mf@1", &[("source", s("root:part/wedge.3mf"))]);
    assert!(session.tree().len() > tree_before);
    assert!(painted(&mut session, "changed"), "the sentence is on the screen at once");
    let lines = all_lines(&mut session);
    assert!(at(&lines, "The project has changed since").is_some() && at(&lines, "Hole 0").is_none(), "{lines:?}");
    // A calculation that is not released is said to be that, in the line of its number.
    let row = [("characteristic", "Lid"), ("value", "1"), ("unit", "mm"), ("upper", "2"), ("uncertainty", "0.1")];
    let cells = row;
    let row = |mark: &str| {
        let kind = [("uncertainty_kind", s("calculated")), ("decision", s("CONFORMS"))];
        let marks = [("marks", V::Arr(vec![s(mark)]))];
        let pairs = row.iter().map(|(k, v)| (*k, s(v))).chain(kind).chain(marks);
        obj(&[("results", V::Arr(vec![obj(&pairs.collect::<Vec<_>>())]))])
    };
    assert!(session.show_findings(&row("kernel_unreleased")));
    let lines = seen(&mut session, "findings-unreleased");
    let u = lines.iter().find(|l| l.contains("0.1")).unwrap();
    assert!(u.contains("uncertainty U 0.1 mm, calculated by a version that has not been released"), "{u}");
    assert!(lines.iter().any(|l| l.starts_with("No decision is made with an uncertainty")), "{lines:?}");
    assert!(lines.iter().all(|l| !l.contains("kernel") && !l.contains("In tolerance")), "{lines:?}");
    assert!(session.show_findings(&row("something_new")));
    let lines = seen(&mut session, "findings-unknown-mark");
    // Its number is there with a note, and no decision, whatever the answer says.
    let note = "This result has a note that this version does not know.";
    let noted =
        |lines: &[String]| lines.iter().any(|l| l.contains("uncertainty U 0.1 mm")) && at(lines, note).is_some();
    assert!(noted(&lines) && at(&lines, "No decision").is_some(), "{lines:?}");
    assert!(lines.iter().all(|l| !l.contains("In tolerance") && !l.contains("something")), "{lines:?}");
    let old = [("outdated", V::Bool(true)), ("marks", V::Arr(vec![s("something_new")]))];
    let old = obj(&cells.iter().map(|(k, v)| (*k, s(v))).chain(old).collect::<Vec<_>>());
    assert!(session.show_findings(&obj(&[("results", V::Arr(vec![old]))])));
    let lines = seen(&mut session, "findings-old-mark");
    assert!(at(&lines, "0.1 mm").is_some() && at(&lines, note).is_some(), "{lines:?}");
    assert!(lines.iter().all(|l| !l.contains("In tolerance")), "{lines:?}");
    // Codes come as sentences.
    for (code, words) in
        [("not_decided_yet", "Nobody has decided"), ("only_proposed_by_agent", "A decision is only proposed")]
    {
        let more =
            [("decision", s("NOT_EVALUATED")), ("reason", s(code)), ("marks", V::Arr(vec![s("decided_before")]))];
        let row = obj(&cells.iter().map(|(k, v)| (*k, s(v))).chain(more).collect::<Vec<_>>());
        assert!(session.show_findings(&obj(&[("results", V::Arr(vec![row]))])));
        let lines = seen(&mut session, &format!("findings-{code}"));
        assert!(at(&lines, words).is_some() && at(&lines, "There are earlier decisions").is_some(), "{lines:?}");
        assert!(lines.iter().all(|l| !l.contains('_')), "{lines:?}");
    }
}
