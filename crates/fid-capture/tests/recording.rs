//! VIZ.CAPTURE.REC.INDIC and VIZ.CAPTURE.REC.REDACT.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::{parse, CValue as V};
use fid_capture::rec::{
    indic::{IndicatorState, SessionObserver},
    redact::*,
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
        assert_eq!(h, if self.scale == 200 { 48 } else { 24 });
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        self.pixels.insert(id.0, rgba.to_vec());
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
        state.started(1, 20, &mut host, &mut out);
        state.started(1, 20, &mut host, &mut out);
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
        for name in [Some("Recording started"), Some("Recording stopped"), None] {
            let tree = host.build_ax_tree(PanelScaleContext::default(), None).unwrap();
            assert_eq!(tree.get_str("shell.reserved.status").map(|node| node.name.as_str()), name)
        }
    }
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
    for (i, &p) in all.pixels().as_chunks::<4>().0.iter().enumerate() {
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
        for (i, p) in got.pixels().as_chunks::<4>().0.iter().enumerate() {
            let id = i % 50 / 10;
            let reference = if id == 1 || id == 3 || add && id == 2 { all.pixels() } else { &original };
            assert_eq!(p.as_slice(), &reference[i * 4..i * 4 + 4]);
        }
        snap.mono_ns = 49;
        assert_eq!(frame().prepare(Some(&snap)), all);
    }
    let mut raw = frame();
    apply_mask(&mut raw, &[PixelRect { x: -10, y: -10, w: u32::MAX, h: u32::MAX }]);
    assert_eq!(raw.prepare(None).pixels(), all.pixels());
    assert!(Redactions::from_settings(&[], &[]).is_none());
}
