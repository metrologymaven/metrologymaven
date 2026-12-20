//! Verified download tables from the staged release manifests (OUTR.SITE.DL).
//! The self-check reads back the visible row text and links, independently of the
//! grouping and sorting code. This renderer never contacts a release host.

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use super::build::{escape, PageOut, Renderer, Staged};
use super::import::{self, fetch, HOSTS_FILE, MAX_MANIFEST_BYTES, RELEASE_MANIFEST};
use fid_canon::CValue;
use semver::Version;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use url::Url;

/// Fragment shared by release notes and the download page.
pub fn anchor(tag: &str) -> String {
    format!("release-{tag}")
}

pub struct Download;

/// Only published tags may get a download anchor or a release-notes link.
pub(super) fn manifest_tags(inputs: &Staged) -> Result<Vec<String>, String> {
    let base = inputs.stage.join("data/inputs");
    let mut tags = Vec::new();
    let mut bytes = 0u64;
    for tag in inputs.releases()? {
        let path = base.join(&tag).join(RELEASE_MANIFEST);
        match path.metadata() {
            Ok(info) if info.is_file() => {
                bytes = bytes.saturating_add(info.len());
                if bytes > 64 * 1024 * 1024 {
                    return Err("BUILD-INPUT release manifests exceed 64 MiB".into());
                }
                tags.push(tag);
            }
            Ok(_) => return Err(format!("BUILD-INPUT {tag}/{RELEASE_MANIFEST} is not a file")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("BUILD-INPUT {tag}/{RELEASE_MANIFEST} {e}")),
        }
    }
    Ok(tags)
}

struct Release {
    tag: String,
    version: Version,
    channel: String,
    date: String,
    files: BTreeMap<String, Artefact>,
}

struct Artefact {
    kind: String,
    os: String,
    arch: String,
    tier: String,
    size: String,
    digest: String,
    url: String,
}

// Check the actual URL authority, including IDNA normalization. No wildcards or suffix matches.
// Keep the original (possibly signed) path and query in the href, escaping only for HTML.
fn check_url(url: &str, hosts: &BTreeSet<String>, tag: &str) -> Result<(), String> {
    if url.len() <= 8192
        && url.starts_with("https://")
        && !url.contains(['\\', '"', '<', '>'])
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && Url::parse(url).is_ok_and(|parsed| {
            parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.host_str().is_some_and(|h| hosts.contains(h))
        })
    {
        Ok(())
    } else {
        Err(format!("DL-HOST {url} {tag}"))
    }
}

fn field(obj: &BTreeMap<String, CValue>, key: &str, tag: &str) -> Result<String, String> {
    match obj.get(key) {
        Some(CValue::Str(s)) if !s.is_empty() && !s.chars().any(char::is_control) => Ok(s.clone()),
        Some(CValue::Num(n)) if matches!(key, "size" | "tier") && n.fract() == 0.0 && *n >= 0.0 => Ok(n.to_string()),
        _ => Err(format!("BUILD-INPUT {tag}/{RELEASE_MANIFEST} invalid {key}")),
    }
}

