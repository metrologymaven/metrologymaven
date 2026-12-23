//! Layout of the nodes of a panel by their role.
use super::*;
use fid_shell::{AxRole, CheckedState, UiRole};

/// The parts a node is drawn as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Table,
    Tree,
    List,
    Group,
    Leaf,
}

/// The state of a list whose items are lines to read and not rows to choose from.
pub(crate) const LINES: &str = "lines";
/// The texts of a row, broken into lines.
struct RowLines {
    name: Vec<String>,
    beside: Vec<String>,
    last: String,
    /// Where the second column begins; none when it stands below the first.
    split: Option<f32>,
}
impl RowLines {
    fn lines(&self) -> usize {
        if self.split.is_some() {
            1
        } else {
            self.name.len() + self.beside.len()
        }
    }
}
/// The width of a panel that stands alone, in logical pixels.
const COLUMN: f32 = 600.;

fn kind(node: &UiNode) -> Kind {
    match node.role {
        UiRole::Table => Kind::Table,
        UiRole::Tree => Kind::Tree,
        _ if node.children.is_empty() => Kind::Leaf,
        _ if node.ax.role_override == Some(AxRole::List) => Kind::List,
        _ => Kind::Group,
    }
}

/// What a leaf shows: a value of record shows its value.
pub(super) fn text(node: &UiNode) -> &str {
    match (&node.ax.role_override, &node.ax.value) {
        (Some(AxRole::ValueOfRecord | AxRole::TextField | AxRole::ComboBox), Some(v)) if !v.is_empty() => v,
        _ => &node.label,
    }
}

/// A control whose content does not say what it is for.
fn is_field(node: &UiNode) -> bool {
    matches!(node.ax.role_override, Some(AxRole::TextField | AxRole::ComboBox))
}

/// Whether a group has a field, or groups that do.
fn has_field(node: &UiNode) -> bool {
    is_field(node) || node.children.iter().any(has_field)
}

pub(super) fn is_button(node: &UiNode) -> bool {
    node.role == UiRole::Button && node.ax.role_override != Some(AxRole::ListItem)
}
pub(super) fn is_chip(node: &UiNode) -> bool {
    node.role == UiRole::Status && node.border.is_some()
}

/// The colour keys of a viewport, `key` and `key_2` and so on, lie over it.
fn is_overlay(node: &UiNode) -> bool {
    let name = node.widget_id.rsplit('/').next().unwrap_or_default();
    name.strip_prefix("key").is_some_and(|n| n.is_empty() || n.starts_with('_'))
}

