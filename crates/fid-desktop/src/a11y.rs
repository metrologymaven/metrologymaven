//! The shell's accessibility tree for the platform (REQ-VIZ.SHELL.DOCK.WINDOW-010).
use accesskit::{Action, Live, Node, NodeId, Rect, Role, Toggled, TreeId, TreeInfo, TreeUpdate};
use fid_shell::{AccessKitNode, AccessKitRole, AxAction, AxNode, AxNodeId, AxTree};

fn role(r: AccessKitRole) -> Role {
    match r {
        AccessKitRole::Window => Role::Window,
        AccessKitRole::Pane => Role::Pane,
        AccessKitRole::Region => Role::Region,
        AccessKitRole::Toolbar => Role::Toolbar,
        AccessKitRole::MenuBar => Role::MenuBar,
        AccessKitRole::Menu => Role::Menu,
        AccessKitRole::MenuItem => Role::MenuItem,
        AccessKitRole::Dialog => Role::Dialog,
        AccessKitRole::Group => Role::Group,
        AccessKitRole::Heading => Role::Heading,
        AccessKitRole::Button => Role::Button,
        AccessKitRole::Label => Role::Label,
        AccessKitRole::TextInput => Role::TextInput,
        AccessKitRole::PasswordInput => Role::PasswordInput,
        AccessKitRole::CheckBox => Role::CheckBox,
        AccessKitRole::ComboBox => Role::ComboBox,
        AccessKitRole::List => Role::List,
        AccessKitRole::ListItem => Role::ListItem,
        AccessKitRole::Tree => Role::Tree,
        AccessKitRole::TreeItem => Role::TreeItem,
        AccessKitRole::Table => Role::Table,
        AccessKitRole::Row => Role::Row,
        AccessKitRole::ColumnHeader => Role::ColumnHeader,
        AccessKitRole::RowHeader => Role::RowHeader,
        AccessKitRole::Cell => Role::Cell,
        AccessKitRole::Canvas => Role::Canvas,
        AccessKitRole::Status => Role::Status,
        AccessKitRole::Note => Role::Note,
        AccessKitRole::TabList => Role::TabList,
        AccessKitRole::Tab => Role::Tab,
        AccessKitRole::TabPanel => Role::TabPanel,
    }
}

fn id(id: AxNodeId) -> NodeId {
    NodeId(id.as_u64())
}

/// The actions that the shell's widgets offer.
const ACTIONS: [(AxAction, Action); 5] = [
    (AxAction::Click, Action::Click),
    (AxAction::Focus, Action::Focus),
    (AxAction::Collapse, Action::Collapse),
    (AxAction::Expand, Action::Expand),
    (AxAction::SetValue, Action::SetValue),
];

fn node(wire: &AccessKitNode, source: Option<&AxNode>) -> Node {
    let mut n = Node::new(role(wire.role));
    n.set_author_id(wire.author_id.as_str());
    n.set_label(wire.label.as_str());
    let b = wire.bounds;
    n.set_bounds(Rect { x0: b.x0, y0: b.y0, x1: b.x1, y1: b.y1 });
    n.set_children(wire.children.iter().map(|c| id(*c)).collect::<Vec<_>>());
    if let Some(v) = &wire.description {
        n.set_description(v.as_str());
    }
    if let Some(v) = &wire.value {
        n.set_value(v.as_str());
    }
    if let Some(v) = &wire.role_description {
        n.set_role_description(v.as_str());
    }
    if let Some(v) = &wire.state_description {
        n.set_state_description(v.as_str());
    }
    if let Some(v) = &wire.keyboard_shortcut {
        n.set_keyboard_shortcut(v.as_str());
    }
    if let Some(v) = wire.expanded {
        n.set_expanded(v);
    }
    if let Some(v) = wire.selected {
        n.set_selected(v);
    }
    match wire.toggled {
        Some("true") => n.set_toggled(Toggled::True),
        Some("mixed") => n.set_toggled(Toggled::Mixed),
        Some(_) => n.set_toggled(Toggled::False),
        None => {}
    }
    match wire.live {
        Some("polite") => n.set_live(Live::Polite),
        Some("assertive") => n.set_live(Live::Assertive),
        _ => {}
    }
    if let Some(p) = &wire.position {
        let size = |v: Option<u32>| v.map(|v| v as usize);
        if let Some(v) = size(p.level) {
            n.set_level(v);
        }
        if let Some(v) = size(p.position_in_set) {
            n.set_position_in_set(v);
        }
        if let Some(v) = size(p.size_of_set) {
            n.set_size_of_set(v);
        }
        if let Some(v) = size(p.row_index) {
            n.set_row_index(v);
        }
        if let Some(v) = size(p.row_count) {
            n.set_row_count(v);
        }
        if let Some(v) = size(p.column_index) {
            n.set_column_index(v);
        }
        if let Some(v) = size(p.column_count) {
            n.set_column_count(v);
        }
    }
    for (from, to) in ACTIONS {
        if wire.actions & from.bit_mask() != 0 {
            n.add_action(to);
        }
    }
    if let Some(state) = source.map(|s| &s.state) {
        if !state.enabled {
            n.set_disabled();
        }
        if state.read_only {
            n.set_read_only();
        }
        if state.hidden {
            n.set_hidden();
        }
        if state.busy {
            n.set_busy();
        }
        if state.required {
            n.set_required();
        }
        if state.modal {
            n.set_modal();
        }
    }
    n
}

/// The whole tree as one update.
pub fn tree_update(tree: &AxTree) -> TreeUpdate {
    let wire = tree.to_accesskit_update();
    let nodes = wire.nodes.iter().map(|(at, n)| (id(*at), node(n, tree.get_by_accesskit_id(*at)))).collect();
    let mut info = TreeInfo::new(id(tree.root_accesskit_id()));
    info.toolkit_name = Some(fid_shell::ACCESSKIT_TOOLKIT_NAME.into());
    info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
    TreeUpdate { nodes, tree: Some(info), tree_id: TreeId::ROOT, focus: id(wire.focus) }
}
