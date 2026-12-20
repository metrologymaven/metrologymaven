//! The HTML frame and semantic token stylesheet are shared by every renderer.
use super::{escape, files, import, read, PageOut, Staged};
use crate::qa::a11y::html;
use fid_canon::CValue;
use regex::Regex;
use std::collections::BTreeMap;

type Palette = BTreeMap<String, BTreeMap<String, String>>;

fn overlay(themes: &mut Palette, data: &[u8]) -> Result<(), String> {
    let invalid = "BUILD-INPUT invalid token package";
    let CValue::Obj(root) = fid_canon::parse(data).map_err(|e| format!("{invalid}: {e}"))? else {
        return Err(invalid.into());
    };
    let Some(CValue::Obj(package)) = root.get("themes") else { return Err(invalid.into()) };
    for theme in ["light", "dark"] {
        let Some(CValue::Obj(values)) = package.get(theme) else { return Err(invalid.into()) };
        let vars = themes.entry(theme.into()).or_default();
        for (name, v) in values {
            if !matches!(
                name.split_once('.'),
                Some(("text" | "surface" | "border" | "focus" | "brand" | "type" | "space", _))
            ) {
                continue;
            }
            let value = match v {
                CValue::Str(s) => s,
                CValue::Obj(map) => match map.get("$value") {
                    Some(CValue::Str(s)) => s,
                    _ => return Err(format!("{invalid} {name}")),
                },
                _ => return Err(format!("{invalid} {name}")),
            };
            if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
                || value.is_empty()
                || value.contains([';', '{', '}', '@', '\\', '<', '>', '/'])
                || value.to_ascii_lowercase().contains("url(")
                || value.chars().any(char::is_control)
            {
                return Err(format!("{invalid} {name}"));
            }
            vars.insert(name.replace('.', "-"), value.clone());
        }
    }
    Ok(())
}

fn relative(url: &str) -> bool {
    let url = url.trim();
    !url.starts_with('/')
        && !url.contains('\\')
        && !url.chars().any(char::is_control)
        && !url.split(['/', '?', '#']).next().is_some_and(|s| s.contains(':'))
}

pub(super) fn validate_css(name: &str, css: &str) -> Result<(), String> {
    let pattern = |s| Regex::new(s).map_err(|e| e.to_string());
    let literal = pattern(
        r"(?i)#[0-9a-f]{3,8}\b|(?:rgb|hsl)a?\([^)]*\)|(?:\d*\.)?\d+(?:px|pt|em|rem|ch|vh|vw|cm|mm|pc|in|ex)\b",
    )?;
    let property = pattern(
        r"^(?:(?:scroll-)?(?:margin|padding)(?:-[a-z-]+)?|(?:column-|row-)?gap|font(?:-size|-family)?|(?:letter|word|border)-spacing|border-radius|(?:color|background|background-color))$",
    )?;
    let variable = pattern(r"^var\(\s*--[a-zA-Z0-9_-]+\s*\)$")?;
    let sheet = crate::qa::a11y::css::parse_sheet(css, 1).map_err(|e| format!("BUILD-INPUT {name} {e}"))?;
    for decl in sheet.iter().flat_map(|rule| &rule.decls) {
        let invalid = || format!("BUILD-LITERAL {name}:{} {}", decl.line, decl.value);
        if !crate::qa::a11y::css::literal_colours(&decl.name, &decl.value).is_empty() || literal.is_match(&decl.value) {
            return Err(invalid());
        }
        if property.is_match(&decl.name) {
            for part in crate::qa::a11y::css::components(&decl.value) {
                if !variable.is_match(&part)
                    && !matches!(part.as_str(), "0" | "auto" | "inherit" | "transparent" | "currentColor" | "normal")
                {
                    return Err(invalid());
                }
            }
        }
    }
    if css.to_ascii_lowercase().contains("@import") {
        return Err(format!("BUILD-LINK {name} @import"));
    }
    for m in pattern(r#"(?i)url\(\s*['"]?([^'")]+)"#)?.captures_iter(css) {
        if !relative(&m[1]) {
            return Err(format!("BUILD-LINK {name} {}", &m[1]));
        }
    }
    Ok(())
}

