//! Acceptance tests of `VIZ.SHELL.DOCK.PAINT`. Set `FID_DESKTOP_SHOTS` to a folder to keep the
//! painted windows as PNG files.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_desktop::paint::{paint_window, Face, Fonts, Frame, Layers, Look, PanelContent, Rect, Target};
use fid_shell::{
    DensityMode, DockTree, LocalizedText, LogicalSize, MessageId, PanelId, PanelScaleContext, PanelUi, ProblemsPanel,
    ResultsPanel, SplitAxis, ThemeId, ThemeTokens, TokenPackage, UiNode, UiStyleToken, UntrustedText,
};
use std::collections::BTreeMap;
use std::path::Path;

fn tokens(theme: ThemeId) -> ThemeTokens {
    TokenPackage::bundled().resolve_theme(theme, DensityMode::Compact).unwrap().clone()
}
fn id(s: &str) -> PanelId {
    PanelId::parse(s).unwrap()
}
fn nodes(panel: &str, body: impl FnOnce(&mut PanelUi)) -> Vec<UiNode> {
    let mut ui = PanelUi::with_scale_context(id(panel), PanelScaleContext::default());
    body(&mut ui);
    ui.finish()
}
fn content(title: &str, nodes: Vec<UiNode>) -> PanelContent {
    PanelContent { title: title.into(), nodes, ..PanelContent::default() }
}
fn raw(s: &str) -> UntrustedText {
    UntrustedText::from_content(s)
}
fn split(axis: SplitAxis, ratio_bps: u16, first: DockTree, second: DockTree) -> DockTree {
    DockTree::Split { axis, ratio_bps, first: Box::new(first), second: Box::new(second) }
}
fn paint(size: [u32; 2], scale: f32, theme: ThemeId, dock: &DockTree, panels: &[(&str, PanelContent)]) -> Frame {
    let tokens = tokens(theme);
    let panels: BTreeMap<_, _> = panels.iter().map(|(k, v)| (id(k), v.clone())).collect();
    let look = Look {
        tokens: &tokens,
        scale,
        focus: None,
        hover: None,
        whole: false,
        names: &[],
        originals: &BTreeMap::new(),
        rest: None,
    };
    paint_window(
        &mut Fonts::bundled().unwrap(),
        look,
        size,
        Layers { dock: Some(dock), panels: &panels, top: &[], status: None, dialog: None, notice: None },
    )
    .unwrap()
}
fn one(panel: &str, size: [u32; 2], scale: f32, content: PanelContent) -> Frame {
    paint(size, scale, ThemeId::Light, &DockTree::single(id(panel)), &[(panel, content)])
}
fn keep(name: &str, frame: &Frame) {
    let Some(dir) = std::env::var_os("FID_DESKTOP_SHOTS") else { return };
    let file = std::fs::File::create(Path::new(&dir).join(format!("{name}.png"))).unwrap();
    let mut out = png::Encoder::new(file, frame.canvas.width(), frame.canvas.height());
    out.set_color(png::ColorType::Rgba);
    out.write_header().unwrap().write_image_data(frame.canvas.rgba()).unwrap();
}
/// Columns of `rect` that hold a pixel different from its first one.
fn inked(frame: &Frame, rect: Rect) -> Vec<u32> {
    let [x0, x1, y0, y1] = [rect.x, rect.right(), rect.y + 1., rect.bottom() - 2.].map(|v| v as u32);
    let ground = frame.canvas.pixel(x0, y0);
    (x0..x1).filter(|&x| (y0..y1).any(|y| frame.canvas.pixel(x, y) != ground)).collect()
}

