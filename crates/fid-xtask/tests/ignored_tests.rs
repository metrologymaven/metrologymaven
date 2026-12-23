//! No test with `#[ignore]` is forgotten: `ci/ignored-tests.txt` says of each when it runs or why it never does.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::fmt::collect_rs_files;
use fid_xtask::ignored_tests::{differences, ignored, read_list, Test};
use std::collections::BTreeSet;
use std::path::Path;

fn all(tests: &[(&str, &str)]) -> Vec<Test> {
    tests.iter().map(|(f, t)| (f.to_string(), t.to_string())).collect()
}

#[test]
fn every_ignored_test_is_in_the_list() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut tests = Vec::new();
    let crates = std::fs::read_dir(root.join("crates")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir());
    for file in crates.flat_map(|c| collect_rs_files(&c).unwrap()) {
        let name = file.strip_prefix(&root).unwrap().to_str().unwrap().replace('\\', "/");
        let source = std::fs::read_to_string(&file).unwrap();
        // The tokens are read only where the word is, which saves most of the time.
        if source.contains("ignore") {
            let found = ignored(&source).unwrap_or_else(|e| panic!("{name}: {e}"));
            tests.extend(found.into_iter().map(|t| (name.clone(), t)));
        }
    }
    assert!(tests.len() > 40, "{tests:?}");
    let list = read_list(&std::fs::read_to_string(root.join("ci/ignored-tests.txt")).unwrap()).unwrap();
    let wrong = differences(&list, &tests);
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn the_attribute_is_found_in_every_form() {
    let source = r##"
//! Not here: `#[ignore]`.
#![allow(ignore)]
const TEXT: &str = "#[ignore] fn no() {}";
#[test]
#[ignore]
fn bare() {}
mod inner {
    #[ignore = "slow, very"]
    #[cfg(unix)]
    pub async fn with_a_reason() {}
}
#[test] #[ignore] fn on_one_line() {}
fn next_to_it() {}
#[ignore] pub(super) unsafe fn with_words() {}
fn after() {}
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "a reason that is so long that rustfmt puts each part of the attribute on a line of its own, as here"
)]
fn over_several_lines() {}
#[cfg_attr(debug_assertions,ignore)]
fn without_a_blank() {}
#[cfg_attr(any(a, b), allow(dead_code), ignore)]
fn the_last_of_several() {}
#[cfg_attr(a, cfg_attr(b, ignore))]
fn within_another() {}
macro_rules! made { ($n:ident) => { #[ignore] fn $n() {} } }
#[cfg_attr(test, derive(Debug))]
fn not_this() {}
#[cfg_attr(ignore, test)]
fn nor_a_condition() {}
#[ignored_by_me]
fn nor_this() {}
"##;
    let found = ignored(source).unwrap();
    let want = [
        "bare",
        "with_a_reason",
        "on_one_line",
        "with_words",
        "over_several_lines",
        "without_a_blank",
        "the_last_of_several",
        "within_another",
        "$",
    ];
    assert_eq!(found, want);
    assert_eq!(ignored("#[ignore]\nstruct S;\n#[ignore] mod m {}").unwrap(), ["(not a function)"; 2]);
    assert!(ignored("fn (").is_err());
}

#[test]
fn a_new_one_and_one_that_is_gone_are_named() {
    let list = read_list("# a\nnever | a.rs | x | child\nweekly | a.rs | y | 3 s\n").unwrap();
    assert_eq!(list, all(&[("a.rs", "x"), ("a.rs", "y")]).into_iter().collect::<BTreeSet<_>>());
    assert!(differences(&list, &all(&[("a.rs", "y"), ("a.rs", "x")])).is_empty());
    let wrong = differences(&list, &all(&[("a.rs", "y"), ("b.rs", "z"), ("a.rs", "y")]));
    assert_eq!(wrong.len(), 3, "{wrong:?}");
    assert!(wrong[0].starts_with("b.rs: z has #[ignore]") && wrong[1].starts_with("a.rs: two tests"), "{wrong:?}");
    assert!(wrong[2].starts_with("a.rs: x is in"), "{wrong:?}");
    let bad = [
        "daily | a.rs | x | w\n",
        "never | a.rs | x\n",
        "never | a.rs |  | w\n",
        "never | b.rs | x | w\nnever | a.rs | x | w\n",
        "never | a | x | w\nweekly | a | x | w\n",
        "weekly  | a.rs | x | w\n",
        " weekly | a.rs | x | w\n",
        "weekly |  a.rs | x | w\n",
        "weekly | a.rs | x | w \n",
    ];
    for text in bad {
        assert!(read_list(text).is_err(), "{text}");
    }
}
