//! Long commands stop soon after they are asked to and change nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Cancel, Project};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use synth::*;

#[test]
fn every_long_command_can_be_stopped() {
    let mut p = Project::default();
    let n = 121u64;
    let wave = |x: f64, y: f64| 0.002 * (x / 0.002).sin() * (y / 0.0017).cos();
    let grid = |shift: f64| {
        let (mut points, mut normals) = (Vec::new(), Vec::new());
        for i in 0..n * n {
            let (x, y) = ((i % n) as f64 * 0.00025, (i / n) as f64 * 0.00025);
            let s = [(x / 0.002).cos() * (y / 0.0017).cos(), -0.002 / 0.0017 * (x / 0.002).sin() * (y / 0.0017).sin()];
            let len = (1. + s[0] * s[0] + s[1] * s[1]).sqrt();
            points.push([x + shift, y, wave(x, y)]);
            normals.push([-s[0] / len, -s[1] / len, 1. / len]);
        }
        (points, normals)
    };
    for k in 1..=3 {
        let (points, normals) = grid(0.0001 * k as f64);
        p.elements.insert(id(k), oriented(&points, &normals));
    }
    let triangles: Vec<[u64; 3]> = (0..(n - 1) * (n - 1))
        .flat_map(|k| {
            let a = k / (n - 1) * n + k % (n - 1);
            [[a, a + 1, a + n + 1], [a, a + n + 1, a + n]]
        })
        .collect();
    p.elements.insert(id(9), mesh(Mesh::from_points(FRAME, &grid(0.).0, &triangles).unwrap()));
    let [c, m] = [id(1), id(9)];
    let lines = [
        format!("compare surface-actual --actual {c} --reference {m} --method shortest --max-distance 1mm"),
        format!("mesh check-defects --mesh {m}"),
        format!("mesh repair --mesh {m}"),
        format!("mesh thin --mesh {m} --max-deviation 0.001mm"),
        format!("cloud register-global --scans {} {} {}", id(1), id(2), id(3)),
        format!("cloud remove-outliers --cloud {c} --method statistical --k 8 --multiplier 2"),
        format!("cloud subsample-curvature --cloud {c} --min-spacing 0.3mm --max-spacing 2mm"),
        format!("cloud estimate-normals --cloud {c} --k 12"),
        // A budget so small that it works in tiles, as for a large cloud.
        format!("mesh polygonize-cloud --cloud {c} --resolution 0.5mm --max-gap 1mm --memory-budget-bytes 700000000"),
    ];
    for line in lines {
        let run = |after: u64| {
            let mut q = p.clone();
            let asked = Arc::new(AtomicU64::new(0));
            let count = asked.clone();
            q.cancel = Cancel::when(move || count.fetch_add(1, Ordering::Relaxed) >= after);
            let words: Vec<&str> = line.split(' ').collect();
            let out = q.invoke_cli(words[0], words[1], &words[2..]);
            assert!(out.is_ok() || (q.journal.is_empty() && q.elements.len() == p.elements.len()), "{line}");
            (out.map(|_| ()).map_err(|e| e.code), asked.load(Ordering::Relaxed))
        };
        let (whole, asked) = run(u64::MAX);
        assert_eq!(whole, Ok(()), "{line}");
        assert!(asked >= 10, "{line} asks only {asked} times");
        for after in [0, asked / 2] {
            let (stopped, asked) = run(after);
            assert!(stopped.unwrap_err().ends_with("cancelled"), "{line}");
            assert!(asked < after + 40, "{line}: {asked} after {after}");
        }
    }
}
