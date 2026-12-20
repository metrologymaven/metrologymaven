#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used)]
use fid_canon::CValue as V;
use fid_render::lod::trav::*;
use fid_view_state::state::{default_view_state, Projection};

fn number(v: &V) -> f64 {
    if let V::Num(n) = v {
        *n
    } else {
        panic!("number")
    }
}
fn cloud() -> InMemoryHierarchy {
    let points = (0..1_000_000_u32)
        .map(|i| {
            let n = i.wrapping_mul(0x9E3779B1).wrapping_add(31);
            [0, 10, 20].map(|k| f64::from((n >> k) & 1023_u32) / 1023.)
        })
        .collect::<Vec<_>>();
    InMemoryHierarchy::build(&points, 4, 128).unwrap()
}

#[test]
fn seeded_million_matches_twenty_stored_cuts_and_covers_misses() {
    let mut tree = cloud();
    let V::Arr(frames) = fid_canon::parse(include_bytes!("../../../fixtures/viz/cloud-1m/lod.json")).unwrap() else {
        panic!()
    };
    assert_eq!(frames.len(), 20);
    let mut view = default_view_state(1280, 720);
    view.camera.target_m = [0.5; 3];
    view.camera.near_m = 0.01;
    view.camera.projection = Projection::Perspective { fov_y_rad: 1. };
    for frame in frames {
        let V::Obj(row) = frame else { panic!() };
        let V::Arr(eye) = &row["eye"] else { panic!() };
        view.camera.eye_m = std::array::from_fn(|k| number(&eye[k]));
        let selected = traverse(&tree, &view, 100_000).unwrap();
        let V::Arr(expected) = &row["draw"] else { panic!() };
        let ids = expected.iter().map(|v| number(v) as u64).collect::<Vec<_>>();
        assert!(selected.draw == ids, "first difference: {:?}", selected.draw.iter().zip(ids).find(|(a, b)| **a != *b));
        assert_eq!(selected.stats.total, 1_000_000);
        assert_eq!(selected.stats.displayed, number(&row["displayed"]) as u64);
        assert_eq!(
            selected.stats.displayed,
            selected.draw.iter().map(|&id| tree.indices(id).unwrap().len() as u64).sum::<u64>()
        );
        assert!(selected.stats.displayed <= 100_000);
    }
    for id in (512..1024).step_by(2) {
        tree.set_resident(id, false).unwrap();
    }
    let selected = traverse(&tree, &view, 100_000).unwrap();
    assert!(!selected.request.is_empty());
    let mut full = 0;
    for id in 4096..8192 {
        let mut ancestor = id;
        while ancestor > 0 && selected.draw.binary_search(&ancestor).is_err() {
            ancestor >>= 3;
        }
        let a = tree.node(ancestor).unwrap();
        assert!(a.resident);
        let leaf = tree.node(id).unwrap();
        for k in 0..3 {
            assert!(a.bounds[0][k] <= leaf.bounds[0][k] && a.bounds[1][k] >= leaf.bounds[1][k]);
        }
        full += leaf.points;
    }
    assert_eq!(full, 1_000_000);
}
#[test]
#[ignore = "informative 2 ms target on PLAT reference hardware"]
fn traverse_100k() {
    struct Synthetic(Vec<Node>);
    impl ChunkHierarchy for Synthetic {
        fn root(&self) -> Id {
            0
        }
        fn total(&self) -> u64 {
            100_000
        }
        fn node(&self, id: Id) -> Option<&Node> {
            self.0.get(id as usize)
        }
    }
    let tree = Synthetic(
        (0..100_000)
            .map(|n| Node {
                bounds: [[0.; 3], [1.; 3]],
                error_m: 1.,
                points: 1,
                resident: true,
                children: (n * 8 + 1..=(n * 8 + 8).min(99_999)).collect(),
            })
            .collect(),
    );
    let view = default_view_state(1280, 720);
    let start = std::time::Instant::now();
    let cut = traverse(&tree, &view, DEFAULT_POINT_BUDGET).unwrap();
    eprintln!("100000 nodes in {:?}, {} selected", start.elapsed(), cut.draw.len());
}
