//! ALN.DATUM.SYS.FIXT acceptance criteria AC-1 to AC-3 and every error path of the fixture
//! generator, writer and v1 reader (`tests/datum_fixtures/`).
//!
//! The expected transforms, free DoF, point counts and the noise-free point-file and case-core
//! digests come from the independent reference `fixtures/aln/datum/sys/fixt/make_datum_fixtures.py`
//! (`truths.txt`), never from running this crate. AC-1 (byte identity on every platform) is
//! the comparison with the committed corpus, run on every CI target. To rewrite the committed
//! corpus after a deliberate format change: `FID_DATUM_FIXT_WRITE=1 cargo test -p
//! fid-align-solve --test datum_fixt`, then `python fixtures/aln/datum/sys/fixt/make_datum_fixtures.py --check`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod datum_fixtures;

use datum_fixtures::{
    canonical, cases, check_feature, corpus_digest, digest, generate, generate_cases, hexf, json_file, load_dir,
    max_surface_distance, num, parse_json_file, points_file, quat_matrix, sample_feature, standard_normal, transform,
    validate, write_files, CaseDef, Feature, FixtError, Jv, Mask, NominalDatum, Side, Transform, CASE_NAMES,
    CORPUS_HEADER, CORPUS_SEED, DOF_ORDER, FORMAT, FRAME_TOL, GENERATOR, INDEX_FORMAT, MAX_ROTATION_RAD, MAX_SEED,
    MAX_TRANSLATION_M, MIN_POINTS, VERSION,
};

fn dir() -> String {
    format!("{}/fixtures/aln/datum/sys/fixt", fid_testkit::WORKSPACE_ROOT)
}

// ------------------------------------------------------------------ the reference truths

#[derive(Debug, Default)]
struct TruthCase {
    name: String,
    streams: u64,
    geometry: u64,
    free: Vec<String>,
    noise: String,
    q: Vec<String>,
    r: Vec<String>,
    t: Vec<String>,
    datums: Vec<(String, String, usize, String)>,
    core: Option<String>,
}

fn kv<'a>(tok: &'a str, key: &str) -> &'a str {
    tok.strip_prefix(&format!("{key}=")).unwrap_or_else(|| panic!("expected {key}= in {tok}"))
}

fn truths() -> (String, Vec<TruthCase>) {
    let text = std::fs::read_to_string(format!("{}/truths.txt", dir())).unwrap();
    assert!(!text.contains('\r'));
    let mut corpus = String::new();
    let mut out: Vec<TruthCase> = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let tok: Vec<&str> = line.split(' ').collect();
        match tok[0] {
            "corpus" => corpus = line.to_string(),
            "case" => out.push(TruthCase {
                name: tok[1].to_string(),
                streams: kv(tok[2], "streams").parse().unwrap(),
                geometry: kv(tok[3], "geometry").parse().unwrap(),
                free: match kv(tok[4], "free") {
                    "-" => vec![],
                    s => s.split(',').map(str::to_string).collect(),
                },
                noise: tok[5..].join(" "),
                ..TruthCase::default()
            }),
            "transform" => {
                let c = out.last_mut().unwrap();
                assert_eq!(c.name, tok[1]);
                c.q = kv(tok[2], "q").split(',').map(str::to_string).collect();
                c.r = kv(tok[3], "r").split(',').map(str::to_string).collect();
                c.t = kv(tok[4], "t").split(',').map(str::to_string).collect();
            }
            "datum" => {
                let c = out.last_mut().unwrap();
                assert_eq!(c.name, tok[1]);
                let count = kv(tok[4], "count").parse().unwrap();
                c.datums.push((tok[2].to_string(), tok[3].to_string(), count, kv(tok[5], "points").to_string()));
            }
            "core" => {
                let c = out.last_mut().unwrap();
                assert_eq!(c.name, tok[1]);
                c.core = Some(tok[2].to_string());
            }
            other => panic!("unknown truths record {other}"),
        }
    }
    (corpus, out)
}

fn hexes(v: &[f64]) -> Vec<String> {
    v.iter().map(|x| hexf(*x)).collect()
}

// ------------------------------------------------------------------ AC-1

#[test]
fn ac1_seed_1_twice_is_byte_identical_and_matches_the_committed_corpus() {
    let a = generate(CORPUS_SEED).unwrap();
    let b = generate(CORPUS_SEED).unwrap();
    assert_eq!(a, b, "two runs differ");
    assert_eq!(a.seed, CORPUS_SEED);
    if std::env::var_os("FID_DATUM_FIXT_WRITE").is_some() {
        assert_eq!(write_files(&dir(), &a.files).unwrap(), a.files.len());
        return;
    }
    let committed = load_dir(&dir()).unwrap();
    let names: Vec<&str> = committed.iter().map(|(n, _)| n.as_str()).collect();
    let want: Vec<&str> = a.files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, want);
    for ((name, got), (_, have)) in a.files.iter().zip(&committed) {
        assert!(got == have, "{name} differs from the committed fixture on {}", std::env::consts::ARCH);
    }
    let index = parse_json_file("corpus.json", &committed[0].1).unwrap();
    assert_eq!(index.get("corpus_digest"), Some(&Jv::Str(a.corpus_digest.clone())));
    let report = validate(&committed).unwrap();
    assert_eq!(report.corpus_digest(), a.corpus_digest);
}