impl Painter<'_> {
    /// The nodes of a panel in its body, scrolled. A viewport slot takes the height that the
    /// other nodes leave. Returns the size of the content.
    pub(super) fn panel(&mut self, panel: &PanelContent, body: Rect) -> [f32; 2] {
        let d = self.dims;
        let slot = panel.nodes.iter().find(|n| n.is_viewport_slot);
        // The tab shows the title.
        let first =
            !self.column && panel.nodes.first().is_some_and(|n| n.role == UiRole::Heading && n.label == panel.title);
        let nodes = &panel.nodes[usize::from(first)..];
        if first {
            if let (Some(node), Some(tab)) = (panel.nodes.first(), self.hits.last().map(|h| h.rect)) {
                self.bounds.insert(node.widget_id.clone(), tab);
            }
        }
        if let Some(slot) = slot {
            let (over, rest): (Vec<&UiNode>, Vec<&UiNode>) =
                nodes.iter().filter(|n| !n.is_viewport_slot).partition(|n| is_overlay(n));
            let inner = Rect::new(body.x + d.pad, body.y, (body.w - 2. * d.pad).max(0.), body.h);
            let used = if rest.is_empty() { 0. } else { self.stack(&rest, inner, body) + d.gap };
            let rect = Rect { y: body.y + used, h: (body.h - used).max(0.), ..body };
            self.canvas.punch(rect, body);
            self.place(slot, rect, body);
            if let (Some(panel), false) = (self.panel.clone(), rect.is_empty()) {
                self.viewports.push(ViewportSlot { panel, widget: slot.widget_id.clone(), rect });
            }
            for node in over {
                self.overlay(node, rect, &panel.samples);
            }
            return [body.w, body.h];
        }
        let nodes: Vec<&UiNode> = nodes.iter().collect();
        let mut w = (body.w - 2. * d.pad).max(0.);
        let mut above = 0.;
        if self.column {
            // Lines of a length that is easy to read, a little below the top edge.
            w = w.min(COLUMN * d.unit).round();
            above = (body.h * 0.06).round();
        }
        let x = (body.x + (body.w - w) / 2.).round();
        let inner = Rect::new(x, body.y + above - panel.scroll[1], w, body.h);
        self.scroll_x = panel.scroll[0];
        self.widest = 0.;
        let height = above + self.stack(&nodes, inner, body) + d.pad;
        let width = self.widest.max(body.w);
        self.scrollbar(body, height, panel.scroll[1]);
        [width, height]
    }

    /// A list in a box at the lower left of a viewport, with a colour sample before each text.
    fn overlay(&mut self, list: &UiNode, slot: Rect, samples: &BTreeMap<String, (Rgb8, Pattern)>) {
        let d = self.dims;
        let side = (d.font * 1.1).round();
        let mut lines = vec![list];
        lines.extend(&list.children);
        // A long name in the title takes no room from the part: it is cut, and its hint has the whole.
        let wide = |fonts: &Fonts, n: &UiNode| fonts.width(Face::Regular, d.font, &n.label).ceil();
        let rows = list.children.iter().map(|n| wide(self.fonts, n)).fold(0., f32::max);
        let title = wide(self.fonts, list).min(rows.max(0.3 * slot.w));
        let widest = rows.max(title);
        let tall = |n: &UiNode| if is_button(n) { d.row } else { d.line };
        let size = [widest + side + 3. * d.pad, lines.iter().map(|n| tall(n)).sum::<f32>() + d.pad];
        // Beside the keys that are there already.
        let left = self.beside_keys.max(slot.x);
        let at = Rect::new(left + d.pad, slot.bottom() - size[1] - d.pad, size[0], size[1]);
        // A viewport too small for the key shows the scene alone.
        if at.y < slot.y + d.pad || at.right() > slot.right() {
            return;
        }
        self.beside_keys = at.right();
        let (edge, under) = (self.colour(UiStyleToken::BorderSubtle), self.colour(UiStyleToken::SurfaceRaised));
        self.canvas.fill(at.inset(-d.unit.max(1.)), edge, slot);
        self.canvas.fill(at, under, slot);
        self.place(list, at, slot);
        let ink = self.colour(UiStyleToken::TextPrimary);
        let mut y = at.y + d.pad / 2.;
        for (i, node) in lines.into_iter().enumerate() {
            let row = Rect::new(at.x + d.pad, y, at.w - 2. * d.pad, tall(node));
            y += row.h;
            if is_button(node) {
                self.leaf_node(node, row, slot);
                continue;
            }
            let mut text = row;
            if i > 0 {
                self.place(node, row, slot);
                if let Some((colour, pattern)) = samples.get(&node.widget_id) {
                    let sample = Rect::new(row.x, (row.y + (row.h - side) / 2.).round(), side, side);
                    self.canvas.fill(sample, *colour, slot);
                    match pattern {
                        Pattern::Plain => {}
                        Pattern::Hatched => self.hatch(sample, slot),
                        Pattern::Crossed(tones) => self.cross(sample, tones.to_owned(), slot),
                        Pattern::NoData(second) => self.chequer(sample, *second, slot),
                    }
                    self.canvas.frame(sample, d.unit.max(1.), edge, slot);
                }
                text.x += side + d.pad;
                text.w -= side + d.pad;
            }
            let face = if i == 0 { Face::Bold } else { Face::Regular };
            self.label(&node.label, face, d.font, text, ink, slot);
        }
    }

    /// Diagonal lines, as the 3D view draws them.
    fn hatch(&mut self, rect: Rect, clip: Rect) {
        let ink = self.colour(UiStyleToken::TextPrimary);
        for y in 0..rect.h as u32 {
            for x in (0..rect.w as u32).filter(|x| (x + y) % 8 < 2) {
                self.canvas.fill(Rect::new(rect.x + x as f32, rect.y + y as f32, 1., 1.), ink, clip);
            }
        }
    }

    /// Crossed lines, as the 3D view draws them in every theme.
    fn cross(&mut self, rect: Rect, [dark, light]: [Rgb8; 2], clip: Rect) {
        for y in 0..rect.h as u32 {
            for x in 0..rect.w as u32 {
                if let Some(grey) = fid_view::draw::outside_mark(x, y) {
                    let ink = if grey > 0.5 { light } else { dark };
                    self.canvas.fill(Rect::new(rect.x + x as f32, rect.y + y as f32, 1., 1.), ink, clip);
                }
            }
        }
    }

    /// Squares of the second colour, as the 3D view draws them in every theme.
    fn chequer(&mut self, rect: Rect, ink: Rgb8, clip: Rect) {
        for y in (0..rect.h as u32).step_by(4) {
            for x in (0..rect.w as u32).step_by(4).filter(|x| (x / 4 + y / 4) % 2 == 0) {
                let square = Rect::new(rect.x + x as f32, rect.y + y as f32, 4., 4.).intersect(rect);
                self.canvas.fill(square, ink, clip);
            }
        }
    }

    fn scrollbar(&mut self, body: Rect, content: f32, offset: f32) {
        if content <= body.h + 1. {
            return;
        }
        let w = (6. * self.dims.unit).round();
        let track = Rect::new(body.right() - w, body.y, w, body.h);
        let h = (body.h * body.h / content).max(2. * w);
        let at = (offset / (content - body.h)).clamp(0., 1.) * (body.h - h);
        let ink = self.colour(UiStyleToken::BorderStrong);
        self.canvas.round(Rect::new(track.x, track.y + at, w - self.dims.unit, h), w / 2., ink, body);
    }

    /// Blocks one under the other. Leaves in a row share lines. Returns the height used.
    pub(super) fn stack(&mut self, nodes: &[&UiNode], area: Rect, clip: Rect) -> f32 {
        let d = self.dims;
        let mut y = area.y + d.gap;
        for (i, node) in nodes.iter().enumerate() {
            // Room before a new part.
            if self.column && i > 0 && node.role == UiRole::Heading {
                y += 2. * d.pad;
            }
            let rect = Rect::new(area.x, y, area.w, 0.);
            y += self.block(node, rect, clip) + d.gap;
        }
        y - area.y - d.gap
    }

    fn block(&mut self, node: &UiNode, at: Rect, clip: Rect) -> f32 {
        let d = self.dims;
        let h = match kind(node) {
            Kind::Table => self.table(node, at, clip),
            Kind::Tree => {
                let mut y = at.y;
                // One rule for the whole tree, so that its chips line up.
                self.short_chips = node.children.iter().any(|item| self.is_tight(item, at));
                for item in &node.children {
                    self.tree_item(item, Rect { y, h: d.row, ..at }, clip);
                    y += d.row;
                }
                y - at.y
            }
            // Lines to read, which take the height they need.
            Kind::List if node.state_summary == LINES => {
                let inner: Vec<&UiNode> = node.children.iter().collect();
                let before = std::mem::replace(&mut self.whole, true);
                let h = self.stack(&inner, Rect { y: at.y - d.gap, ..at }, clip);
                self.whole = before;
                h
            }
            Kind::List => {
                let mut y = at.y;
                // A sentence in a row is read to its end.
                let before = std::mem::replace(&mut self.whole, true);
                let line = self.colour(UiStyleToken::BorderSubtle);
                for item in &node.children {
                    let h = if item.children.is_empty() {
                        self.leaf_node(item, Rect { y, h: d.row, ..at }, clip);
                        d.row
                    } else {
                        self.block(item, Rect { y, ..at }, clip) + d.gap
                    };
                    self.canvas.fill(Rect::new(at.x, y + h - 1., at.w, 1.), line, clip);
                    y += h + 1.;
                }
                self.whole = before;
                y - at.y
            }
            // Entries that belong together: their common name, and below it each with its own.
            Kind::Group if self.named_fields && has_field(node) => {
                let ink = self.colour(UiStyleToken::TextPrimary);
                self.label(&node.label, Face::Bold, d.font, Rect { h: d.line, ..at }, ink, clip);
                let inner: Vec<&UiNode> = node.children.iter().collect();
                let within = Rect::new(at.x + d.pad, at.y + d.line - d.gap, (at.w - d.pad).max(0.), at.h);
                d.line + self.stack(&inner, within, clip)
            }
            Kind::Group if node.children.iter().all(|c| c.children.is_empty()) => {
                let leaves: Vec<&UiNode> = node.children.iter().collect();
                self.wrap(&leaves, at, clip)
            }
            Kind::Group => {
                let inner: Vec<&UiNode> = node.children.iter().collect();
                self.stack(&inner, Rect { y: at.y - d.gap, ..at }, clip)
            }
            Kind::Leaf if self.named_fields && is_field(node) => {
                let ink = self.colour(UiStyleToken::TextSecondary);
                let name = if node.ax.required { format!("{} *", node.label) } else { node.label.clone() };
                self.label(&name, Face::Regular, d.font, Rect { h: d.line, ..at }, ink, clip);
                // The name is above the field, so an empty field shows nothing.
                let value = UiNode { label: String::new(), ..node.clone() };
                let mut line = Rect { y: at.y + d.line, h: d.row, ..at };
                for side in self.beside.get(&node.widget_id).cloned().unwrap_or_default() {
                    let w = self.natural(&side).max(3. * d.row).min(line.w / 2.);
                    line.w -= w + d.gap;
                    self.leaf_node(&side, Rect { x: line.right() + d.gap, w, ..line }, clip);
                }
                self.leaf_node(&value, line, clip);
                d.line + d.row
            }
            Kind::Leaf if self.rows.contains_key(&node.widget_id) => {
                let lines = self.row_lines(&node.widget_id, at.w - 2. * d.pad).map_or(1, |r| r.lines());
                let h = d.row + lines.saturating_sub(1) as f32 * d.line;
                self.leaf_node(node, Rect { h, ..at }, clip);
                h
            }
            Kind::Leaf if is_button(node) || is_chip(node) => self.wrap(&[node], at, clip),
            Kind::Leaf if node.interactive => {
                self.leaf_node(node, Rect { h: d.row, ..at }, clip);
                d.row
            }
            Kind::Leaf => return self.paragraph(node, at, clip),
        };
        if kind(node) != Kind::Leaf {
            self.place(node, Rect { h, ..at }, clip);
        }
        h
    }

    /// The natural width of a leaf.
    pub(super) fn natural(&self, node: &UiNode) -> f32 {
        let d = self.dims;
        let mark = if node.ax.checked.is_some() { (d.font * 0.9).round() + d.gap } else { 0. };
        let w = self.fonts.width(self.face(node), d.font, text(node)).ceil() + mark;
        if is_button(node) {
            (w + 2. * d.pad).max(d.row)
        } else if is_chip(node) && node.widget_id.starts_with("viz.rail/") {
            // The steps stay where they are when a state changes. A longer one is cut, and the pointer shows it whole.
            self.fonts.width(Face::Regular, d.font, "[ ] Partly done").ceil() + 2. * d.pad
        } else if is_chip(node) {
            w + 2. * d.pad
        } else {
            w
        }
    }

    pub(super) fn face(&self, node: &UiNode) -> Face {
        match node.role {
            UiRole::Heading | UiRole::ColumnHeader => Face::Bold,
            _ => Face::Regular,
        }
    }

    /// Leaves side by side, on as many lines as they need.
    fn wrap(&mut self, nodes: &[&UiNode], at: Rect, clip: Rect) -> f32 {
        let d = self.dims;
        let (mut x, mut y) = (at.x, at.y);
        for (i, node) in nodes.iter().enumerate() {
            let w = self.natural(node).min(at.w);
            // The last text takes the rest of its line instead of a new one.
            let rest = at.right() - x;
            let cut = !self.whole && !node.interactive && !is_chip(node) && rest >= w.min(160. * d.unit);
            if x > at.x && w > rest && !cut {
                x = at.x;
                y += d.row + d.gap;
            }
            // What is wider than a whole line takes several: its end can be what tells it from others.
            if self.natural(node) > at.w && (is_button(node) || (self.whole && !is_chip(node))) {
                let h = self.tall(node, Rect { x: at.x, y, ..at }, clip);
                y += h - d.row;
                x = at.right();
                continue;
            }
            let w = w.min(at.right() - x);
            self.leaf_node(node, Rect::new(x, y, w, d.row), clip);
            x += w + if i + 1 < nodes.len() { d.pad } else { 0. };
        }
        y + d.row - at.y
    }

    /// A leaf with its text in as many lines as it needs. Returns the height.
    fn tall(&mut self, node: &UiNode, at: Rect, clip: Rect) -> f32 {
        let d = self.dims;
        let (pad, mark) = (self.natural(node), self.fonts.width(self.face(node), d.font, text(node)).ceil());
        let lines = self.fonts.lines(self.face(node), d.font, text(node), (at.w - (pad - mark)).max(d.font));
        let more = lines.len().saturating_sub(1) as f32;
        let h = d.row + more * d.line;
        self.leaf_lines(node, Rect { h, ..at }, clip, &lines);
        h
    }

    /// The texts of a button that is a row of columns, in a width: side by side where they fit, and
    /// otherwise the name above the other two, whole. Its end can be what tells it from others.
    fn row_lines(&self, id: &str, w: f32) -> Option<RowLines> {
        let d = self.dims;
        let [name, beside, last] = self.rows.get(id)?;
        let width = |face, text: &str| self.fonts.width(face, d.font, text).ceil();
        let end = width(Face::Regular, last);
        let split = ((w - end - d.pad) * 0.55).round();
        let fits = width(Face::Bold, name) <= split - d.pad && width(Face::Regular, beside) <= w - end - d.pad - split;
        let broken = |face, text: &str, w: f32| self.fonts.lines(face, d.font, text, w.max(d.font));
        Some(if fits {
            RowLines { name: vec![name.clone()], beside: vec![beside.clone()], last: last.clone(), split: Some(split) }
        } else {
            let beside = broken(Face::Regular, beside, w - end - d.pad);
            RowLines { name: broken(Face::Bold, name, w), beside, last: last.clone(), split: None }
        })
    }

    /// Text that may take several lines.
    fn paragraph(&mut self, node: &UiNode, at: Rect, clip: Rect) -> f32 {
        let mut d = self.dims;
        // The greeting stands above everything else in its column.
        if self.column && node.role == UiRole::Heading && !std::mem::replace(&mut self.greeted, true) {
            (d.font, d.line) = ((d.font * 1.5).round(), (d.line * 1.5).round());
        }
        let face = self.face(node);
        let ink = self.ink(node);
        let lines = self.fonts.lines(face, d.font, text(node), at.w);
        let mut y = at.y;
        for (i, line) in lines.iter().enumerate() {
            self.signed = i == 0 && node.role == UiRole::Status;
            self.label(line, face, d.font, Rect { y, h: d.line, ..at }, ink, clip);
            y += d.line;
        }
        self.signed = false;
        self.place(node, Rect { h: y - at.y, ..at }, clip);
        y - at.y
    }

    fn ink(&self, node: &UiNode) -> Rgb8 {
        if self.named_fields && node.widget_id.contains("/error/") {
            return self.colour(UiStyleToken::StatusNonconforms);
        }
        self.colour(if node.ax.disabled { UiStyleToken::TextMuted } else { node.fg })
    }

    /// One leaf in a given rectangle.
    pub(super) fn leaf_node(&mut self, node: &UiNode, rect: Rect, clip: Rect) {
        self.leaf_lines(node, rect, clip, &[]);
    }
    /// The same with its text in lines that were broken before; without any, on one line.
    fn leaf_lines(&mut self, node: &UiNode, rect: Rect, clip: Rect, lines: &[String]) {
        self.signed = node.role == UiRole::Status;
        self.leaf_text(node, rect, clip, lines);
        self.signed = false;
    }
    fn leaf_text(&mut self, node: &UiNode, rect: Rect, clip: Rect, lines: &[String]) {
        self.place(node, rect, clip);
        if rect.intersect(clip).is_empty() {
            return;
        }
        if node.role == UiRole::TreeItem {
            return self.tree_item(node, rect, clip);
        }
        let d = self.dims;
        let ink = self.ink(node);
        let hover = node.interactive && self.look.hover == Some(node.widget_id.as_str());
        let field = node.ax.role_override == Some(AxRole::TextField);
        let choice = node.ax.role_override == Some(AxRole::ComboBox) && !node.ax.read_only;
        let wrong = self.named_fields && self.wrong.contains(&node.widget_id);
        let mut inner = rect;
        if is_button(node) || is_chip(node) || field {
            let bounds = if is_chip(node) { chip(rect, d) } else { rect.inset(d.unit) };
            let radius = if is_chip(node) { bounds.h / 2. } else { 4. * d.unit };
            // The line at the lower edge only tells: an outline there would look like a button.
            let tells = is_chip(node) && node.widget_id.starts_with("shell.status_bar/");
            let edge = if tells { node.bg } else { node.border.unwrap_or(UiStyleToken::BorderSubtle) };
            let edge = self.colour(edge);
            // A filled button keeps its fill: its text is made for it.
            let plain = matches!(node.bg, UiStyleToken::SurfaceRaised | UiStyleToken::SurfaceBase);
            let under = if field || (hover && plain) { UiStyleToken::SurfaceSunken } else { node.bg };
            let edge = if wrong { self.colour(UiStyleToken::StatusNonconforms) } else { edge };
            self.canvas.round(bounds, radius, edge, clip);
            let fill = self.colour(under);
            let border = if wrong { 2. * d.unit } else { d.unit };
            self.canvas.round(bounds.inset(border.max(1.)), radius - border, fill, clip);
            inner = Rect::new(rect.x + d.pad, rect.y, (rect.w - 2. * d.pad).max(0.), rect.h);
            // A field that opens a list has an arrow down at its end.
            if self.named_fields && choice {
                let half = (d.font * 0.3).round().max(2.);
                inner.w = (inner.w - 2. * half - d.gap).max(0.);
                let (x, y) = (rect.right() - d.pad - 2. * half, (rect.y + (rect.h - half) / 2.).round());
                for row in 0..half as u32 {
                    let r = row as f32;
                    self.canvas.fill(Rect::new(x + r, y + r, 2. * (half - r), 1.), ink, clip);
                }
            }
        } else if hover || node.ax.selected == Some(true) {
            let under = if hover { UiStyleToken::SurfaceSunken } else { UiStyleToken::BrandSubtle };
            let fill = self.colour(under);
            self.canvas.fill(rect, fill, clip);
        }
        if node.interactive && node.state_summary == "choice" {
            // Room for the frame of the focus.
            inner = Rect::new(rect.x + d.pad, rect.y, (rect.w - 2. * d.pad).max(0.), rect.h);
        }
        if let Some(state) = node.ax.checked {
            let side = (d.font * 0.9).round();
            let at = Rect::new(inner.x, (rect.y + (rect.h - side) / 2.).round(), side, side);
            let edge = self.colour(UiStyleToken::BorderStrong);
            self.canvas.frame(at, d.unit.max(1.), edge, clip);
            if state != CheckedState::False {
                let mark = self.colour(UiStyleToken::BrandAccent);
                // A bar for "not set", a full square for "on".
                let full = at.inset(3. * d.unit);
                let bar = Rect::new(full.x, full.y + full.h / 3., full.w, full.h / 3.);
                self.canvas.fill(if state == CheckedState::True { full } else { bar }, mark, clip);
            }
            inner.x += side + d.gap;
            inner.w = (inner.w - side - d.gap).max(0.);
        }
        let face = self.face(node);
        if let Some(row) = self.row_lines(&node.widget_id, inner.w) {
            let soft = self.colour(UiStyleToken::TextSecondary);
            let mut line = Rect { h: d.line, y: inner.y + (inner.h - row.lines() as f32 * d.line) / 2., ..inner };
            for text in &row.name {
                self.label(text, Face::Bold, d.font, line, ink, clip);
                line.y += if row.split.is_some() { 0. } else { d.line };
            }
            let end = self.fonts.width(Face::Regular, d.font, &row.last).ceil().min(inner.w);
            self.label(&row.last, Face::Regular, d.font, Rect { x: inner.right() - end, w: end, ..line }, soft, clip);
            let x = row.split.unwrap_or(0.);
            line = Rect { x: inner.x + x, w: (inner.w - x - end - d.pad).max(0.), ..line };
            for text in &row.beside {
                self.label(text, Face::Regular, d.font, line, soft, clip);
                line.y += d.line;
            }
            return;
        }
        if field
            && self.look.whole
            && self.look.focus == Some(node.widget_id.as_str())
            && node.ax.value.as_deref().is_some_and(|v| !v.is_empty())
        {
            // All of it is marked: what is typed takes its place.
            let w = self.fonts.width(face, d.font, text(node)).ceil().min(inner.w);
            let mark = self.colour(UiStyleToken::BrandSubtle);
            self.canvas.fill(Rect::new(inner.x, rect.y + (rect.h - d.line) / 2., w, d.line), mark, clip);
        }
        if lines.is_empty() {
            return self.label(text(node), face, d.font, inner, ink, clip);
        }
        let mut y = inner.y + (inner.h - lines.len() as f32 * d.line) / 2.;
        for line in lines {
            self.label(line, face, d.font, Rect { y, h: d.line, ..inner }, ink, clip);
            y += d.line;
        }
    }

    /// Where the name of a tree item starts.
    fn name_start(&self, node: &UiNode, rect: Rect) -> f32 {
        let d = self.dims;
        let level = node.ax.position.as_ref().and_then(|p| p.level).unwrap_or(1).clamp(1, 32);
        rect.x + d.pad / 2. + level as f32 * 14. * d.unit + d.unit * 2.
    }
    /// Whether the name and the full chips of a tree item do not fit beside each other.
    fn is_tight(&self, node: &UiNode, rect: Rect) -> bool {
        let d = self.dims;
        let name = self.fonts.width(Face::Regular, d.font, text(node)).ceil();
        let chips: f32 = node.children.iter().map(|c| self.natural(c) + d.gap).sum();
        self.name_start(node, rect) + name + chips > rect.right()
    }

    fn tree_item(&mut self, node: &UiNode, rect: Rect, clip: Rect) {
        if rect.intersect(clip).is_empty() {
            return;
        }
        let d = self.dims;
        if !self.bounds.contains_key(&node.widget_id) {
            self.place(node, rect, clip);
        }
        let selected = node.ax.selected == Some(true);
        let hover = self.look.hover == Some(node.widget_id.as_str());
        if selected || hover {
            let under = if selected { UiStyleToken::BrandSubtle } else { UiStyleToken::SurfaceSunken };
            let fill = self.colour(under);
            self.canvas.fill(rect, fill, clip);
        }
        let step = 14. * d.unit;
        let at = self.name_start(node, rect);
        let x = at - step - d.unit * 2.;
        if let Some(open) = node.ax.expanded {
            let cell = Rect::new(x, rect.y, step, rect.h);
            self.chevron(cell, open, clip);
            let target = Target::Expand(node.widget_id.clone());
            self.hits.push(Hit { panel: self.panel.clone(), target, rect: cell.intersect(clip) });
        }
        let ink = self.ink(node);
        // Chips and actions that belong to the item stand at its right end. Where the name needs
        // the room, a chip shows its sign only; its text stays in the accessibility tree.
        let tight = self.short_chips;
        let mut right = rect.right();
        let mut named_anew = false;
        for child in node.children.iter().rev() {
            let sign = child.label.split(' ').next().filter(|_| tight && is_chip(child));
            let short = sign.map(|sign| UiNode { label: sign.to_string(), ..child.clone() });
            let shown = short.as_ref().unwrap_or(child);
            let room = (right - at).max(0.);
            // A new name takes the place of the old one, with all the room that there is.
            named_anew = shown.ax.role_override == Some(AxRole::TextField);
            let w = if named_anew { room } else { self.natural(shown).min(room) };
            right -= w + d.gap;
            self.leaf_node(shown, Rect::new(right.max(at), rect.y, w, rect.h), clip);
        }
        if named_anew {
            return;
        }
        let inner = Rect::new(at, rect.y, (right - at).max(0.), rect.h);
        self.label(text(node), Face::Regular, d.font, inner, ink, clip);
    }

    /// A small triangle that points right, or down when the item is open.
    fn chevron(&mut self, cell: Rect, open: bool, clip: Rect) {
        let ink = self.colour(UiStyleToken::TextSecondary);
        let half = (4. * self.dims.unit).round().max(2.);
        let (cx, cy) = ((cell.x + cell.w / 2.).round(), (cell.y + cell.h / 2.).round());
        for i in 0..half as u32 {
            let i = i as f32;
            let len = 2. * (half - i);
            let bar = if open {
                Rect::new(cx - half + i, cy - half / 2. + i, len, 1.)
            } else {
                Rect::new(cx - half / 2. + i, cy - half + i, 1., len)
            };
            self.canvas.fill(bar, ink, clip);
        }
    }

    /// A one-line strip across the window: the bar above or below the dock area.
    pub(super) fn strip(&mut self, nodes: &[UiNode], rect: Rect) -> f32 {
        let d = self.dims;
        let fill = self.colour(UiStyleToken::SurfaceRaised);
        let line = self.colour(UiStyleToken::BorderSubtle);
        self.canvas.fill(rect, fill, rect);
        let mut leaves = Vec::new();
        for node in nodes {
            table::leaves(node, &mut leaves);
            // What holds the buttons is no button: a press beside them does nothing.
            self.bounds.insert(node.widget_id.clone(), rect);
        }
        let mut x = rect.x + d.pad;
        for node in leaves {
            let w = self.natural(node).min((rect.right() - x).max(0.));
            self.leaf_node(node, Rect::new(x, rect.y + (rect.h - d.row) / 2., w, d.row), rect);
            x += w + d.pad;
        }
        let edge = if rect.y > 0. { rect.y } else { rect.bottom() - 1. };
        self.canvas.fill(Rect::new(rect.x, edge, rect.w, 1.), line, rect);
        rect.h
    }
}

/// The pill inside the line of a chip.
fn chip(rect: Rect, d: Dims) -> Rect {
    let h = d.line.min(rect.h);
    Rect::new(rect.x, rect.y + ((rect.h - h) / 2.).round(), rect.w, h)
}
