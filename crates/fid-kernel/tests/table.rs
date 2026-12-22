//! KRN.MAN.ASM: what is in the table, and that nothing is left out without a word.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use fid_kci::{parse_card, CardRegistry, InputArity, KernelAlgorithm};
use fid_kernel::{fits::FITS, table};
use fid_kunc::contrib::operators::Operator;

/// Cards of `fid-fit` whose algorithm is not registered, and why.
const NOT_REGISTERED: [(&str, &str); 21] = [
    ("fit.curve2d.mz@1.0.0", "settings beside the fit parameters (the nominal curve)"),
    ("fit.polyline.ls@1.0.0", "settings beside the fit parameters (the number of vertices)"),
    ("fit.spline.ls@1.0.0", "settings beside the fit parameters (degree, knots and smoothing)"),
    ("fit.circle2.mi@1.0.0", "settings beside the fit parameters (trust region)"),
    ("fit.cylinder.mi@1.0.0", "settings beside the fit parameters (trust region)"),
    ("fit.cylinder.mi_held@1.0.0", "settings beside the fit parameters (what holds the axis)"),
    ("fit.cylinder.mc_held@1.0.0", "settings beside the fit parameters (what holds the axis)"),
    ("fit.sphere.mi@1.0.0", "settings beside the fit parameters (trust region)"),
    ("fit.cylinder.tan_l1@1.0.0", "settings beside the fit parameters (side)"),
    ("fit.cylinder.tan_l2@1.0.0", "settings beside the fit parameters (side)"),
    ("fit.cylinder.tan_minimax@1.0.0", "settings beside the fit parameters (side)"),
    ("fit.line2.tan_l1@1.0.0", "settings beside the fit parameters (material side)"),
    ("fit.line2.tan_l2@1.0.0", "settings beside the fit parameters (material side)"),
    ("fit.line2.tan_minimax@1.0.0", "settings beside the fit parameters (material side)"),
    ("fit.plane.tan_l1@1.0.0", "settings beside the fit parameters (material side, normal)"),
    ("fit.plane.tan_l2@1.0.0", "settings beside the fit parameters (material side, normal)"),
    ("fit.plane.tan_minimax@1.0.0", "settings beside the fit parameters (material side, normal)"),
    ("fit.circle2d.mcc_welzl@1.0.0", "takes points in a plane and has a result of its own"),
    ("fit.circle2d.mic_vor@1.0.0", "takes points in a plane and has a result of its own"),
    ("fit.circle2d.mz_vor@1.0.0", "takes points in a plane and has a result of its own"),
    ("fit.sphere.mcc_welzl@1.0.0", "has a result of its own"),
];

/// Crates with spec cards of which none is registered yet: their inputs have no encoding.
const CRATES_NOT_REGISTERED: [&str; 2] = ["fid-construct", "fid-kdec"];

/// Cards of `fid-kunc` whose algorithm is not registered: they work on models and samples and not on values.
const KUNC_NOT_REGISTERED: [&str; 10] = [
    "unc.inst.arm_cov@1.0.0",
    "unc.inst.opt_cov@1.0.0",
    "unc.inst.sph_cov@1.0.0",
    "unc.inst.weights@1.0.0",
    "unc.prop.assess_nonlinearity@1.0.0",
    "unc.prop.lpu@1.0.0",
    "unc.prop.mcm_adapt@1.0.0",
    "unc.prop.mcm_block@1.0.0",
    "unc.prop.rank@1.0.0",
    "unc.prop.validate_lpu@1.0.0",
];

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// File names in `dir` that end in `.toml`, sorted.
fn cards_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".toml"))
        .collect();
    names.sort();
    names
}

#[test]
fn every_algorithm_has_its_card() {
    let table = table().unwrap();
    assert_eq!(table.ids().len(), FITS.len() + Operator::ALL.len());
    assert!(fid_kci::check(&table.ids(), &table.cards().ids()).is_clean());
    assert_eq!(table.manifest_core_digest(), None);
    for f in &FITS {
        let id = f.id();
        assert_eq!((id.module.as_str(), id.method.as_str()), ("fit", f.method().slug()), "{id}");
        assert_eq!(table.cards().get(&id).unwrap().input_arity, InputArity::exactly(1));
        assert_eq!(f.fit().algorithm_id(), id);
        assert_eq!(format!("{f:?}"), format!("FitAlgorithm({id})"));
    }
}