#[test]
fn ac1_matches_the_reference_truths() {
    let (corpus, tr) = truths();
    assert_eq!(
        corpus,
        format!("corpus format={FORMAT} version={VERSION} generator={GENERATOR} seed={CORPUS_SEED} cases=4")
    );
    let generated = generate(CORPUS_SEED).unwrap();
    let defs = cases();
    assert_eq!(tr.len(), defs.len());
    assert_eq!(defs.iter().map(|c| c.name).collect::<Vec<_>>(), CASE_NAMES);
    for ((t, d), g) in tr.iter().zip(&defs).zip(&generated.cases) {
        assert_eq!((t.name.as_str(), t.streams, t.geometry), (d.name, d.stream_case, d.geometry_case));
        assert_eq!(g.name, d.name);
        assert_eq!(t.free, d.free, "{}: free DoF", d.name);
        let noise = match d.noise {
            None => format!("noise=none sigma={} seed=0", hexf(0.0)),
            Some((s, n)) => format!("noise=gaussian_normal sigma={} seed={n}", hexf(s)),
        };
        assert_eq!(t.noise, noise, "{}", d.name);
        assert_eq!(hexes(&g.transform.q), t.q, "{}: quaternion", d.name);
        assert_eq!(hexes(&g.transform.r), t.r, "{}: rotation", d.name);
        assert_eq!(hexes(&g.transform.t), t.t, "{}: translation", d.name);
        assert_eq!(transform(CORPUS_SEED, d.geometry_case).unwrap(), g.transform);
        assert_eq!(t.datums.len(), g.point_files.len());
        for ((label, kind, count, pdig), (feat, (file, bytes, pts))) in
            t.datums.iter().zip(d.features.iter().zip(&g.point_files))
        {
            assert_eq!(label, feat.label());
            let k = match feat {
                Feature::Plane { .. } => "plane",
                Feature::Cylinder { .. } => "cylinder",
            };
            assert_eq!(kind, k);
            assert_eq!(*count, pts.len(), "{file}");
            assert!(pts.len() >= MIN_POINTS);
            if d.noise.is_none() {
                assert_eq!(*pdig, digest(bytes), "{file}: point file digest");
            } else {
                assert_eq!(pdig, "-");
            }
        }
        match &t.core {
            Some(c) => assert_eq!(*c, digest(&canonical(&g.core)), "{}: core digest", d.name),
            None => assert!(d.noise.is_some()),
        }
    }
}

#[test]
fn block_abc_noisy_is_block_abc_plus_normal_noise() {
    let generated = generate(CORPUS_SEED).unwrap();
    let (clean, noisy) = (&generated.cases[0], &generated.cases[3]);
    assert_eq!((clean.name, noisy.name), ("block_abc", "block_abc_noisy"));
    assert_eq!(clean.transform, noisy.transform);
    let def = &cases()[3];
    let (sigma, nseed) = def.noise.unwrap();
    assert_eq!((sigma, nseed), (2e-6, 17));
    let mut moved = 0;
    for (fi, ((_, _, a), (_, _, b))) in clean.point_files.iter().zip(&noisy.point_files).enumerate() {
        let samples = sample_feature(CORPUS_SEED, 1, fi as u64, &def.features[fi]).unwrap();
        for (i, ((pa, pb), s)) in a.iter().zip(b).zip(&samples).enumerate() {
            assert_eq!(*pa, clean.transform.apply(s.p));
            let d = sigma * standard_normal(nseed, (4 << 32) | (16 + fi as u64), i as u64).unwrap();
            let mut p = s.p;
            for (pk, nk) in p.iter_mut().zip(s.n) {
                *pk += d * nk;
            }
            assert_eq!(*pb, noisy.transform.apply(p));
            moved += usize::from(pa != pb);
        }
    }
    assert!(moved > 700, "noise moved {moved} of 768 points");
}

// ------------------------------------------------------------------ AC-2

fn noise_free_distances(report_cases: &[datum_fixtures::FixtureCase]) -> (usize, f64) {
    let mut checked = 0;
    let mut worst: f64 = 0.0;
    for c in report_cases.iter().filter(|c| c.noise().is_none()) {
        for (d, pts) in c.datums().iter().zip(c.points()) {
            let (n, m) = max_surface_distance(d, c.transform(), pts).unwrap();
            assert_eq!(n, pts.len());
            checked += n;
            worst = num("test.max", fid_num::f::total_max(worst, m)).unwrap();
        }
    }
    (checked, worst)
}

#[test]
fn ac2_noise_free_points_lie_on_the_transformed_surfaces() {
    let report = validate(&load_dir(&dir()).unwrap()).unwrap();
    let (checked, worst) = noise_free_distances(report.cases());
    assert_eq!(checked, 768 + 548 + 572);
    assert!(worst <= 1e-12, "largest distance {worst:e} m");
    // Not vacuous: the noisy case is off the surfaces by about sigma.
    let noisy = &report.cases()[3];
    let (sigma, _) = noisy.noise().unwrap();
    let (n, m) = max_surface_distance(&noisy.datums()[0], noisy.transform(), &noisy.points()[0]).unwrap();
    assert_eq!(n, 256);
    assert!(m > 1e-12 && m < 10.0 * sigma, "noisy max {m:e}");
}

#[test]
fn ac2_checker_detects_an_off_surface_point() {
    let report = validate(&load_dir(&dir()).unwrap()).unwrap();
    let block = &report.cases()[0];
    let mut pts = block.points()[0].clone();
    pts[17][2] += 1e-9;
    let (_, m) = max_surface_distance(&block.datums()[0], block.transform(), &pts).unwrap();
    assert!(m > 0.9e-9, "{m:e}");
    let plate = &report.cases()[1];
    let NominalDatum::Cylinder { point, radius, side, .. } = &plate.datums()[1] else { panic!("bore") };
    assert_eq!((*radius, *side), (0.01, Side::Internal));
    let mut pts = plate.points()[1].clone();
    let q = plate.transform().preimage(pts[3]);
    let scale = 1.0 + 1e-6;
    let moved = [point[0] + (q[0] - point[0]) * scale, point[1] + (q[1] - point[1]) * scale, q[2]];
    pts[3] = plate.transform().apply(moved);
    let (_, m) = max_surface_distance(&plate.datums()[1], plate.transform(), &pts).unwrap();
    assert!(m > 0.9e-8, "{m:e}");
}

// ------------------------------------------------------------------ AC-3