fn read_release(path: &Path, tag: &str, hosts: &BTreeSet<String>) -> Result<Release, String> {
    let invalid = |field: &str| format!("BUILD-INPUT {tag}/{RELEASE_MANIFEST} invalid {field}");
    let bytes = import::read_bounded(path, MAX_MANIFEST_BYTES).map_err(|e| format!("BUILD-INPUT {e}"))?;
    let CValue::Obj(obj) = fid_canon::parse_with_limits(&bytes, MAX_MANIFEST_BYTES as usize, fid_canon::MAX_DEPTH)
        .map_err(|_| invalid("JSON"))?
    else {
        return Err(invalid("object"));
    };
    let version = field(&obj, "version", tag)?;
    if !import::is_tag(tag) || !import::tag_matches(tag, &version) {
        return Err(invalid("version"));
    }
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).map_err(|_| invalid("version"))?;
    let channel = field(&obj, "channel", tag)?;
    // The release producer calls this "date". Also accept the original "release_date" spelling.
    let recorded = field(&obj, if obj.contains_key("release_date") { "release_date" } else { "date" }, tag)?;
    let date = recorded.split('T').next().filter(|d| import::is_date(d)).ok_or_else(|| invalid("date"))?;
    let Some(CValue::Arr(items)) = obj.get("artefacts") else {
        return Err(invalid("artefacts"));
    };
    let mut files = BTreeMap::new();
    for item in items {
        let CValue::Obj(row) = item else { return Err(invalid("artefact")) };
        let get = |key| field(row, key, tag);
        let name = get("name")?;
        let url = get("url")?;
        check_url(&url, hosts, tag)?;
        let size = get("size")?;
        if size.parse::<u64>().is_err() {
            return Err(invalid("size"));
        }
        // Only inputs of kind release_manifest receive the importer's schema check.
        // A misclassified file at the canonical path must not display an invalid digest.
        let digest = get("sha256")?;
        let canonical = if digest.len() == 64 { format!("sha256:{digest}") } else { digest.clone() };
        fid_types::Digest::parse(&canonical).map_err(|_| invalid(&format!("sha256 for {name}")))?;
        let file =
            Artefact { kind: get("kind")?, os: get("os")?, arch: get("arch")?, tier: get("tier")?, size, digest, url };
        if files.insert(name.clone(), file).is_some() {
            return Err(format!("DL-MISMATCH {tag} {name}"));
        }
    }
    for (name, code) in [("SHA256SUMS", "DL-NO-SUMS"), ("SHA256SUMS.sig", "DL-NO-SIG")] {
        if !files.contains_key(name) {
            return Err(format!("{code} {tag}"));
        }
    }
    Ok(Release { tag: tag.into(), version, channel, date: date.to_string(), files })
}

fn guide_links(config: &toml::Value, hosts: &BTreeSet<String>, tag: &str) -> Result<(String, String), String> {
    let link = |value: Option<&toml::Value>, key: &str, label: &str| {
        let url =
            value.and_then(toml::Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| format!("DL-CONFIG {key}"))?;
        check_url(url, hosts, tag)?;
        Ok::<_, String>(format!("<a rel=\"external\" href=\"{}\">{label}</a>", escape(url)))
    };
    let guides = config.get("verify_guide");
    let mut links = Vec::new();
    for os in ["Windows", "Linux", "macOS"] {
        let key = os.to_ascii_lowercase();
        links.push(link(guides.and_then(|t| t.get(&key)), &format!("verify_guide.{key}"), os)?);
    }
    let support = link(config.get("support_matrix_url"), "support_matrix_url", "Support matrix")?;
    Ok((format!("<p>Verify a download on {}.</p>\n", links.join(" · ")), support))
}

fn group<'a>(name: &str, file: &'a Artefact) -> (u8, &'a str) {
    if matches!(name, "SHA256SUMS" | "SHA256SUMS.sig") || file.kind == "sbom" || name.ends_with(".spdx.json") {
        return (5, "Verification files");
    }
    match file.kind.as_str() {
        "installer" => (0, "Installers"),
        "package" => (1, "Packages"),
        "archive" => (2, "Archives"),
        "web_bundle" => (3, "Web bundles"),
        other => (4, other),
    }
}

