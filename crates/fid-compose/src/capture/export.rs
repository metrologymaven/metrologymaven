//! `capture.export_media@1` (`VIZ.CAPTURE.EXPORT`): copies of recorded media, their manifests and
//! the journal, in an approved local export root. The caller names a root, never a path. Files
//! are staged first and placed only after the entry that lists them is committed.
use super::{bad, missing, storage, Args, DOMAIN, OPERATION};
use crate::{scan::Host, sources::ProjectParts};
use fid_bus::{
    error::{BusError, Detail, PolicyReason},
    handler::{
        Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, PreparedFile, StagedTempFile,
        StateView, ValidParams,
    },
    policy::fs::{Root, RootKind, Roots},
};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_capture::export::{animation_names, screenshot_names, segment_names};
use fid_geo_cmd::scan_def::{obj, text};
use fid_types::{Digest, PrincipalKind};
use fid_view_defs::capture::{ATTACH_SEGMENT, EXPORT_MEDIA, RENDER_ANIMATION, TAKE_SCREENSHOT};
use std::{collections::BTreeMap, io, path::Path, sync::Arc};

/// Largest file one call copies: a segment may not be larger either.
const MAX_FILE: u64 = 2 << 30;
/// A larger payload is named by its digest in the exported journal, not copied into it.
const MAX_LINE_PAYLOAD: usize = 1 << 20;

pub(super) struct Export {
    scan: Option<Arc<Host>>,
    roots: Arc<Roots>,
    entries: Arc<dyn fid_inbox::EntrySource>,
}
/// The export root of this name. Copying to a network share would send the media out of this
/// computer, which this command does not do.
fn local_root<'a>(
    roots: &'a Roots,
    wanted: &str,
    network: impl Fn(&Path) -> io::Result<bool>,
) -> Result<&'a Root, BusError> {
    let bad_root = |detail| BusError::Policy(PolicyReason::BadRoot, Detail::new(detail));
    let mut named = roots.iter().filter(|r| r.kind() == RootKind::Export && r.id().as_str() == wanted);
    let root = named.next().ok_or_else(|| bad_root("UnknownRoot"))?;
    if network(root.path()).map_err(|_| storage("export root"))? {
        return Err(bad_root("EgressRequiresX1: the export root is on a network file system"));
    }
    Ok(root)
}
impl Export {
    pub(super) fn new(parts: &ProjectParts) -> Self {
        Self { scan: parts.scan.clone(), roots: Arc::clone(&parts.free.roots), entries: Arc::clone(&parts.entries) }
    }