fn workspace() -> (DockTree, Vec<(&'static str, PanelContent)>) {
    let tree = split(
        SplitAxis::Horizontal,
        2400,
        DockTree::single(id("viz.tree")),
        split(
            SplitAxis::Vertical,
            6200,
            DockTree::single(id("viz.viewport")),
            split(
                SplitAxis::Horizontal,
                6000,
                DockTree::single(id("viz.results")),
                DockTree::single(id("viz.problems")),
            ),
        ),
    );
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/viz/results-500/results-500.json");
    let mut results = ResultsPanel::with_shipped_fixes();
    results.set_rows(ResultsPanel::load_fixture_file(&fixture).unwrap()).unwrap();
    results.set_max_visible_rows(12);
    let problems = ProblemsPanel::with_shipped_fixes();
    let title = |id: &str| LocalizedText::new(MessageId::parse(id).unwrap(), "3D view");
    let panels = vec![
        (
            "viz.tree",
            content(
                "Elements",
                nodes("viz.tree", |ui| {
                    ui.tree("items", raw("Elements"), "expanded", |t| {
                        t.ax_tree_item("a", raw("Plate scan"), true, Some(true), None, "selected");
                        t.ax_tree_item("b", raw("Datum A plane"), false, None, None, "unselected");
                        t.ax_tree_item("c", raw("Bore Ø12"), false, Some(false), None, "unselected");
                    });
                }),
            ),
        ),
        (
            "viz.viewport",
            content(
                "3D view",
                nodes("viz.viewport", |ui| {
                    ui.ax_group("tools", raw("View"), "group", |g| {
                        g.button("fit", raw("Fit"), None, "enabled");
                        g.button("front", raw("Front"), None, "enabled");
                    });
                    ui.viewport_slot("canvas", title("panel.viz.viewport.canvas"), "active");
                }),
            ),
        ),
        ("viz.results", content("Results", nodes("viz.results", |ui| results.render_ui(ui)))),
        ("viz.problems", content("Problems", nodes("viz.problems", |ui| problems.render_ui(ui)))),
    ];
    (tree, panels)
}

#[test]
fn ac1_the_painter_names_no_literal_colour() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/paint");
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let source = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        files += 1;
        for banned in ["Rgb8 { r", "Rgb8::", "Rgb8(", "parse_hex", "\"#"] {
            assert!(!source.contains(banned), "{banned}");
        }
    }
    assert!(files >= 5);
}

#[test]
fn ac2_panels_lie_inside_the_window_and_do_not_overlap() {
    let (tree, panels) = workspace();
    for theme in ThemeId::ALL {
        let frame = paint([1280, 800], 1., theme, &tree, &panels);
        keep(&format!("workspace-{}", theme.as_str()), &frame);
        let rects: Vec<Rect> = frame.panels.values().map(|p| p.rect).collect();
        assert_eq!(rects.len(), 4);
        for (i, a) in rects.iter().enumerate() {
            assert_eq!(a.intersect(frame.canvas.bounds()), *a);
            assert!(rects[i + 1..].iter().all(|b| a.intersect(*b).is_empty()));
        }
        assert_eq!(frame.viewports.len(), 1);
        let slot = frame.viewports[0].rect;
        assert!(slot.h > 200.);
        assert_eq!(frame.canvas.pixel(slot.x as u32 + 5, slot.y as u32 + 5).unwrap()[3], 0);
    }
}

#[test]
fn ac3_decimals_line_up_on_the_separator() {
    let values = ["12.0000", "0.05", "-0.012"];
    let nodes = nodes("t.table", |ui| {
        ui.table("t", raw("Values"), "ready", |t| {
            t.column_header("col_name", raw("Name"), "column-header");
            t.column_header("col_value", raw("Value"), "column-header");
            for v in values {
                t.row_header(&format!("name{v}"), raw("x"), "row");
                t.table_cell(&format!("value{v}"), raw(v), "measured", Some("col_value"));
            }
        });
    });
    let frame = one("t.table", [400, 300], 1., content("Values", nodes));
    keep("decimals", &frame);
    // The ink of a value starts at its first digit, so the separator is the width of the whole
    // part after it.
    let fonts = Fonts::bundled().unwrap();
    let at: Vec<f32> = values
        .iter()
        .map(|v| {
            let start = inked(&frame, frame.bounds[&format!("t.table/value{v}")])[0];
            start as f32 + fonts.width(Face::Regular, 14., v.split_once('.').unwrap().0)
        })
        .collect();
    let spread = at.iter().fold(f32::MIN, |a, &b| a.max(b)) - at.iter().fold(f32::MAX, |a, &b| a.min(b));
    assert!(spread <= 1.5, "{at:?}");
}