fn section(release: &Release, latest: bool, guides: &str) -> String {
    let mut out = format!(
        "<section id=\"{}\">\n<h2>{}</h2>\n<p>{}{} · <time>{}</time></p>\n{guides}",
        anchor(&release.tag),
        release.tag,
        if latest { "Latest " } else { "" },
        escape(&release.channel),
        release.date
    );
    let mut groups = BTreeMap::new();
    for (name, file) in &release.files {
        groups.entry(group(name, file)).or_insert_with(Vec::new).push((name, file));
    }
    for ((_, label), mut files) in groups {
        out.push_str(&format!("<table>\n<caption>{}</caption>\n<thead><tr>", escape(label)));
        for heading in ["File", "Kind", "OS", "Architecture", "Tier", "Bytes", "SHA-256"] {
            out.push_str(&format!("<th scope=\"col\">{heading}</th>"));
        }
        out.push_str("</tr></thead>\n<tbody>\n");
        files.sort_by_key(|(name, file)| (&file.os, &file.arch, *name));
        for (name, file) in files {
            out.push_str(&format!(
                "<tr><th scope=\"row\"><a rel=\"external\" href=\"{}\">{}</a></th>",
                escape(&file.url),
                escape(name)
            ));
            for value in [&file.kind, &file.os, &file.arch, &file.tier, &file.size] {
                out.push_str(&format!("<td>{}</td>", escape(value)));
            }
            out.push_str(&format!("<td><code>{}</code></td></tr>\n", escape(&file.digest)));
        }
        out.push_str("</tbody>\n</table>\n");
    }
    out.push_str("</section>\n");
    out
}

// Parse the finished HTML fragment as XML (all elements explicitly closed). Match
// by *visible* filename and compare rendered values, never hidden copies in data-*.
fn check_section(html: &str, release: &Release) -> Result<(), String> {
    let mismatch = |name: &str| format!("DL-MISMATCH {} {name}", release.tag);
    let doc = roxmltree::Document::parse(html).map_err(|_| mismatch("section"))?;
    if doc.root_element().attribute("id") != Some(anchor(&release.tag).as_str()) {
        return Err(mismatch("section"));
    }
    let mut missing: BTreeSet<_> = release.files.keys().map(String::as_str).collect();
    for row in doc.descendants().filter(|n| n.has_tag_name("tr") && n.parent().is_some_and(|p| p.has_tag_name("tbody")))
    {
        let mut cells = row.children().filter(roxmltree::Node::is_element);
        let link = cells.next().and_then(|n| n.first_element_child()).ok_or_else(|| mismatch("link"))?;
        let name = link.text().unwrap_or_default();
        let file = release.files.get(name).ok_or_else(|| mismatch(name))?;
        let values = [&file.kind, &file.os, &file.arch, &file.tier, &file.size, &file.digest];
        let shown = cells.map(|c| c.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect::<String>());
        if !missing.remove(name) || link.attribute("href") != Some(&file.url) || shown.ne(values.map(String::as_str)) {
            return Err(mismatch(name));
        }
    }
    if let Some(name) = missing.first() {
        return Err(mismatch(name));
    }
    Ok(())
}

fn download_page(mut releases: Vec<Release>, guides: &str, support: &str) -> Result<String, String> {
    releases.sort_by(|a, b| b.date.cmp(&a.date).then(a.tag.cmp(&b.tag)));
    let mut latest = BTreeMap::new();
    for r in &releases {
        let candidate = (&r.date, &r.version, &r.tag);
        let current = latest.entry(&r.channel).or_insert(candidate);
        if candidate > *current {
            *current = candidate;
        }
    }
    let mut body = format!("{guides}<p>{support}</p>\n");
    if releases.is_empty() {
        body.push_str("<p>No release has been published yet.</p>\n");
    }
    for r in &releases {
        let html = section(r, latest.get(&r.channel).is_some_and(|(_, _, tag)| *tag == &r.tag), guides);
        check_section(&html, r)?;
        body.push_str(&html);
    }
    Ok(body)
}