#[test]
fn ac3_committed_files_validate_against_v1() {
    let report = validate(&load_dir(&dir()).unwrap()).unwrap();
    assert_eq!(report.files(), 1 + 4 + 10);
    assert_eq!(report.points(), 768 + 548 + 572 + 768);
    assert!(report.checks() > report.files(), "{} checks", report.checks());
    let names: Vec<&str> = report.cases().iter().map(|c| c.name()).collect();
    assert_eq!(names, CASE_NAMES);
    let labels: Vec<Vec<&str>> =
        report.cases().iter().map(|c| c.datums().iter().map(NominalDatum::label).collect()).collect();
    assert_eq!(labels, [vec!["A", "B", "C"], vec!["A", "B"], vec!["A", "B"], vec!["A", "B", "C"]]);
    let free: Vec<&[String]> = report.cases().iter().map(|c| c.expected_free_dof()).collect();
    assert_eq!(free, [&[][..], &["rz".to_string()][..], &["rz".to_string()][..], &[][..]]);
    for c in report.cases() {
        assert_eq!(c.seed(), CORPUS_SEED);
        for pts in c.points() {
            assert!(pts.len() >= MIN_POINTS);
        }
        let tf = c.transform();
        assert_eq!(quat_matrix(tf.q), tf.r);
        let qq = (tf.q[0] * tf.q[0] + tf.q[1] * tf.q[1]) + (tf.q[2] * tf.q[2] + tf.q[3] * tf.q[3]);
        assert!((qq - 1.0).abs() <= FRAME_TOL);
        let vn = (tf.q[1] * tf.q[1] + tf.q[2] * tf.q[2]) + tf.q[3] * tf.q[3];
        assert!(2.0 * fid_num::f::asin(fid_num::f::sqrt(vn).unwrap()).unwrap() <= MAX_ROTATION_RAD);
        assert!((tf.t[0] * tf.t[0] + tf.t[1] * tf.t[1]) + tf.t[2] * tf.t[2] <= MAX_TRANSLATION_M * MAX_TRANSLATION_M);
    }
    assert_eq!(report.cases()[3].noise(), Some((2e-6, 17)));
    let NominalDatum::Cylinder { side, .. } = &report.cases()[2].datums()[0] else { panic!("shaft") };
    assert_eq!(*side, Side::External);
    let committed = load_dir(&dir()).unwrap();
    let text = String::from_utf8(committed[1].1.clone()).unwrap();
    assert!(text.contains("\"data\":\"synthetic\"") && text.contains("\"source\":\"simulated\""), "D-045 markers");
    assert!(String::from_utf8_lossy(&committed[2].1).starts_with("# DatumAlignFixture v1 simulated points "));
}

#[test]
fn ac3_other_seeds_generate_valid_corpora() {
    let one = generate(CORPUS_SEED).unwrap();
    for seed in [2, 3, 17, MAX_SEED] {
        let g = generate(seed).unwrap();
        assert_ne!(g.corpus_digest, one.corpus_digest);
        let report = validate(&g.files).unwrap();
        assert_eq!(report.cases().len(), 4);
        let (checked, worst) = noise_free_distances(report.cases());
        assert_eq!(checked, 768 + 548 + 572);
        assert!(worst <= 1e-12, "seed {seed}: {worst:e}");
    }
}

#[test]
fn corpus_digest_covers_every_core_in_order() {
    let g = generate(CORPUS_SEED).unwrap();
    let refs: Vec<(&str, &Jv)> = g.cases.iter().map(|c| (c.name, &c.core)).collect();
    assert_eq!(corpus_digest(&refs), g.corpus_digest);
    let mut pre = String::from(CORPUS_HEADER);
    for c in &g.cases {
        pre.push_str(&format!("{} {}\n", c.name, digest(&canonical(&c.core))));
    }
    assert_eq!(digest(pre.as_bytes()), g.corpus_digest);
    let swapped = [refs[1], refs[0], refs[2], refs[3]];
    assert_ne!(corpus_digest(&swapped), g.corpus_digest);
    let pf = &g.cases[0].point_files[0];
    assert_eq!(points_file("block_abc", "A", &pf.2), pf.1);
    assert_eq!(DOF_ORDER, ["tx", "ty", "tz", "rx", "ry", "rz"]);
}

// ------------------------------------------------------------------ generator errors

#[test]
fn seed_zero_is_invalid_seed() {
    let e = generate(0).unwrap_err();
    assert_eq!(e.code(), "invalid_seed");
    assert!(e.to_string().contains("reserved"));
    assert_eq!(generate_cases(0, &cases()).unwrap_err(), FixtError::InvalidSeed { seed: 0 });
    for seed in [MAX_SEED + 1, u64::MAX] {
        assert_eq!(generate(seed).unwrap_err(), FixtError::InvalidSeed { seed });
    }
}

#[test]
fn unwritable_directory_is_write_failed() {
    let g = generate(CORPUS_SEED).unwrap();
    // A directory path under a regular file cannot be written on any platform.
    let e = write_files(&format!("{}/corpus.json", dir()), &g.files[..1]).unwrap_err();
    assert_eq!(e.code(), "write_failed");
    assert!(e.to_string().starts_with("write_failed: "));
}

#[test]
fn missing_corpus_is_read_failed() {
    let e = load_dir(&format!("{}/no_such_dir", dir())).unwrap_err();
    assert_eq!(e.code(), "read_failed");
    assert!(e.to_string().contains("corpus.json"));
}

#[test]
fn numeric_refusal_is_numeric() {
    let e = num("test.sqrt", fid_num::f::sqrt(-1.0)).unwrap_err();
    assert_eq!(e.code(), "numeric");
    assert!(e.to_string().contains("test.sqrt"));
    assert_eq!(num("test.sqrt", fid_num::f::sqrt(4.0)).unwrap(), 2.0);
}

fn plane_a() -> Feature {
    cases()[0].features[0].clone()
}

fn bore_b() -> Feature {
    cases()[1].features[1].clone()
}

