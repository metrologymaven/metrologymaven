//! `VIZ.SHELL.TREE.ELTREE`: the panel over a scripted port. The journal side of AC-2 runs over a
//! real project in `fid-desktop`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
use fid_canon::CValue as V;
use fid_shell::{
    AxRole, DockHost, ElementState, ElementTree, PanelHost, PanelScaleContext, ReadOnlyBadge, ReadOnlyInfo,
    ResultOutcome, SelectMode, ShellBus, TreeError, TreeRowModel, TreeStep, WidgetId, TREE_RENAME_CMD,
    TREE_VISIBILITY_CMD,
};
use fid_types::{CommandId, Digest};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

type Calls = Arc<Mutex<Vec<(String, V)>>>;

/// Answers each call with the next reply and keeps what was asked.
struct Script {
    replies: VecDeque<ApiReply>,
    calls: Calls,
}
impl BusPort for Script {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo { kind: PortKind::Cli, identity: "user:test".into(), session: "test".into() }
    }
    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Script
    }
    fn confirm_human(&mut self) -> Result<(), ApiError> {
        panic!("the panel asks for no confirmation")
    }
    fn call_cancellable(&mut self, call: &BusCall, _: Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
        self.calls.lock().unwrap().push((call.command.as_str().into(), call.params.clone()));
        self.replies.pop_front().expect("an unexpected call")
    }
}
fn bus(replies: Vec<ApiReply>) -> (ShellBus, Calls) {
    let calls = Calls::default();
    (ShellBus::new(Box::new(Script { replies: replies.into(), calls: calls.clone() })), calls)
}
fn json(s: &str) -> V {
    fid_canon::parse(s.as_bytes()).unwrap()
}
fn computed(s: &str) -> ApiReply {
    ApiReply::Computed { result: Some(json(s)) }
}
fn uid(n: u64) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}
fn row(id: u64, parent: Option<u64>, kind: &str, name: &str) -> TreeRowModel {
    TreeRowModel {
        entity_id: uid(id),
        parent: parent.map(uid),
        kind: kind.into(),
        name: name.into(),
        status: ResultOutcome::NotEvaluated,
        state: ElementState::Current,
        within: Vec::new(),
        visible: true,
    }
}
fn small() -> Vec<TreeRowModel> {
    vec![
        row(1, None, "group", "Datums"),
        row(2, Some(1), "element.plane", "Datum A"),
        row(3, Some(1), "group", "Bores"),
        row(4, Some(3), "element.cylinder", "Bore 1"),
        row(5, None, "element.point_set", "Scan"),
    ]
}
fn shown(tree: &ElementTree) -> Vec<String> {
    tree.shown().map(|id| tree.row(id).unwrap().name.clone()).collect()
}
fn ax(tree: ElementTree) -> fid_shell::AxTree {
    let mut host = DockHost::new(1);
    host.register(ElementTree::panel_decl(Arc::new(Mutex::new(tree))).unwrap()).unwrap();
    host.build_ax_tree(PanelScaleContext::default(), None).unwrap()
}

fn fixture() -> Vec<TreeRowModel> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/viz/tree-10k/tree.tsv");
    let text = std::fs::read_to_string(path).unwrap();
    let rows: Vec<_> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let f: Vec<&str> = l.splitn(5, '\t').collect();
            let parent = f[1].parse().ok().filter(|&p: &u64| p != 0);
            row(f[0].parse().unwrap(), parent, if f[2] == "part" { "group" } else { f[2] }, f[4])
        })
        .collect();
    assert_eq!(rows.len(), 10_000);
    rows
}

#[test]
fn ac1_ten_thousand_rows_scroll_expand_and_filter() {
    let mut tree = ElementTree::default();
    tree.set_rows(fixture()).unwrap();
    tree.set_max_visible_rows(40);
    let tree = Arc::new(Mutex::new(tree));
    let mut host = DockHost::new(1);
    host.register(ElementTree::panel_decl(tree.clone()).unwrap()).unwrap();
    let id = fid_shell::PanelId::parse("viz.tree").unwrap();
    let mut times = Vec::new();
    let mut frame = |act: &dyn Fn(&mut ElementTree)| {
        let start = Instant::now();
        act(&mut tree.lock().unwrap());
        let nodes = host.render_panel(&id).unwrap();
        times.push(start.elapsed().as_secs_f64() * 1e3);
        nodes.iter().map(|n| n.children.len()).max().unwrap()
    };
    // Only the rows in view become widgets, whatever the tree holds.
    assert_eq!(frame(&|t| t.expand_all()), 40);
    for i in 0..200 {
        assert_eq!(frame(&|t| t.set_scroll_offset(i * 50)), 40);
    }
    for text in ["c", "cy", "cyl", "cylinder 12"] {
        assert!(frame(&|t| t.set_filter(text).unwrap()) > 0);
    }
    frame(&|t| t.set_filter("").unwrap());
    frame(&|t| t.collapse_all());
    times.sort_by(f64::total_cmp);
    // The 33 ms budget is for the H1 profile and an optimised build; this host reports only.
    println!("tree-10k frame: p50 {:.3} ms, p95 {:.3} ms", times[times.len() / 2], times[times.len() * 95 / 100]);
}