pub(super) fn stylesheet(staged: &Staged, entries: &[import::LockEntry]) -> Result<String, String> {
    let mut themes = Palette::new();
    overlay(&mut themes, include_bytes!("tokens.json"))?;
    for entry in entries.iter().filter(|e| e.kind == "tokens") {
        let data = import::read_bounded(&staged.stage.join("data").join(&entry.path), 1024 * 1024)
            .map_err(|e| format!("BUILD-INPUT {e}"))?;
        overlay(&mut themes, &data).map_err(|e| format!("{e} {}", entry.path))?;
    }
    let mut output = String::new();
    for theme in ["light", "dark"] {
        if theme == "dark" {
            output.push_str("@media (prefers-color-scheme: dark) {\n");
        }
        output.push_str(":root {\n");
        for (key, value) in themes.get(theme).into_iter().flatten() {
            output.push_str(&format!("  --{key}: {value};\n"));
        }
        output.push_str("}\n");
        if theme == "dark" {
            output.push_str("}\n");
        }
    }
    let css = include_str!("frame.css");
    validate_css("frame.css", css)?;
    output.push_str(css);
    let dir = staged.site.join("templates");
    if dir.is_dir() {
        for name in files(&dir)?.into_iter().filter(|n| n.ends_with(".css")) {
            let css = read(&dir.join(&name))?;
            validate_css(&name, &css)?;
            output.push_str(&css);
            output.push('\n');
        }
    }
    Ok(output)
}

pub(super) fn frame(page: &PageOut, nav: &[(i64, String, String)], revision: &str) -> Result<String, String> {
    let prefix = "../".repeat(page.path.matches('/').count());
    let title = escape(&page.title);
    let mut links = String::new();
    for (_, path, label) in nav {
        let active = if *path == page.path { " aria-current=\"page\"" } else { "" };
        links.push_str(&format!("<a{active} href=\"{prefix}{}\">{}</a>\n", escape(path), escape(label)));
    }
    let output = format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · Metrology Maven</title>
<link rel="stylesheet" href="{prefix}assets/site.css">
</head>
<body>
<a class="skip" href="#main">Skip to content</a>
<header><nav aria-label="Main">
{links}</nav></header>
<main id="main">
<h1>{title}</h1>
{}
</main>
<footer>Revision <code>{}</code> · <a href="{prefix}build-manifest.json">Build manifest</a></footer>
</body>
</html>
"##,
        page.body,
        escape(revision)
    );
    let doc = html::parse(&output).map_err(|e| format!("BUILD-HTML {} {e}", page.path))?;
    for (_, e) in doc.elements() {
        if matches!(e.name.as_str(), "base" | "script" | "iframe" | "object" | "embed" | "style")
            || e.attrs.iter().any(|(k, _)| k.starts_with("on") || matches!(k.as_str(), "style" | "http-equiv"))
        {
            return Err(format!("BUILD-HTML {}:{}", page.path, e.line));
        }
        for (attr, url) in &e.attrs {
            if attr == "srcset" {
                for item in url.split(',') {
                    if !relative(item.split_whitespace().next().unwrap_or("")) {
                        return Err(format!("BUILD-LINK {} {url}", page.path));
                    }
                }
            }
            if !matches!(attr.as_str(), "href" | "src" | "poster" | "action" | "xlink:href" | "formaction")
                || relative(url)
            {
                continue;
            }
            if e.name == "a"
                && attr == "href"
                && url.starts_with("https://")
                && e.attr("rel").is_some_and(|rel| rel.split_whitespace().any(|word| word == "external"))
            {
                continue;
            }
            return Err(format!("BUILD-LINK {}:{} {url}", page.path, e.line));
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::validate_css;

    #[test]
    fn token_policy_also_covers_shorthands_sides_and_fallbacks() {
        for rule in
            ["margin-left: 10%", "border: solid red", "font-size: var(--type-size, large)", "padding-inline: 0 2rem"]
        {
            let css = format!(".demo {{ {rule}; }}");
            assert!(validate_css("brand.css", &css).is_err(), "{rule}");
        }
        assert!(validate_css("brand.css", ".demo { border: thin solid var(--border-rule); margin: 0 auto; }").is_ok());
    }
}