#[test]
fn bad_features_are_invalid_feature() {
    let mut bad: Vec<(Feature, &str)> = Vec::new();
    let with = |f: fn(&mut Feature)| {
        let mut p = plane_a();
        f(&mut p);
        p
    };
    bad.push((
        with(|p| {
            if let Feature::Plane { origin, .. } = p {
                origin[0] = f64::NAN
            }
        }),
        "origin",
    ));
    bad.push((
        with(|p| {
            if let Feature::Plane { normal, .. } = p {
                *normal = [0.6, 0.8, 0.0]
            }
        }),
        "normal",
    ));
    bad.push((
        with(|p| {
            if let Feature::Plane { eu, .. } = p {
                *eu = [0.0, 0.0, 1.0]
            }
        }),
        "distinct",
    ));
    bad.push((
        with(|p| {
            if let Feature::Plane { a, .. } = p {
                *a = [0.09, 0.01]
            }
        }),
        "a range",
    ));
    bad.push((
        with(|p| {
            if let Feature::Plane { b, .. } = p {
                b[1] = f64::INFINITY
            }
        }),
        "b range",
    ));
    bad.push((
        with(|p| {
            if let Feature::Plane { na, .. } = p {
                *na = 0
            }
        }),
        "na count",
    ));
    bad.push((
        with(|p| {
            if let Feature::Plane { nb, .. } = p {
                *nb = 5000
            }
        }),
        "nb count",
    ));
    bad.push((
        with(|p| {
            if let Feature::Plane { mask, .. } = p {
                *mask = Mask::Include { a: 0.0, b: 0.0, rho: -1.0 }
            }
        }),
        "mask",
    ));
    bad.push((
        with(|p| {
            if let Feature::Plane { mask, .. } = p {
                *mask = Mask::Exclude { a: f64::NAN, b: 0.0, rho: 1.0 }
            }
        }),
        "mask",
    ));
    let cyl = |f: fn(&mut Feature)| {
        let mut c = bore_b();
        f(&mut c);
        c
    };
    bad.push((
        cyl(|c| {
            if let Feature::Cylinder { radius, .. } = c {
                *radius = f64::NAN
            }
        }),
        "radius",
    ));
    bad.push((
        cyl(|c| {
            if let Feature::Cylinder { radius, .. } = c {
                *radius = 0.0
            }
        }),
        "radius",
    ));
    bad.push((
        cyl(|c| {
            if let Feature::Cylinder { centre, .. } = c {
                centre[2] = f64::INFINITY
            }
        }),
        "centre",
    ));
    bad.push((
        cyl(|c| {
            if let Feature::Cylinder { e1, .. } = c {
                *e1 = [0.0, 0.0, 1.0]
            }
        }),
        "distinct",
    ));
    bad.push((
        cyl(|c| {
            if let Feature::Cylinder { axis, .. } = c {
                *axis = [0.0, 0.0, 2.0]
            }
        }),
        "axis",
    ));
    bad.push((
        cyl(|c| {
            if let Feature::Cylinder { h, .. } = c {
                *h = [0.0, 0.0]
            }
        }),
        "h range",
    ));
    bad.push((
        cyl(|c| {
            if let Feature::Cylinder { nk, .. } = c {
                *nk = 0
            }
        }),
        "nk count",
    ));
    for (f, why) in &bad {
        let e = check_feature(f).unwrap_err();
        assert_eq!(e.code(), "invalid_feature", "{why}");
        assert!(e.to_string().contains(why), "{why}: {e}");
        assert_eq!(sample_feature(CORPUS_SEED, 1, 0, f).unwrap_err(), e);
    }
    // A valid definition with too few points (12 x 16 = 192 < 200) is refused too.
    let few = with(|p| {
        if let Feature::Plane { na, .. } = p {
            *na = 12
        }
    });
    check_feature(&few).unwrap();
    let e = sample_feature(CORPUS_SEED, 1, 0, &few).unwrap_err();
    assert!(e.to_string().contains("192 points, fewer than 200"), "{e}");
}

#[test]
fn bad_case_tables_are_invalid_feature() {
    let base = cases();
    let mut none = base[1].clone();
    none.features.clear();
    let mut four = base[0].clone();
    four.features.push(plane_a());
    let dup = vec![base[0].clone(), base[0].clone()];
    let mut unnamed = base[0].clone();
    unnamed.name = "";
    let mut zero_sigma = base[3].clone();
    zero_sigma.noise = Some((0.0, 17));
    let mut nan_sigma = base[3].clone();
    nan_sigma.noise = Some((f64::NAN, 17));
    let mut zero_noise_seed = base[3].clone();
    zero_noise_seed.noise = Some((2e-6, 0));
    let mut big_noise_seed = base[3].clone();
    big_noise_seed.noise = Some((2e-6, MAX_SEED + 1));
    let mut bad_feat = base[2].clone();
    bad_feat.features[1] = with_plane(|p| {
        if let Feature::Plane { na, .. } = p {
            *na = 0
        }
    });
    for (table, why) in [
        (vec![none], "one to three"),
        (vec![four], "one to three"),
        (dup, "unique"),
        (vec![unnamed], "unique"),
        (vec![bad_feat], "na count"),
        (vec![zero_sigma], "noise needs"),
        (vec![nan_sigma], "noise needs"),
        (vec![zero_noise_seed], "noise needs"),
        (vec![big_noise_seed], "noise needs"),
        (vec![named("con")], "case-name rule"),
        (vec![named("Lpt9")], "case-name rule"),
        (vec![named("block.abc")], "case-name rule"),
    ] {
        let e = generate_cases(CORPUS_SEED, &table).unwrap_err();
        assert_eq!(e.code(), "invalid_feature");
        assert!(e.to_string().contains(why), "{why}: {e}");
    }
    let one: [CaseDef; 1] = [base[2].clone()];
    let g = generate_cases(CORPUS_SEED, &one).unwrap();
    assert_eq!(validate(&g.files).unwrap().cases().len(), 1);
}

fn named(name: &'static str) -> CaseDef {
    let mut c = cases()[0].clone();
    c.name = name;
    c
}

fn with_plane(f: fn(&mut Feature)) -> Feature {
    let mut p = plane_a();
    f(&mut p);
    p
}

// ------------------------------------------------------------------ reader errors