/// The fits that draw random starts. A fit that is not here refuses a seed.
#[test]
fn the_fits_that_take_a_seed() {
    let seeded: Vec<String> = FITS.iter().filter(|f| f.seeded()).map(|f| f.id().to_string()).collect();
    assert_eq!(
        seeded,
        [
            "fit.cylinder.ls@1.0.0",
            "fit.cone.ls@1.0.0",
            "fit.circle2.mz@1.0.0",
            "fit.cylinder.mz@1.0.0",
            "fit.cylinder.mc@1.0.0",
            "fit.sphere.mz@1.0.0",
            "fit.cone.mz@1.0.0",
            "fit.ellipse.mz@1.0.0",
            "fit.torus.ls@1.0.0",
            "fit.paraboloid.ls@1.0.0",
        ]
    );
}

/// A fit that gets a card is either registered or named above.
#[test]
fn every_card_of_the_fits_is_accounted_for() {
    let registered = table().unwrap().ids();
    let mut missing: Vec<String> = fid_fit::cards::CARDS
        .iter()
        .map(|text| parse_card(text).unwrap().id)
        .filter(|id| !registered.contains(id))
        .map(|id| id.to_string())
        .collect();
    missing.sort();
    let mut named: Vec<&str> = NOT_REGISTERED.iter().map(|(id, _)| *id).collect();
    named.sort_unstable();
    assert_eq!(missing, named);
    let all = fid_kunc::cards::CARDS.iter().map(|text| parse_card(text).unwrap().id);
    let missing: Vec<String> = all.filter(|id| !registered.contains(id)).map(|id| id.to_string()).collect();
    assert_eq!(missing, KUNC_NOT_REGISTERED);
}

#[test]
fn the_operators_of_uncertainty_models() {
    let table = table().unwrap();
    for o in Operator::ALL {
        let id = fid_kci::AlgorithmId::parse(o.id()).unwrap();
        assert!(table.cards().get(&id).is_some() && table.ids().contains(&id), "{id}");
    }
}

/// `fid-fit/src/cards.rs`, made from the card files.
fn cards_source(dir: &Path, names: &[String]) -> String {
    let mut out = format!(
        "//! The spec cards of this crate's algorithms (spec node `KRN.MAN.CARD`), compiled in for the\n\
         //! kernel assembly (`KRN.MAN.ASM`).\n\
         //!\n\
         //! Generated from `cards/`; do not edit. The text is here and not behind an `include_str!`,\n\
         //! because implementation digests cover `src/` and nothing that is compiled may lie outside\n\
         //! (`KRN.MAN.MANI.IMPL`). After a change of a card run the tests of `fid-kernel` once with\n\
         //! `KRN_MAN_ASM_WRITE=1`.\n\n\
         /// Every card, sorted by file name.\npub const CARDS: [&str; {}] = [\n",
        names.len()
    );
    for name in names {
        let text = std::fs::read_to_string(dir.join(name)).unwrap();
        assert!(!text.contains("\"#"), "{name}");
        out.push_str(&format!("    r#\"{text}\"#,\n"));
    }
    out + "];\n"
}

/// The compiled cards of a crate are every card file, in order.
fn check_cards(krate: &str, compiled: &[&str]) {
    let dir = crates().join(krate).join("cards");
    let on_disk = cards_in(&dir);
    let (file, source) = (crates().join(krate).join("src/cards.rs"), cards_source(&dir, &on_disk));
    if std::env::var_os("KRN_MAN_ASM_WRITE").is_some() {
        std::fs::write(&file, &source).unwrap();
        return;
    }
    assert!(std::fs::read_to_string(&file).unwrap() == source, "stale: see the head of {krate}/src/cards.rs");
    let cards: Vec<_> = compiled.iter().map(|t| parse_card(t).unwrap()).collect();
    assert_eq!(cards.iter().map(|c| format!("{}.toml", c.id)).collect::<Vec<_>>(), on_disk);
    for (name, text) in on_disk.iter().zip(compiled) {
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), *text, "{name}");
    }
    assert_eq!(CardRegistry::new(cards).unwrap().ids().len(), on_disk.len());
}

#[test]
fn the_cards_are_those_on_disk() {
    check_cards("fid-fit", &fid_fit::cards::CARDS);
    check_cards("fid-kunc", &fid_kunc::cards::CARDS);
}

/// A crate that starts to have algorithms with cards must be registered here or be named above.
#[test]
fn every_crate_with_cards_is_accounted_for() {
    let mut with_cards = Vec::new();
    for e in std::fs::read_dir(crates()).unwrap() {
        let e = e.unwrap();
        let dir = e.path().join("cards");
        if dir.is_dir() && !cards_in(&dir).is_empty() {
            with_cards.push(e.file_name().into_string().unwrap());
        }
    }
    with_cards.retain(|c| c != "fid-fit" && c != "fid-kunc");
    with_cards.sort();
    assert_eq!(with_cards, CRATES_NOT_REGISTERED);
}
