#![allow(clippy::unwrap_used)]
use fid_geo_ooc::{to_chunks, ChunkCache, LayoutParams, MemStore};
use fid_geo_types::{FrameRef, PointCloud};
use fid_scan_cmd::{Cloud, Element, Project};
use fid_uuid::Uuid;

#[test]
fn same_result_on_cli_chunk_index_and_replay() {
    assert!(fid_scan_cmd::command_defs().unwrap().len() >= 8);
    let pts = (0..400).map(|i| [(i % 20) as f64 * 0.001, (i / 20) as f64 * 0.001, 0.]).collect::<Vec<_>>();
    let c = PointCloud::from_points(FrameRef::from_bytes([1; 16]), &pts).unwrap();
    let store = MemStore::new();
    let m = to_chunks(&c, &store, &LayoutParams { max_chunk_points: 64 }).unwrap();
    let mut p = Project::default();
    let id = Uuid::MAX;
    p.elements.insert(id, Element::Cloud(Box::new(Cloud::new(c))));
    let mut other = p.clone();
    let mut replay = p.clone();
    let args = format!(r#"{{"cloud":"{id}","method":"statistical","k":16,"multiplier":2}}"#);
    p.invoke_cli(
        "cloud",
        "remove-outliers",
        &["--cloud", &id.to_string(), "--method", "statistical", "--k", "16", "--multiplier", "2", "--json"],
    )
    .unwrap();
    other.invoke_chunked("cloud_remove_outliers", args.as_bytes(), &m, &store, &ChunkCache::new(16 << 20)).unwrap();
    assert_eq!(p.journal, other.journal);
    p.invoke_cli("cloud", "subsample-random", &["--cloud", &id.to_string(), "--seed", "42", "--target", "50"]).unwrap();
    p.invoke_cli("cloud", "estimate-normals", &["--cloud", &id.to_string(), "--k", "16"]).unwrap();
    let normals = p.journal[2].outputs[0].0;
    p.invoke_cli("cloud", "orient-normals", &["--cloud", &normals.to_string(), "--propagate", "--axis", "z"]).unwrap();
    for entry in &p.journal {
        replay.replay(entry).unwrap();
    }
    assert_eq!(p.journal, replay.journal);
    assert!(p.invoke_cli("cloud", "subsample-grid", &["--cloud", &id.to_string(), "--spacing", "0"]).is_err());
    assert_eq!(p.journal.len(), 4);
}

#[test]
fn partial_normals_are_retained_outside_the_new_selection() {
    use fid_scan_cloud::process::normals::Normals;
    use fid_scan_cmd::Selection;
    let mut p = Project::default();
    let points = (0..16).map(|i| [(i % 4) as f64, (i / 4) as f64, 0.]).collect::<Vec<_>>();
    let mut c = Cloud::new(PointCloud::from_points(FrameRef::from_bytes([1; 16]), &points).unwrap());
    let mut previous = vec![None; 16];
    previous[1] = Some([1., 0., 0.]);
    c.sparse = Some(Normals::from_vectors(&c.data, previous).unwrap().into());
    let (id, sel) = (Uuid::MAX, Uuid::from_u128(2));
    p.selections.insert(sel, Selection { target: id, digest: c.digest(), mask: (0..16).map(|i| i == 0).collect() });
    p.elements.insert(id, Element::Cloud(Box::new(c)));
    let raw = format!(r#"{{"cloud":"{id}","selection":"{sel}","k":8}}"#);
    p.invoke_mcp("cloud_estimate_normals", raw.as_bytes()).unwrap();
    let updated = p.cloud(p.journal[0].outputs[0].0).unwrap().sparse.as_ref().unwrap();
    assert_eq!(updated.valid_count, 2);
    assert_eq!(updated.vectors[1], Some([1., 0., 0.]));
    assert!(updated.vectors[0].is_some());
}

#[test]
fn eight_scan_ring_preserves_markers_and_rotates_partial_normals() {
    use fid_scan_cloud::process::normals::Normals;
    let mut p = Project::default();
    let ids = (1..=8).map(Uuid::from_u128).collect::<Vec<_>>();
    let ring = [[1., 0.], [1., 1.], [0., 1.], [-1., 1.], [-1., 0.], [-1., -1.], [0., -1.], [1., -1.]];
    for (i, id) in ids.iter().enumerate() {
        // Each station sees only two adjacent targets. Together these form
        // a closed overlap loop, including the edge from scan 8 to scan 1.
        let mut pts = Vec::new();
        let mut vectors = Vec::new();
        let (s, c) = (0.0002 * i as f64).sin_cos();
        for centre in [ring[i], ring[(i + 1) % 8]] {
            for axis in 0..3 {
                for j in 0..25 {
                    let mut pt = [0.; 3];
                    pt[(axis + 1) % 3] = (j % 5) as f64 * 0.009 - 0.018;
                    pt[(axis + 2) % 3] = (j / 5) as f64 * 0.009 - 0.018;
                    pt[axis] = 0.05;
                    pt[0] += centre[0] * 0.3;
                    pt[1] += centre[1] * 0.3;
                    let rotate = |[x, y, z]: [f64; 3]| [c * x - s * y, s * x + c * y, z];
                    let mut xyz = rotate(pt);
                    xyz[0] += i as f64 * 0.0001;
                    pts.push(xyz);
                    let mut dir = [0.; 3];
                    dir[axis] = 1.;
                    vectors.push((j != 0).then_some(rotate(dir)));
                }
            }
        }
        let mut cloud = Cloud::new(PointCloud::from_points(FrameRef::from_bytes([1; 16]), &pts).unwrap());
        cloud.sparse = Some(Normals::from_vectors(&cloud.data, vectors).unwrap().into());
        p.elements.insert(*id, Element::Cloud(Box::new(cloud)));
    }
    let mut replay = p.clone();
    let scans = ids.iter().map(|id| format!(r#""{id}""#)).collect::<Vec<_>>().join(",");
    p.invoke_mcp("cloud_register_global", format!(r#"{{"scans":[{scans}]}}"#).as_bytes()).unwrap();
    let out = &p.journal[0].outputs;
    assert_eq!(out.len(), 8);
    let first = &p.cloud(out[0].0).unwrap().registration.as_ref().unwrap().marker;
    for (id, (output, _)) in ids.iter().zip(out) {
        let original = p.cloud(*id).unwrap();
        let c = p.cloud(*output).unwrap();
        let evidence = c.registration.as_ref().unwrap();
        assert_eq!(evidence.marker.group_id(), first.group_id());
        assert_eq!(evidence.marker.report_digest(), first.report_digest());
        assert_eq!(evidence.source_digest, original.digest());
        assert_eq!(evidence.input_digest, fid_geo_types::digest_point_cloud(&original.data));
        let n = c.sparse.as_ref().unwrap();
        assert_eq!(n.valid, original.sparse.as_ref().unwrap().valid);
        assert_eq!(n.vectors[0], None);
        let normal = n.vectors[1].unwrap();
        assert!(normal[1].abs() < 1e-8 && (normal[0] - 1.).abs() < 1e-8, "{normal:?}");
        assert!(c.data.attributes().normal.is_none());
    }
    replay.replay(&p.journal[0]).unwrap();
    assert_eq!(p.journal, replay.journal);
    let args = format!(r#"{{"scans":[{scans}]}}"#);
    let mut altered = replay.clone();
    let (member, digest) = out[1];
    if let Some(Element::Cloud(c)) = altered.elements.get_mut(&member) {
        c.registration.as_mut().unwrap().marker = first.clone();
    }
    assert_eq!(altered.cloud(member).unwrap().digest(), digest);
    assert_eq!(altered.invoke_mcp("cloud_register_global", args.as_bytes()).unwrap_err().code, "scan.id_collision");
    assert_eq!(altered.journal, replay.journal);
    let missing = out[3].0;
    let surviving: Vec<_> =
        out.iter().filter(|(id, _)| *id != missing).map(|(id, _)| (*id, p.cloud(*id).unwrap().data.clone())).collect();
    p.elements.remove(&missing);
    assert_eq!(p.invoke_mcp("cloud_register_global", args.as_bytes()).unwrap_err().code, "scan.id_collision");
    assert_eq!(p.journal, replay.journal);
    assert!(!p.elements.contains_key(&missing));
    for (id, before) in surviving {
        assert!(std::sync::Arc::ptr_eq(&before, &p.cloud(id).unwrap().data));
    }
}

#[test]
fn curvature_cli_and_chunked_queries_replay_the_same_surface() {
    let points = (0..32 * 20)
        .map(|i| {
            let x = ((i % 32) as f64 - 16.) * 0.00035;
            [x, (i / 32) as f64 * 0.00035, x.max(0.).powi(2) / 0.004]
        })
        .collect::<Vec<_>>();
    let cloud = PointCloud::from_points(FrameRef::from_bytes([1; 16]), &points).unwrap();
    let store = MemStore::new();
    let manifest = to_chunks(&cloud, &store, &LayoutParams { max_chunk_points: 64 }).unwrap();
    let mut cli = Project::default();
    let id = Uuid::MAX;
    cli.elements.insert(id, Element::Cloud(Box::new(Cloud::new(cloud))));
    let mut chunks = cli.clone();
    let mut replay = cli.clone();
    let params = format!(r#"{{"cloud":"{id}","min_spacing":0.0005,"max_spacing":0.004}}"#);
    let input = id.to_string();
    let invoke = |p: &mut Project, min: &str| {
        p.invoke_cli(
            "cloud",
            "subsample-curvature",
            &["--cloud", &input, "--min-spacing", min, "--max-spacing", "0.004", "--json"],
        )
    };
    assert!(invoke(&mut cli, "0.005").is_err());
    assert!(cli.journal.is_empty());
    invoke(&mut cli, "0.0005").unwrap();
    chunks
        .invoke_chunked("cloud_subsample_curvature", params.as_bytes(), &manifest, &store, &ChunkCache::new(16 << 20))
        .unwrap();
    assert_eq!(cli.journal, chunks.journal);
    replay.replay(&cli.journal[0]).unwrap();
    assert_eq!(cli.journal, replay.journal);
    let out = cli.journal[0].outputs[0].0;
    let sample = cli.cloud(out).unwrap();
    assert!((2..points.len() as u64).contains(&sample.data.len()));
    assert_eq!(sample.digest(), replay.cloud(out).unwrap().digest());
    assert_eq!(sample.digest(), chunks.cloud(out).unwrap().digest());
    assert_eq!(fid_geo_types::digest_point_cloud(&cli.cloud(id).unwrap().data), manifest.original_digest);
}

#[test]
fn repeating_a_seed_reuses_only_an_intact_derived_element() {
    let points = (0..64).map(|i| [i as f64, 1., 0.]).collect::<Vec<_>>();
    let cloud = PointCloud::from_points(FrameRef::from_bytes([1; 16]), &points).unwrap();
    let id = Uuid::MAX;
    let mut p = Project::default();
    p.elements.insert(id, Element::Cloud(Box::new(Cloud::new(cloud))));
    let mut replay = p.clone();
    let mut imported = p.clone();
    let sample = |project: &mut Project, seed: &str| {
        project.invoke_cli("cloud", "subsample-random", &["--cloud", &id.to_string(), "--seed", seed, "--target", "10"])
    };
    let first = sample(&mut p, "42").unwrap();
    let (out, digest) = p.journal[0].outputs[0];
    let saved = p.cloud(out).unwrap().data.clone();
    sample(&mut p, "43").unwrap();
    assert_ne!(digest, p.journal[1].outputs[0].1);
    assert_eq!(first, sample(&mut p, "42").unwrap());
    assert_eq!(p.journal[0], p.journal[2]);
    assert_eq!(p.elements.len(), 3);
    assert!(std::sync::Arc::ptr_eq(&saved, &p.cloud(out).unwrap().data));
    for entry in &p.journal {
        replay.replay(entry).unwrap();
    }
    assert_eq!(replay.journal, p.journal);
    // Even identical data is not a prior derivation when the ID was imported.
    imported.elements.insert(out, p.elements[&out].clone());
    assert_eq!(sample(&mut imported, "42").unwrap_err().code, "scan.id_collision");
    assert!(imported.journal.is_empty());
    p.elements.insert(out, p.elements[&id].clone());
    let before = p.cloud(out).unwrap().digest();
    assert_eq!(sample(&mut p, "42").unwrap_err().code, "scan.id_collision");
    assert_eq!(p.cloud(out).unwrap().digest(), before);
    p.elements.remove(&out);
    assert_eq!(sample(&mut p, "42").unwrap_err().code, "scan.id_collision");
    assert!(!p.elements.contains_key(&out));
    assert_eq!(p.journal.len(), 3);
}