#[test]
fn json_reader_refuses_noncanonical_bytes() {
    let bad: [(&[u8], &str); 13] = [
        (b"\xef\xbb\xbf{}\n", "byte order mark"),
        (b"{}", "exactly one LF"),
        (b"{}\n\n", "exactly one LF"),
        (b"{\"a\":\t1}\n", "control"),
        (b"{\"a\":1}\r\n", "control"),
        (b"{\"a\":\"\xc3\xa9\"}\n", "non-ASCII"),
        (b"{\"a\":\"x\\ny\"}\n", "escape"),
        (b"{\"b\":1,\"a\":2}\n", "out of order"),
        (b"{\"a\":1,\"a\":2}\n", "duplicate"),
        (b"{\"a\":01}\n", "leading zero"),
        (b"{\"a\":9007199254740992}\n", "2^53"),
        (b"{\"a\":1} \n", "trailing"),
        (b"{ \"a\":1}\n", "expected '\"'"),
    ];
    for (raw, why) in bad {
        let e = parse_json_file("t.json", raw).unwrap_err();
        assert_eq!(e.code(), "invalid_fixture");
        assert!(e.to_string().contains(why), "{why}: {e}");
    }
    let deep = format!("{}1{}\n", "[".repeat(17), "]".repeat(17));
    let e = parse_json_file("t.json", deep.as_bytes()).unwrap_err();
    assert!(e.to_string().contains("nesting too deep"), "{e}");
    let shallow = format!("{}1{}\n", "[".repeat(16), "]".repeat(16));
    parse_json_file("t.json", shallow.as_bytes()).unwrap();
    let ok = parse_json_file("t.json", b"{\"a\":[1,\"x\",{}],\"b\":[]}\n").unwrap();
    assert_eq!(json_file(&ok), b"{\"a\":[1,\"x\",{}],\"b\":[]}\n");
    for raw in [&b"{\"a\":true}\n"[..], b"{\"a\":-1}\n", b"{\"a\":1.5}\n", b"{\"a\":\"x}\n", b"{\"a\"1}\n", b"[1 2]\n"]
    {
        assert_eq!(parse_json_file("t.json", raw).unwrap_err().code(), "invalid_fixture");
    }
}

/// The in-memory corpus with case file `case` rewritten by `f` (keys re-sorted, final LF).
fn mutate_case(case: &str, f: impl FnOnce(&mut Jv)) -> Vec<(String, Vec<u8>)> {
    let mut files = generate(CORPUS_SEED).unwrap().files;
    let entry = files.iter_mut().find(|(n, _)| n == &format!("{case}.json")).unwrap();
    let mut doc = parse_json_file(case, &entry.1).unwrap();
    f(&mut doc);
    entry.1 = json_file(&doc);
    files
}

/// The corpus with point file `file` rewritten by `f` and its digest updated in the case file.
fn mutate_points(case: &str, label: &str, f: impl FnOnce(String) -> String) -> Vec<(String, Vec<u8>)> {
    let mut files = generate(CORPUS_SEED).unwrap().files;
    let pname = format!("{case}.{label}.pts");
    let pe = files.iter_mut().find(|(n, _)| *n == pname).unwrap();
    pe.1 = f(String::from_utf8(pe.1.clone()).unwrap()).into_bytes();
    let dg = digest(&pe.1);
    let ce = files.iter_mut().find(|(n, _)| n == &format!("{case}.json")).unwrap();
    let mut doc = parse_json_file(case, &ce.1).unwrap();
    if let Some(Jv::Arr(ms)) = doc.get_mut("measured") {
        for m in ms.iter_mut() {
            if m.get("label") == Some(&Jv::Str(label.to_string())) {
                *m.get_mut("digest").unwrap() = Jv::Str(dg.clone());
            }
        }
    }
    ce.1 = json_file(&doc);
    files
}

fn set(doc: &mut Jv, k: &str, v: Jv) {
    match doc {
        Jv::Obj(m) => match m.iter_mut().find(|(key, _)| key == k) {
            Some(e) => e.1 = v,
            None => m.push((k.to_string(), v)),
        },
        _ => panic!("not an object"),
    }
}

fn s(v: &str) -> Jv {
    Jv::Str(v.to_string())
}

fn datum0(doc: &mut Jv) -> &mut Jv {
    match doc.get_mut("nominal_datums") {
        Some(Jv::Arr(a)) => &mut a[0],
        _ => panic!("nominal_datums"),
    }
}

fn measured0(doc: &mut Jv) -> &mut Jv {
    match doc.get_mut("measured") {
        Some(Jv::Arr(a)) => &mut a[0],
        _ => panic!("measured"),
    }
}

fn tf(doc: &mut Jv) -> &mut Jv {
    doc.get_mut("true_transform").unwrap()
}

fn expect(files: &[(String, Vec<u8>)], code: &str, why: &str) {
    let e = validate(files).unwrap_err();
    assert_eq!(e.code(), code, "{why}: {e}");
    assert!(e.to_string().contains(why), "{why}: {e}");
}

