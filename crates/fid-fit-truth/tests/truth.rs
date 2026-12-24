//! The least-squares fits of the kernel against the generated references (`KRN.MAN.VAL.TRUTH`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::process::Command;

use fid_fit_truth::{cases, compare, Answer, Limits, Plan};
use fid_kernel::fits::FITS;
use fid_rdl_gen::ls::Family;

/// AC-1 and AC-2: one case of every family and grid point. All answers are within the limits, and
/// the fits refuse only arcs and caps below their coverage limit, and
/// the shortest arc of a cylinder, whose points also lie on another one.
#[test]
fn every_family_is_within_the_limits() {
    let (table, limits) = (fid_kernel::table().unwrap(), Limits::load().unwrap());
    let (mut groups, mut refused, mut above) = (BTreeSet::new(), Vec::new(), Vec::new());
    for case in cases(&Plan { cases: 1, seed: 1, extent: 0.1, family: "" }).unwrap() {
        assert!(groups.insert(case.group.clone()), "{} is there twice", case.group);
        match compare(&table, &case.case).unwrap() {
            Answer::Refused(code) => refused.push(format!("{} {code}", case.group)),
            Answer::Compared(found) => {
                assert!(found.len() >= 3, "{found:?}");
                above.extend(found.into_iter().filter(|d| !limits.hold(d)).map(|d| (case.group.clone(), d)));
            }
        }
    }
    assert!(above.is_empty(), "{above:?}");
    // 6 shapes, 25 points of their geometry, 33 of noise and outliers.
    assert_eq!(groups.len(), 64);
    assert_eq!(
        refused,
        [
            "ls.circle.partial/5 insufficient_coverage",
            "ls.circle.partial/10 insufficient_coverage",
            "ls.sphere.cap/5 insufficient_coverage",
            "ls.sphere.cap/10 insufficient_coverage",
            "ls.cylinder.partial/5 axis_ambiguous",
        ]
    );
}

/// The points of a short arc determine the cylinder well, but at 10 m the sum of squares no longer
/// shows which of two fits is the better one. The fit has to go by the gradient then. The limit is four
/// times the largest deviation of 600 cases for each arc (seeds 100 to 159), 2.7e-10 m at 5 degrees.
#[test]
fn short_arcs_of_large_cylinders() {
    let table = fid_kernel::table().unwrap();
    let made = cases(&Plan { cases: 3, seed: 2, extent: 10.0, family: "ls.cylinder.partial" }).unwrap();
    assert_eq!(made.len(), 15);
    for case in made {
        let Answer::Compared(found) = compare(&table, &case.case).unwrap() else { panic!("{}", case.group) };
        assert!(found.iter().all(|d| d.value < 1e-9), "{} {found:?}", case.group);
    }
}

/// AC-3: the fits that nothing is compared with are named here, so that a new one is noticed.
#[test]
fn fits_without_a_reference_are_named() {
    let names = |of: Vec<String>| of.into_iter().collect::<BTreeSet<_>>();
    let fits =
        names(FITS.iter().map(|f| f.fit().algorithm_id().to_string().split('@').next().unwrap().into()).collect());
    let aims = names(Family::ALL.iter().map(|f| f.aim().to_string()).collect());
    assert!(aims.is_subset(&fits), "{aims:?}");
    let without: Vec<&str> = fits.difference(&aims).map(String::as_str).collect();
    assert_eq!(
        without,
        [
            "fit.circle2.ls",
            "fit.circle2.mc",
            "fit.circle2.mz",
            "fit.cone.mz",
            "fit.cylinder.mc",
            "fit.cylinder.mz",
            "fit.ellipse.ls",
            "fit.ellipse.mz",
            "fit.line2.ls",
            "fit.line2.mz",
            "fit.line3.mz",
            "fit.paraboloid.ls",
            "fit.plane.mz",
            "fit.point.ls",
            "fit.rectangle.ls",
            "fit.rectangle.mz",
            "fit.slot.ls",
            "fit.slot.mz",
            "fit.sphere.mc",
            "fit.sphere.mz",
            "fit.torus.ls",
        ]
    );
}

#[test]
fn the_program() {
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_fid-fit-truth")).args(args).output().unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (o.status.code(), text(o.stdout), text(o.stderr))
    };
    let (code, out, _) = run(&["--family", "ls.plane", "--cases", "2"]);
    assert_eq!((code, out.lines().count()), (Some(0), 1));
    assert!(out.starts_with("ls.plane ") && out.contains(" 2 position=") && !out.contains('!'), "{out}");
    // Another seed gives other cases. Above a limit there is a mark, and the exit code is 1.
    let one = ["--family", "ls.plane", "--cases", "1", "--seed"];
    let table = |more: &[&str]| run(&[&one[..], more].concat());
    assert!(table(&["1"]).1 == table(&["1"]).1 && table(&["1"]).1 != table(&["2"]).1);
    let file = std::env::temp_dir().join(format!("fid-fit-truth-{}.toml", std::process::id()));
    let limits = "position = 1\nradius = 1\ndirection = 1\nhalf_angle = 1\nrms = 1e-40\n";
    std::fs::write(&file, limits).unwrap();
    let (code, out, err) = table(&["1", "--limits", file.to_str().unwrap()]);
    std::fs::remove_file(&file).unwrap();
    assert!(code == Some(1) && out.matches('!').count() == 1 && out.contains(" rms="), "{out}{err}");
    for (args, why) in [
        (&["--limits", "no-such-file"][..], "cannot read no-such-file"),
        (&["--family"], "missing value for --family"),
        (&["--cases", "0"], "--cases does not take"),
        (&["--sets", "1"], "unknown option"),
    ] {
        let (code, _, err) = run(args);
        assert!(code == Some(2) && err.contains(why) && err.contains("usage:"), "{err}");
    }
}

/// Size and seed reach each of the three generators.
#[test]
fn the_plan_is_used() {
    for family in ["ls.plane", "ls.cone.angle", "ls.circle.noise"] {
        let points = |seed, extent| {
            let made = cases(&Plan { cases: 1, seed, extent, family }).unwrap();
            made.iter().map(|c| c.case.points().to_vec()).collect::<Vec<_>>()
        };
        let first = points(1, 0.1);
        assert_eq!(first, points(1, 0.1));
        assert!(first != points(2, 0.1) && first != points(1, 0.2), "{family}");
    }
}