impl Renderer for Download {
    fn name(&self) -> &'static str {
        "download"
    }

    fn render(&self, inputs: &Staged) -> Result<Vec<PageOut>, String> {
        let base = inputs.stage.join("data/inputs");
        let manifests = manifest_tags(inputs)?;
        if manifests.is_empty()
            && inputs.config.get("verify_guide").is_none()
            && inputs.config.get("support_matrix_url").is_none()
        {
            return Ok(Vec::new());
        }
        let hosts = fetch::read_hosts(&inputs.site.join(HOSTS_FILE)).map_err(|e| format!("BUILD-INPUT {e}"))?;
        let tag = manifests.first().map_or("none", String::as_str);
        let (guides, support) = guide_links(&inputs.config, &hosts, tag)?;
        let mut releases = Vec::new();
        for tag in manifests {
            releases.push(read_release(&base.join(&tag).join(RELEASE_MANIFEST), &tag, &hosts)?);
        }
        let body = download_page(releases, &guides, &support)?;
        Ok(vec![PageOut::page("download/index.html", "Downloads", body, self.name())])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Result<Release, String> {
        let site = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/site/dl/ok");
        let hosts = fetch::read_hosts(&site.join(HOSTS_FILE)).map_err(|e| e.to_string())?;
        read_release(&site.join("inputs/v0.1.0").join(RELEASE_MANIFEST), "v0.1.0", &hosts)
    }

    #[test]
    fn rejects_invalid_digest_even_without_import_schema_validation() -> Result<(), String> {
        let site = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/site/dl/ok");
        let hosts = fetch::read_hosts(&site.join(HOSTS_FILE)).map_err(|e| e.to_string())?;
        let source = site.join("inputs/v0.1.0").join(RELEASE_MANIFEST);
        let text = std::fs::read_to_string(source).map_err(|e| e.to_string())?;
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = temp.path().join(RELEASE_MANIFEST);
        std::fs::write(&path, text.replacen("sha256:", "bad:", 1)).map_err(|e| e.to_string())?;
        let error = read_release(&path, "v0.1.0", &hosts).err().ok_or("accepted malformed SHA-256")?;
        assert!(error.contains("sha256 for SHA256SUMS"));
        Ok(())
    }

    #[test]
    fn self_check_rejects_omitted_row_and_changed_checksum_or_url() -> Result<(), String> {
        let r = fixture()?;
        let html = section(&r, true, "");
        check_section(&html, &r)?;
        let row = html.lines().find(|line| line.contains(">fid.msi</a>")).ok_or("row")?;
        let file = r.files.get("fid.msi").ok_or("artefact")?;
        for broken in [
            html.replace(row, ""),
            html.replace(row, &row.repeat(2)),
            html.replace(&file.digest, "0"),
            html.replace(&escape(&file.url), "https://other.example/"),
        ] {
            assert_eq!(check_section(&broken, &r), Err("DL-MISMATCH v0.1.0 fid.msi".to_string()));
        }
        Ok(())
    }

    #[test]
    fn latest_uses_date_then_numeric_version_precedence() -> Result<(), String> {
        let release = |patch: u64, date: &str| Release {
            tag: format!("v1.0.{patch}"),
            version: Version::new(1, 0, patch),
            channel: "stable".into(),
            date: date.into(),
            files: BTreeMap::new(),
        };
        let page = download_page(
            vec![release(2, "2026-11-01"), release(19, "2026-10-01"), release(10, "2026-11-01")],
            "",
            "",
        )?;
        assert_eq!(page.matches("Latest stable").count(), 1);
        assert!(page.contains("<h2>v1.0.10</h2>\n<p>Latest stable"));
        Ok(())
    }

    #[test]
    fn exact_host_and_checked_configuration() {
        let hosts = BTreeSet::from(["maven.example".to_string()]);
        assert!(check_url("https://Maven.example/#linux", &hosts, "v1").is_ok());
        for url in [
            "https://maven.example.evil.example/file",
            "https://maven.example@evil.example/",
            "https://user@maven.example/",
            "https://maven.example\\evil.example/",
            "http://maven.example/",
        ] {
            assert_eq!(check_url(url, &hosts, "v1"), Err(format!("DL-HOST {url} v1")));
        }
        let cfg = toml::Value::Table(toml::Table::new());
        assert_eq!(guide_links(&cfg, &hosts, "v1"), Err("DL-CONFIG verify_guide.windows".into()));
    }
}