#[test]
fn case_file_violations_are_refused() {
    let big = {
        let v = 0.05;
        let w = fid_num::f::sqrt(1.0 - v * v).unwrap();
        let q = [w, v, 0.0, 0.0];
        (q, quat_matrix(q))
    };
    let arr = |v: &[f64]| Jv::Arr(v.iter().map(|x| Jv::Str(hexf(*x))).collect());
    let cases: Vec<(&str, Mutation, &str, &str)> = vec![
        ("block_abc", m(|d| set(d, "version", Jv::Int(2))), "unsupported_version", "version 2"),
        ("block_abc", m(|d| set(d, "format", s("Other"))), "invalid_fixture", "format must be"),
        ("block_abc", m(|d| set(d, "zzz", s("x"))), "invalid_fixture", "unknown key \"zzz\""),
        (
            "block_abc",
            m(|d| {
                if let Jv::Obj(m) = d {
                    m.retain(|(k, _)| k != "units")
                }
            }),
            "invalid_fixture",
            "missing key \"units\"",
        ),
        ("block_abc", m(|d| set(d, "case", s("Bad-Name"))), "invalid_fixture", "must match"),
        ("block_abc", m(|d| set(d, "case", s("aux"))), "invalid_fixture", "is a Windows device name"),
        ("block_abc", m(|d| set(d, "case", s("com7"))), "invalid_fixture", "is a Windows device name"),
        ("block_abc", m(|d| set(d, "case", s("plate_bore"))), "invalid_fixture", "must live in"),
        ("block_abc", m(|d| set(d, "generator", s(""))), "invalid_fixture", "generator must not be empty"),
        ("block_abc", m(|d| set(d, "data", s("measured"))), "invalid_fixture", "data must be"),
        ("block_abc", m(|d| set(d, "license", s("MIT"))), "invalid_fixture", "license must be"),
        ("block_abc", m(|d| set(d, "units", s("mm"))), "invalid_fixture", "units must be"),
        ("block_abc", m(|d| set(d, "seed", Jv::Int(0))), "invalid_fixture", "seed 0 is reserved"),
        ("block_abc", m(|d| set(d, "seed", Jv::Int(7))), "invalid_fixture", "seed differs"),
        ("block_abc", m(|d| set(d, "seed", s("1"))), "invalid_fixture", "seed must be an integer"),
        ("block_abc", m(|d| set(d, "corpus_digest", s("sha256:00"))), "invalid_fixture", "is not a sha256: digest"),
        ("block_abc", m(|d| set(d, "corpus_digest", s(&digest(b"x")))), "invalid_fixture", "differs from corpus.json"),
        ("block_abc", m(|d| set(d, "nominal_datums", Jv::Arr(vec![]))), "invalid_fixture", "1 to 3 entries"),
        ("block_abc", m(|d| set(datum0(d), "precedence", s("secondary"))), "invalid_fixture", "out of order"),
        ("block_abc", m(|d| set(datum0(d), "label", s("a"))), "invalid_fixture", "one uppercase letter"),
        ("block_abc", m(|d| set(datum0(d), "label", s("B"))), "invalid_fixture", "repeated"),
        (
            "block_abc",
            m(|d| set(datum0(d), "feature_type", s("sphere"))),
            "invalid_fixture",
            "is not plane or cylinder",
        ),
        ("block_abc", m(|d| set(datum0(d), "side", s("internal"))), "invalid_fixture", "unknown key \"side\""),
        ("block_abc", m(move |d| set(datum0(d), "normal", arr(&[0.0, 0.0, 2.0]))), "invalid_fixture", "unit vector"),
        (
            "block_abc",
            m(|d| set(datum0(d), "normal", Jv::Arr(vec![s("0"); 3]))),
            "invalid_fixture",
            "not 16 lowercase hex",
        ),
        (
            "block_abc",
            m(|d| set(datum0(d), "point", Jv::Arr(vec![s("7ff0000000000000"); 3]))),
            "invalid_fixture",
            "not a finite number",
        ),
        (
            "block_abc",
            m(|d| set(datum0(d), "point", Jv::Arr(vec![s("0000000000000000"); 2]))),
            "invalid_fixture",
            "must have 3 entries",
        ),
        ("block_abc", m(|d| set(datum0(d), "point", Jv::Arr(vec![Jv::Int(0); 3]))), "invalid_fixture", "hex strings"),
        ("block_abc", m(|d| set(datum0(d), "point", s("x"))), "invalid_fixture", "point must be an array"),
        ("plate_bore", m(|d| set(datum1(d), "side", s("both"))), "invalid_fixture", "is not internal or external"),
        (
            "plate_bore",
            m(|d| set(datum1(d), "radius_m", s(&hexf(-0.01)))),
            "invalid_fixture",
            "radius_m must be positive",
        ),
        (
            "plate_bore",
            m(move |d| set(datum1(d), "axis", arr(&[0.0, 1.0, 1.0]))),
            "invalid_fixture",
            "axis must be a unit vector",
        ),
        ("block_abc", m(|d| set(d, "measured", Jv::Arr(vec![]))), "invalid_fixture", "one entry per nominal datum"),
        ("block_abc", m(|d| set(measured0(d), "label", s("C"))), "invalid_fixture", "measured labels"),
        ("block_abc", m(|d| set(measured0(d), "source", s("measured"))), "invalid_fixture", "D-045"),
        (
            "block_abc",
            m(|d| set(measured0(d), "file", s("block_abc.B.pts"))),
            "invalid_fixture",
            "must be block_abc.A.pts",
        ),
        ("block_abc", m(|d| set(measured0(d), "count", Jv::Int(199))), "invalid_fixture", "199 points, fewer than 200"),
        ("block_abc", m(|d| set(measured0(d), "count", Jv::Int(300))), "invalid_fixture", "header must be"),
        (
            "block_abc",
            m(|d| set(measured0(d), "digest", s(&digest(b"x")))),
            "invalid_fixture",
            "digest differs from the case file",
        ),
        ("block_abc", m(|d| set(measured0(d), "extra", Jv::Int(1))), "invalid_fixture", "unknown key \"extra\""),
        ("block_abc", m(|d| set(tf(d), "maps", s("measured_to_nominal"))), "invalid_fixture", "maps must be"),
        ("block_abc", m(|d| set(tf(d), "scale", s("x"))), "invalid_fixture", "unknown key \"scale\""),
        (
            "block_abc",
            m(move |d| set(tf(d), "rotation", arr(&[1.001, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]))),
            "invalid_fixture",
            "not orthonormal",
        ),
        (
            "block_abc",
            m(move |d| set(tf(d), "rotation", arr(&[-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]))),
            "invalid_fixture",
            "determinant",
        ),
        (
            "block_abc",
            m(move |d| set(tf(d), "quaternion_wxyz", arr(&[1.0, 0.0, 0.0, 0.0]))),
            "invalid_fixture",
            "disagree",
        ),
        (
            "block_abc",
            m(move |d| set(tf(d), "quaternion_wxyz", arr(&[-1.0, 0.0, 0.0, 0.0]))),
            "invalid_fixture",
            "w > 0",
        ),
        (
            "block_abc",
            m(move |d| {
                set(tf(d), "quaternion_wxyz", arr(&big.0));
                set(tf(d), "rotation", arr(&big.1));
            }),
            "invalid_fixture",
            "above 5 degrees",
        ),
        (
            "block_abc",
            m(move |d| set(tf(d), "translation_m", arr(&[0.02, 0.0, 0.0]))),
            "invalid_fixture",
            "above 10 mm",
        ),
        ("plate_bore", m(|d| set(d, "expected_free_dof", Jv::Arr(vec![s("rw")]))), "invalid_fixture", "is not one of"),
        (
            "plate_bore",
            m(|d| set(d, "expected_free_dof", Jv::Arr(vec![s("rz"), s("tx")]))),
            "invalid_fixture",
            "unique and in",
        ),
        (
            "plate_bore",
            m(|d| set(d, "expected_free_dof", Jv::Arr(vec![s("rz"), s("rz")]))),
            "invalid_fixture",
            "unique and in",
        ),
        (
            "plate_bore",
            m(|d| set(d, "expected_free_dof", Jv::Arr(vec![Jv::Int(5)]))),
            "invalid_fixture",
            "must be strings",
        ),
        (
            "block_abc",
            m(|d| set(d.get_mut("noise").unwrap(), "seed", Jv::Int(5))),
            "invalid_fixture",
            "kind none needs",
        ),
        (
            "block_abc",
            m(|d| set(d.get_mut("noise").unwrap(), "sigma_m", s(&hexf(-0.0)))),
            "invalid_fixture",
            "kind none needs",
        ),
        (
            "block_abc",
            m(|d| set(d.get_mut("noise").unwrap(), "kind", s("uniform"))),
            "invalid_fixture",
            "is not none or gaussian_normal",
        ),
        (
            "block_abc",
            m(|d| set(d.get_mut("noise").unwrap(), "kind", s("gaussian_normal"))),
            "invalid_fixture",
            "needs sigma_m > 0",
        ),
        ("block_abc", m(|d| set(d, "noise", Jv::Int(0))), "invalid_fixture", "noise must be an object"),
    ];
    let n = cases.len();
    for (case, f, code, why) in cases {
        expect(&mutate_case(case, f), code, why);
    }
    assert!(n > 50, "{n} mutations");
}

