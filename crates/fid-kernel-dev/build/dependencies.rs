/// The paths in the `[dependencies]` tables of a manifest. An entry that is written in a way that this does not read
/// is refused, with its line: a crate that is passed over in silence would change without the digest changing.
pub(crate) fn paths(manifest: &str) -> Result<Vec<String>, String> {
    // A name can stand in quotes and with spaces around it.
    let plain = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\'')).collect::<String>();
    // `dependencies` alone or as the first part of a name, not those for tests or build scripts.
    let is_table = |s: &str| s == "dependencies" || s.starts_with("dependencies.");
    let (mut inside, mut top, mut out) = (false, true, Vec::new());
    for line in manifest.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let refuse = || line.to_owned();
        if line.starts_with('[') {
            let header = line.trim_start_matches('[').split(']').next().unwrap_or_default();
            (inside, top) = (is_table(header), false);
            let name = plain(header);
            // `[target.x.dependencies]`, `[ dependencies ]` and `["dependencies"]`.
            if (name.starts_with("target") && name.contains("dependencies")) || (is_table(&name) && !inside) {
                return Err(refuse());
            }
        } else if inside {
            let (_, value) = line.split_once('=').ok_or_else(refuse)?;
            if line.contains("path") {
                let path = line.split_once("path = \"").and_then(|(_, rest)| rest.split_once('"'));
                out.push(path.ok_or_else(refuse)?.0.to_owned());
            } else if line.contains("workspace") || line.starts_with("fid-") || !value.contains('"') {
                return Err(refuse());
            }
        } else if top {
            // `dependencies.x.path = ...` and `dependencies = { ... }` before the first table.
            let key = plain(line.split_once('=').map_or(line, |(key, _)| key));
            if is_table(&key) || key.starts_with("target") {
                return Err(refuse());
            }
        }
    }
    Ok(out)
}

/// The paths in every table of dependencies of a manifest, those of a single platform too, but not those for tests or
/// build scripts.
#[allow(dead_code)] // for the build script of `fid-compose`
pub(crate) fn anywhere(manifest: &str) -> Vec<String> {
    let (mut inside, mut out) = (false, Vec::new());
    for line in manifest.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        if line.starts_with('[') {
            let other = ["dev-dependencies", "build-dependencies"].iter().any(|t| line.contains(t));
            inside = line.contains("dependencies") && !other;
        } else if inside {
            let path = line.split_once("path = \"").and_then(|(_, rest)| rest.split_once('"'));
            out.extend(path.map(|(path, _)| path.to_owned()));
        }
    }
    out
}
