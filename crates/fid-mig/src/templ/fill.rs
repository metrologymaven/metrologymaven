//! Patch only resolved cell spans. Inline strings require no shared-string table edits.
use super::*;
use fid_io_reg::{AtomicWriter, WriteOptions};
use xlsx::{Cell, Package};
pub const COMMAND: &str = "migrate.fill_form@1";
pub struct Fill<'a> {
    pub form: &'a str,
    pub root: &'a str,
    pub name: &'a str,
    pub allow_truncate: bool,
    pub release: bool,
}
/// Project the CLI's --root <id> --name <leaf> into the single file
/// capability the command bus resolves. No directory or drive in the leaf.
pub fn bus_target(root: &str, name: &str) -> Result<String> {
    if name.contains(['/', '\\'])
        || root.contains(['/', '\\'])
        || !matches!(name.rsplit_once('.').map(|(_, e)| e), Some("xlsx" | "xlsm"))
    {
        return Err("invalid_target".into());
    }
    let target = format!("root:{root}/{name}");
    fid_bus::policy::fs::FileHandle::parse(&target).map_err(|_| "invalid_target")?;
    Ok(target)
}

impl<'a> Fill<'a> {
    /// Parse the bus target back to a validated root and a single filename.
    pub fn from_target(form: &'a str, target: &'a str, allow_truncate: bool, release: bool) -> Result<Self> {
        let (root, name) = target.strip_prefix("root:").and_then(|s| s.split_once('/')).ok_or("invalid_target")?;
        bus_target(root, name)?;
        Ok(Self { form, root, name, allow_truncate, release })
    }
}
fn escape(t: &str) -> Result<String> {
    if t.chars().any(|c| c < ' ' && !matches!(c, '\n' | '\r' | '\t') || matches!(c, '\u{fffe}' | '\u{ffff}')) {
        return Err("invalid_xml_text".into());
    }
    Ok(t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\r', "&#13;"))
}
fn replacement(c: &Cell, numeric: bool, text: &str) -> Result<String> {
    let prefix = c.start.name.prefix.as_ref().map_or(String::new(), |p| format!("{p}:"));
    let mut out = format!("<{prefix}c");
    for ns in &c.start.ns_declared {
        let key = ns.prefix.as_ref().map_or(String::new(), |p| format!(":{p}"));
        out.push_str(&format!(" xmlns{key}=\"{}\"", escape(&ns.uri)?));
    }
    for attr in &c.start.attrs {
        if attr.name.local == "t" && attr.name.prefix.is_none() {
            continue;
        }
        let key = attr.name.prefix.as_ref().map_or(String::new(), |p| format!("{p}:"));
        out.push_str(&format!(" {key}{}=\"{}\"", attr.name.local, escape(attr.value.raw())?));
    }
    if numeric {
        out.push_str(&format!(" t=\"n\"><{prefix}v>{text}</{prefix}v>"))
    } else {
        out.push_str(&format!(
            " t=\"inlineStr\"><{prefix}is><{prefix}t xml:space=\"preserve\">{}</{prefix}t></{prefix}is>",
            escape(text)?
        ))
    }
    out.push_str(&format!("</{prefix}c>"));
    Ok(out)
}
pub struct PreparedFill {
    pub result: CValue,
    writer: AtomicWriter,
}
impl PreparedFill {
    pub fn place(self) -> Result<CValue> {
        let receipt = self.writer.commit()?;
        if !matches!(&self.result,Obj(m) if m.get("sha256")==Some(&s(receipt.sha256.as_str()))) {
            return Err("digest_mismatch".into());
        }
        Ok(self.result)
    }
}
impl Store {
    pub fn prepare_fill(
        &self,
        roots: &RootSet,
        v: &Version,
        run: &check::Run<'_>,
        options: Fill<'_>,
    ) -> Result<PreparedFill> {
        let (target, output, result) = self.render_fill(roots, v, run, options)?;
        let mut writer =
            AtomicWriter::create(roots.resolve_export(Principal::Script, &target)?, WriteOptions::overwrite(false))?;
        writer.write_bytes(&output)?;
        Ok(PreparedFill { result, writer })
    }
    pub fn fill_form(
        &mut self,
        roots: &RootSet,
        v: &Version,
        run: &check::Run<'_>,
        options: Fill<'_>,
    ) -> Result<CValue> {
        let result = self.prepare_fill(roots, v, run, options)?.place()?;
        self.journal.push(obj([("type", s(COMMAND)), ("output", result.clone())]));
        Ok(result)
    }
    pub fn render_fill(
        &self,
        roots: &RootSet,
        v: &Version,
        run: &check::Run<'_>,
        options: Fill<'_>,
    ) -> Result<(String, Vec<u8>, CValue)> {
        let form = self.draft(v)?.form();
        if options.release && self.form_map_release_block(v)?.is_some() {
            return Err("form_map_not_adopted".into());
        }
        bus_target(options.root, options.name)?;
        let ext = |s: &str| s.rsplit_once('.').map(|(_, e)| e.to_owned());
        if !matches!(ext(options.form).as_deref(), Some("xlsx" | "xlsm")) {
            return Err("extension_refused".into());
        }
        let blank = read(roots, options.form, 1 << 30)?;
        if digest(&blank) != form.source {
            return Err("form_source_mismatch".into());
        }
        if ext(options.form) != ext(options.name) {
            return Err("extension_refused".into());
        }
        let plan = check::plan(form, run)?;
        if let Some(error) = plan.blocked {
            return Err(error);
        }
        if plan.overflow && !options.allow_truncate {
            return Err("form_overflow".into());
        }
        let workbook = xlsx::read(&blank, budget()?)?;
        let pkg = Package::open(&blank)?;
        let mut replacements = BTreeMap::new();
        let mut limits = budget()?;
        for (name, patches) in plan.patches {
            let sheet = workbook.sheets.iter().find(|s| s.name.raw() == name).ok_or("sheet_not_found")?;
            let raw = pkg.xml(&sheet.part, &mut limits)?;
            if std::str::from_utf8(&raw).is_err() {
                return Err("xml_encoding_unsupported".into());
            }
            let mut edits = vec![];
            for (a, (num, t)) in patches {
                let cell = sheet.cells.get(&a).ok_or("cell_not_found")?;
                edits.push((cell.span.clone(), replacement(cell, num, &t)?));
            }
            edits.sort_by_key(|(span, _)| span.start);
            let mut pos = 0;
            let mut out = vec![];
            for (span, bytes) in edits {
                out.extend(raw.get(pos..span.start).ok_or("malformed")?);
                out.extend(bytes.as_bytes());
                pos = span.end;
                if out.len() > 256 << 20 {
                    return Err("limit_exceeded".into());
                }
            }
            out.extend(raw.get(pos..).ok_or("malformed")?);
            replacements.insert(sheet.part.clone(), out);
        }
        let output = pkg.replace(replacements)?;
        let target = format!("root://{}/{}", options.root, options.name);

        let result = obj([
            ("file", s(&target)),
            ("sha256", s(digest(&output).as_str())),
            ("truncated", Bool(plan.overflow)),
            ("release", Bool(options.release)),
            ("run", s(run.id)),
            ("head", s(run.head.digest().as_str())),
            ("form_map_digest", s(form.digest.as_str())),
        ]);
        Ok((target, output, result))
    }
}