type Mutation = Box<dyn FnOnce(&mut Jv)>;

fn m(f: impl FnOnce(&mut Jv) + 'static) -> Mutation {
    Box::new(f)
}

fn datum1(doc: &mut Jv) -> &mut Jv {
    match doc.get_mut("nominal_datums") {
        Some(Jv::Arr(a)) => &mut a[1],
        _ => panic!("nominal_datums"),
    }
}

#[test]
fn point_file_violations_are_refused() {
    type Edit = fn(String) -> String;
    let edits: [(Edit, &str, &str); 7] = [
        (|t: String| format!("\u{feff}{t}"), "invalid_fixture", "byte order mark"),
        (|t: String| t.replacen('\n', "\r\n", 2), "invalid_fixture", "control"),
        (|t: String| t.trim_end_matches('\n').to_string(), "invalid_fixture", "must end with LF"),
        (|t: String| t.replacen("# DatumAlignFixture v1 ", "# DatumAlignFixture v2 ", 1), "unsupported_version", "v2"),
        (|t: String| t.replacen("simulated", "measured", 1), "invalid_fixture", "header must be"),
        (
            |t: String| {
                let mut lines: Vec<String> = t.lines().map(str::to_string).collect();
                lines[1] = format!("7ff0000000000000 {}", &lines[1][17..]);
                lines.join("\n") + "\n"
            },
            "invalid_fixture",
            "not a finite number",
        ),
        (
            |t: String| {
                let mut lines: Vec<String> = t.lines().map(str::to_string).collect();
                lines[2] = lines[2][..33].to_string();
                lines.join("\n") + "\n"
            },
            "invalid_fixture",
            "record 1 must be three hex numbers",
        ),
    ];
    for (edit, code, why) in edits {
        expect(&mutate_points("block_abc", "A", edit), code, why);
    }
    // One record too many: the header still says 256, so the record count check fires.
    expect(
        &mutate_points("block_abc", "A", |t| {
            let extra = t.lines().nth(1).unwrap().to_string();
            format!("{t}{extra}\n")
        }),
        "invalid_fixture",
        "more than 256 records",
    );
}

