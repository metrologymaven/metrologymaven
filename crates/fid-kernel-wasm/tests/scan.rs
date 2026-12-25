//! KRN.MAN.WASM AC-4: the shim source has no `unsafe` and calls into the kernel only through
//! `evaluate`. The scan rules are pinned in the leaf's Design:
//!
//! - no source file of the crate contains the word `unsafe` (comments included);
//! - the read-call-write files (`main.rs`, `shim.rs`, `call.rs`) import from `fid_kci` only
//!   the items in [`ALLOWED_ITEMS`], and the only function among them is `evaluate`;
//! - in those files, `Type::function(` calls on kernel types are only the constructors in
//!   [`ALLOWED_CONSTRUCTORS`] (building the call);
//! - from `fid_kernel` they use only `table`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

const SHIM_FILES: [&str; 3] = ["main.rs", "shim.rs", "call.rs"];
const ALLOWED_ITEMS: [&str; 5] = ["AlgorithmId", "AlgorithmTable", "Digest", "KernelCall", "evaluate"];
const ALLOWED_CONSTRUCTORS: [&str; 2] = ["AlgorithmId::parse", "Digest::parse"];

fn src(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name)).unwrap()
}

fn code_only(text: &str) -> String {
    text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

/// Items named in `use <krate>::...;` statements and in inline `<krate>::<item>` paths.
fn items_of(krate: &str, code: &str) -> Vec<String> {
    let path = format!("{krate}::");
    let mut items = Vec::new();
    let mut rest = code;
    while let Some(i) = rest.find(&path) {
        rest = &rest[i + path.len()..];
        let group = if let Some(inner) = rest.strip_prefix('{') {
            &inner[..inner.find('}').unwrap()]
        } else {
            &rest[..rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len())]
        };
        items.extend(group.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    }
    items
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[test]
fn ac4_no_unsafe_anywhere_in_the_crate_sources() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut n = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("unsafe"), "{} mentions unsafe", path.display());
        n += 1;
    }
    assert_eq!(n, 6, "lib.rs, main.rs, shim.rs, call.rs, stand_in.rs, manifest_core_digest.rs");
}

#[test]
fn ac4_the_only_kernel_function_the_shim_calls_is_evaluate() {
    let mut functions = Vec::new();
    for f in SHIM_FILES {
        let code = code_only(&src(f));
        assert!(items_of("fid_kernel", &code).iter().all(|i| i == "table"), "{f}");
        for item in items_of("fid_kci", &code) {
            assert!(ALLOWED_ITEMS.contains(&item.as_str()), "{f}: imports fid_kci::{item}");
            if item.starts_with(|c: char| c.is_ascii_lowercase()) {
                functions.push(item);
            }
        }
        for ty in ["AlgorithmId", "AlgorithmTable", "CardRegistry", "Digest", "KernelCall", "KernelResult"] {
            let pat = format!("{ty}::");
            let mut rest = code.as_str();
            while let Some(i) = rest.find(&pat) {
                let before_ok = rest[..i].chars().next_back().is_none_or(|c| !is_ident(c));
                rest = &rest[i + pat.len()..];
                let method: String = rest.chars().take_while(|&c| is_ident(c)).collect();
                if before_ok && rest[method.len()..].starts_with('(') {
                    let call = format!("{ty}::{method}");
                    assert!(ALLOWED_CONSTRUCTORS.contains(&call.as_str()), "{f}: calls {call}");
                }
            }
        }
    }
    assert_eq!(functions, ["evaluate"]);
    // And `evaluate` is actually called, once, in shim.rs.
    assert_eq!(code_only(&src("shim.rs")).matches("evaluate(").count(), 1);
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `text` without the test module at its end, which is in no artifact. It is left out only if
/// nothing can be behind it: between its first and its last line every line is indented, and its
/// braces close in the last line and not before.
fn shipped(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let Some((code, tests)) = text.split_once("\n#[cfg(test)]\n") else { return text };
    let lines: Vec<&str> = tests.lines().skip_while(|l| l.starts_with("#[allow(") && l.ends_with(")]")).collect();
    let ["mod tests {", body @ .., "}"] = lines.as_slice() else { return text };
    let mut depth = 1u32;
    for line in body {
        if !(line.is_empty() || line.starts_with(' ')) {
            return text;
        }
        for c in line.chars() {
            match c {
                '{' => depth += 1,
                '}' if depth == 1 => return text,
                '}' => depth -= 1,
                _ => {}
            }
        }
    }
    if depth == 1 {
        return code.to_owned();
    }
    text
}

#[test]
fn only_a_test_module_at_the_end_is_left_out() {
    let tests = "\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
    assert_eq!(shipped(&format!("fn a() {{}}\n{tests}")), "fn a() {}\n");
    let allowed = tests.replace("mod tests", "#[allow(clippy::unwrap_used)]\nmod tests");
    assert_eq!(shipped(&format!("fn a() {{}}\n{allowed}")), "fn a() {}\n");
    for kept in [
        format!("fn a() {{}}\n{tests}fn b() {{\n}}\n"),
        format!("fn a() {{}}\n{tests}const B: u8 = 1;\n"),
        "fn a() {}\n\n#[cfg(test)]\nfn b() {\n}\n".to_owned(),
        "fn a() {}\n".to_owned(),
        // A module that closes in an indented line, with code behind it.
        "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    fn t() {}\n    }\n    pub fn now() {\n}\n".to_owned(),
        "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    fn t() {}\n    }\npub fn now() {\n}\n".to_owned(),
        "fn a() {}\n\n#[cfg(test)]\n#[rustfmt::skip]\nmod tests {\n    fn t() {}\n}\n".to_owned(),
        // Braces in comments, which the count takes for code: one case for each of the three rules.
        "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    // {\n}\npub fn now() {\n    // }\n}\n".to_owned(),
        "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    }\n    pub fn now() {}\n    mod x {\n    // }\n}\n".to_owned(),
        "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    // {\n}\n".to_owned(),
    ] {
        assert_eq!(shipped(&kept), kept);
    }
}

/// Defence in depth behind `clock = "trap"` (the sealed clock import traps when called): no
/// code in the crates the module is built from (the shim and the kernel graph it links) names a
/// clock API.
#[test]
fn no_clock_api_in_the_module_sources() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in ["fid-kernel-wasm", "fid-kernel", "fid-fit", "fid-solv", "fid-kci", "fid-num", "fid-types"] {
        rust_files(&crates.join(c).join("src"), &mut files);
    }
    rust_files(&crates.join("../vendor/fid-clarabel/crate/src"), &mut files);
    assert!(files.len() > 10);
    for f in &files {
        let code = code_only(&shipped(&std::fs::read_to_string(f).unwrap()));
        for api in ["std::time", "core::time", "Instant", "SystemTime", "clock_gettime", "clock_time_get"] {
            assert!(!code.contains(api), "{} uses {api}", f.display());
        }
    }
}

#[test]
fn the_scanner_sees_what_it_should() {
    assert_eq!(
        items_of("fid_kci", "use fid_kci::{evaluate, AlgorithmTable};\nlet x = fid_kci::sha256(b);"),
        ["evaluate", "AlgorithmTable", "sha256"]
    );
    assert_eq!(code_only("// unsafe\nlet a = 1;"), "let a = 1;");
}
