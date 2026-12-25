//! Root-relative, portable provenance for every input, including names files
//! used indirectly by the claim lint. Regeneration accepts no absolute paths,
//! traversal or symbolic links supplied by a report.
use crate::{channels, cli_util::Args, metrics::snap::sha256, moderation::Quarter};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};
use toml::Value;

const ROLES: [&str; 6] = ["defs", "quarters", "surveys", "moderation", "milestones", "lint-rules"];

pub(super) struct Inputs {
    root: PathBuf,
    sources: BTreeMap<String, String>,
    digests: BTreeMap<String, String>,
    budget: usize,
}

fn relative(path: &Path) -> Result<String, String> {
    let name = path.to_str().ok_or("invalid path")?.replace('\\', "/");
    if name.len() > 1024
        || !name.chars().all(|c| c.is_alphanumeric() || "/_. -".contains(c))
        || name.split('/').any(|s| s == ".." || s.is_empty() || s.ends_with(' ') || (s != "." && s.ends_with('.')))
    {
        return Err("parse invalid input path".into());
    }
    Ok(name)
}

impl Inputs {
    pub(super) fn new(args: &Args) -> Result<Self, String> {
        let mut absolute = BTreeMap::new();
        for key in ROLES {
            let p = std::path::absolute(args.required(&format!("--{key}"))?).map_err(|e| e.to_string())?;
            absolute.insert(key, p);
        }
        let mut base = absolute.get("defs").and_then(|p| p.parent()).ok_or("invalid defs path")?;
        while !absolute.values().all(|p| p.starts_with(base)) {
            base = base.parent().ok_or("inputs must share a root")?;
        }
        let root = base.canonicalize().map_err(|_| "input_missing defs")?;
        let mut sources = BTreeMap::new();
        for (&role, path) in &absolute {
            let rel = path.strip_prefix(base).map_err(|_| "parse inputs root")?;
            let name = if rel.as_os_str().is_empty() { ".".to_string() } else { relative(rel)? };
            sources.insert(role.to_string(), name);
        }
        Ok(Self { root, sources, digests: BTreeMap::new(), budget: 16 * 1024 * 1024 })
    }

    pub(super) fn restore(root: &Path, page: &str) -> Result<Self, String> {
        let (meta, _) = crate::site::build::frontmatter(page)?;
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        let mut sources = BTreeMap::new();
        for role in ROLES {
            let p =
                meta.get("sources").and_then(|s| s.get(role)).and_then(Value::as_str).ok_or("missing report source")?;
            sources.insert(role.into(), relative(Path::new(p))?);
        }
        // The rebuilt header includes a fresh digest of every input. Comparing
        // the entire report checks the map, additions and deletions as well.
        Ok(Self { root, sources, digests: BTreeMap::new(), budget: 16 * 1024 * 1024 })
    }

    pub(super) fn name(&self, role: &str) -> Result<&str, String> {
        self.sources.get(role).map(String::as_str).ok_or_else(|| "unknown source".into())
    }

    fn path(&self, role: &str, leaf: &str) -> Result<(String, PathBuf), String> {
        let mut name = PathBuf::from(self.name(role)?);
        if !leaf.is_empty() {
            name.push(leaf);
        }
        let key = relative(&name)?;
        let mut path = self.root.clone();
        for component in Path::new(&key).components() {
            match component {
                Component::Normal(c) => path.push(c),
                Component::CurDir => continue,
                _ => return Err("invalid report path".into()),
            }
            match path.symlink_metadata() {
                Ok(m) if m.is_symlink() => return Err("symlink in report input".into()),
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
        }
        Ok((key, path))
    }

    pub(super) fn read(&mut self, role: &str, leaf: &str) -> Result<Option<String>, String> {
        let (name, path) = self.path(role, leaf)?;
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(None);
        }
        if !path.is_file() {
            return Err("invalid report input".into());
        }
        let text = channels::read(&path, 1024 * 1024)?;
        self.budget = self.budget.checked_sub(text.len()).ok_or("report inputs too large")?;
        self.digests.insert(name, sha256(text.as_bytes()).to_string());
        Ok(Some(text))
    }

    pub(super) fn rules(&mut self) -> Result<PathBuf, String> {
        let rules = self.read("lint-rules", "")?.ok_or("lint_failed missing rules")?;
        let t = rules.parse::<toml::Table>().map_err(|e| e.message().to_string())?;
        let name = PathBuf::from(self.name("lint-rules")?);
        let directory = name.parent().ok_or("invalid rule path")?;
        let mut names = BTreeSet::new();
        for rule in t.get("rule").and_then(Value::as_array).into_iter().flatten() {
            if let Some(s) = rule.get("names_file").and_then(Value::as_str) {
                names.insert(relative(Path::new(s))?);
            }
        }
        if names.len() > 128 {
            return Err("too many lint dependencies".into());
        }
        for n in names {
            let path = relative(&directory.join(n))?;
            self.sources.insert("names".into(), path);
            self.read("names", "")?.ok_or("missing lint names file")?;
            self.sources.remove("names");
        }
        Ok(self.path("lint-rules", "")?.1)
    }

    pub(super) fn surveys(&self, q: Quarter) -> Result<Vec<String>, String> {
        let mut names = Vec::new();
        let prefix = format!("{q}-");
        let filename = format!("{q}.json");
        for sub in [String::new(), q.to_string()] {
            let (_, dir) = self.path("surveys", &sub)?;
            if !dir.try_exists().map_err(|e| e.to_string())? {
                continue;
            }
            for (i, file) in fs::read_dir(dir).map_err(|e| e.to_string())?.enumerate() {
                if i >= 10_000 || names.len() > 256 {
                    return Err("too many survey files".into());
                }
                let name =
                    file.map_err(|e| e.to_string())?.file_name().into_string().map_err(|_| "invalid survey path")?;
                if name.ends_with(".json") && (!sub.is_empty() || name == filename || name.starts_with(&prefix)) {
                    names.push(relative(&Path::new(&sub).join(name))?);
                }
            }
        }
        names.sort();
        Ok(names)
    }

    pub(super) fn header(&self, q: Quarter) -> String {
        let mut out = format!(
            "+++\ntitle = \"Adoption report for {q}\"\nquarter = \"{q}\"\ngenerator_version = \"adoption-report@1\"\n"
        );
        for (name, map) in [("sources", &self.sources), ("inputs", &self.digests)] {
            out.push_str(&format!("\n[{name}]\n"));
            for (key, value) in map {
                out.push_str(&format!("\"{key}\" = \"{value}\"\n"));
            }
        }
        out.push_str("+++\n\n");
        out
    }
}