#[test]
fn corpus_level_violations_are_refused() {
    let base = generate(CORPUS_SEED).unwrap().files;
    let with_index = |f: &dyn Fn(&mut Jv)| {
        let mut files = base.clone();
        let mut idx = parse_json_file("corpus.json", &files[0].1).unwrap();
        f(&mut idx);
        files[0].1 = json_file(&idx);
        files
    };
    expect(&with_index(&|d: &mut Jv| set(d, "version", Jv::Int(3))), "unsupported_version", "version 3");
    expect(
        &with_index(&|d: &mut Jv| set(d, "format", s(INDEX_FORMAT.to_lowercase().as_str()))),
        "invalid_fixture",
        "format must be",
    );
    expect(&with_index(&|d: &mut Jv| set(d, "extra", Jv::Int(1))), "invalid_fixture", "unknown key \"extra\"");
    expect(&with_index(&|d: &mut Jv| set(d, "seed", Jv::Int(0))), "invalid_fixture", "seed 0 is reserved");
    expect(&with_index(&|d: &mut Jv| set(d, "cases", Jv::Arr(vec![]))), "invalid_fixture", "cases must not be empty");
    expect(
        &with_index(&|d: &mut Jv| set(d, "corpus_digest", s("md5:x"))),
        "invalid_fixture",
        "is not a sha256: digest",
    );
    let entries = |d: &mut Jv| -> Vec<Jv> {
        match d.get("cases") {
            Some(Jv::Arr(a)) => a.clone(),
            _ => panic!("cases"),
        }
    };
    expect(
        &with_index(&|d: &mut Jv| {
            let mut e = entries(d);
            e[1] = e[0].clone();
            set(d, "cases", Jv::Arr(e));
        }),
        "invalid_fixture",
        "listed twice",
    );
    expect(
        &with_index(&|d: &mut Jv| {
            let mut e = entries(d);
            set(&mut e[0], "case", s("plate_bore"));
            set(d, "cases", Jv::Arr(e));
        }),
        "invalid_fixture",
        "points at case",
    );
    expect(
        &with_index(&|d: &mut Jv| {
            let mut e = entries(d);
            set(&mut e[0], "core_digest", s(&digest(b"x")));
            set(d, "cases", Jv::Arr(e));
        }),
        "invalid_fixture",
        "core digest differs",
    );
    expect(
        &with_index(&|d: &mut Jv| {
            let mut e = entries(d);
            set(&mut e[0], "file", s("nothere.json"));
            set(d, "cases", Jv::Arr(e));
        }),
        "invalid_fixture",
        "nothere.json: missing",
    );
    expect(
        &with_index(&|d: &mut Jv| {
            let mut e = entries(d);
            set(&mut e[0], "extra", Jv::Int(1));
            set(d, "cases", Jv::Arr(e));
        }),
        "invalid_fixture",
        "unknown key \"extra\"",
    );
    // A dropped case leaves its files unreferenced.
    expect(
        &with_index(&|d: &mut Jv| {
            let mut e = entries(d);
            e.pop();
            set(d, "cases", Jv::Arr(e));
        }),
        "invalid_fixture",
        "15 files given, 11 referenced",
    );
    // Every corpus_digest replaced consistently: only the recomputation catches it.
    let other = digest(b"another corpus");
    let mut files = with_index(&|d: &mut Jv| set(d, "corpus_digest", s(&other)));
    for (name, bytes) in files.iter_mut().skip(1).filter(|(n, _)| n.ends_with(".json")) {
        let mut doc = parse_json_file(name, bytes).unwrap();
        set(&mut doc, "corpus_digest", s(&other));
        *bytes = json_file(&doc);
    }
    expect(&files, "invalid_fixture", "differs from the recomputation");
    // File-set problems.
    let mut extra = base.clone();
    extra.push(("stray.Z.pts".to_string(), b"x\n".to_vec()));
    expect(&extra, "invalid_fixture", "16 files given, 15 referenced");
    let mut twice = base.clone();
    twice.push(base[1].clone());
    expect(&twice, "invalid_fixture", "file given twice");
    let mut traversal = base.clone();
    traversal.push(("../outside.pts".to_string(), b"x\n".to_vec()));
    expect(&traversal, "invalid_fixture", "outside the format's pattern");
    // Windows device stems (any case, any extension) and other names outside the rule.
    for bad in [
        "con.json",
        "NUL.json",
        "Aux.A.pts",
        "prn.B.pts",
        "com1.json",
        "COM9.C.pts",
        "lpt1.json",
        "LpT9.A.pts",
        "block_abc.a.pts",
        "block_abc.AB.pts",
        "block_abc.pts",
        "Block_abc.json",
        "block_abc.json.bak",
        "sub/block_abc.json",
        "sub\\block_abc.json",
        ".json",
    ] {
        let mut files = base.clone();
        files.push((bad.to_string(), b"x\n".to_vec()));
        expect(&files, "invalid_fixture", "outside the format's pattern");
    }
    // Device-like names that are not device stems stay valid names.
    for ok in ["com10.json", "console.A.pts", "lpt0.json", "nul_case.json"] {
        let mut files = base.clone();
        files.push((ok.to_string(), b"x\n".to_vec()));
        expect(&files, "invalid_fixture", "16 files given, 15 referenced");
    }
    let missing_pts: Vec<_> = base.iter().filter(|(n, _)| n != "shaft_face.B.pts").cloned().collect();
    expect(&missing_pts, "invalid_fixture", "point file shaft_face.B.pts is missing");
    expect(&base[1..], "invalid_fixture", "corpus.json: missing");
    let mut bom = base.clone();
    bom[1].1.splice(0..0, [0xEF, 0xBB, 0xBF]);
    expect(&bom, "invalid_fixture", "byte order mark");
    validate(&base).unwrap();
}

#[test]
fn loader_checks_every_name_before_reading_it() {
    use std::cell::RefCell;
    let base = generate(CORPUS_SEED).unwrap().files;
    // The in-memory loader returns exactly the generated corpus.
    let served = |files: Vec<(String, Vec<u8>)>| {
        let asked: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let r = datum_fixtures::load_with(|name| {
            asked.borrow_mut().push(name.to_string());
            files
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| FixtError::ReadFailed { file: name.to_string(), reason: "not served".to_string() })
        });
        (r, asked.into_inner())
    };
    let (r, asked) = served(base.clone());
    assert_eq!(r.unwrap(), base);
    assert_eq!(asked.len(), base.len());
    // An index naming a device or traversal file is refused before that name is read.
    for bad in ["con.json", "../block_abc.json", "LPT1.json"] {
        let mut files = base.clone();
        let mut idx = parse_json_file("corpus.json", &files[0].1).unwrap();
        if let Some(Jv::Arr(entries)) = idx.get_mut("cases") {
            set(&mut entries[0], "file", s(bad));
        }
        files[0].1 = json_file(&idx);
        let (r, asked) = served(files);
        let e = r.unwrap_err();
        assert_eq!(e.code(), "invalid_fixture", "{bad}");
        assert!(e.to_string().contains("outside the format's pattern"), "{bad}: {e}");
        assert_eq!(asked, ["corpus.json"], "{bad} was read");
    }
    // A case file naming a bad point file: refused before the point file is read.
    let mut files = base.clone();
    let ce = files.iter_mut().find(|(n, _)| n == "plate_bore.json").unwrap();
    let mut doc = parse_json_file("plate_bore.json", &ce.1).unwrap();
    set(measured0(&mut doc), "file", s("nul.A.pts"));
    ce.1 = json_file(&doc);
    let (r, asked) = served(files);
    assert!(r.unwrap_err().to_string().contains("invalid_fixture: nul.A.pts: file name outside"));
    assert!(!asked.iter().any(|n| n == "nul.A.pts"));
}

#[test]
fn transform_round_trips_and_stays_in_bounds_for_many_streams() {
    let mut worst_angle: f64 = 0.0;
    for case in 1..200 {
        let t: Transform = transform(CORPUS_SEED, case).unwrap();
        let p = [0.03, -0.02, 0.05];
        let back = t.preimage(t.apply(p));
        for (a, b) in back.iter().zip(p) {
            assert!((a - b).abs() <= 1e-16, "case {case}");
        }
        let vn = fid_num::f::sqrt((t.q[1] * t.q[1] + t.q[2] * t.q[2]) + t.q[3] * t.q[3]).unwrap();
        assert!(vn < 0.04);
        worst_angle = fid_num::f::total_max(worst_angle, 2.0 * fid_num::f::asin(vn).unwrap()).unwrap();
        let tn = fid_num::f::sqrt((t.t[0] * t.t[0] + t.t[1] * t.t[1]) + t.t[2] * t.t[2]).unwrap();
        assert!(tn < 0.0099);
    }
    assert!(worst_angle < MAX_ROTATION_RAD && worst_angle > 0.5 * MAX_ROTATION_RAD, "{worst_angle}");
}