    /// File names by digest of every medium that the commits up to this head stored, grouped under the digest that
    /// selects it. A person also gets every video segment of a recording, whatever branch it is on.
    fn media(
        &self,
        view: &dyn StateView,
        host: &Host,
        person: bool,
    ) -> Result<BTreeMap<Digest, Vec<(String, Digest)>>, BusError> {
        let mut out = BTreeMap::new();
        // The video of one recording can be on several branches: each segment is on that of the call that stored it.
        // What was rendered as a film belongs to its branch, like the film.
        let all = if person { super::session::recorded(self.entries.as_ref())? } else { Vec::new() };
        for (command, body) in all {
            let args = Args(&body);
            let get = |key: &str| args.text(key).ok().flatten();
            let is_recorded = matches!(get("source"), Some("viewport" | "window"));
            let digest = |key: &str| get(key).and_then(|d| Digest::parse(d).ok());
            if let (ATTACH_SEGMENT, true, Some(segment), Some(manifest)) =
                (command.as_str(), is_recorded, digest("segment"), digest("manifest"))
            {
                out.insert(segment, segment_names(segment, manifest));
            }
        }
        for (_, event) in view.project_events() {
            let V::Obj(body) = event.body() else { continue };
            let args = Args(body);
            if event.type_id().as_str() != OPERATION || args.text("domain").ok().flatten() != Some(DOMAIN) {
                continue;
            }
            let digest = |key: &str| Digest::parse(args.need(key)?).map_err(|_| bad("bad digest"));
            match args.need("command")? {
                RENDER_ANIMATION => {
                    let key = digest("manifest_digest")?;
                    let raw = host.store().blobs().read_object(&key, 64 << 20).map_err(|_| missing("UnknownMedia"))?;
                    out.insert(key, animation_names(key, &raw).ok_or_else(|| storage("animation manifest"))?);
                }
                ATTACH_SEGMENT => {
                    let (segment, manifest) = (digest("segment")?, digest("manifest")?);
                    out.insert(segment, segment_names(segment, manifest));
                }
                TAKE_SCREENSHOT => {
                    let (image, manifest) = (digest("image_digest")?, digest("manifest_digest")?);
                    out.insert(image, screenshot_names(image, manifest));
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Every entry of the journal in order, one canonical JSON object per line: `hash`, `header`
    /// and `payload`. The chain is verified on the way.
    fn journal(&self) -> Result<Vec<u8>, BusError> {
        let mut out = Vec::new();
        self.entries.visit(&mut |entry| {
            let header = entry.header.to_value();
            let bytes = to_canonical_bytes(&header).map_err(|_| storage("journal header"))?;
            let payload = entry.payload.to_value();
            let size = to_canonical_bytes(&payload).map_err(|_| storage("journal payload"))?;
            let mut line = BTreeMap::from([("header".to_owned(), header)]);
            let sha = |b: &[u8]| text(Digest::from_bytes(digest_bytes(b).0).as_str());
            line.insert("header_sha256".into(), sha(&bytes));
            if size.len() > MAX_LINE_PAYLOAD {
                line.insert(
                    "payload_omitted".into(),
                    obj([("bytes", V::Num(size.len() as f64)), ("sha256", sha(&size))]),
                );
            } else {
                line.insert("payload".into(), payload);
            }
            out.extend(to_canonical_bytes(&V::Obj(line)).map_err(|_| storage("journal line"))?);
            out.push(b'\n');
            Ok(())
        })?;
        Ok(out)
    }

    fn run(
        &self,
        view: &dyn StateView,
        params: &V,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<HandlerOutcome, HandlerError> {
        let args = Args::of(params)?;
        let wanted = args.need("root")?;
        let root = local_root(&self.roots, wanted, fid_store::layout::is_network_folder)?;
        let host = self.scan.as_ref().ok_or_else(|| missing("no project store"))?;
        let media = self.media(view, host, ctx.principal().kind() == PrincipalKind::Human)?;
        let mut files: BTreeMap<String, Digest> = BTreeMap::new();
        let mut journal = false;
        for item in args.need("items")?.split(',') {
            match item {
                "all" => {
                    journal = true;
                    files.extend(media.values().flatten().cloned());
                }
                "journal" => journal = true,
                key => {
                    let key = Digest::parse(key).map_err(|_| bad("UnknownMedia"))?;
                    files.extend(media.get(&key).ok_or_else(|| missing("UnknownMedia"))?.iter().cloned());
                }
            }
        }
        let mut written = Vec::new();
        let mut prepared: Vec<Box<dyn PreparedFile>> = Vec::new();
        // An early return drops what is staged, and a dropped staged file is removed.
        let mut stage = |name: &str, digest: Digest, bytes: &[u8]| -> Result<(), BusError> {
            if Digest::from_bytes(digest_bytes(bytes).0) != digest {
                return Err(storage("WriteFailed: digest"));
            }
            if dry_run {
                if root.path().join(name).symlink_metadata().is_ok() {
                    return Err(BusError::Policy(PolicyReason::WouldOverwrite, Detail::new("WouldOverwrite")));
                }
            } else {
                let staged = StagedTempFile::prepare(root.path(), name, bytes)?;
                let back = staged.temp_path().and_then(|p| std::fs::read(p).ok());
                if back.is_none_or(|b| Digest::from_bytes(digest_bytes(&b).0) != digest) {
                    return Err(storage("WriteFailed: read back"));
                }
                prepared.push(Box::new(staged));
            }
            written.push(obj([("name", text(name)), ("digest", text(digest.as_str()))]));
            Ok(())
        };
        for (name, digest) in &files {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            let bytes = host.store().blobs().read_object(digest, MAX_FILE).map_err(|_| missing("UnknownMedia"))?;
            stage(name, *digest, &bytes)?;
        }
        if journal {
            let bytes = self.journal()?;
            let digest = Digest::from_bytes(digest_bytes(&bytes).0);
            stage(&format!("journal-{}.jsonl", &digest.hex()[..16]), digest, &bytes)?;
        }
        let result = obj([("files", V::Arr(written))]);
        let body = obj([
            ("domain", text(DOMAIN)),
            ("command", text(EXPORT_MEDIA)),
            ("root", text(wanted)),
            ("result", result.clone()),
        ]);
        let events = if dry_run { vec![] } else { vec![Event::new(EventType::new(OPERATION)?, body)] };
        let mut outcome = HandlerOutcome::with_result(events, Some(result));
        outcome.prepared = prepared;
        Ok(outcome)
    }
}

impl Handler for Export {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(storage("file operations require the extended bus").into())
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        Export::run(self, view, p.value(), ctx, caps.dry_run())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// `VIZ.CAPTURE.EXPORT` AC-3 without a share to mount: the system's answer is given here, and
    /// `fid-store` tests how it is read. The root is asked before any file is prepared.
    #[test]
    fn ac3_a_root_on_a_network_share_is_refused() {
        let root = obj([
            ("id", text("exports")),
            ("kind", text("export")),
            ("path", text(std::env::temp_dir().canonicalize().unwrap().to_str().unwrap())),
        ]);
        let roots = Roots::from_value(&V::Arr(vec![root])).unwrap();
        let ask = |answer: fn(&Path) -> io::Result<bool>| local_root(&roots, "exports", answer);
        assert!(format!("{:?}", ask(|_| Ok(true)).err().unwrap()).contains("EgressRequiresX1"));
        assert!(ask(|_| Err(io::ErrorKind::Other.into())).is_err(), "unknown counts as refused");
        assert_eq!(ask(|_| Ok(false)).unwrap().id().as_str(), "exports");
    }
}
