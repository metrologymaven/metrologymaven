//! Tables: columns that line up, numbers aligned on the decimal separator, a header that stays.
use super::node::{is_button, is_chip, text};
use super::*;
use fid_shell::UiRole;

/// The leaves of a node, in order.
pub(super) fn leaves<'n>(node: &'n UiNode, out: &mut Vec<&'n UiNode>) {
    if node.children.is_empty() {
        out.push(node);
    }
    for child in &node.children {
        leaves(child, out);
    }
}

fn key(node: &UiNode) -> &str {
    node.widget_id.rsplit('/').next().unwrap_or_default()
}

#[derive(Default)]
struct Column<'n> {
    header: Option<&'n UiNode>,
    width: f32,
    /// The widest part before the decimal separator, when the column holds numbers.
    whole: Option<f32>,
    /// The widest part from the decimal separator on.
    rest: f32,
}

/// The digits before the decimal separator.
fn whole(s: &str) -> &str {
    s.split(['.', ',']).next().unwrap_or(s)
}

impl Painter<'_> {
    /// Rows of a table, as (row node, cells). Cells without a row node belong to the row
    /// header before them.
    fn rows(table: &UiNode) -> Vec<(Option<&UiNode>, Vec<&UiNode>)> {
        let mut rows: Vec<(Option<&UiNode>, Vec<&UiNode>)> = Vec::new();
        for child in &table.children {
            match child.role {
                UiRole::ColumnHeader => {}
                UiRole::Row => {
                    let mut cells = Vec::new();
                    leaves(child, &mut cells);
                    rows.push((Some(child), cells));
                }
                UiRole::RowHeader => rows.push((None, vec![child])),
                _ => match rows.last_mut() {
                    Some((None, cells)) => cells.push(child),
                    _ => rows.push((None, vec![child])),
                },
            }
        }
        rows
    }

    pub(super) fn table(&mut self, table: &UiNode, at: Rect, clip: Rect) -> f32 {
        let d = self.dims;
        let headers: Vec<&UiNode> = table.children.iter().filter(|c| c.role == UiRole::ColumnHeader).collect();
        let rows = Self::rows(table);
        let flat = rows.iter().any(|(row, _)| row.is_none());
        // Which column a cell belongs to: by place in a flat table, otherwise by its key.
        let named = |cell: &UiNode| {
            headers.iter().position(|h| {
                let name = key(h);
                cell.decimal_column.as_deref() == Some(name) || name.strip_prefix("col_") == Some(key(cell))
            })
        };
        let taken: Vec<usize> = rows.iter().flat_map(|(_, cells)| cells.iter().filter_map(|c| named(c))).collect();
        let free = (0..headers.len()).find(|i| !taken.contains(i));
        let mut columns: Vec<Column<'_>> =
            headers.iter().map(|h| Column { header: Some(h), ..Column::default() }).collect();
        let extra = columns.len();
        columns.push(Column::default());
        let placed: Vec<Vec<(usize, &UiNode)>> = rows
            .iter()
            .map(|(_, cells)| {
                let column = |(i, c): (usize, &&UiNode)| match named(c) {
                    _ if flat => i.min(extra),
                    Some(at) => at,
                    None if c.role == UiRole::RowHeader => free.unwrap_or(extra),
                    None => extra,
                };
                cells.iter().enumerate().map(|c| (column(c), *c.1)).collect()
            })
            .collect();

        for column in &mut columns {
            if let Some(h) = column.header {
                column.width = self.fonts.width(Face::Bold, d.font, text(h)).ceil();
            }
        }
        let limit = 260. * d.unit;
        for cells in &placed {
            let mut trailing = 0.;
            for &(i, cell) in cells {
                let w = self.natural(cell);
                if i == extra {
                    trailing += w + d.gap;
                    continue;
                }
                let Some(column) = columns.get_mut(i) else { continue };
                if cell.decimal_column.is_some() {
                    let before = self.fonts.width(Face::Regular, d.font, whole(text(cell)));
                    let widest = column.whole.unwrap_or(0.).max(before);
                    column.whole = Some(widest);
                    column.rest = column.rest.max(w - before);
                    column.width = column.width.max((widest + column.rest).ceil());
                } else {
                    column.width = column.width.max(w.min(limit));
                }
            }
            if let Some(last) = columns.last_mut() {
                last.width = last.width.max(trailing);
            }
        }

        let mut x = at.x - self.scroll_x;
        let mut lefts = Vec::with_capacity(columns.len());
        for column in &columns {
            lefts.push(x);
            x += column.width + 2. * d.pad;
        }
        self.widest = self.widest.max(x + self.scroll_x - at.x + 2. * d.pad);
        let header_h = if headers.is_empty() { 0. } else { d.row };
        // Cells that scroll under the header are not drawn over it and take no pointer.
        let under = Rect::new(clip.x, clip.y + header_h, clip.w, clip.h - header_h).intersect(clip);
        let below = if at.y < clip.y { under } else { clip };
        let line = self.colour(UiStyleToken::BorderSubtle);
        let mut y = at.y + header_h;
        for ((row, _), cells) in rows.iter().zip(&placed) {
            let band = Rect::new(at.x, y, at.w, d.row);
            if let Some(row) = row {
                self.place(row, band, below);
                // The whole row takes the pointer; the buttons in it lie on top.
                let target = Target::Widget { id: row.widget_id.clone(), command: None };
                self.hits.push(Hit { panel: self.panel.clone(), target, rect: band.intersect(below) });
            }
            if !band.intersect(below).is_empty() {
                if cells.iter().any(|(_, c)| c.state_summary.split(", ").any(|s| s == "selected")) {
                    let fill = self.colour(UiStyleToken::BrandSubtle);
                    self.canvas.fill(band, fill, below);
                }
                let mut tail = lefts.last().copied().unwrap_or(at.x);
                for &(i, cell) in cells {
                    let w = self.natural(cell);
                    if i == extra {
                        self.leaf_node(cell, Rect::new(tail, y, w, d.row), below);
                        tail += w + d.gap;
                    } else if let (Some(&left), Some(column)) = (lefts.get(i), columns.get(i)) {
                        self.cell(cell, column, Rect::new(left, y, column.width, d.row), below);
                    }
                }
                self.canvas.fill(Rect::new(at.x, y + d.row - 1., at.w, 1.), line, below);
            }
            y += d.row;
        }
        if header_h > 0. {
            let top = at.y.max(clip.y).min((y - header_h).max(at.y));
            let band = Rect::new(at.x, top, at.w, header_h);
            let fill = self.colour(UiStyleToken::SurfaceSunken);
            self.canvas.fill(Rect::new(clip.x, top, clip.w, header_h), fill, clip);
            for (column, &left) in columns.iter().zip(&lefts) {
                let Some(node) = column.header else { continue };
                let rect = Rect { x: left, w: column.width, ..band };
                self.place(node, rect, clip);
                let ink = self.colour(UiStyleToken::TextSecondary);
                // A header of numbers ends where the numbers end.
                let free = rect.w - self.fonts.width(Face::Bold, d.font, text(node)).ceil();
                let shift = if column.whole.is_some() { free.max(0.) } else { 0. };
                let shown = Rect { x: rect.x + shift, w: rect.w - shift, ..rect };
                self.label(text(node), Face::Bold, d.font, shown, ink, clip);
            }
        }
        y - at.y
    }

    fn cell(&mut self, node: &UiNode, column: &Column<'_>, rect: Rect, clip: Rect) {
        let d = self.dims;
        if is_button(node) || is_chip(node) {
            let w = self.natural(node).min(rect.w);
            return self.leaf_node(node, Rect { w, ..rect }, clip);
        }
        self.place(node, rect, clip);
        let ink = self.colour(node.fg);
        let mut inner = rect;
        if let (Some(_), Some(_)) = (column.whole, &node.decimal_column) {
            let before = self.fonts.width(Face::Regular, d.font, whole(text(node)));
            let shift = (column.width - column.rest - before).max(0.);
            inner = Rect::new(rect.x + shift, rect.y, rect.w - shift, rect.h);
        }
        self.signed = node.role == UiRole::Status;
        self.label(text(node), self.face(node), d.font, inner, ink, clip.intersect(rect));
        self.signed = false;
    }
}
