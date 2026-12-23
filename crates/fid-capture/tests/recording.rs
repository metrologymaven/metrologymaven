//! VIZ.CAPTURE.REC.INDIC and VIZ.CAPTURE.REC.REDACT.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::{parse, CValue as V};
use fid_capture::rec::{
    indic::{IndicatorState, SessionObserver},
    redact::*,
    session::StartedBy,
};
use fid_shell::{
    dock::{DockHost, WindowId, WindowRect},
    panel::{DockArea, MessageId, PanelId, PanelMeta},
    reserved::WindowTarget,
    PanelScaleContext,
};
use fid_store::settings::{Resolved, Source};
use std::collections::BTreeMap;

#[derive(Default)]
struct Screen {
    scale: u32,
    pixels: BTreeMap<u32, Vec<u8>>,
    lost: bool,
    fallback: Vec<&'static str>,
    whole: (u32, Vec<u8>),
    /// Width of the window, where it matters.
    room: Option<u32>,
    /// Any scale, and no comparison with the golden.
    free: bool,
}
impl WindowTarget for Screen {
    fn scale_percent(&self, _: WindowId) -> u32 {
        self.scale
    }
    fn blit(&mut self, id: WindowId, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) -> bool {
        if self.lost {
            return false;
        }
        assert_eq!((x, y), (0, 0));
        if self.room.is_some_and(|room| w > room) {
            return false;
        }
        assert_eq!(h, (24 * self.scale.max(100)).div_ceil(100));
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        self.whole = (w, rgba.to_vec());
        if self.free {
            return true;
        }
        // The golden has the part with the word and the time; what follows depends on who started it.
        let part = if self.scale == 200 { 488 } else { 244 };
        let rows = rgba.chunks_exact((w * 4) as usize).flat_map(|row| &row[..part * 4]);
        self.pixels.insert(id.0, rows.copied().collect());
        true
    }
    fn fallback(&mut self, _: WindowId, label: &'static str) {
        self.fallback.push(label)
    }
}
#[test]
fn indicator_ac1_ac2_ac4_ac5() {
    let expected: Vec<_> = include_str!("../../../fixtures/viz/capture/indicator-matrix/golden.txt")
        .lines()
        .flat_map(|line| {
            line.bytes().flat_map(|p| match p {
                b'#' => [255, 255, 255, 255],
                b'R' => [255, 80, 72, 255],
                b'.' => [18, 20, 26, 255],
                _ => panic!(),
            })
        })
        .collect();
    for (index, row) in
        include_str!("../../../fixtures/viz/capture/indicator-matrix/kiosk.csv").lines().skip(1).enumerate()
    {
        let mut host = DockHost::new(1);
        host.register_demo_panels().unwrap();
        let other = host
            .float_panel(&PanelId::parse("viz.tree").unwrap(), 1, WindowRect { x: 1, y: 2, width: 800, height: 600 })
            .unwrap();
        let mut state = IndicatorState::default();
        let mut out = Screen { scale: 75, ..Screen::default() };
        // Every window starts with a different simulated theme surface, including
        // the skin whose tokens all equal the window background.
        let background = if row.contains("all-background") { 0 } else { index as u8 + 10 };
        for id in [0, other.0] {
            out.pixels.insert(id, vec![background; expected.len()]);
        }
        state.started(1, &StartedBy::Person, 20, &mut host, &mut out);
        state.started(1, &StartedBy::Person, 20, &mut host, &mut out);
        for id in [0, other.0] {
            assert_eq!(out.pixels[&id], expected, "{row}")
        }
        host.finish_windows(&state, 1_000_000_020, &mut out);
        assert_ne!(out.pixels[&0], expected);
        out.scale = 200;
        host.finish_windows(&state, 2_000_000_020, &mut out);
        assert_eq!(out.pixels[&other.0].len(), 4 * expected.len());
        out.lost = true;
        host.finish_windows(&state, 3_000_000_020, &mut out);
        assert_eq!(out.fallback, ["Recording", "Recording"]);
        state.stopped(9, &mut host);
        state.stopped(1, &mut host);
        state.stopped(1, &mut host);
        host.finish_windows(&state, 4_000_000_020, &mut out);
        assert_eq!(out.fallback.len(), 2);
        for name in [Some("Recording started by a person"), Some("Recording stopped"), None] {
            let tree = host.build_ax_tree(PanelScaleContext::default(), None).unwrap();
            assert_eq!(tree.get_str("shell.reserved.status").map(|node| node.name.as_str()), name)
        }
    }
}
/// The sign names who started the recording, and has a place that stops it, whoever that was. A click counts on
/// every pixel of the drawn button and on none beside it, in every window by what is drawn there.
#[test]
fn the_sign_names_who_started_it_and_can_be_clicked() {
    const RED: [u8; 4] = [176, 32, 28, 255];
    let main = WindowId(0);
    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    let mut widths = vec![];
    for (n, by) in [
        StartedBy::Person,
        StartedBy::Script,
        StartedBy::Policy,
        StartedBy::assistant(Some("Claude 3")),
        StartedBy::assistant(Some("\u{6a5f}\u{68b0}")),
        StartedBy::assistant(Some(&"W".repeat(500))),
    ]
    .iter()
    .enumerate()
    {
        // Nobody can stop what the policy mandates.
        let can_stop = *by != StartedBy::Policy;
        for scale in [100, 125, 150, 200] {
            let mut out = Screen { scale, free: true, ..Screen::default() };
            let mut state = IndicatorState::default();
            assert!(!state.stops_at(main, [260, 10]), "nothing to stop");
            state.started(n as u64, by, 0, &mut host, &mut out);
            // Also after 100 hours, when the time is longer.
            for hours in [0, 100] {
                host.finish_windows(&state, hours * 3_600_000_000_000, &mut out);
                let mut room = u32::MAX;
                let mut drawn = vec![];
                loop {
                    let (w, rgba) = &out.whole;
                    let mut box_of = [u32::MAX, 0, u32::MAX, 0];
                    for (i, _) in rgba.chunks_exact(4).enumerate().filter(|(_, p)| *p == RED) {
                        let [x, y] = [i as u32 % w, i as u32 / w];
                        let [a, b, c, d] = box_of;
                        box_of = [a.min(x), b.max(x), c.min(y), d.max(y)];
                    }
                    let [a, b, c, d] = box_of;
                    assert_eq!(a < b, can_stop);
                    for (i, _) in rgba.chunks_exact(4).enumerate() {
                        let [x, y] = [i as u32 % w, i as u32 / w];
                        let inside = (a..=b).contains(&x) && (c..=d).contains(&y);
                        assert_eq!(state.stops_at(main, [x, y]), inside, "{x} {y} of {w}");
                    }
                    if scale == 100 && hours == 0 {
                        drawn.push(*w);
                    }
                    room = room.min(*w) - 1;
                    out = Screen { scale, room: Some(room), free: true, ..Screen::default() };
                    host.finish_windows(&state, hours * 3_600_000_000_000, &mut out);
                    if !out.fallback.is_empty() {
                        break;
                    }
                }
                // Where only the label of the toolkit is left, there is no button that nobody sees.
                assert!((0..600).all(|x| !state.stops_at(main, [x, 10])));
                assert!(room < 300 * scale / 100, "there is a sign in every window of a usual size: {room}");
                if !drawn.is_empty() {
                    widths.push(drawn);
                }
                out = Screen { scale, free: true, ..Screen::default() };
            }
            host.finish_windows(&state, 0, &mut out);
            assert_eq!(state.stops_at(main, [260 * scale / 100, 10 * scale / 100]), can_stop);
            state.stopped(n as u64, &mut host);
            assert!(!state.stops_at(main, [260 * scale / 100, 10 * scale / 100]));
        }
    }
    // A name of any length takes a place of limited length, and "Stop" is the last that goes.
    assert!(widths.iter().all(|w| w[0] < 1000), "{widths:?}");
    assert!(widths[3].len() == 4 && widths[3][3] < 150 && widths[3][0] > widths[0][0], "{widths:?}");
}
#[test]
fn indicator_ac3() {
    let cat = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&cat).unwrap();
    let registry = fid_registry_build::workspace_settings(&cat).unwrap();
    for bytes in [manifest.bytes, registry.manifest().unwrap()] {
        let s = String::from_utf8(bytes).unwrap().to_lowercase();
        for key in ["capture.indicator", "recording_indicator", "hide_indicator", "show_indicator", "indicator_visible"]
        {
            assert!(!s.contains(key), "{key}");
        }
    }
    assert!(String::from_utf8(registry.manifest().unwrap()).unwrap().contains(KEY));
}
#[test]
fn redact_ac1_to_ac4() {
    let V::Obj(layout) = parse(include_bytes!("../../../fixtures/viz/capture/redact-layout.json")).unwrap() else {
        panic!()
    };
    let V::Arr(records) = &layout["panels"] else { panic!() };
    let mut panels = vec![];
    for record in records {
        let V::Obj(m) = record else { panic!() };
        let V::Str(id) = &m["type_id"] else { panic!() };
        let n = |k: &str| if let V::Num(n) = m[k] { n as i32 } else { panic!() };
        let meta = PanelMeta {
            id: PanelId::parse(id).unwrap(),
            owning_crate: "fid-capture".into(),
            title: MessageId::parse("panel.title").unwrap(),
            default_area: DockArea::Left,
            is_viewport: false,
            redact_in_capture: m["redact_in_capture"] == V::Bool(true),
        };
        panels.push((meta, PixelRect { x: n("x"), y: n("y"), w: n("w") as u32, h: n("h") as u32 }));
    }
    let original: Vec<_> = (0..500).flat_map(|p| [1 + (p % 50 / 10) as u8, 0, 0, 255]).collect();
    let frame = || Frame::new(WindowId(2), 50, 50, 10, original.clone()).unwrap();
    let all = frame().prepare(None);
    for (i, p) in all.pixels().chunks_exact(4).enumerate() {
        let v = if (i % 50 + i / 50) % 8 < 2 { 88 } else { 40 };
        assert_eq!(p, [v, v, v, 255]);
    }
    for add in [false, true] {
        let ids = if add { vec![V::Str("demo.panel2".into())] } else { vec![] };
        let settings =
            Redactions::from_settings(&[Resolved { key: KEY.into(), value: V::Arr(ids), source: Source::User }], &[])
                .unwrap();
        let mut snap = LayoutSnapshot {
            window_id: WindowId(2),
            mono_ns: 50,
            width: 50,
            height: 10,
            settings: &settings,
            panels: &panels,
        };
        let got = frame().prepare(Some(&snap));
        assert_eq!(got.redacted_rectangles(), if add { 3 } else { 2 });
        assert_eq!(got, frame().prepare(Some(&snap)));
        for (i, p) in got.pixels().chunks_exact(4).enumerate() {
            let id = i % 50 / 10;
            let reference = if id == 1 || id == 3 || add && id == 2 { all.pixels() } else { &original };
            assert_eq!(p, &reference[i * 4..i * 4 + 4]);
        }
        snap.mono_ns = 49;
        assert_eq!(frame().prepare(Some(&snap)), all);
    }
    let mut raw = frame();
    apply_mask(&mut raw, &[PixelRect { x: -10, y: -10, w: u32::MAX, h: u32::MAX }]);
    assert_eq!(raw.prepare(None).pixels(), all.pixels());
    assert!(Redactions::from_settings(&[], &[]).is_none());
}
