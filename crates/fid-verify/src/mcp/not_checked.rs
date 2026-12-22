//! What a report does not say of itself: which checks a tool did not make, and what it was not given. A client may drop
//! the instructions of the server, so this stands beside each result.

use super::trust::Trust;
use fid_canon::CValue;

const FILES: &str = "whether the files of the package are the ones in its manifest";
const SIGNATURES: &str = "signatures";
const CHAIN: &str = "the journal chain and the links of the results to it";
const RESULTS: &str = "the results: they were not computed again";

fn at<'a>(v: &'a CValue, path: &str) -> Option<&'a CValue> {
    path.split('.').try_fold(v, |v, k| match v {
        CValue::Obj(o) => o.get(k),
        _ => None,
    })
}

fn word<'a>(v: &'a CValue, path: &str) -> Option<&'a str> {
    match at(v, path) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// What the tool for `command` did not check, in fixed words. `dated` is whether the client gave a time (`as_of`).
pub(super) fn not_checked(command: &str, result: &CValue, trust: &Trust, dated: bool) -> Vec<String> {
    let mut missing: Vec<&str> = Vec::new();
    let mut signatures = false;
    match command {
        "verify.package@1" => {
            let skipped = |section: &str| word(result, &format!("{section}.status")) != Some("checked");
            signatures = !skipped("signatures");
            missing.extend(skipped("signatures").then_some(SIGNATURES));
            missing.extend(skipped("chain").then_some(CHAIN));
            let replayed = matches!(word(result, "replay.status"), Some("IDENTICAL" | "EQUIVALENT" | "DIVERGENT"));
            missing.extend((!replayed).then_some(RESULTS));
        }
        "verify.check_signature@1" => {
            signatures = true;
            missing.extend([FILES, CHAIN, RESULTS]);
        }
        "verify.check_chain@1" => missing.extend([FILES, "signatures of the package", RESULTS]),
        "verify.inspect_package@1" => missing.extend([SIGNATURES, CHAIN, RESULTS]),
        "verify.replay@1" => missing.extend([FILES, SIGNATURES, CHAIN]),
        _ => missing.push("the listed files: none was opened"),
    }
    let origin = word(result, "replay.kernel.origin").or_else(|| word(result, "kernel.origin"));
    if origin.is_some_and(|o| o != "bundled") {
        missing.push("who made the kernel that computed the results again: it did not come with this verifier");
    }
    if signatures {
        let lacks = |what: &'static str, given: bool| (!given).then_some(what);
        missing.extend(lacks(
            "whom to trust: the person gave no trust root, so no signature is trusted",
            trust.has("trust_root"),
        ));
        missing.extend(lacks(
            "whether a key was withdrawn: the person gave no list of revoked keys",
            trust.has("revoked"),
        ));
        missing.extend(lacks("whether the keys are still valid today: no as_of was given", dated));
    }
    missing.into_iter().map(str::to_string).collect()
}

/// The finding for the first line. Only the full check has a `verdict`.
pub(super) fn finding(result: &CValue) -> Option<String> {
    // The words of the schemas. Anything else could be text of a package.
    let fixed = |s: &&str| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_uppercase() || b == b'_');
    let list = |v: &CValue, path: &str| match at(v, path) {
        Some(CValue::Arr(all)) => all.clone(),
        _ => Vec::new(),
    };
    // How many of a list are as they should be.
    let count = |path: &str, good: &str| {
        let all = list(result, path);
        format!("{}_of_{}", all.iter().filter(|x| word(x, "status") == Some(good)).count(), all.len())
    };
    let mut said = String::new();
    let mut say = |name: &str, what: &str| said.push_str(&format!(" {name}={what}"));
    let verdict = word(result, "verdict").filter(fixed);
    if at(result, "links").is_some() {
        say("chain", verdict.unwrap_or("UNKNOWN"));
        say("results_linked", &count("links", "LINKED"));
        say("checkpoints_matching", &count("checkpoints", "MATCH"));
    } else if let Some(verdict) = verdict {
        say("verdict", verdict);
    } else if let Some(outcome) = word(result, "package_outcome").filter(fixed) {
        say("replay", outcome);
    } else if at(result, "signatures").is_some() {
        say("signatures_trusted", &count("signatures", "VALID_TRUSTED"));
    } else if at(result, "members").is_some() {
        say("files_intact", &count("members", "ok"));
    } else {
        return None;
    }
    // The codes of the limitations: a report that is too large is not there to be read.
    let codes = |path: &str| {
        let all = list(result, path);
        all.iter().filter_map(|l| word(l, "code").map(str::to_string)).collect::<Vec<_>>()
    };
    let codes: Vec<String> = [codes("limitations"), codes("replay.limitations")].concat();
    if !codes.is_empty() {
        say("limitations", &codes.join(","));
    }
    Some(said)
}
