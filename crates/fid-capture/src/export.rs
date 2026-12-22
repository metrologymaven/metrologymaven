//! File names of exported media (`VIZ.CAPTURE.EXPORT`): fixed extensions, and names that are made
//! from content digests only, never from text somebody typed.
use fid_canon::CValue as V;
use fid_types::Digest;

/// The segment as `<sha256>.webm`, the name the video package check looks for, and its manifest.
pub fn segment_names(segment: Digest, manifest: Digest) -> Vec<(String, Digest)> {
    let hex = segment.hex();
    vec![(format!("{hex}.webm"), segment), (format!("{hex}.segment.json"), manifest)]
}

/// A screenshot and its manifest.
pub fn screenshot_names(image: Digest, manifest: Digest) -> Vec<(String, Digest)> {
    let hex = image.hex();
    vec![(format!("{hex}.png"), image), (format!("{hex}.screenshot.json"), manifest)]
}

/// The manifest of an animation and its frames in order. `None` when it is not such a manifest.
pub fn animation_names(manifest: Digest, bytes: &[u8]) -> Option<Vec<(String, Digest)>> {
    let V::Obj(m) = fid_canon::parse_with_limits(bytes, bytes.len(), 8).ok()? else { return None };
    if m.get("format") != Some(&V::Str(crate::anim::FORMAT.into())) {
        return None;
    }
    let V::Arr(frames) = m.get("frames")? else { return None };
    let stem: String = manifest.hex().chars().take(16).collect();
    let mut out = vec![(format!("{stem}.animation.json"), manifest)];
    for (i, f) in frames.iter().enumerate() {
        let V::Obj(f) = f else { return None };
        let Some(V::Str(image)) = f.get("image") else { return None };
        out.push((format!("{stem}-{i:04}.png"), Digest::parse(image).ok()?));
    }
    Some(out)
}
