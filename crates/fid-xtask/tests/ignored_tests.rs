//! No test with `#[ignore]` is forgotten: `ci/ignored-tests.txt` says of each when it runs or why it never does.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::fmt::collect_rs_files;
use fid_xtask::ignored_tests::{differences, ignored, read_list, Test};
use std::collections::BTreeSet;
use std::path::Path;

fn set(tests: &[(&str, &str)]) -> BTreeSet<Test> {
    tests.iter().map(|(f, t)| (f.to_string(), t.to_string())).collect()
}

#[test]
fn every_ignored_test_is_in_the_list() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut tests = BTreeSet::new();
    let crates = std::fs::read_dir(root.join("crates")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir());
    for file in crates.flat_map(|c| collect_rs_files(&c).unwrap()) {
        // This file has the word in its examples.
        if file.ends_with("fid-xtask/tests/ignored_tests.rs") {
            continue;
        }
        let name = file.strip_prefix(&root).unwrap().to_str().unwrap().replace('\\', "/");
        let source = std::fs::read_to_string(&file).unwrap();
        tests.extend(ignored(&source).into_iter().map(|t| (name.clone(), t)));
    }
    assert!(tests.len() > 40, "{tests:?}");
    let list = read_list(&std::fs::read_to_string(root.join("ci/ignored-tests.txt")).unwrap()).unwrap();
    let wrong = differences(&list, &tests);
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn the_attribute_is_found_in_every_form() {
    let source = r#"
//! Not here: `#[ignore]`.
#[test]
#[ignore]
fn bare() {}
    #[ignore = "slow, very"]
    #[cfg(unix)]
    pub async fn with_a_reason() {}
#[test]
#[cfg_attr(debug_assertions, ignore = "slow")]
fn under_a_condition() {}
#[cfg_attr(any(a, b), allow(dead_code), ignore)]
fn the_last_of_several() {}
#[cfg_attr(test, derive(Debug))]
fn not_this() {}
#[ignored_by_me]
fn nor_this() {}
"#;
    assert_eq!(ignored(source), ["bare", "with_a_reason", "under_a_condition", "the_last_of_several"]);
    assert!(ignored("#[ignore]\nstruct S;\n")[0].contains("no function"));
}

#[test]
fn a_new_one_and_one_that_is_gone_are_named() {
    let list = read_list("# a\nnever | a.rs | x | child\nweekly | a.rs | y | 3 s\n").unwrap();
    assert_eq!(list, set(&[("a.rs", "x"), ("a.rs", "y")]));
    assert!(differences(&list, &list).is_empty());
    let wrong = differences(&list, &set(&[("a.rs", "y"), ("b.rs", "z")]));
    assert_eq!(wrong.len(), 2);
    assert!(wrong[0].starts_with("b.rs: z has #[ignore]") && wrong[1].starts_with("a.rs: x is in"), "{wrong:?}");
    let two = "never | b.rs | x | w\nnever | a.rs | x | w\n";
    let bad = [
        "daily | a.rs | x | w\n",
        "never | a.rs | x\n",
        "never | a.rs |  | w\n",
        two,
        "never | a | x | w\nweekly | a | x | w\n",
    ];
    for text in bad {
        assert!(read_list(text).is_err(), "{text}");
    }
}