#[test]
fn ac4_clipped_text_ends_with_an_ellipsis_and_the_node_keeps_it_all() {
    let long = "deviation ".repeat(20);
    let fonts = Fonts::bundled().unwrap();
    let shown = fonts.fit(Face::Regular, 14., &long, 60.);
    assert!(shown.ends_with('…') || shown.ends_with("..."), "{shown}");
    assert!(fonts.width(Face::Regular, 14., &shown) <= 60.);
    let nodes = nodes("t.cut", |ui| {
        ui.button_sized("b", raw(&long), None, "enabled", LogicalSize::new(60., 24.));
    });
    let label = nodes[0].label.clone();
    assert_eq!(label.chars().count(), long.chars().count());
    let frame = one("t.cut", [120, 90], 1., content("Cut", nodes));
    let cell = frame.bounds["t.cut/b"];
    assert_eq!(cell.intersect(frame.canvas.bounds()), cell);
}

#[test]
fn ac5_a_missing_glyph_is_visible() {
    let nodes = nodes("t.box", |ui| ui.text("x", raw("測"), UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised));
    let frame = one("t.box", [120, 90], 1., content("Box", nodes));
    assert!(inked(&frame, frame.bounds["t.box/x"]).len() >= 3);
}

#[test]
fn ac6_only_visible_rows_take_the_pointer() {
    let nodes = nodes("t.list", |ui| {
        ui.tree("items", raw("Rows"), "expanded", |t| {
            for i in 0..100 {
                t.ax_tree_item(&format!("r{i}"), raw(&format!("Row {i}")), false, None, None, "unselected");
            }
        });
    });
    let mut panel = content("Rows", nodes);
    let row = 24.;
    panel.scroll[1] = 50. * row;
    let frame = one("t.list", [300, 264], 1., panel);
    keep("scrolled", &frame);
    let body = frame.panels[&id("t.list")].body;
    let hits: Vec<_> = frame.hits.iter().filter(|h| matches!(h.target, Target::Widget { .. })).collect();
    assert!((10..=11).contains(&hits.len()), "{}", hits.len());
    for hit in &hits {
        assert_eq!(hit.rect.intersect(body), hit.rect);
    }
    assert!(!frame.bounds.contains_key("t.list/r48") && !frame.bounds.contains_key("t.list/r0"));
    assert!(frame.bounds.contains_key("t.list/r55"));
    assert!(frame.panels[&id("t.list")].content[1] >= 100. * row);
}

#[test]
fn ac7_painting_repeats_byte_for_byte_and_scales() {
    let (tree, panels) = workspace();
    for scale in [1., 1.5] {
        let size = [(1280. * scale) as u32, (800. * scale) as u32];
        let frame = paint(size, scale, ThemeId::Light, &tree, &panels);
        assert_eq!(frame, paint(size, scale, ThemeId::Light, &tree, &panels));
        keep(&format!("scale-{}", (scale * 100.) as u32), &frame);
    }
    let fonts = Fonts::bundled().unwrap();
    let height = |px| {
        let (a, d) = fonts.line(Face::Regular, px);
        a + d
    };
    assert!((height(21.) - 1.5 * height(14.)).abs() <= 1.);
}

/// Text in lines loses nothing but white space, and only a word wider than a line is broken.
#[test]
fn broken_lines_keep_every_character() {
    let fonts = fid_desktop::paint::Fonts::bundled().unwrap();
    let face = fid_desktop::paint::Face::Regular;
    let word = "0123456789".repeat(30);
    for text in ["", "one", "one two  three four five six", word.as_str(), &format!("a {word} b c"), "Maß und Zahl ßßß"]
    {
        let lines = fonts.lines(face, 14., text, 60.);
        let bare = |s: &str| s.split_whitespace().collect::<String>();
        assert_eq!(bare(&lines.concat()), bare(text));
        assert!(lines.iter().all(|l| fonts.width(face, 14., l) <= 60.01), "{lines:?}");
    }
    assert_eq!(fonts.lines(face, 14., "one two three", 60.), ["one two", "three"]);
    // Narrower than any character, it still ends.
    assert_eq!(fonts.lines(face, 14., "abc", 0.).len(), 3);
}