#[test]
fn ac2_a_rename_is_one_command_and_the_tree_waits_for_the_project() {
    let (mut port, calls) = bus(vec![ApiReply::Committed { entry: Digest::from_bytes([7; 32]), result: None }]);
    let mut tree = ElementTree::default();
    tree.set_rows(small()).unwrap();
    tree.begin_rename(&uid(5)).unwrap();
    assert_eq!(tree.renaming(), Some((uid(5).as_str(), "Scan")));
    tree.set_rename_text("Plate scan");
    let reply = tree.commit_rename(&mut port).unwrap().unwrap();
    assert_eq!(reply.outcome, fid_surface::Outcome::Committed);
    let calls = calls.lock().unwrap();
    let args = json(&format!(r#"{{"id":"{}","name":"Plate scan"}}"#, uid(5)));
    assert_eq!(*calls, [(TREE_RENAME_CMD.to_string(), args)]);
    assert_eq!(tree.row(&uid(5)).unwrap().name, "Scan");
    // Nothing is sent when the name stays, or when the edit is given up.
    tree.begin_rename(&uid(5)).unwrap();
    assert!(tree.commit_rename(&mut port).unwrap().is_none());
    tree.begin_rename(&uid(5)).unwrap();
    tree.cancel_rename();
    assert!(tree.commit_rename(&mut port).unwrap().is_none());
}

#[test]
fn a_refresh_reads_every_page_and_names_the_groups() {
    let item = |n: u64, parent: u64, state: &str| {
        format!(
            r#"{{"id":"{}","name":{{"text":"e{n}","untrusted":true}},"parent":"{}","stage":"s","state":"{state}","type":"element.plane","visible":true}}"#,
            uid(n),
            uid(parent)
        )
    };
    // As `project.describe_element@1` answers: the names of the groups, without their IDs.
    let path = r#"{"group_path":[{"text":"Outer","untrusted":true},{"text":"Inner","untrusted":true}]}"#;
    let (mut port, calls) = bus(vec![
        computed(&format!(r#"{{"elements":[{}],"next":"more"}}"#, item(3, 2, "current"))),
        computed(&format!(r#"{{"elements":[{},{}],"next":null}}"#, item(4, 2, "outdated"), item(5, 9, "current"))),
        computed(path),
        computed(r#"{"group_path":[]}"#),
    ]);
    let mut tree = ElementTree::default();
    tree.refresh(&mut port).unwrap();
    assert_eq!(shown(&tree), ["Inner", "e3", "e4", "e5"]);
    assert_eq!(tree.row(&uid(2)).unwrap().within, ["Outer"]);
    // The panel shows the group above; the stored name stays its own.
    assert_eq!(tree.label(&uid(2)).as_deref(), Some("Outer / Inner"));
    assert_eq!(tree.row(&uid(4)).unwrap().status, ResultOutcome::Stale);
    assert_eq!(calls.lock().unwrap()[1].1, json(r#"{"page_token":"more"}"#));
    // A failed read leaves the rows as they were.
    let (mut port, _) = bus(vec![computed("{}")]);
    assert_eq!(tree.refresh(&mut port).unwrap_err().code(), "malformed_result");
    assert_eq!(tree.len(), 4);
}

#[test]
fn ac3_control_and_bidi_characters_of_a_name_are_visible() {
    let mut tree = ElementTree::default();
    tree.set_rows(vec![row(1, None, "element.plane", "<b>x</b>\u{202e}")]).unwrap();
    let ax = ax(tree);
    let node = ax.get_str(&format!("viz.tree/{}", uid(1))).unwrap();
    assert_eq!(node.name, "<b>x</b>\\u{202e}");
}

struct OneLocked;
impl ReadOnlyInfo for OneLocked {
    fn read_only(&self, id: &str) -> Option<ReadOnlyBadge> {
        (id == uid(2)).then(|| ReadOnlyBadge {
            command: CommandId::parse("cmm.measure_plane@1").unwrap(),
            principal: PrincipalKind::Device,
            entry: Digest::from_bytes([0xab; 32]),
        })
    }
}

#[test]
fn ac4_a_read_only_row_says_who_made_it_and_refuses_edits() {
    let (mut port, calls) = bus(vec![]);
    let mut tree = ElementTree::new(Box::new(OneLocked));
    tree.set_rows(small()).unwrap();
    let refused = TreeError::ReadOnly { entity_id: uid(2), command: "cmm.measure_plane@1".into() };
    assert_eq!(tree.begin_rename(&uid(2)).unwrap_err(), refused);
    assert_eq!(tree.rename(&mut port, &uid(2), "x").unwrap_err(), refused);
    assert_eq!(tree.move_to(&mut port, &[&uid(5), &uid(2)], &uid(3)).unwrap_err(), refused);
    assert_eq!(tree.set_visible(&mut port, "main", &[&uid(2)], false).unwrap_err(), refused);
    assert!(calls.lock().unwrap().is_empty());
    let ax = ax(tree);
    let badge = ax.get_str(&format!("viz.tree/{}/read_only", uid(2))).unwrap();
    let text = badge.attrs.description.clone().unwrap();
    for part in ["cmm.measure_plane@1", "device", &format!("sha256:{}", "ab".repeat(32))] {
        assert!(text.contains(part), "{text}");
    }
    let act = ax.get_str(&format!("viz.tree/{}/visibility", uid(2))).unwrap();
    assert!(!act.state.enabled);
    assert!(ax.get_str(&format!("viz.tree/{}/read_only", uid(4))).is_none());
}

#[test]
fn ac5_rows_and_actions_have_stable_ids_and_commands() {
    let mut tree = ElementTree::default();
    tree.set_rows(small()).unwrap();
    let ax = ax(tree);
    for n in 1..=5 {
        let node = ax.get_str(&format!("viz.tree/{}", uid(n))).unwrap();
        assert_eq!(node.role, AxRole::TreeItem);
        assert_eq!(node.attrs.entity_id, Some(uid(n)));
        let act = ax.get_str(&format!("viz.tree/{}/visibility", uid(n))).unwrap();
        assert_eq!(act.attrs.command.as_ref().unwrap().as_str(), "view.set_visibility@1");
    }
    // The chip has an icon and a text, never the colour alone.
    // An element carries no decision, so it has no chip; one that is out of date says so.
    assert!(ax.get_str(&format!("viz.tree/{}/status", uid(2))).is_none());
    assert!(WidgetId::parse(&format!("viz.tree/{}", uid(1))).is_ok());
}

#[test]
fn keys_walk_the_tree_and_selection_follows() {
    let mut tree = ElementTree::default();
    tree.set_rows(small()).unwrap();
    let name = |t: &ElementTree| t.focused().map(|id| t.row(id).unwrap().name.clone()).unwrap_or_default();
    tree.step(TreeStep::Down, SelectMode::Replace);
    assert_eq!(name(&tree), "Datums");
    for (step, at) in [
        (TreeStep::Right, "Datum A"),
        (TreeStep::Down, "Bores"),
        (TreeStep::Left, "Bores"),
        (TreeStep::Down, "Scan"),
        (TreeStep::Up, "Bores"),
        (TreeStep::Left, "Datums"),
        (TreeStep::End, "Scan"),
        (TreeStep::Home, "Datums"),
    ] {
        tree.step(step, SelectMode::Replace);
        assert_eq!(name(&tree), at, "{step:?}");
    }
    tree.select(&uid(2), SelectMode::Replace).unwrap();
    tree.step(TreeStep::Down, SelectMode::Extend);
    assert_eq!(tree.selection().iter().cloned().collect::<Vec<_>>(), [uid(2), uid(3)]);
    tree.select(&uid(2), SelectMode::Toggle).unwrap();
    assert_eq!(tree.selection().len(), 1);
    assert_eq!(tree.select("nope", SelectMode::Replace).unwrap_err().code(), "UnknownRow");
}

#[test]
fn hiding_a_group_hides_the_elements_in_it() {
    let (mut port, calls) = bus(vec![ApiReply::Committed { entry: Digest::from_bytes([7; 32]), result: None }]);
    let mut tree = ElementTree::default();
    tree.set_rows(small()).unwrap();
    tree.set_visible(&mut port, "main", &[&uid(1)], false).unwrap();
    let args = json(&format!(r#"{{"viewport":"main","op":"hide","entities":["{}","{}"]}}"#, uid(2), uid(4)));
    assert_eq!(*calls.lock().unwrap(), [(TREE_VISIBILITY_CMD.to_string(), args)]);
}

#[test]
fn a_filter_keeps_the_groups_above_a_match() {
    let mut tree = ElementTree::default();
    tree.set_rows(small()).unwrap();
    tree.collapse_all();
    assert_eq!(shown(&tree), ["Datums", "Scan"]);
    tree.set_filter("BORE 1").unwrap();
    assert_eq!(shown(&tree), ["Datums", "Bores", "Bore 1"]);
    tree.set_filter("").unwrap();
    assert_eq!(shown(&tree), ["Datums", "Scan"]);
    assert_eq!(tree.set_filter(&"x".repeat(257)).unwrap_err().code(), "FilterTooLong");
}

#[test]
fn a_cycle_of_groups_is_still_shown_once() {
    let mut tree = ElementTree::default();
    tree.set_rows(vec![row(1, Some(2), "group", "a"), row(2, Some(1), "group", "b")]).unwrap();
    tree.expand_all();
    assert_eq!(shown(&tree).len(), 2);
    let twice = vec![row(1, None, "group", "a"), row(1, None, "group", "b")];
    assert_eq!(tree.set_rows(twice).unwrap_err().code(), "DuplicateRow");
    assert_eq!(tree.len(), 2);
}

#[test]
fn a_menu_offers_registry_commands_that_take_an_element() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let (port, _) = bus(vec![]);
    let port = port.with_manifest_bytes(&manifest.bytes).unwrap();
    let mut tree = ElementTree::new(Box::new(OneLocked));
    tree.set_rows(small()).unwrap();
    let menu = |id| -> BTreeMap<String, bool> {
        tree.context_commands(&port, id).into_iter().map(|(c, on)| (c.as_str().to_string(), on)).collect()
    };
    let (open, locked) = (menu(&uid(5)), menu(&uid(2)));
    assert!(open[TREE_RENAME_CMD] && open["project.describe_element@1"]);
    assert!(!locked[TREE_RENAME_CMD] && locked["project.describe_element@1"]);
}

#[test]
fn a_row_opens_with_its_first_children_and_stays_as_it_was_put() {
    let mut tree = ElementTree::default();
    let scan = || row(1, None, "scan.mesh", "Scan");
    let field = |id| row(id, Some(1), "scan.field", "Deviation");
    tree.set_rows(vec![scan()]).unwrap();
    tree.set_rows(vec![scan(), field(2)]).unwrap();
    assert_eq!(shown(&tree), ["Scan", "Deviation"]);
    tree.set_open(&uid(1), false).unwrap();
    tree.set_rows(vec![scan(), field(2), field(3)]).unwrap();
    assert_eq!(shown(&tree), ["Scan"]);
    tree.set_open(&uid(1), true).unwrap();
    let mut stale = field(3);
    stale.status = ResultOutcome::Stale;
    tree.set_rows(vec![scan(), field(2), stale]).unwrap();
    let ax = ax(tree);
    // Only what is out of date has a status, and a field has no shape to hide.
    let has = |n: u64, what: &str| ax.get_str(&format!("viz.tree/{}/{what}", uid(n))).is_some();
    assert_eq!([has(1, "status"), has(2, "status"), has(3, "status")], [false, false, true]);
    assert_eq!([has(1, "visibility"), has(2, "visibility")], [true, false]);
}

#[test]
fn a_failed_element_says_failed_and_a_group_is_shown_while_anything_in_it_is() {
    let mut rows = small();
    rows[1].state = ElementState::Failed;
    rows[3].state = ElementState::NotComputed;
    for i in [1, 3] {
        rows[i].visible = false;
    }
    let mut made = row(6, Some(4), "scan.mesh", "Surface");
    rows.push(row(7, Some(4), "scan.field", "Deviation"));
    rows.push(made.clone());
    let mut tree = ElementTree::default();
    tree.set_rows(rows.clone()).unwrap();
    // The surface made from the hidden bore is still shown, so its groups are.
    assert_eq!([1, 3].map(|n| tree.row(&uid(n)).unwrap().visible), [true, true]);
    let mut shapes = tree.shapes(&uid(1));
    shapes.sort();
    assert_eq!(shapes, [2, 4, 6].map(uid));
    assert_eq!(tree.shapes(&uid(4)), [uid(4)]);
    made.visible = false;
    rows.pop();
    rows.push(made);
    tree.set_rows(rows).unwrap();
    assert_eq!([1, 3].map(|n| tree.row(&uid(n)).unwrap().visible), [false, false]);
    let ax = ax(tree);
    let chip = |n: u64| ax.get_str(&format!("viz.tree/{}/status", uid(n))).map(|c| c.name.clone());
    assert_eq!([chip(2), chip(4)], [Some("[!] Failed".into()), Some("[ ] Not computed".into())]);
}
