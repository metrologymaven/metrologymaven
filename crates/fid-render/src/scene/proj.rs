//! View-model projection and dirty-set re-projection (spec leaf `VIZ.RENDER.SCENE.PROJ`).
//!
//! The scene graph is the display-side projection of the document. Each element of the
//! document ([`ElementView`], in tree order inside a [`Document`]) is handed to the
//! [`Projector`] registered for its [`ElementKind`], which emits scene nodes into a
//! [`NodeSink`]: at most one primary node bound to the element itself and at most one derived
//! node per [`ViewOp`] (whisker, label, leader, ...). Render IDs come from the session's
//! [`IdTable`] (`VIZ.RENDER.SCENE.IDTAB`).
//!
//! # Rules pinned here
//!
//! - **Node fields** (REQ-001). A [`SceneNode`] records render ID, identity, kind, frame,
//!   f64 origin and bounds in metres, style token, display status and data digest. A
//!   projector chooses only origin, bounds and style ([`NodeDraw`]); frame and status are
//!   always the element's (status is kernel-supplied, constitution C2: no value of record is
//!   computed here), the kind follows from the identity, and the digest is fixed by the
//!   crate: a primary node shows the element's data digest, a derived node the
//!   [`derived_digest`] of the element's data digest and its view operation.
//! - **Derived digest.** `SHA-256(b"FIDSCN" || 0x01 || source digest (32 bytes) || op code)`.
//!   A derived node changes digest exactly when its source's digest changes (REQ-004).
//! - **Order** (REQ-003, REQ-005). Full projection registers nodes element by element in
//!   tree order and, within an element, in emission order. Re-projection handles the dirty
//!   elements in tree order (dirty entities no longer in the document last, ascending), and
//!   registers new nodes in that order. Change-batch lists are ascending.
//! - **Diff** (REQ-002). Re-projection re-runs the projector of each dirty element only. A
//!   node whose identity is emitted again keeps its render ID; it is listed as updated when
//!   any field differs (floats compared by bit pattern) and is left untouched otherwise. A
//!   node no longer emitted is retired (its render ID becomes a tombstone); a new identity
//!   is added under a fresh render ID. Nodes of clean elements are never visited.
//! - **Derived nodes** (REQ-004, AC-5). There is no way to insert a node except through a
//!   projector, so derived nodes cannot be loaded from storage: they live in memory only and
//!   are regenerated from their source on every projection.
//! - **Missing projector** (REQ-006). The element is skipped (no node; on re-projection its
//!   old nodes are retired) and a [`Diagnostic::NoProjector`] naming the kind is recorded.
//! - **Projector failure.** If the projector returns a [`ProjError`], the element is drawn
//!   as one primary node with style `error`, the element's origin, bounds, digest and
//!   **kernel status unchanged** (so a nonconforming element is never hidden behind the
//!   failure), [`SceneNode::proj_error`] set, and a [`Diagnostic::ProjectorFailed`] is
//!   recorded. It is never dropped silently.
//! - **Status** (C2). [`DisplayStatus`] carries the kdec outcome (including `INDETERMINATE`
//!   and `NOT_DECIDABLE(reason)`) with the claimed, declared-input and
//!   uncharacterized-input flags; it is copied, never mapped, so no fact is lost or upgraded.
//!   The one exception is staleness (`VIZ.RENDER.SCENE.STALE`, module
//!   [`stale`](super::stale)): a node of an element CORE marks `outdated` shows
//!   [`DisplayStatus::Stale`] instead, which keeps the evidence flags. A document may not
//!   supply `Stale` itself ([`SceneError::StaleInDocument`]): staleness is the scene's.
//! - **Serialised form** (AC-1, AC-3). One line per node, ascending by render ID:
//!   `<rid> <identity> <kind> <frame> <ox> <oy> <oz> <minx> <miny> <minz> <maxx> <maxy> <maxz>
//!   <style> <status> <proj error> <digest>\n`, status as in [`DisplayStatus`], proj error
//!   `-` or the [`ProjError::code`], identity `e:<uuid>` or `d:<uuid>:<op>`, kind
//!   `element:<kind>` or `derived:<op>`, frame as 32 lowercase hex digits, each f64 as the 16
//!   lowercase hex digits of its IEEE 754 bits. The graph digest is the SHA-256 of that text.
//!
//! # Bounds and failure
//!
//! A document holds at most [`MAX_ELEMENTS`] elements, a registry at most [`MAX_KINDS`]
//! projectors, tokens are 1 to [`MAX_TOKEN_BYTES`] bytes. Element origins must be finite
//! (bounds are a finite [`Aabb`] by construction). Every error is a value; nothing here
//! panics (CONSTITUTION §8). Re-projection plans the whole batch before touching the graph
//! and checks the render-ID budget first, so a failed batch leaves the nodes unchanged (at
//! worst it consumes render IDs that stay unused tombstones). Determinism D0: `BTreeMap`
//! only, no clock, no randomness, no float arithmetic.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::hash::{Hash, Hasher};

use fid_geo_frame::{FrameId, FrameTree};
use fid_geo_types::Aabb;
use fid_kdec::Outcome as KernelOutcome;
use fid_types::Digest;

use super::idtab::{DerivedId, EntityId, IdError, IdTable, Identity, RenderId, ViewOp, MAX_IDS_PER_ENTITY};
use super::stale::{next_status, Evidence};

/// Largest number of elements in one [`Document`] (and in one dirty set).
pub const MAX_ELEMENTS: usize = 1 << 20;
/// Largest number of projectors in one [`ProjectorRegistry`].
pub const MAX_KINDS: usize = 1024;
/// Longest element-kind or style token, in bytes.
pub const MAX_TOKEN_BYTES: usize = 64;
/// Domain tag of the derived-node digest.
pub const DERIVED_TAG: [u8; 6] = *b"FIDSCN";
/// Layout version of the derived-node digest.
pub const DERIVED_VERSION: u8 = 1;
/// The style of the node drawn for an element whose projector failed.
pub const ERROR_STYLE: &str = "error";

/// An axis-aligned f64 box in metres, finite with `min <= max` (GEO.TYPES).
pub type Aabb64 = Aabb;

/// A token is 1 to [`MAX_TOKEN_BYTES`] bytes: a lowercase ASCII letter, then lowercase ASCII
/// letters, digits, `_` or `.`.
fn is_token(s: &str) -> bool {
    let b = s.as_bytes();
    match b.split_first() {
        Some((first, rest)) => {
            b.len() <= MAX_TOKEN_BYTES
                && first.is_ascii_lowercase()
                && rest.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'.')
        }
        None => false,
    }
}

/// Maximum byte length stored inline in [`SmallToken`] without heap allocation.
/// Chosen so `size_of::<SmallToken>() == 24 == size_of::<String>()` on 64-bit targets,
/// keeping `SceneNode` compact and preserving enum tag niches for [`NodeKind`].
const INLINE_TOKEN_CAP: usize = 22;

/// Validated ASCII token stored inline up to 22 bytes or on the heap as `Box<str>` up to
/// [`MAX_TOKEN_BYTES`] (64 bytes).
#[derive(Clone)]
enum SmallToken {
    Inline { len: u8, buf: [u8; INLINE_TOKEN_CAP] },
    Heap(Box<str>),
}

const ERROR_TOKEN: SmallToken = SmallToken::from_short_ascii(ERROR_STYLE.as_bytes());

impl SmallToken {
    const fn from_short_ascii(bytes: &[u8]) -> SmallToken {
        let mut buf = [0u8; INLINE_TOKEN_CAP];
        let len = if bytes.len() <= INLINE_TOKEN_CAP { bytes.len() } else { INLINE_TOKEN_CAP };
        let mut i = 0;
        while i < len {
            buf[i] = bytes[i];
            i += 1;
        }
        SmallToken::Inline { len: len as u8, buf }
    }

    fn from_validated(s: &str) -> SmallToken {
        let bytes = s.as_bytes();
        if bytes.len() <= INLINE_TOKEN_CAP {
            let mut buf = [0u8; INLINE_TOKEN_CAP];
            if let Some(dst) = buf.get_mut(..bytes.len()) {
                dst.copy_from_slice(bytes);
            }
            SmallToken::Inline { len: bytes.len() as u8, buf }
        } else {
            SmallToken::Heap(Box::<str>::from(s))
        }
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        match self {
            SmallToken::Inline { len, buf } => buf.get(..usize::from(*len)).unwrap_or(&[]),
            SmallToken::Heap(s) => s.as_bytes(),
        }
    }

    #[inline]
    fn as_str(&self) -> &str {
        match self {
            SmallToken::Inline { len, buf } => {
                // Validated ASCII by construction (`is_token` or static wire names).
                let slice = buf.get(..usize::from(*len)).unwrap_or(&[]);
                std::str::from_utf8(slice).unwrap_or_default()
            }
            SmallToken::Heap(s) => s,
        }
    }
}

impl fmt::Debug for SmallToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl PartialEq for SmallToken {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for SmallToken {}

impl PartialOrd for SmallToken {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SmallToken {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

impl Hash for SmallToken {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

/// The kind of a document element, the key projectors are registered under (`mesh`,
/// `point_set`, `characteristic`, ...). Open-ended, so a document may hold kinds no projector
/// knows (REQ-006).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ElementKind(SmallToken);

impl ElementKind {
    /// The kind with this name, or [`SceneError::BadToken`].
    pub fn new(name: &str) -> Result<ElementKind, SceneError> {
        if is_token(name) {
            Ok(ElementKind(SmallToken::from_validated(name)))
        } else {
            Err(SceneError::BadToken)
        }
    }

    /// The kind of a geometry element, under its GEO.TYPES wire name.
    pub fn from_geo(kind: fid_geo_types::ElementKind) -> ElementKind {
        ElementKind(SmallToken::from_validated(kind.as_str()))
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Display for ElementKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A style token naming the visual style of a node; resolved to colours by SHADE.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StyleToken(SmallToken);

impl StyleToken {
    /// The token with this name, or [`SceneError::BadToken`].
    pub fn new(name: &str) -> Result<StyleToken, SceneError> {
        if is_token(name) {
            Ok(StyleToken(SmallToken::from_validated(name)))
        } else {
            Err(SceneError::BadToken)
        }
    }

    /// The [`ERROR_STYLE`] token.
    pub fn error() -> StyleToken {
        StyleToken(ERROR_TOKEN.clone())
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Display for StyleToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the kernel decided for an element, with every fact of its evidence basis that a
/// display must not lose (`fid_kdec::Decision` and `EvidenceBasis`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KernelStatus {
    /// The outcome, including `INDETERMINATE` and `NOT_DECIDABLE(reason)`.
    pub outcome: KernelOutcome,
    /// The value was declared or derived from a specification, not evaluated.
    pub claimed: bool,
    /// The value rests on at least one declared input.
    pub declared_input: bool,
    /// The value rests on at least one uncharacterized input.
    pub uncharacterized_input: bool,
}

/// The display status of a node, supplied by the kernel through the element (C2), or `Stale`
/// while CORE marks the element `outdated` (`VIZ.RENDER.SCENE.STALE`). Nothing here upgrades
/// or drops a kernel fact.
///
/// Serialised (pinned): `kernel:<OUTCOME>:<flags>` where `<OUTCOME>` is the kdec wire name and
/// `NOT_DECIDABLE` is written `NOT_DECIDABLE(<reason>)`, and `<flags>` is three characters,
/// `c` (claimed), `d` (declared input), `u` (uncharacterized input), each `-` when unset;
/// `stale:<flags>:<since digest>` with the same flags and the `sha256:` digest the node
/// displayed when it became stale; `not_evaluated`; `error:<code>` with a token code.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DisplayStatus {
    /// A kernel decision.
    Kernel(KernelStatus),
    /// The node's element is (or was, until the projector delivers again) marked `outdated`
    /// by CORE; its kernel outcome must not be shown (`VIZ.RENDER.SCENE.STALE` REQ-003).
    Stale {
        /// The data digest the node displayed when it became stale.
        since_digest: Digest,
        /// The evidence facts of the status it replaced, kept so a claimed or provisional
        /// value never looks measured, even while stale (D-045).
        evidence: Evidence,
    },
    /// Nothing evaluated (plain geometry, or no decision yet).
    NotEvaluated,
    /// Evaluation failed in the kernel, with its error code.
    Error(StatusCode),
}

/// A kernel error code carried by [`DisplayStatus::Error`]: a token (`[a-z][a-z0-9_.]*`, at
/// most [`MAX_TOKEN_BYTES`] bytes).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StatusCode(SmallToken);

impl StatusCode {
    /// The code with this name, or [`SceneError::BadToken`].
    pub fn new(name: &str) -> Result<StatusCode, SceneError> {
        if is_token(name) {
            Ok(StatusCode(SmallToken::from_validated(name)))
        } else {
            Err(SceneError::BadToken)
        }
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

/// Longest serialised [`DisplayStatus`] accepted by [`DisplayStatus::parse`].
pub const MAX_STATUS_BYTES: usize = 128;

impl DisplayStatus {
    /// Parses the serialised form (case-sensitive). Fails with [`SceneError::BadStatus`].
    pub fn parse(s: &str) -> Result<DisplayStatus, SceneError> {
        if s.len() > MAX_STATUS_BYTES {
            return Err(SceneError::BadStatus);
        }
        if s == "not_evaluated" {
            return Ok(DisplayStatus::NotEvaluated);
        }
        if let Some(code) = s.strip_prefix("error:") {
            return StatusCode::new(code).map(DisplayStatus::Error).map_err(|_| SceneError::BadStatus);
        }
        if let Some(rest) = s.strip_prefix("stale:") {
            let (flags, digest) = rest.split_once(':').ok_or(SceneError::BadStatus)?;
            let evidence = parse_flags(flags)?;
            let since_digest = Digest::parse(digest).map_err(|_| SceneError::BadStatus)?;
            return Ok(DisplayStatus::Stale { since_digest, evidence });
        }
        let rest = s.strip_prefix("kernel:").ok_or(SceneError::BadStatus)?;
        let (outcome, flags) = rest.rsplit_once(':').ok_or(SceneError::BadStatus)?;
        let outcome = match outcome.strip_prefix("NOT_DECIDABLE(") {
            Some(r) => {
                let reason = r.strip_suffix(')').ok_or(SceneError::BadStatus)?;
                KernelOutcome::from_wire("NOT_DECIDABLE", Some(reason))
            }
            None => KernelOutcome::from_wire(outcome, None),
        }
        .map_err(|_| SceneError::BadStatus)?;
        let e = parse_flags(flags)?;
        Ok(DisplayStatus::Kernel(KernelStatus {
            outcome,
            claimed: e.claimed,
            declared_input: e.declared_input,
            uncharacterized_input: e.uncharacterized_input,
        }))
    }

    /// Whether the status is [`DisplayStatus::Stale`].
    pub const fn is_stale(&self) -> bool {
        matches!(self, DisplayStatus::Stale { .. })
    }
}

/// Parses the three evidence flags `c`, `d`, `u` (each `-` when unset).
fn parse_flags(flags: &str) -> Result<Evidence, SceneError> {
    let b = flags.as_bytes();
    if b.len() != 3 {
        return Err(SceneError::BadStatus);
    }
    let flag = |i: usize, set: u8| match b.get(i) {
        Some(&c) if c == set => Ok(true),
        Some(b'-') => Ok(false),
        _ => Err(SceneError::BadStatus),
    };
    Ok(Evidence { claimed: flag(0, b'c')?, declared_input: flag(1, b'd')?, uncharacterized_input: flag(2, b'u')? })
}

/// Writes the three evidence flags.
fn write_flags(f: &mut fmt::Formatter<'_>, e: Evidence) -> fmt::Result {
    let c = |on: bool, ch: char| if on { ch } else { '-' };
    write!(f, "{}{}{}", c(e.claimed, 'c'), c(e.declared_input, 'd'), c(e.uncharacterized_input, 'u'))
}

impl fmt::Display for DisplayStatus {
    /// The serialised form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DisplayStatus::Kernel(k) => {
                f.write_str("kernel:")?;
                match k.outcome.reason() {
                    Some(r) => write!(f, "{}({})", k.outcome.wire(), r.wire())?,
                    None => f.write_str(k.outcome.wire())?,
                }
                f.write_str(":")?;
                write_flags(f, Evidence::of_kernel(k))
            }
            DisplayStatus::Stale { since_digest, evidence } => {
                f.write_str("stale:")?;
                write_flags(f, *evidence)?;
                write!(f, ":{}", since_digest.as_str())
            }
            DisplayStatus::NotEvaluated => f.write_str("not_evaluated"),
            DisplayStatus::Error(code) => write!(f, "error:{}", code.as_str()),
        }
    }
}

/// What a node draws: an element as itself, or a view operation of it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKind {
    /// The element drawn as itself.
    Element(ElementKind),
    /// A derived drawable (whisker, label, leader, ...).
    Derived(ViewOp),
}

impl fmt::Display for NodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeKind::Element(k) => write!(f, "element:{k}"),
            NodeKind::Derived(op) => write!(f, "derived:{}", op.name()),
        }
    }
}

/// One scene node (REQ-001).
#[derive(Debug, Clone, PartialEq)]
pub struct SceneNode {
    /// Session-local render ID.
    pub id: RenderId,
    /// The entity or derived identity it is bound to.
    pub identity: Identity,
    /// What it draws.
    pub kind: NodeKind,
    /// The frame its origin and bounds are expressed in (GEO.FRAME).
    pub frame: FrameId,
    /// Origin in metres.
    pub origin_m: [f64; 3],
    /// Bounds in metres.
    pub bounds_m: Aabb64,
    /// Style token.
    pub style: StyleToken,
    /// Kernel-supplied display status.
    pub status: DisplayStatus,
    /// Why the projector failed, for the error node drawn in its place; `None` otherwise.
    pub proj_error: Option<ProjError>,
    /// SHA-256 digest of the data the node displays.
    pub data_digest: Digest,
}

impl SceneNode {
    /// Whether the node is derived (in memory only, never persisted).
    pub const fn is_derived(&self) -> bool {
        matches!(self.identity, Identity::Derived(_))
    }

    /// Equal field by field, floats by bit pattern ("byte-identical").
    fn same_as(&self, p: &Planned) -> bool {
        self.identity == p.identity
            && self.kind == p.kind
            && self.frame == p.frame
            && bits3(self.origin_m) == bits3(p.origin_m)
            && bits3(self.bounds_m.min()) == bits3(p.bounds_m.min())
            && bits3(self.bounds_m.max()) == bits3(p.bounds_m.max())
            && self.style == p.style
            && self.status == p.status
            && self.proj_error == p.proj_error
            && self.data_digest == p.data_digest
    }
}

fn bits3(v: [f64; 3]) -> [u64; 3] {
    [v[0].to_bits(), v[1].to_bits(), v[2].to_bits()]
}

/// Upper bound on one valid serialised node line (proven exact max is 554 bytes incl. `\n`).
const MAX_NODE_LINE_BYTES: usize = 640;

const HEX2: [[u8; 2]; 256] = build_hex2();

const fn build_hex2() -> [[u8; 2]; 256] {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut table = [[0u8; 2]; 256];
    let mut i = 0usize;
    while i < 256 {
        table[i] = [DIGITS[i >> 4], DIGITS[i & 0x0f]];
        i += 1;
    }
    table
}

/// Safe, zero-allocation byte writer for a single serialised [`SceneNode`] line.
struct LineBuf<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> LineBuf<'a> {
    #[inline]
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    #[inline]
    fn push_byte(&mut self, b: u8) {
        if let Some(slot) = self.buf.get_mut(self.pos) {
            *slot = b;
            self.pos += 1;
        }
    }

    #[inline]
    fn push_bytes(&mut self, src: &[u8]) {
        let end = self.pos.saturating_add(src.len());
        if let Some(dst) = self.buf.get_mut(self.pos..end) {
            dst.copy_from_slice(src);
            self.pos = end;
        }
    }

    #[inline]
    fn push_u32(&mut self, mut n: u32) {
        let mut tmp = [0u8; 10];
        let mut i = 10usize;
        loop {
            i -= 1;
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        if let Some(digits) = tmp.get(i..) {
            self.push_bytes(digits);
        }
    }

    #[inline]
    fn push_hex_bytes(&mut self, bytes: &[u8]) {
        let end = self.pos.saturating_add(bytes.len().saturating_mul(2));
        if let Some(dst) = self.buf.get_mut(self.pos..end) {
            for (pair, &b) in dst.chunks_exact_mut(2).zip(bytes.iter()) {
                let h = HEX2[usize::from(b)];
                pair[0] = h[0];
                pair[1] = h[1];
            }
            self.pos = end;
        }
    }

    #[inline]
    fn push_uuid(&mut self, id: EntityId) {
        let b = id.as_bytes();
        let end = self.pos.saturating_add(36);
        if let Some(dst) = self.buf.get_mut(self.pos..end) {
            let write_pair = |out: &mut [u8], at: usize, byte: u8| {
                let h = HEX2[usize::from(byte)];
                out[at] = h[0];
                out[at + 1] = h[1];
            };
            write_pair(dst, 0, b[0]);
            write_pair(dst, 2, b[1]);
            write_pair(dst, 4, b[2]);
            write_pair(dst, 6, b[3]);
            dst[8] = b'-';
            write_pair(dst, 9, b[4]);
            write_pair(dst, 11, b[5]);
            dst[13] = b'-';
            write_pair(dst, 14, b[6]);
            write_pair(dst, 16, b[7]);
            dst[18] = b'-';
            write_pair(dst, 19, b[8]);
            write_pair(dst, 21, b[9]);
            dst[23] = b'-';
            write_pair(dst, 24, b[10]);
            write_pair(dst, 26, b[11]);
            write_pair(dst, 28, b[12]);
            write_pair(dst, 30, b[13]);
            write_pair(dst, 32, b[14]);
            write_pair(dst, 34, b[15]);
            self.pos = end;
        }
    }

    #[inline]
    fn push_f64_bits_9(&mut self, origin: [f64; 3], bmin: [f64; 3], bmax: [f64; 3]) {
        const TOTAL: usize = 9 * 17;
        let end = self.pos.saturating_add(TOTAL);
        if let Some(dst) = self.buf.get_mut(self.pos..end) {
            let vals = [origin[0], origin[1], origin[2], bmin[0], bmin[1], bmin[2], bmax[0], bmax[1], bmax[2]];
            for (slot, v) in dst.chunks_exact_mut(17).zip(vals) {
                slot[0] = b' ';
                let be = v.to_bits().to_be_bytes();
                for (pair, b) in slot[1..].chunks_exact_mut(2).zip(be) {
                    let h = HEX2[usize::from(b)];
                    pair[0] = h[0];
                    pair[1] = h[1];
                }
            }
            self.pos = end;
        }
    }

    #[inline]
    fn push_evidence_flags(&mut self, e: Evidence) {
        let flags = [
            if e.claimed { b'c' } else { b'-' },
            if e.declared_input { b'd' } else { b'-' },
            if e.uncharacterized_input { b'u' } else { b'-' },
        ];
        self.push_bytes(&flags);
    }
}

/// Encodes one [`SceneNode`] line WITHOUT trailing `\n` into `buf` (exact single source of
/// truth shared by [`fmt::Display`], [`SceneGraph::serialise`], and [`SceneGraph::digest`]).
#[inline]
fn encode_node_line(node: &SceneNode, buf: &mut [u8]) -> usize {
    let mut w = LineBuf::new(buf);
    w.push_u32(node.id.get());
    w.push_byte(b' ');
    match node.identity {
        Identity::Entity(e) => {
            w.push_bytes(b"e:");
            w.push_uuid(e);
        }
        Identity::Derived(d) => {
            w.push_bytes(b"d:");
            w.push_uuid(d.source);
            w.push_byte(b':');
            w.push_bytes(d.op.name().as_bytes());
        }
    }
    w.push_byte(b' ');
    match &node.kind {
        NodeKind::Element(k) => {
            w.push_bytes(b"element:");
            w.push_bytes(k.as_bytes());
        }
        NodeKind::Derived(op) => {
            w.push_bytes(b"derived:");
            w.push_bytes(op.name().as_bytes());
        }
    }
    w.push_byte(b' ');
    if node.frame == FrameId::WORLD {
        w.push_bytes(&[b'0'; 32]);
    } else {
        let fb = node.frame.to_bytes();
        w.push_hex_bytes(&fb);
    }
    w.push_f64_bits_9(node.origin_m, node.bounds_m.min(), node.bounds_m.max());
    w.push_byte(b' ');
    w.push_bytes(node.style.as_bytes());
    w.push_byte(b' ');
    match &node.status {
        DisplayStatus::Kernel(k) => {
            w.push_bytes(b"kernel:");
            w.push_bytes(k.outcome.wire().as_bytes());
            if let Some(r) = k.outcome.reason() {
                w.push_byte(b'(');
                w.push_bytes(r.wire().as_bytes());
                w.push_byte(b')');
            }
            w.push_byte(b':');
            w.push_evidence_flags(Evidence::of_kernel(k));
        }
        DisplayStatus::Stale { since_digest, evidence } => {
            w.push_bytes(b"stale:");
            w.push_evidence_flags(*evidence);
            w.push_byte(b':');
            w.push_bytes(since_digest.as_str().as_bytes());
        }
        DisplayStatus::NotEvaluated => w.push_bytes(b"not_evaluated"),
        DisplayStatus::Error(code) => {
            w.push_bytes(b"error:");
            w.push_bytes(code.as_bytes());
        }
    }
    w.push_byte(b' ');
    match node.proj_error {
        Some(e) => w.push_bytes(e.code().as_bytes()),
        None => w.push_byte(b'-'),
    }
    w.push_byte(b' ');
    w.push_bytes(node.data_digest.as_str().as_bytes());
    w.pos
}

impl fmt::Display for SceneNode {
    /// The serialised line, without the newline.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut buf = [0u8; MAX_NODE_LINE_BYTES];
        let len = encode_node_line(self, &mut buf);
        // Every encoded field is validated ASCII (`is_token`, hex, digits, wire constants).
        let text = std::str::from_utf8(buf.get(..len).unwrap_or(&[])).unwrap_or_default();
        f.write_str(text)
    }
}

#[inline]
fn build_derived_msg(source_raw: &[u8; 32], op: ViewOp) -> [u8; 40] {
    let mut msg = [0u8; 40];
    msg[0..6].copy_from_slice(&DERIVED_TAG);
    msg[6] = DERIVED_VERSION;
    msg[7..39].copy_from_slice(source_raw);
    msg[39] = op.code();
    msg
}

/// The digest a derived node displays: `SHA-256(b"FIDSCN" || 0x01 || source || op code)`.
pub fn derived_digest(source: &Digest, op: ViewOp) -> Digest {
    let msg = build_derived_msg(&source.to_bytes(), op);
    Digest::from_bytes(fid_canon::digest_bytes(&msg).0)
}

/// The document state of one element, as projectors see it.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementView {
    /// The element's entity ID.
    pub entity: EntityId,
    /// Its kind; selects the projector.
    pub kind: ElementKind,
    /// The frame its geometry is expressed in.
    pub frame: FrameId,
    /// Origin in metres; must be finite.
    pub origin_m: [f64; 3],
    /// Bounds in metres.
    pub bounds_m: Aabb64,
    /// Kernel-supplied status.
    pub status: DisplayStatus,
    /// Digest of the element's data (GEO.TYPES.DIGEST for geometry).
    pub data_digest: Digest,
}

/// The document state to project: elements in tree order (CORE.PRJ.TREE walk), with an
/// entity index.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Document {
    elements: Vec<ElementView>,
    index: BTreeMap<EntityId, usize>,
}

impl Document {
    /// A document from elements in tree order. Fails with [`SceneError::TooManyElements`],
    /// [`SceneError::DuplicateEntity`], [`SceneError::NonFiniteOrigin`] or
    /// [`SceneError::StaleInDocument`].
    pub fn new(elements: Vec<ElementView>) -> Result<Document, SceneError> {
        if elements.len() > MAX_ELEMENTS {
            return Err(SceneError::TooManyElements);
        }
        let mut index = BTreeMap::new();
        for (i, el) in elements.iter().enumerate() {
            if !el.origin_m.iter().all(|v| v.is_finite()) {
                return Err(SceneError::NonFiniteOrigin(el.entity));
            }
            if el.status.is_stale() {
                return Err(SceneError::StaleInDocument(el.entity));
            }
            if index.insert(el.entity, i).is_some() {
                return Err(SceneError::DuplicateEntity(el.entity));
            }
        }
        Ok(Document { elements, index })
    }

    /// The elements in tree order.
    pub fn elements(&self) -> &[ElementView] {
        &self.elements
    }

    /// The element with this entity ID.
    pub fn get(&self, entity: EntityId) -> Option<&ElementView> {
        self.index.get(&entity).and_then(|&i| self.elements.get(i))
    }

    /// Checks that every element's frame exists in `tree`, else
    /// [`SceneError::UnknownFrame`] for the first one (tree order) that does not.
    pub fn check_frames(&self, tree: &FrameTree) -> Result<(), SceneError> {
        match self.elements.iter().find(|el| tree.get(el.frame).is_none()) {
            Some(el) => Err(SceneError::UnknownFrame { entity: el.entity, frame: el.frame }),
            None => Ok(()),
        }
    }
}

/// What a projector chooses for one node.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeDraw {
    /// Origin in metres; must be finite.
    pub origin_m: [f64; 3],
    /// Bounds in metres.
    pub bounds_m: Aabb64,
    /// Style token.
    pub style: StyleToken,
}

/// A node planned by a projector, before it has a render ID.
#[derive(Debug, Clone, PartialEq)]
struct Planned {
    identity: Identity,
    kind: NodeKind,
    frame: FrameId,
    origin_m: [f64; 3],
    bounds_m: Aabb64,
    style: StyleToken,
    status: DisplayStatus,
    proj_error: Option<ProjError>,
    data_digest: Digest,
}

impl Planned {
    fn into_node(self, id: RenderId) -> SceneNode {
        SceneNode {
            id,
            identity: self.identity,
            kind: self.kind,
            frame: self.frame,
            origin_m: self.origin_m,
            bounds_m: self.bounds_m,
            style: self.style,
            status: self.status,
            proj_error: self.proj_error,
            data_digest: self.data_digest,
        }
    }
}

/// Slab geometry for [`SceneGraph::nodes`]: 256 nodes per slab (`~84 KiB < 128 KiB`), staying
/// below glibc's `M_MMAP_THRESHOLD` so projection avoids kernel `mmap`/`munmap` page-fault storms
/// and eliminates whole-graph `Vec` doubling copies.
const SLAB_SHIFT: usize = 8;
const SLAB_LEN: usize = 1 << SLAB_SHIFT;
const SLAB_MASK: usize = SLAB_LEN - 1;

#[derive(Debug)]
enum SinkBuf<'a> {
    Planned(&'a mut Vec<Planned>),
    Slabs {
        slabs: &'a mut Vec<Vec<Option<SceneNode>>>,
        identities: &'a mut Vec<Identity>,
        count: &'a mut usize,
        slab_cap_hint: usize,
    },
}

impl SinkBuf<'_> {
    #[inline]
    fn len(&self) -> usize {
        match self {
            SinkBuf::Planned(v) => v.len(),
            SinkBuf::Slabs { count, .. } => **count,
        }
    }

    fn reserve_for_element(&mut self) -> Result<(), SceneError> {
        match self {
            SinkBuf::Planned(v) => v.try_reserve(MAX_IDS_PER_ENTITY).map_err(|_| SceneError::AllocationFailed),
            SinkBuf::Slabs { slabs, identities, count, slab_cap_hint } => {
                identities.try_reserve(MAX_IDS_PER_ENTITY).map_err(|_| SceneError::AllocationFailed)?;
                let cur = **count;
                let end = cur.checked_add(MAX_IDS_PER_ENTITY).ok_or(SceneError::AllocationFailed)?;
                let needed_slabs = (end + SLAB_MASK) >> SLAB_SHIFT;
                if needed_slabs > slabs.len() {
                    slabs.try_reserve(needed_slabs - slabs.len()).map_err(|_| SceneError::AllocationFailed)?;
                }
                // Ensure the current (and if crossing boundary, next) slab has reserved capacity.
                let first_slab = cur >> SLAB_SHIFT;
                let last_slab = (end - 1) >> SLAB_SHIFT;
                for s_idx in first_slab..=last_slab {
                    let target = if s_idx < last_slab {
                        SLAB_LEN
                    } else {
                        let off_end = ((end - 1) & SLAB_MASK) + 1;
                        off_end.max((*slab_cap_hint).min(SLAB_LEN))
                    };
                    if s_idx == slabs.len() {
                        let mut slab = Vec::new();
                        slab.try_reserve_exact(target).map_err(|_| SceneError::AllocationFailed)?;
                        slabs.push(slab);
                    } else if let Some(slab) = slabs.get_mut(s_idx) {
                        if slab.capacity() < target {
                            slab.try_reserve(target - slab.len()).map_err(|_| SceneError::AllocationFailed)?;
                        }
                    }
                }
                Ok(())
            }
        }
    }

    fn truncate(&mut self, target_count: usize) {
        match self {
            SinkBuf::Planned(v) => v.truncate(target_count),
            SinkBuf::Slabs { slabs, identities, count, .. } => {
                truncate_slabs(slabs, target_count);
                identities.truncate(target_count);
                **count = target_count;
            }
        }
    }

    fn push_planned(&mut self, p: Planned) -> Result<(), ProjError> {
        match self {
            SinkBuf::Planned(v) => {
                v.push(p);
                Ok(())
            }
            SinkBuf::Slabs { slabs, identities, count, .. } => {
                let idx = **count;
                let raw = u32::try_from(idx.saturating_add(1)).unwrap_or(0);
                let Some(rid) = RenderId::new(raw) else {
                    return Err(ProjError::TooManyNodes);
                };
                let s_idx = idx >> SLAB_SHIFT;
                let Some(slab) = slabs.get_mut(s_idx) else {
                    return Err(ProjError::TooManyNodes);
                };
                identities.push(p.identity);
                slab.push(Some(p.into_node(rid)));
                **count = idx + 1;
                Ok(())
            }
        }
    }
}

fn truncate_slabs(slabs: &mut Vec<Vec<Option<SceneNode>>>, target_count: usize) {
    let full_slabs = target_count >> SLAB_SHIFT;
    let rem = target_count & SLAB_MASK;
    if rem == 0 {
        slabs.truncate(full_slabs);
    } else {
        slabs.truncate(full_slabs + 1);
        if let Some(last) = slabs.last_mut() {
            last.truncate(rem);
        }
    }
}

/// Where a projector emits the nodes of one element: one primary node and one derived node
/// per view operation at most, so never more than [`MAX_IDS_PER_ENTITY`].
#[derive(Debug)]
pub struct NodeSink<'a> {
    el: &'a ElementView,
    /// The kernel-supplied status the planned nodes carry (the element's own, even when the
    /// projector sees a stale view).
    status: &'a DisplayStatus,
    buf: SinkBuf<'a>,
    pending_derived: &'a mut Vec<([u8; 40], usize)>,
    start: usize,
    /// Bit 0 = primary emitted; bits 1..=6 = [`ViewOp::code`] emitted for this element.
    seen_mask: u8,
    /// Cached decoded 32-byte digest of `el.data_digest`, decoded at most once per element.
    source_raw: Option<[u8; 32]>,
}

impl<'a> NodeSink<'a> {
    fn new(
        el: &'a ElementView,
        status: &'a DisplayStatus,
        mut buf: SinkBuf<'a>,
        pending_derived: &'a mut Vec<([u8; 40], usize)>,
    ) -> Result<NodeSink<'a>, SceneError> {
        buf.reserve_for_element()?;
        pending_derived.try_reserve(MAX_IDS_PER_ENTITY - 1).map_err(|_| SceneError::AllocationFailed)?;
        let start = buf.len();
        Ok(NodeSink { el, status, buf, pending_derived, start, seen_mask: 0, source_raw: None })
    }

    /// The element being projected, as the projector sees it (status `Stale` while CORE
    /// marks the element `outdated`).
    pub fn element(&self) -> &ElementView {
        self.el
    }

    /// Emits the element's own node. Fails with [`ProjError::NonFiniteOrigin`] or
    /// [`ProjError::DuplicatePrimary`].
    pub fn primary(&mut self, draw: NodeDraw) -> Result<(), ProjError> {
        if (self.seen_mask & 1) != 0 {
            return Err(ProjError::DuplicatePrimary);
        }
        let identity = Identity::Entity(self.el.entity);
        self.push(identity, NodeKind::Element(self.el.kind.clone()), self.el.data_digest, draw)?;
        self.seen_mask |= 1;
        Ok(())
    }

    /// Emits a derived node. Fails with [`ProjError::NonFiniteOrigin`] or
    /// [`ProjError::DuplicateDerived`].
    pub fn derived(&mut self, op: ViewOp, draw: NodeDraw) -> Result<(), ProjError> {
        let bit = 1u8 << op.code();
        if (self.seen_mask & bit) != 0 {
            return Err(ProjError::DuplicateDerived(op));
        }
        let identity = Identity::Derived(DerivedId { source: self.el.entity, op });
        let planned_idx = self.buf.len();
        self.push(identity, NodeKind::Derived(op), Digest::TOMBSTONE, draw)?;
        let raw = *self.source_raw.get_or_insert_with(|| self.el.data_digest.to_bytes());
        self.pending_derived.push((build_derived_msg(&raw, op), planned_idx));
        self.seen_mask |= bit;
        Ok(())
    }

    fn push(&mut self, identity: Identity, kind: NodeKind, data_digest: Digest, d: NodeDraw) -> Result<(), ProjError> {
        if !d.origin_m.iter().all(|v| v.is_finite()) {
            return Err(ProjError::NonFiniteOrigin);
        }
        // Identities are unique per element, so at most MAX_IDS_PER_ENTITY nodes arrive and
        // the reserved capacity is never exceeded; guard it anyway (fail closed).
        if self.buf.len().saturating_sub(self.start) >= MAX_IDS_PER_ENTITY {
            return Err(ProjError::TooManyNodes);
        }
        self.buf.push_planned(Planned {
            identity,
            kind,
            frame: self.el.frame,
            origin_m: d.origin_m,
            bounds_m: d.bounds_m,
            style: d.style,
            status: self.status.clone(),
            proj_error: None,
            data_digest,
        })
    }
}

/// Projects elements of one kind into scene nodes.
pub trait Projector {
    /// The element kind this projector handles.
    fn kind(&self) -> ElementKind;
    /// Emits the nodes of `el` into `out`.
    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError>;
}

/// The projectors, one per element kind.
#[derive(Default)]
pub struct ProjectorRegistry {
    by_kind: BTreeMap<ElementKind, Box<dyn Projector>>,
}

impl fmt::Debug for ProjectorRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.by_kind.keys()).finish()
    }
}

impl ProjectorRegistry {
    /// An empty registry.
    pub fn new() -> ProjectorRegistry {
        ProjectorRegistry::default()
    }

    /// Registers a projector under its kind. Fails with [`SceneError::DuplicateProjector`]
    /// or [`SceneError::TooManyKinds`].
    pub fn register(&mut self, p: Box<dyn Projector>) -> Result<(), SceneError> {
        let kind = p.kind();
        if self.by_kind.contains_key(&kind) {
            return Err(SceneError::DuplicateProjector(kind));
        }
        if self.by_kind.len() >= MAX_KINDS {
            return Err(SceneError::TooManyKinds);
        }
        self.by_kind.insert(kind, p);
        Ok(())
    }

    /// The registered kinds, ascending.
    pub fn kinds(&self) -> impl Iterator<Item = &ElementKind> {
        self.by_kind.keys()
    }
}

/// Why a projector could not project one element. The element is then drawn as an error
/// node; projection continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjError {
    /// A node origin was NaN or infinite.
    NonFiniteOrigin,
    /// The primary node was emitted twice.
    DuplicatePrimary,
    /// A derived node of this operation was emitted twice.
    DuplicateDerived(ViewOp),
    /// More nodes than one element may have (guards the per-entity bound).
    TooManyNodes,
    /// The projector's own failure.
    Failed {
        /// A short stable reason.
        reason: &'static str,
    },
}

impl ProjError {
    /// The stable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            ProjError::NonFiniteOrigin => "NonFiniteOrigin",
            ProjError::DuplicatePrimary => "DuplicatePrimary",
            ProjError::DuplicateDerived(_) => "DuplicateDerived",
            ProjError::TooManyNodes => "TooManyNodes",
            ProjError::Failed { .. } => "ProjectorFailed",
        }
    }
}

impl fmt::Display for ProjError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjError::DuplicateDerived(op) => write!(f, "{}: {}", self.code(), op.name()),
            ProjError::Failed { reason } => write!(f, "{}: {reason}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for ProjError {}

/// A non-fatal finding of a projection run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diagnostic {
    /// No projector is registered for the element's kind; it was skipped (REQ-006).
    NoProjector {
        /// The element.
        entity: EntityId,
        /// Its kind.
        kind: ElementKind,
    },
    /// The projector failed; the element is drawn as an error node.
    ProjectorFailed {
        /// The element.
        entity: EntityId,
        /// Its kind.
        kind: ElementKind,
        /// The failure.
        error: ProjError,
    },
}

impl Diagnostic {
    /// The stable diagnostic code.
    pub const fn code(&self) -> &'static str {
        match self {
            Diagnostic::NoProjector { .. } => "NoProjector",
            Diagnostic::ProjectorFailed { .. } => "ProjectorFailed",
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Diagnostic::NoProjector { entity, kind } => write!(f, "NoProjector: kind {kind} (entity {entity})"),
            Diagnostic::ProjectorFailed { entity, kind, error } => {
                write!(f, "ProjectorFailed: kind {kind} (entity {entity}): {error}")
            }
        }
    }
}

/// A fatal error: the graph is left unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneError {
    /// A kind or style token is not 1..=64 bytes of `[a-z][a-z0-9_.]*`.
    BadToken,
    /// A serialised display status does not parse.
    BadStatus,
    /// The document or dirty set has more than [`MAX_ELEMENTS`] entries.
    TooManyElements,
    /// Two elements share an entity ID.
    DuplicateEntity(EntityId),
    /// An element origin is NaN or infinite.
    NonFiniteOrigin(EntityId),
    /// An element's status is `Stale`: staleness is set by the scene from CORE's `outdated`
    /// marks (`VIZ.RENDER.SCENE.STALE`), never supplied by the document.
    StaleInDocument(EntityId),
    /// An element names a frame the frame tree does not hold.
    UnknownFrame {
        /// The element.
        entity: EntityId,
        /// Its frame.
        frame: FrameId,
    },
    /// A projector for this kind is already registered.
    DuplicateProjector(ElementKind),
    /// The registry holds [`MAX_KINDS`] projectors.
    TooManyKinds,
    /// The render-ID table refused (for example `IdSpaceExhausted`).
    Id(IdError),
    /// Memory could not be reserved.
    AllocationFailed,
}

impl SceneError {
    /// The stable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            SceneError::BadToken => "BadToken",
            SceneError::BadStatus => "BadStatus",
            SceneError::TooManyElements => "TooManyElements",
            SceneError::DuplicateEntity(_) => "DuplicateEntity",
            SceneError::NonFiniteOrigin(_) => "NonFiniteOrigin",
            SceneError::StaleInDocument(_) => "StaleInDocument",
            SceneError::UnknownFrame { .. } => "UnknownFrame",
            SceneError::DuplicateProjector(_) => "DuplicateProjector",
            SceneError::TooManyKinds => "TooManyKinds",
            SceneError::Id(e) => e.code(),
            SceneError::AllocationFailed => "AllocationFailed",
        }
    }
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SceneError::DuplicateEntity(e) | SceneError::NonFiniteOrigin(e) | SceneError::StaleInDocument(e) => {
                write!(f, "{}: {e}", self.code())
            }
            SceneError::UnknownFrame { entity, frame } => write!(f, "{}: {entity} names {frame}", self.code()),
            SceneError::DuplicateProjector(k) => write!(f, "{}: {k}", self.code()),
            SceneError::Id(e) => write!(f, "{e}"),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for SceneError {}

impl From<IdError> for SceneError {
    fn from(e: IdError) -> SceneError {
        SceneError::Id(e)
    }
}

/// The render IDs one projection run added, updated and retired, each ascending (REQ-003).
/// FRAME, LOD, SHADE and GLYPH consume it as the scene's change stream.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeBatch {
    /// Newly registered nodes.
    pub added: Vec<RenderId>,
    /// Nodes that kept their render ID but changed.
    pub updated: Vec<RenderId>,
    /// Nodes whose render ID is now a tombstone.
    pub retired: Vec<RenderId>,
}

impl ChangeBatch {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.retired.is_empty()
    }
}

/// The result of a projection run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// What changed.
    pub batch: ChangeBatch,
    /// Skipped and failed elements, in processing order.
    pub diagnostics: Vec<Diagnostic>,
}

/// The scene graph of one session: nodes ordered by render ID, the session's ID table and
/// the entities CORE currently marks `outdated` (`VIZ.RENDER.SCENE.STALE`).
#[derive(Debug, Clone, Default)]
pub struct SceneGraph {
    pub(super) ids: IdTable,
    pub(super) nodes: Vec<Vec<Option<SceneNode>>>,
    pub(super) live_count: usize,
    pub(super) stale_count: usize,
    pub(super) outdated: BTreeSet<EntityId>,
}

impl PartialEq for SceneGraph {
    fn eq(&self, other: &Self) -> bool {
        self.ids == other.ids
            && self.outdated == other.outdated
            && self.live_count == other.live_count
            && self.stale_count == other.stale_count
            && self.nodes().eq(other.nodes())
    }
}

#[inline]
fn node_index(id: RenderId) -> usize {
    usize::try_from(id.get() - 1).unwrap_or(usize::MAX)
}

#[inline]
fn slab_coords(id: RenderId) -> (usize, usize) {
    let idx = node_index(id);
    (idx >> SLAB_SHIFT, idx & SLAB_MASK)
}

#[inline]
fn slab_node_mut(slabs: &mut [Vec<Option<SceneNode>>], idx: usize) -> Option<&mut SceneNode> {
    slabs.get_mut(idx >> SLAB_SHIFT).and_then(|s| s.get_mut(idx & SLAB_MASK)).and_then(Option::as_mut)
}

/// Reserves capacity in `slabs` (plus pre-allocated `extra_slabs` for brand-new slabs) so
/// that writing any slot `< target_len` during Step 4 commit is 100% infallible without
/// mutating `slabs`'s logical content if Step 3 fails.
fn prepare_slab_growth(
    slabs: &mut Vec<Vec<Option<SceneNode>>>,
    target_len: usize,
) -> Result<Vec<Vec<Option<SceneNode>>>, SceneError> {
    if target_len == 0 {
        return Ok(Vec::new());
    }
    let needed_slabs = (target_len + SLAB_MASK) >> SLAB_SHIFT;
    if needed_slabs > slabs.len() {
        slabs.try_reserve(needed_slabs - slabs.len()).map_err(|_| SceneError::AllocationFailed)?;
    }
    // Ensure every existing slab that must reach `SLAB_LEN` (or `target_len & SLAB_MASK`) has capacity.
    for (s_idx, slab) in slabs.iter_mut().enumerate() {
        let desired = if s_idx + 1 < needed_slabs {
            SLAB_LEN
        } else {
            let rem = target_len & SLAB_MASK;
            if rem == 0 {
                SLAB_LEN
            } else {
                rem
            }
        };
        if slab.capacity() < desired {
            slab.try_reserve(desired - slab.len()).map_err(|_| SceneError::AllocationFailed)?;
        }
    }
    let mut extra = Vec::new();
    let new_count = needed_slabs.saturating_sub(slabs.len());
    if new_count > 0 {
        extra.try_reserve_exact(new_count).map_err(|_| SceneError::AllocationFailed)?;
        for s_idx in slabs.len()..needed_slabs {
            let cap = if s_idx + 1 < needed_slabs {
                SLAB_LEN
            } else {
                let rem = target_len & SLAB_MASK;
                if rem == 0 {
                    SLAB_LEN
                } else {
                    rem.clamp(MAX_IDS_PER_ENTITY, SLAB_LEN)
                }
            };
            let mut slab = Vec::new();
            slab.try_reserve_exact(cap).map_err(|_| SceneError::AllocationFailed)?;
            extra.push(slab);
        }
    }
    Ok(extra)
}

/// Ensures `slabs` has a `Option<SceneNode>` slot at `idx` (infallible after `prepare_slab_growth`).
#[inline]
fn slab_slot_mut_infallible(slabs: &mut [Vec<Option<SceneNode>>], idx: usize) -> Option<&mut Option<SceneNode>> {
    let s_idx = idx >> SLAB_SHIFT;
    let off = idx & SLAB_MASK;
    // Pad any intermediate slab that wasn't filled to SLAB_LEN yet.
    let slab = slabs.get_mut(s_idx)?;
    if slab.len() <= off {
        slab.resize_with(off + 1, || None);
    }
    slab.get_mut(off)
}

impl SceneGraph {
    /// An empty graph whose ID table may allocate up to `RenderId::MAX` IDs.
    pub fn new() -> SceneGraph {
        SceneGraph::default()
    }

    /// An empty graph whose ID table allocates at most `limit` IDs.
    pub fn with_id_limit(limit: u32) -> SceneGraph {
        SceneGraph {
            ids: IdTable::with_limit(limit),
            nodes: Vec::new(),
            live_count: 0,
            stale_count: 0,
            outdated: BTreeSet::new(),
        }
    }

    /// Full projection of `doc` into a new graph (tree order).
    pub fn project(registry: &ProjectorRegistry, doc: &Document) -> Result<(SceneGraph, Outcome), SceneError> {
        let mut g = SceneGraph::new();
        let out = g.project_into(registry, doc)?;
        Ok((g, out))
    }

    /// Projects every element of `doc` into this graph in tree order, as if all were dirty.
    /// Nodes of entities that are not in `doc` are left alone, so call it on an empty graph
    /// (or use [`SceneGraph::reproject`] with their IDs to retire them).
    pub fn project_into(&mut self, registry: &ProjectorRegistry, doc: &Document) -> Result<Outcome, SceneError> {
        if self.ids.allocated() == 0 && self.live_count == 0 {
            return self.project_into_empty(registry, doc);
        }
        let mut order: Vec<(EntityId, Option<&ElementView>)> = Vec::new();
        order.try_reserve_exact(doc.elements.len()).map_err(|_| SceneError::AllocationFailed)?;
        order.extend(doc.elements.iter().map(|e| (e.entity, Some(e))));
        self.apply(registry, &order)
    }

    /// Zero-copy fast path for projecting a [`Document`] into a fresh graph (`allocated == 0`,
    /// `live_count == 0`, preserving any pre-existing `outdated` marks). Writes [`SceneNode`]s
    /// directly into 256-node slabs (`~84 KiB < 128 KiB`), hashes deferred derived digests in
    /// parallel with O(N) sorted bulk [`IdTable`] construction, and moves slabs into `self.nodes`.
    fn project_into_empty(&mut self, registry: &ProjectorRegistry, doc: &Document) -> Result<Outcome, SceneError> {
        let n_elems = doc.elements.len();
        let has_outdated = !self.outdated.is_empty();

        // 1. Plan directly from `doc.elements` into local 256-node slabs (zero mutation to `self`).
        let mut diagnostics = Vec::new();
        let mut new_slabs: Vec<Vec<Option<SceneNode>>> = Vec::new();
        let mut identities: Vec<Identity> = Vec::new();
        identities.try_reserve(n_elems.saturating_mul(3)).map_err(|_| SceneError::AllocationFailed)?;
        let mut total_nodes = 0usize;
        let slab_cap_hint = n_elems.saturating_mul(3).clamp(MAX_IDS_PER_ENTITY, SLAB_LEN);
        let mut pending_derived: Vec<([u8; 40], usize)> = Vec::new();
        pending_derived.try_reserve(n_elems.saturating_mul(2)).map_err(|_| SceneError::AllocationFailed)?;
        let mut runs: Vec<(EntityId, usize, usize, bool)> = Vec::new();
        runs.try_reserve_exact(n_elems).map_err(|_| SceneError::AllocationFailed)?;

        let mut cached_kind: Option<&ElementKind> = None;
        let mut cached_proj: Option<&dyn Projector> = None;

        for el in &doc.elements {
            let projector = if cached_kind == Some(&el.kind) {
                cached_proj
            } else {
                let p = registry.by_kind.get(&el.kind).map(Box::as_ref);
                cached_kind = Some(&el.kind);
                cached_proj = p;
                p
            };
            let marked = has_outdated && self.outdated.contains(&el.entity);
            let start = total_nodes;
            plan_element_into(
                projector,
                el,
                marked,
                SinkBuf::Slabs {
                    slabs: &mut new_slabs,
                    identities: &mut identities,
                    count: &mut total_nodes,
                    slab_cap_hint,
                },
                &mut pending_derived,
                &mut diagnostics,
            )?;
            let count = total_nodes.saturating_sub(start);
            runs.push((el.entity, start, count, marked));
        }
        truncate_slabs(&mut new_slabs, total_nodes);
        identities.truncate(total_nodes);

        let budget = u64::from(self.ids.limit());
        if u64::try_from(total_nodes).unwrap_or(u64::MAX) > budget {
            return Err(SceneError::Id(IdError::IdSpaceExhausted));
        }

        let mut batch = ChangeBatch::default();
        batch.added.try_reserve_exact(total_nodes).map_err(|_| SceneError::AllocationFailed)?;

        // 2. Overlap 4-wide derived-digest hashing with O(N) sorted bulk IdTable registration
        //    (identical D0 results regardless of thread availability).
        let mut raw_derived: Vec<[u8; 32]> = Vec::new();
        raw_derived.try_reserve_exact(pending_derived.len()).map_err(|_| SceneError::AllocationFailed)?;
        raw_derived.resize(pending_derived.len(), [0u8; 32]);

        let sorted_entities = doc
            .index
            .iter()
            .filter_map(|(&entity, &pos)| runs.get(pos).map(|&(_, start, count, _)| (entity, start, count)));

        #[cfg(not(target_arch = "wasm32"))]
        let id_res: Result<(), IdError> = if pending_derived.len() >= 512 {
            // Balance work across 2 cores: main thread handles ~40% of hashes + bulk IdTable;
            // scoped worker handles the remaining ~60% of hashes concurrently.
            let mid = (pending_derived.len() * 2) / 5;
            let (p_lo, p_hi) = pending_derived.split_at(mid);
            let (r_lo, r_hi) = raw_derived.split_at_mut(mid);
            let (res, worker_ok) = std::thread::scope(|s| {
                let worker = std::thread::Builder::new().spawn_scoped(s, || {
                    hash_derived_slice(p_hi, r_hi);
                });
                hash_derived_slice(p_lo, r_lo);
                let res = self.ids.register_fresh_sorted_bulk(&identities, n_elems, sorted_entities, &mut batch.added);
                let ok = match worker {
                    Ok(handle) => handle.join().is_ok(),
                    Err(_) => false,
                };
                (res, ok)
            });
            if !worker_ok {
                hash_derived_slice(p_hi, r_hi);
            }
            res
        } else {
            hash_derived_slice(&pending_derived, &mut raw_derived);
            self.ids.register_fresh_sorted_bulk(&identities, n_elems, sorted_entities, &mut batch.added)
        };

        #[cfg(target_arch = "wasm32")]
        let id_res: Result<(), IdError> = {
            hash_derived_slice(&pending_derived, &mut raw_derived);
            self.ids.register_fresh_sorted_bulk(&identities, n_elems, sorted_entities, &mut batch.added)
        };

        id_res.map_err(SceneError::Id)?;

        // Write resolved derived digests into slabs.
        for (digest_bytes, &(_, idx)) in raw_derived.iter().zip(pending_derived.iter()) {
            if let Some(node) = slab_node_mut(&mut new_slabs, idx) {
                node.data_digest = Digest::from_bytes(*digest_bytes);
            }
        }

        // 3. Apply stale transition only if any pre-existing `outdated` marks exist.
        let mut added_stale = 0usize;
        if has_outdated {
            for &(_, start, count, marked) in &runs {
                if marked {
                    for idx in start..start + count {
                        if let Some(node) = slab_node_mut(&mut new_slabs, idx) {
                            node.status = next_status(&node.status, node.data_digest, None, true);
                            if node.status.is_stale() {
                                added_stale += 1;
                            }
                        }
                    }
                }
            }
        }

        // 4. Commit: O(1) pointer move (`new_slabs` already has exact monotonic RenderIds `1..=total_nodes`).
        self.nodes = new_slabs;
        self.live_count = total_nodes;
        self.stale_count = added_stale;
        Ok(Outcome { batch, diagnostics })
    }

    /// Re-projects the elements of a dirty set (`CORE.DEP.PROP`) against the new document
    /// state; every other node stays byte-identical (REQ-002). Duplicate entries count
    /// once; entities neither in the document nor in the graph are ignored.
    pub fn reproject(
        &mut self,
        registry: &ProjectorRegistry,
        doc: &Document,
        dirty: &[EntityId],
    ) -> Result<Outcome, SceneError> {
        if dirty.len() > MAX_ELEMENTS {
            return Err(SceneError::TooManyElements);
        }
        let mut unique: Vec<EntityId> = Vec::new();
        unique.try_reserve_exact(dirty.len()).map_err(|_| SceneError::AllocationFailed)?;
        unique.extend_from_slice(dirty);
        unique.sort_unstable();
        unique.dedup();
        let mut present: Vec<(usize, EntityId)> = Vec::new();
        let mut gone: Vec<EntityId> = Vec::new();
        present.try_reserve_exact(unique.len()).map_err(|_| SceneError::AllocationFailed)?;
        for e in unique {
            match doc.index.get(&e) {
                Some(&pos) => present.push((pos, e)),
                None if !self.ids.render_ids(e).is_empty() => {
                    gone.try_reserve(1).map_err(|_| SceneError::AllocationFailed)?;
                    gone.push(e);
                }
                None => {}
            }
        }
        present.sort_unstable();
        let mut order: Vec<(EntityId, Option<&ElementView>)> = Vec::new();
        order.try_reserve_exact(present.len() + gone.len()).map_err(|_| SceneError::AllocationFailed)?;
        order.extend(present.iter().map(|&(pos, e)| (e, doc.elements.get(pos))));
        order.extend(gone.iter().map(|&e| (e, None)));
        self.apply(registry, &order)
    }

    /// Plans every listed element, then applies the plan.
    fn apply(
        &mut self,
        registry: &ProjectorRegistry,
        order: &[(EntityId, Option<&ElementView>)],
    ) -> Result<Outcome, SceneError> {
        let has_outdated = !self.outdated.is_empty();

        // 1. Plan into a single flat buffer (no mutation).
        let mut diagnostics = Vec::new();
        let mut planned: Vec<Planned> = Vec::new();
        planned.try_reserve(order.len()).map_err(|_| SceneError::AllocationFailed)?;
        let mut pending_derived: Vec<([u8; 40], usize)> = Vec::new();
        let mut runs: Vec<(EntityId, usize, bool)> = Vec::new();
        runs.try_reserve_exact(order.len()).map_err(|_| SceneError::AllocationFailed)?;

        let mut cached_kind: Option<&ElementKind> = None;
        let mut cached_proj: Option<&dyn Projector> = None;

        for &(entity, el) in order {
            let marked = has_outdated && self.outdated.contains(&entity);
            let start = planned.len();
            if let Some(el) = el {
                let projector = if cached_kind == Some(&el.kind) {
                    cached_proj
                } else {
                    let p = registry.by_kind.get(&el.kind).map(Box::as_ref);
                    cached_kind = Some(&el.kind);
                    cached_proj = p;
                    p
                };
                plan_element_into(
                    projector,
                    el,
                    marked,
                    SinkBuf::Planned(&mut planned),
                    &mut pending_derived,
                    &mut diagnostics,
                )?;
            }
            runs.push((entity, planned.len().saturating_sub(start), marked));
            if pending_derived.len() >= DERIVED_BATCH_CHUNK {
                resolve_pending_derived_planned(&mut planned, &pending_derived);
                pending_derived.clear();
            }
        }

        // 1b. Flush remaining deferred derived digests before `next_status` and `same_as`.
        if !pending_derived.is_empty() {
            resolve_pending_derived_planned(&mut planned, &pending_derived);
        }

        // 2. Classify against the current graph (zero per-entity `old: Vec`, zero `render_id_of` B-tree lookups).
        let mut batch = ChangeBatch::default();
        let mut to_add: Vec<Planned> = Vec::new();
        let mut to_update: Vec<(RenderId, Planned)> = Vec::new();
        let mut plan_iter = planned.into_iter();

        for (entity, count, marked) in runs {
            let old_rids = self.ids.render_ids(entity);
            let mut kept_mask: u8 = 0;

            for _ in 0..count {
                let Some(mut p) = plan_iter.next() else {
                    break;
                };
                let matched = old_rids
                    .iter()
                    .enumerate()
                    .find(|&(_, &rid)| self.ids.live_identity(rid) == Some(p.identity))
                    .map(|(j, &rid)| (j, rid));

                match matched {
                    Some((j, rid)) => {
                        if j < 8 {
                            kept_mask |= 1u8 << j;
                        }
                        let current = self.get(rid);
                        // VIZ.RENDER.SCENE.STALE REQ-002: a node of an element still marked outdated
                        // stays (or becomes) stale; otherwise it shows the delivered kernel status.
                        p.status = next_status(&p.status, p.data_digest, current, marked);
                        if !current.is_some_and(|n| n.same_as(&p)) {
                            to_update.try_reserve(1).map_err(|_| SceneError::AllocationFailed)?;
                            to_update.push((rid, p));
                        }
                    }
                    None => {
                        p.status = next_status(&p.status, p.data_digest, None, marked);
                        to_add.try_reserve(1).map_err(|_| SceneError::AllocationFailed)?;
                        to_add.push(p);
                    }
                }
            }

            for (j, &rid) in old_rids.iter().enumerate() {
                let kept = j < 8 && (kept_mask & (1u8 << j)) != 0;
                if !kept {
                    batch.retired.try_reserve(1).map_err(|_| SceneError::AllocationFailed)?;
                    batch.retired.push(rid);
                }
            }
        }

        let budget = u64::from(self.ids.limit()).saturating_sub(u64::from(self.ids.allocated()));
        if u64::try_from(to_add.len()).unwrap_or(u64::MAX) > budget {
            return Err(SceneError::Id(IdError::IdSpaceExhausted));
        }
        let target_nodes_len = usize::try_from(self.ids.allocated())
            .ok()
            .and_then(|a| a.checked_add(to_add.len()))
            .ok_or(SceneError::AllocationFailed)?;
        batch.added.try_reserve_exact(to_add.len()).map_err(|_| SceneError::AllocationFailed)?;
        batch.updated.try_reserve_exact(to_update.len()).map_err(|_| SceneError::AllocationFailed)?;
        self.ids.reserve_additional(to_add.len()).map_err(SceneError::Id)?;
        let extra_slabs = prepare_slab_growth(&mut self.nodes, target_nodes_len)?;

        // 3. Register new identities first; on failure undo them so no node changes.
        for p in &to_add {
            match self.ids.register(Some(p.identity)) {
                Ok(rid) => batch.added.push(rid),
                Err(e) => {
                    for &rid in &batch.added {
                        // Just registered and live, so retiring cannot fail.
                        let _ = self.ids.retire(rid);
                    }
                    return Err(SceneError::Id(e));
                }
            }
        }

        // 4. Commit: nothing below can fail.
        self.nodes.extend(extra_slabs);
        for &rid in &batch.retired {
            let _ = self.ids.retire(rid);
            let (slab_i, off) = slab_coords(rid);
            if let Some(slot) = self.nodes.get_mut(slab_i).and_then(|s| s.get_mut(off)) {
                if let Some(old) = slot.take() {
                    self.live_count = self.live_count.saturating_sub(1);
                    if old.status.is_stale() {
                        self.stale_count = self.stale_count.saturating_sub(1);
                    }
                }
            }
        }
        for (p, &rid) in to_add.into_iter().zip(batch.added.iter()) {
            let idx = node_index(rid);
            let node = p.into_node(rid);
            let now_stale = node.status.is_stale();
            if let Some(slot) = slab_slot_mut_infallible(&mut self.nodes, idx) {
                match slot.replace(node) {
                    Some(prev) => {
                        if prev.status.is_stale() {
                            self.stale_count = self.stale_count.saturating_sub(1);
                        }
                    }
                    None => self.live_count += 1,
                }
                if now_stale {
                    self.stale_count += 1;
                }
            }
        }
        for (rid, p) in to_update {
            batch.updated.push(rid);
            let idx = node_index(rid);
            let node = p.into_node(rid);
            let now_stale = node.status.is_stale();
            if let Some(slot) = slab_slot_mut_infallible(&mut self.nodes, idx) {
                let was_stale = match slot.replace(node) {
                    Some(prev) => prev.status.is_stale(),
                    None => {
                        self.live_count += 1;
                        false
                    }
                };
                match (was_stale, now_stale) {
                    (false, true) => self.stale_count += 1,
                    (true, false) => self.stale_count = self.stale_count.saturating_sub(1),
                    _ => {}
                }
            }
        }
        batch.added.sort_unstable();
        batch.updated.sort_unstable();
        batch.retired.sort_unstable();
        Ok(Outcome { batch, diagnostics })
    }

    /// The node with this render ID.
    pub fn get(&self, id: RenderId) -> Option<&SceneNode> {
        let (slab_i, off) = slab_coords(id);
        self.nodes.get(slab_i).and_then(|s| s.get(off)).and_then(Option::as_ref)
    }

    /// Mutable access to a live node by render ID (internal to `scene::stale`).
    pub(super) fn get_mut_node(&mut self, id: RenderId) -> Option<&mut SceneNode> {
        let (slab_i, off) = slab_coords(id);
        self.nodes.get_mut(slab_i).and_then(|s| s.get_mut(off)).and_then(Option::as_mut)
    }

    /// The nodes, ascending by render ID.
    pub fn nodes(&self) -> impl Iterator<Item = &SceneNode> {
        self.nodes.iter().flat_map(|slab| slab.iter()).filter_map(Option::as_ref)
    }

    /// Number of nodes.
    pub fn len(&self) -> usize {
        self.live_count
    }

    /// Whether the graph has no node.
    pub fn is_empty(&self) -> bool {
        self.live_count == 0
    }

    /// The session's render-ID table (both lookups, for VIZ.PICK).
    pub fn ids(&self) -> &IdTable {
        &self.ids
    }

    /// The live render IDs bound to an entity or derived from it, ascending.
    pub fn render_ids(&self, entity: EntityId) -> &[RenderId] {
        self.ids.render_ids(entity)
    }

    /// The serialised node list (module docs), one line per node.
    pub fn serialise(&self) -> Result<String, SceneError> {
        let mut out = String::new();
        if self.live_count > 0 {
            let est = self.live_count.saturating_mul(368);
            out.try_reserve(est).map_err(|_| SceneError::AllocationFailed)?;
        }
        let mut buf = [0u8; MAX_NODE_LINE_BYTES];
        for slab in &self.nodes {
            for node in slab.iter().flatten() {
                let len = encode_node_line(node, &mut buf);
                if let Some(nl) = buf.get_mut(len) {
                    *nl = b'\n';
                }
                let text = std::str::from_utf8(buf.get(..len + 1).unwrap_or(&[])).unwrap_or_default();
                out.try_reserve(text.len()).map_err(|_| SceneError::AllocationFailed)?;
                out.push_str(text);
            }
        }
        Ok(out)
    }

    /// The SHA-256 digest of [`SceneGraph::serialise`], computed without building the full text.
    ///
    /// On native targets (`not(wasm32)`), streams encoded chunks into hardware-accelerated FIPS
    /// 180-4 SHA-256 (`ring::digest::SHA256`: AVX2/BMI2/SHA-NI/ARMv8-SHA2), overlapping line
    /// encoding on a scoped producer thread with SHA-256 compression on the calling thread for
    /// large graphs (`live_count >= 512`). Produces the exact bit-identical SHA-256 of
    /// [`SceneGraph::serialise`] on every platform.
    pub fn digest(&self) -> Result<Digest, SceneError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.live_count >= 512 {
                if let Some(d) = self.digest_ring_pipelined()? {
                    return Ok(d);
                }
            }
            Ok(self.digest_ring_serial())
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(self.digest_fast_sha256())
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn digest_ring_serial(&self) -> Digest {
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let mut chunk = [0u8; 32 * 1024];
        let mut used = 0usize;
        for slab in &self.nodes {
            for node in slab.iter().flatten() {
                if used > chunk.len() - MAX_NODE_LINE_BYTES {
                    ctx.update(&chunk[..used]);
                    used = 0;
                }
                if let Some(dst) = chunk.get_mut(used..) {
                    let len = encode_node_line(node, dst);
                    if let Some(nl) = dst.get_mut(len) {
                        *nl = b'\n';
                    }
                    used += len + 1;
                }
            }
        }
        if used > 0 {
            ctx.update(&chunk[..used]);
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(ctx.finish().as_ref());
        Digest::from_bytes(out)
    }

    /// 2-thread pipelined `encode_node_line` -> `ring::digest::SHA256` over 3 recycled 64 KiB
    /// buffers. Returns `Ok(None)` if thread creation fails so the caller falls back cleanly to
    /// [`Self::digest_ring_serial`].
    #[cfg(not(target_arch = "wasm32"))]
    fn digest_ring_pipelined(&self) -> Result<Option<Digest>, SceneError> {
        // 64 KiB stays below glibc's 128 KiB M_MMAP_THRESHOLD (avoiding per-call mmap/munmap
        // page faults) while keeping channel synchronization to ~32 handoffs per 2 MiB graph.
        const CHUNK_CAP: usize = 64 * 1024;
        const POOL: usize = 3;
        let (tx_full, rx_full) = std::sync::mpsc::sync_channel::<(Vec<u8>, usize)>(POOL);
        let (tx_empty, rx_empty) = std::sync::mpsc::sync_channel::<Vec<u8>>(POOL);
        for _ in 0..POOL {
            let mut v = Vec::new();
            v.try_reserve_exact(CHUNK_CAP).map_err(|_| SceneError::AllocationFailed)?;
            v.resize(CHUNK_CAP, 0u8);
            if tx_empty.send(v).is_err() {
                return Ok(None);
            }
        }
        let nodes = &self.nodes;
        std::thread::scope(|s| {
            let producer = std::thread::Builder::new().spawn_scoped(s, move || {
                let Ok(mut buf) = rx_empty.recv() else { return };
                let mut used = 0usize;
                for slab in nodes {
                    for node in slab.iter().flatten() {
                        if used > CHUNK_CAP - MAX_NODE_LINE_BYTES {
                            if tx_full.send((buf, used)).is_err() {
                                return;
                            }
                            let Ok(next) = rx_empty.recv() else { return };
                            buf = next;
                            used = 0;
                        }
                        if let Some(dst) = buf.get_mut(used..) {
                            let len = encode_node_line(node, dst);
                            if let Some(nl) = dst.get_mut(len) {
                                *nl = b'\n';
                            }
                            used += len + 1;
                        }
                    }
                }
                if used > 0 {
                    let _ = tx_full.send((buf, used));
                }
            });
            let Ok(handle) = producer else {
                return Ok(None);
            };
            let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
            while let Ok((buf, used)) = rx_full.recv() {
                if let Some(slice) = buf.get(..used) {
                    ctx.update(slice);
                }
                let _ = tx_empty.send(buf);
            }
            drop(tx_empty);
            if handle.join().is_err() {
                return Ok(None);
            }
            let mut out = [0u8; 32];
            out.copy_from_slice(ctx.finish().as_ref());
            Ok(Some(Digest::from_bytes(out)))
        })
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn digest_fast_sha256(&self) -> Digest {
        let mut h = FastSha256::new();
        let mut chunk = [0u8; 8192];
        let mut used = 0usize;
        for slab in &self.nodes {
            for node in slab.iter().flatten() {
                if used > chunk.len() - MAX_NODE_LINE_BYTES {
                    let full = used & !255;
                    if full > 0 {
                        h.update(&chunk[..full]);
                        chunk.copy_within(full..used, 0);
                        used -= full;
                    }
                }
                if let Some(dst) = chunk.get_mut(used..) {
                    let len = encode_node_line(node, dst);
                    if let Some(nl) = dst.get_mut(len) {
                        *nl = b'\n';
                    }
                    used += len + 1;
                }
            }
        }
        if used > 0 {
            h.update(&chunk[..used]);
        }
        Digest::from_bytes(h.finish())
    }
}

/// Chunk size `> 64` skips `fid_canon::digest_batch`'s LPT length-sort (all derived messages
/// are identical 40-byte single-block inputs) while staying small on the stack (`10 KiB`).
const DERIVED_BATCH_CHUNK: usize = 256;

/// Hashes a slice of deferred 40-byte derived messages 4-wide into `out` (1:1 aligned).
fn hash_derived_slice(pending: &[([u8; 40], usize)], out: &mut [[u8; 32]]) {
    if pending.is_empty() {
        return;
    }
    let mut refs: [&[u8]; DERIVED_BATCH_CHUNK] = [&[]; DERIVED_BATCH_CHUNK];
    for (chunk, dst) in pending.chunks(DERIVED_BATCH_CHUNK).zip(out.chunks_mut(DERIVED_BATCH_CHUNK)) {
        let n = chunk.len();
        for (slot, (msg, _)) in refs.iter_mut().zip(chunk.iter()) {
            *slot = msg.as_slice();
        }
        fid_canon::digest_batch(&refs[..n], dst);
    }
}

/// Resolves deferred derived digests 4-wide into `planned`.
fn resolve_pending_derived_planned(planned: &mut [Planned], pending_derived: &[([u8; 40], usize)]) {
    if pending_derived.is_empty() {
        return;
    }
    let mut refs: [&[u8]; DERIVED_BATCH_CHUNK] = [&[]; DERIVED_BATCH_CHUNK];
    let mut raw = [[0u8; 32]; DERIVED_BATCH_CHUNK];
    for chunk in pending_derived.chunks(DERIVED_BATCH_CHUNK) {
        let n = chunk.len();
        for (slot, (msg, _)) in refs.iter_mut().zip(chunk.iter()) {
            *slot = msg.as_slice();
        }
        fid_canon::digest_batch(&refs[..n], &mut raw[..n]);
        for (digest_bytes, &(_, idx)) in raw[..n].iter().zip(chunk.iter()) {
            if let Some(p) = planned.get_mut(idx) {
                p.data_digest = Digest::from_bytes(*digest_bytes);
            }
        }
    }
}

/// Runs the projector of one element into `buf` / `pending_derived`; a missing projector or a
/// failure becomes a diagnostic. While the element is marked `outdated` (`marked`), the
/// projector sees a view whose status is `Stale` (`VIZ.RENDER.SCENE.STALE`), so it cannot style
/// from the hidden kernel outcome; the planned nodes still carry the element's kernel status,
/// which the stale rule then hides.
fn plan_element_into(
    projector: Option<&dyn Projector>,
    el: &ElementView,
    marked: bool,
    buf: SinkBuf<'_>,
    pending_derived: &mut Vec<([u8; 40], usize)>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), SceneError> {
    let Some(projector) = projector else {
        diagnostics.try_reserve(1).map_err(|_| SceneError::AllocationFailed)?;
        diagnostics.push(Diagnostic::NoProjector { entity: el.entity, kind: el.kind.clone() });
        return Ok(());
    };
    let stale_view;
    let view = if marked {
        let mut v = el.clone();
        v.status = DisplayStatus::Stale { since_digest: el.data_digest, evidence: Evidence::of(&el.status) };
        stale_view = v;
        &stale_view
    } else {
        el
    };
    let start = buf.len();
    let derived_start = pending_derived.len();
    let mut sink = NodeSink::new(view, &el.status, buf, pending_derived)?;
    match projector.project(view, &mut sink) {
        Ok(()) => Ok(()),
        Err(error) => {
            let NodeSink { mut buf, pending_derived, .. } = sink;
            buf.truncate(start);
            pending_derived.truncate(derived_start);
            diagnostics.try_reserve(1).map_err(|_| SceneError::AllocationFailed)?;
            diagnostics.push(Diagnostic::ProjectorFailed { entity: el.entity, kind: el.kind.clone(), error });
            buf.reserve_for_element()?;
            buf.push_planned(Planned {
                identity: Identity::Entity(el.entity),
                kind: NodeKind::Element(el.kind.clone()),
                frame: el.frame,
                origin_m: el.origin_m,
                bounds_m: el.bounds_m,
                style: StyleToken::error(),
                status: el.status.clone(),
                proj_error: Some(error),
                data_digest: el.data_digest,
            })
            .map_err(|_| SceneError::Id(IdError::IdSpaceExhausted))?;
            Ok(())
        }
    }
}

// ============================================================================
// Pure-Rust Safe Streaming FIPS 180-4 SHA-256 (wasm32 fallback + test oracle)
// ============================================================================

#[cfg(any(target_arch = "wasm32", test))]
use fast_sha::FastSha256;

#[cfg(any(target_arch = "wasm32", test))]
mod fast_sha {
    const SHA256_IV: [u32; 8] =
        [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19];

    const SHA256_K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    #[derive(Clone, Copy)]
    #[repr(align(16))]
    struct W4([u32; 4]);

    /// Computes the `W + K` message schedules of 4 consecutive 64-byte SHA-256 blocks in parallel
    /// using 4-wide auto-vectorizable SSE2/NEON arithmetic (`#![forbid(unsafe_code)]`).
    #[inline(never)]
    fn schedule_4_blocks(blocks: &[u8; 256], wk: &mut [W4; 64]) {
        let mut w = [W4([0; 4]); 16];
        for r in 0..16 {
            let o = r * 4;
            let v = [
                u32::from_be_bytes([blocks[o], blocks[o + 1], blocks[o + 2], blocks[o + 3]]),
                u32::from_be_bytes([blocks[64 + o], blocks[64 + o + 1], blocks[64 + o + 2], blocks[64 + o + 3]]),
                u32::from_be_bytes([blocks[128 + o], blocks[128 + o + 1], blocks[128 + o + 2], blocks[128 + o + 3]]),
                u32::from_be_bytes([blocks[192 + o], blocks[192 + o + 1], blocks[192 + o + 2], blocks[192 + o + 3]]),
            ];
            w[r] = W4(v);
            let kr = SHA256_K[r];
            wk[r] = W4([v[0].wrapping_add(kr), v[1].wrapping_add(kr), v[2].wrapping_add(kr), v[3].wrapping_add(kr)]);
        }
        for r in 16..64 {
            let idx = r & 15;
            let w0 = w[idx].0;
            let w1 = w[(idx + 1) & 15].0;
            let w9 = w[(idx + 9) & 15].0;
            let w14 = w[(idx + 14) & 15].0;
            let kr = SHA256_K[r];
            let mut nv = [0u32; 4];
            let mut nvk = [0u32; 4];
            for i in 0..4 {
                let x0 = w1[i];
                let s0 = ((x0 >> 7) ^ (x0 >> 18) ^ (x0 >> 3)) ^ ((x0 << 25) ^ (x0 << 14));
                let x1 = w14[i];
                let s1 = ((x1 >> 17) ^ (x1 >> 19) ^ (x1 >> 10)) ^ ((x1 << 15) ^ (x1 << 13));
                let val = w0[i].wrapping_add(s0).wrapping_add(w9[i]).wrapping_add(s1);
                nv[i] = val;
                nvk[i] = val.wrapping_add(kr);
            }
            w[idx] = W4(nv);
            wk[r] = W4(nvk);
        }
    }

    /// Executes 64 SHA-256 compression rounds for one pre-scheduled lane (`0..4`) with zero GPR spills.
    #[inline(never)]
    fn rounds_lane(s: &mut [u32; 8], wk: &[W4; 64], lane: usize) {
        let l = lane & 3;
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *s;
        macro_rules! rnd {
            ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $wk:expr) => {{
                let hw = $h.wrapping_add($wk);
                let ch = $g ^ ($e & ($f ^ $g));
                let sig1 = $e.rotate_right(6) ^ $e.rotate_right(11) ^ $e.rotate_right(25);
                let maj = ($a & $b) ^ ($c & ($a ^ $b));
                let sig0 = $a.rotate_right(2) ^ $a.rotate_right(13) ^ $a.rotate_right(22);
                let t1 = hw.wrapping_add(ch).wrapping_add(sig1);
                let t2 = sig0.wrapping_add(maj);
                $d = $d.wrapping_add(t1);
                $h = t1.wrapping_add(t2);
            }};
        }
        for chunk in wk.chunks_exact(8) {
            rnd!(a, b, c, d, e, f, g, h, chunk[0].0[l]);
            rnd!(h, a, b, c, d, e, f, g, chunk[1].0[l]);
            rnd!(g, h, a, b, c, d, e, f, chunk[2].0[l]);
            rnd!(f, g, h, a, b, c, d, e, chunk[3].0[l]);
            rnd!(e, f, g, h, a, b, c, d, chunk[4].0[l]);
            rnd!(d, e, f, g, h, a, b, c, chunk[5].0[l]);
            rnd!(c, d, e, f, g, h, a, b, chunk[6].0[l]);
            rnd!(b, c, d, e, f, g, h, a, chunk[7].0[l]);
        }
        s[0] = s[0].wrapping_add(a);
        s[1] = s[1].wrapping_add(b);
        s[2] = s[2].wrapping_add(c);
        s[3] = s[3].wrapping_add(d);
        s[4] = s[4].wrapping_add(e);
        s[5] = s[5].wrapping_add(f);
        s[6] = s[6].wrapping_add(g);
        s[7] = s[7].wrapping_add(h);
    }

    /// Scalar 1-block compression for tail blocks (`0..3` blocks at the end of a stream).
    fn compress_1_block(s: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 16];
        let mut wk = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            let v = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            w[i] = v;
            wk[i] = v.wrapping_add(SHA256_K[i]);
        }
        for r in 16..64 {
            let idx = r & 15;
            let w15 = w[(idx + 1) & 15];
            let w2 = w[(idx + 14) & 15];
            let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
            let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
            let v = w[idx].wrapping_add(s0).wrapping_add(w[(idx + 9) & 15]).wrapping_add(s1);
            w[idx] = v;
            wk[r] = v.wrapping_add(SHA256_K[r]);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *s;
        macro_rules! rnd {
            ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $wk:expr) => {{
                let hw = $h.wrapping_add($wk);
                let ch = $g ^ ($e & ($f ^ $g));
                let sig1 = $e.rotate_right(6) ^ $e.rotate_right(11) ^ $e.rotate_right(25);
                let maj = ($a & $b) ^ ($c & ($a ^ $b));
                let sig0 = $a.rotate_right(2) ^ $a.rotate_right(13) ^ $a.rotate_right(22);
                let t1 = hw.wrapping_add(ch).wrapping_add(sig1);
                let t2 = sig0.wrapping_add(maj);
                $d = $d.wrapping_add(t1);
                $h = t1.wrapping_add(t2);
            }};
        }
        for chunk in wk.chunks_exact(8) {
            rnd!(a, b, c, d, e, f, g, h, chunk[0]);
            rnd!(h, a, b, c, d, e, f, g, chunk[1]);
            rnd!(g, h, a, b, c, d, e, f, chunk[2]);
            rnd!(f, g, h, a, b, c, d, e, chunk[3]);
            rnd!(e, f, g, h, a, b, c, d, chunk[4]);
            rnd!(d, e, f, g, h, a, b, c, chunk[5]);
            rnd!(c, d, e, f, g, h, a, b, chunk[6]);
            rnd!(b, c, d, e, f, g, h, a, chunk[7]);
        }
        s[0] = s[0].wrapping_add(a);
        s[1] = s[1].wrapping_add(b);
        s[2] = s[2].wrapping_add(c);
        s[3] = s[3].wrapping_add(d);
        s[4] = s[4].wrapping_add(e);
        s[5] = s[5].wrapping_add(f);
        s[6] = s[6].wrapping_add(g);
        s[7] = s[7].wrapping_add(h);
    }

    pub(super) struct FastSha256 {
        state: [u32; 8],
        buf: [u8; 256],
        buf_len: usize,
        total_bytes: u64,
        wk: [W4; 64],
    }

    impl FastSha256 {
        pub(super) fn new() -> Self {
            Self { state: SHA256_IV, buf: [0u8; 256], buf_len: 0, total_bytes: 0, wk: [W4([0; 4]); 64] }
        }

        #[inline]
        fn compress_4(&mut self, blocks: &[u8; 256]) {
            schedule_4_blocks(blocks, &mut self.wk);
            rounds_lane(&mut self.state, &self.wk, 0);
            rounds_lane(&mut self.state, &self.wk, 1);
            rounds_lane(&mut self.state, &self.wk, 2);
            rounds_lane(&mut self.state, &self.wk, 3);
        }

        pub(super) fn update(&mut self, mut data: &[u8]) {
            self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
            if self.buf_len > 0 {
                let need = 256 - self.buf_len;
                if data.len() < need {
                    let end = self.buf_len + data.len();
                    if let Some(dst) = self.buf.get_mut(self.buf_len..end) {
                        dst.copy_from_slice(data);
                    }
                    self.buf_len = end;
                    return;
                }
                if let (Some(dst), Some(src)) = (self.buf.get_mut(self.buf_len..256), data.get(..need)) {
                    dst.copy_from_slice(src);
                }
                let block = self.buf;
                self.compress_4(&block);
                self.buf_len = 0;
                data = data.get(need..).unwrap_or(&[]);
            }
            let mut chunks = data.chunks_exact(256);
            for chunk in &mut chunks {
                if let Ok(blocks) = <&[u8; 256]>::try_from(chunk) {
                    self.compress_4(blocks);
                }
            }
            let rem = chunks.remainder();
            if !rem.is_empty() {
                if let Some(dst) = self.buf.get_mut(..rem.len()) {
                    dst.copy_from_slice(rem);
                }
                self.buf_len = rem.len();
            }
        }

        pub(super) fn finish(mut self) -> [u8; 32] {
            let full64 = self.buf_len & !63;
            let mut off = 0usize;
            while off < full64 {
                if let Some(slice) = self.buf.get(off..off + 64) {
                    if let Ok(block) = <&[u8; 64]>::try_from(slice) {
                        compress_1_block(&mut self.state, block);
                    }
                }
                off += 64;
            }
            let rem_len = self.buf_len - full64;
            let mut pad = [0u8; 128];
            if let (Some(dst), Some(src)) = (pad.get_mut(..rem_len), self.buf.get(full64..self.buf_len)) {
                dst.copy_from_slice(src);
            }
            if let Some(slot) = pad.get_mut(rem_len) {
                *slot = 0x80;
            }
            let bit_len = self.total_bytes.wrapping_mul(8).to_be_bytes();
            if rem_len <= 55 {
                pad[56..64].copy_from_slice(&bit_len);
                if let Ok(b0) = <&[u8; 64]>::try_from(&pad[0..64]) {
                    compress_1_block(&mut self.state, b0);
                }
            } else {
                pad[120..128].copy_from_slice(&bit_len);
                if let Ok(b0) = <&[u8; 64]>::try_from(&pad[0..64]) {
                    compress_1_block(&mut self.state, b0);
                }
                if let Ok(b1) = <&[u8; 64]>::try_from(&pad[64..128]) {
                    compress_1_block(&mut self.state, b1);
                }
            }
            let mut out = [0u8; 32];
            for (i, chunk) in out.chunks_exact_mut(4).enumerate() {
                chunk.copy_from_slice(&self.state[i].to_be_bytes());
            }
            out
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_kdec::NotDecidableReason;
    use std::fmt::Write as _;

    #[test]
    fn tokens() {
        assert!(is_token("geom.point_set"));
        assert!(is_token("a"));
        assert!(!is_token(""));
        assert!(!is_token("Mesh"));
        assert!(!is_token("1mesh"));
        assert!(!is_token("mesh label"));
        assert!(is_token(&"a".repeat(MAX_TOKEN_BYTES)));
        assert!(!is_token(&"a".repeat(MAX_TOKEN_BYTES + 1)));
    }

    #[test]
    fn status_text_is_strict() {
        for bad in [
            "",
            "none",
            "kernel:CONFORMS",
            "kernel:CONFORMS:---x",
            "kernel:CONFORMS:dcu",
            "kernel:conforms:---",
            "kernel:NOT_DECIDABLE:---",
            "kernel:NOT_DECIDABLE(nope):---",
            "kernel:INDETERMINATE(u_missing):---",
            "error:",
            "error:Bad",
            "Not_evaluated",
        ] {
            assert_eq!(DisplayStatus::parse(bad), Err(SceneError::BadStatus), "{bad}");
        }
        assert_eq!(DisplayStatus::parse(&"x".repeat(MAX_STATUS_BYTES + 1)), Err(SceneError::BadStatus));
    }

    /// Independent legacy `std::fmt` serializer matching the pinned wire grammar verbatim.
    fn legacy_format_node_line(node: &SceneNode) -> String {
        let mut out = String::new();
        write!(out, "{} ", node.id).unwrap();
        match node.identity {
            Identity::Entity(e) => write!(out, "e:{e}").unwrap(),
            Identity::Derived(d) => write!(out, "d:{}:{}", d.source, d.op.name()).unwrap(),
        }
        write!(out, " {} {}", node.kind, node.frame).unwrap();
        for v in node.origin_m.iter().chain(node.bounds_m.min().iter()).chain(node.bounds_m.max().iter()) {
            write!(out, " {:016x}", v.to_bits()).unwrap();
        }
        write!(out, " {} {} ", node.style, node.status).unwrap();
        match node.proj_error {
            Some(e) => out.push_str(e.code()),
            None => out.push('-'),
        }
        writeln!(out, " {}", node.data_digest.as_str()).unwrap();
        out
    }

    #[test]
    fn fast_line_writer_matches_display_across_all_variants_and_extremes() {
        let max_tok = "a".repeat(MAX_TOKEN_BYTES);
        let tok22 = "b".repeat(INLINE_TOKEN_CAP);
        let tok23 = "c".repeat(INLINE_TOKEN_CAP + 1);
        let asym_uuid = EntityId::from_bytes([
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
        ]);
        let asym_frame = FrameId::from_bytes([
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        ]);
        let rids = [
            RenderId::new(1).unwrap(),
            RenderId::new(9).unwrap(),
            RenderId::new(10).unwrap(),
            RenderId::new(999_999).unwrap(),
            RenderId::new(RenderId::MAX).unwrap(),
        ];
        let mut identities =
            vec![Identity::Entity(EntityId::NIL), Identity::Entity(EntityId::MAX), Identity::Entity(asym_uuid)];
        for op in ViewOp::ALL {
            identities.push(Identity::Derived(DerivedId { source: asym_uuid, op }));
        }
        let mut kinds = vec![
            NodeKind::Element(ElementKind::new("a").unwrap()),
            NodeKind::Element(ElementKind::new("a0_b.9").unwrap()),
            NodeKind::Element(ElementKind::new(&tok22).unwrap()),
            NodeKind::Element(ElementKind::new(&tok23).unwrap()),
            NodeKind::Element(ElementKind::new(&max_tok).unwrap()),
        ];
        for op in ViewOp::ALL {
            kinds.push(NodeKind::Derived(op));
        }
        let frames = [FrameId::WORLD, FrameId::from_bytes([0xff; 16]), asym_frame];
        let styles = [
            StyleToken::new("a").unwrap(),
            StyleToken::error(),
            StyleToken::new(&tok22).unwrap(),
            StyleToken::new(&tok23).unwrap(),
            StyleToken::new(&max_tok).unwrap(),
        ];
        let outcomes = [
            KernelOutcome::Conforms,
            KernelOutcome::Nonconforms,
            KernelOutcome::Indeterminate,
            KernelOutcome::NotDecidable(NotDecidableReason::UMissing),
            KernelOutcome::NotDecidable(NotDecidableReason::RuleMissing),
            KernelOutcome::NotDecidable(NotDecidableReason::PdfUnavailable),
            KernelOutcome::NotDecidable(NotDecidableReason::LabelOnly),
        ];
        let digest_ff = Digest::from_bytes([0xff; 32]);
        let mut statuses = Vec::new();
        for o in outcomes {
            for e in Evidence::ALL {
                statuses.push(DisplayStatus::Kernel(KernelStatus {
                    outcome: o,
                    claimed: e.claimed,
                    declared_input: e.declared_input,
                    uncharacterized_input: e.uncharacterized_input,
                }));
            }
        }
        for e in Evidence::ALL {
            statuses.push(DisplayStatus::Stale { since_digest: Digest::TOMBSTONE, evidence: e });
            statuses.push(DisplayStatus::Stale { since_digest: digest_ff, evidence: e });
        }
        statuses.push(DisplayStatus::NotEvaluated);
        statuses.push(DisplayStatus::Error(StatusCode::new("a").unwrap()));
        statuses.push(DisplayStatus::Error(StatusCode::new(&max_tok).unwrap()));

        let mut errors = vec![
            None,
            Some(ProjError::NonFiniteOrigin),
            Some(ProjError::DuplicatePrimary),
            Some(ProjError::TooManyNodes),
            Some(ProjError::Failed { reason: "custom reason that must not appear" }),
        ];
        for op in ViewOp::ALL {
            errors.push(Some(ProjError::DuplicateDerived(op)));
        }

        let float_cases: [([f64; 3], [f64; 3], [f64; 3]); 5] = [
            ([0.0, -0.0, f64::MIN_POSITIVE], [-0.0, 0.0, -f64::from_bits(1)], [0.0, f64::from_bits(1), f64::MAX]),
            ([f64::MIN, f64::MAX, std::f64::consts::PI], [f64::MIN, -1.0, -0.0], [0.0, 1.0, f64::MAX]),
            ([f64::from_bits(1), -f64::from_bits(1), -0.0], [-1e-308, -0.0, -1.0], [1e-308, 0.0, 1.0]),
            // Direct-constructed SceneNode with non-finite IEEE bit patterns (Display must match to_bits).
            ([f64::NAN, f64::INFINITY, f64::NEG_INFINITY], [-0.0, -0.0, -0.0], [0.0, 0.0, 0.0]),
            ([f64::from_bits(0x7ff8_0000_0000_0001), -0.0, 42.25], [-100.0, -200.0, -300.0], [100.0, 200.0, 300.0]),
        ];

        let max_len = rids
            .len()
            .max(identities.len())
            .max(kinds.len())
            .max(frames.len())
            .max(styles.len())
            .max(statuses.len())
            .max(errors.len())
            .max(float_cases.len());

        let mut observed_max = 0usize;
        let mut buf = [0u8; MAX_NODE_LINE_BYTES];
        for i in 0..max_len {
            let (origin_m, bmin, bmax) = float_cases[i % float_cases.len()];
            let node = SceneNode {
                id: rids[i % rids.len()],
                identity: identities[i % identities.len()],
                kind: kinds[i % kinds.len()].clone(),
                frame: frames[i % frames.len()],
                origin_m,
                bounds_m: Aabb::new(bmin, bmax).unwrap(),
                style: styles[i % styles.len()].clone(),
                status: statuses[i % statuses.len()].clone(),
                proj_error: errors[i % errors.len()],
                data_digest: if i % 2 == 0 { Digest::TOMBSTONE } else { digest_ff },
            };
            let len = encode_node_line(&node, &mut buf);
            buf[len] = b'\n';
            let fast = std::str::from_utf8(&buf[..len + 1]).unwrap();
            let expected = legacy_format_node_line(&node);
            assert_eq!(fast, expected, "case {i}");
            assert_eq!(format!("{node}\n"), expected, "Display case {i}");
            observed_max = observed_max.max(len + 1);
            if matches!(node.proj_error, Some(ProjError::Failed { .. })) {
                assert!(fast.contains(" ProjectorFailed sha256:"));
                assert!(!fast.contains("custom reason"));
            }
            if matches!(node.proj_error, Some(ProjError::DuplicateDerived(_))) {
                assert!(fast.contains(" DuplicateDerived sha256:"));
            }
        }
        assert!(observed_max <= 554, "observed line len {observed_max} exceeded 554");

        // Absolute worst-case length node simultaneously maxing every single field.
        let worst = SceneNode {
            id: RenderId::new(RenderId::MAX).unwrap(),
            identity: Identity::Derived(DerivedId { source: asym_uuid, op: ViewOp::ClipCap }),
            kind: NodeKind::Element(ElementKind::new(&max_tok).unwrap()),
            frame: asym_frame,
            origin_m: [-0.0, f64::MIN, f64::MAX],
            bounds_m: Aabb::new([f64::MIN; 3], [f64::MAX; 3]).unwrap(),
            style: StyleToken::new(&max_tok).unwrap(),
            status: DisplayStatus::Stale {
                since_digest: digest_ff,
                evidence: Evidence { claimed: true, declared_input: true, uncharacterized_input: true },
            },
            proj_error: Some(ProjError::DuplicatePrimary),
            data_digest: digest_ff,
        };
        let worst_len = encode_node_line(&worst, &mut buf);
        buf[worst_len] = b'\n';
        assert_eq!(std::str::from_utf8(&buf[..worst_len + 1]).unwrap(), legacy_format_node_line(&worst));
        assert!(worst_len < 554, "worst line len {} > 554", worst_len + 1);
        assert!(legacy_format_node_line(&worst).contains(" 8000000000000000 "));
    }

    #[test]
    fn derived_digest_matches_independent_sha256_all_ops() {
        let sample = fid_kci::kci::sha256_digest(b"metrology-maven-derived-sample");
        for source in [Digest::TOMBSTONE, Digest::from_bytes([0xff; 32]), sample] {
            for op in ViewOp::ALL {
                let mut msg = Vec::with_capacity(40);
                msg.extend_from_slice(b"FIDSCN");
                msg.push(1u8);
                msg.extend_from_slice(&source.to_bytes());
                msg.push(op.code());
                let expected = fid_kci::kci::sha256_digest(&msg);
                assert_eq!(derived_digest(&source, op), expected, "source={source} op={op:?}");
            }
        }
    }

    #[test]
    fn fast_sha256_streaming_matches_fid_kci_across_lengths_and_chunks() {
        for len in 0..=325usize {
            let data: Vec<u8> = (0..len).map(|i| ((i * 131 + len * 17 + 7) & 0xff) as u8).collect();
            let expected = fid_kci::kci::sha256_digest(&data).to_bytes();

            let mut h1 = FastSha256::new();
            h1.update(&data);
            assert_eq!(h1.finish(), expected, "one-shot len={len}");

            for step in [1usize, 7, 55, 63, 64, 127, 255, 256, 257] {
                let mut h = FastSha256::new();
                for piece in data.chunks(step) {
                    h.update(piece);
                }
                assert_eq!(h.finish(), expected, "chunked len={len} step={step}");
            }
        }
        // Multi-kilobyte streaming input (crossing multiple 256-byte and 8 KiB boundaries).
        let big: Vec<u8> = (0..20_003usize).map(|i| ((i * 73 + 29) & 0xff) as u8).collect();
        let expected = fid_kci::kci::sha256_digest(&big).to_bytes();
        let mut h = FastSha256::new();
        for piece in big.chunks(359) {
            h.update(piece);
        }
        assert_eq!(h.finish(), expected);
    }

    #[test]
    fn small_token_sizes_niches_and_inline_heap_parity() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<SmallToken>(), 24);
            assert_eq!(std::mem::size_of::<ElementKind>(), 24);
            assert_eq!(std::mem::size_of::<StyleToken>(), 24);
            assert_eq!(std::mem::size_of::<StatusCode>(), 24);
            assert_eq!(std::mem::size_of::<NodeKind>(), 24);
        }
        assert_eq!(std::mem::size_of::<Option<SceneNode>>(), std::mem::size_of::<SceneNode>());

        let s1 = "a".to_owned();
        let s22 = "a".repeat(INLINE_TOKEN_CAP);
        let s23 = "a".repeat(INLINE_TOKEN_CAP + 1);
        let s64 = "a".repeat(MAX_TOKEN_BYTES);
        let mixed = "z0_1.23456789012345678901234567890".to_owned();
        let samples = [s1.as_str(), "mesh", "characteristic", s22.as_str(), s23.as_str(), s64.as_str(), mixed.as_str()];

        for &s in &samples {
            let ek = ElementKind::new(s).unwrap();
            let st = StyleToken::new(s).unwrap();
            let sc = StatusCode::new(s).unwrap();
            assert_eq!(ek.as_str(), s);
            assert_eq!(ek.to_string(), s);
            assert_eq!(format!("{ek:?}"), format!("ElementKind({s:?})"));
            assert_eq!(st.as_str(), s);
            assert_eq!(st.to_string(), s);
            assert_eq!(format!("{st:?}"), format!("StyleToken({s:?})"));
            assert_eq!(sc.as_str(), s);
            assert_eq!(format!("{sc:?}"), format!("StatusCode({s:?})"));

            // Exact Hash parity with `str::hash` / `String::hash`.
            let mut h_str = std::hash::DefaultHasher::new();
            s.hash(&mut h_str);
            let mut h_ek = std::hash::DefaultHasher::new();
            ek.hash(&mut h_ek);
            let mut h_st = std::hash::DefaultHasher::new();
            st.hash(&mut h_st);
            let mut h_sc = std::hash::DefaultHasher::new();
            sc.hash(&mut h_sc);
            assert_eq!(h_ek.finish(), h_str.finish(), "ElementKind hash for len={}", s.len());
            assert_eq!(h_st.finish(), h_str.finish(), "StyleToken hash for len={}", s.len());
            assert_eq!(h_sc.finish(), h_str.finish(), "StatusCode hash for len={}", s.len());
        }

        // Ordering parity across inline (<= 22 B) and heap (23..=64 B) tokens.
        let mut eks: Vec<ElementKind> = samples.iter().map(|s| ElementKind::new(s).unwrap()).collect();
        eks.sort();
        let mut strs: Vec<&str> = samples.to_vec();
        strs.sort();
        let got: Vec<&str> = eks.iter().map(ElementKind::as_str).collect();
        assert_eq!(got, strs);
    }

    #[test]
    fn derived_batch_and_slab_truncation_parity() {
        let mut msgs = Vec::new();
        for i in 0..13u8 {
            let src = fid_kci::kci::sha256_digest(&[i, i.wrapping_mul(37)]).to_bytes();
            let op = ViewOp::ALL[usize::from(i) % ViewOp::ALL.len()];
            msgs.push(build_derived_msg(&src, op));
        }
        // Test exact 4-lane chunks and 1..=3 remainder padding.
        for count in 1..=msgs.len() {
            let mut planned: Vec<Planned> = (0..count)
                .map(|i| Planned {
                    identity: Identity::Entity(EntityId::from_u128(i as u128 + 1)),
                    kind: NodeKind::Derived(ViewOp::Label),
                    frame: FrameId::WORLD,
                    origin_m: [0.0; 3],
                    bounds_m: Aabb::new([0.0; 3], [0.0; 3]).unwrap(),
                    style: StyleToken::error(),
                    status: DisplayStatus::NotEvaluated,
                    proj_error: None,
                    data_digest: Digest::TOMBSTONE,
                })
                .collect();
            let pending: Vec<([u8; 40], usize)> = msgs[..count].iter().enumerate().map(|(i, m)| (*m, i)).collect();
            resolve_pending_derived_planned(&mut planned, &pending);
            for (i, p) in planned.iter().enumerate() {
                let expected = fid_kci::kci::sha256_digest(&msgs[i]);
                assert_eq!(p.data_digest, expected, "count={count} idx={i}");
            }
        }

        // Test truncate_slabs across exact SLAB_LEN (256) boundaries.
        let dummy = SceneNode {
            id: RenderId::new(1).unwrap(),
            identity: Identity::Entity(EntityId::NIL),
            kind: NodeKind::Derived(ViewOp::Label),
            frame: FrameId::WORLD,
            origin_m: [0.0; 3],
            bounds_m: Aabb::new([0.0; 3], [0.0; 3]).unwrap(),
            style: StyleToken::error(),
            status: DisplayStatus::NotEvaluated,
            proj_error: None,
            data_digest: Digest::TOMBSTONE,
        };
        for target in [0usize, 1, 255, 256, 257, 511, 512] {
            let mut slabs = vec![
                vec![Some(dummy.clone()); SLAB_LEN],
                vec![Some(dummy.clone()); SLAB_LEN],
                vec![Some(dummy.clone()); 3],
            ];
            truncate_slabs(&mut slabs, target);
            let total: usize = slabs.iter().map(Vec::len).sum();
            assert_eq!(total, target, "target={target}");
            assert!(slabs.iter().all(|s| !s.is_empty()), "target={target}");
        }
    }

    #[test]
    fn ring_pipelined_serial_and_fast_sha256_digests_match_serialise() {
        struct ThreeNodeProj {
            kind: ElementKind,
            p: StyleToken,
            l: StyleToken,
            r: StyleToken,
        }
        impl Projector for ThreeNodeProj {
            fn kind(&self) -> ElementKind {
                self.kind.clone()
            }
            fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
                out.primary(NodeDraw { origin_m: el.origin_m, bounds_m: el.bounds_m, style: self.p.clone() })?;
                out.derived(
                    ViewOp::Label,
                    NodeDraw { origin_m: el.origin_m, bounds_m: el.bounds_m, style: self.l.clone() },
                )?;
                out.derived(
                    ViewOp::Leader,
                    NodeDraw { origin_m: el.origin_m, bounds_m: el.bounds_m, style: self.r.clone() },
                )
            }
        }

        let mut reg = ProjectorRegistry::new();
        let kind = ElementKind::new("characteristic").unwrap();
        reg.register(Box::new(ThreeNodeProj {
            kind: kind.clone(),
            p: StyleToken::new("char.primary").unwrap(),
            l: StyleToken::new("char.label").unwrap(),
            r: StyleToken::new("char.leader").unwrap(),
        }))
        .unwrap();

        // 260 elements -> 780 nodes (520 derived, exceeding both 512 derived-parallel and 512
        // digest-pipeline thresholds) in scrambled EntityId order so sorted_entities differs from
        // document tree order.
        let mut elems = Vec::with_capacity(260);
        for i in 0..260usize {
            let scrambled = (i.wrapping_mul(173) + 19) % 260;
            let entity = EntityId::from_u128(0x9000_0000_0000_0001u128 + scrambled as u128);
            let x = (i as f64) * 0.001 - 0.1;
            let bounds = Aabb::new([x - 0.01, -0.01, -0.01], [x + 0.01, 0.01, 0.01]).unwrap();
            elems.push(ElementView {
                entity,
                kind: kind.clone(),
                frame: FrameId::WORLD,
                origin_m: [x, 0.0, 0.0],
                bounds_m: bounds,
                status: DisplayStatus::Kernel(KernelStatus {
                    outcome: if i % 2 == 0 { KernelOutcome::Conforms } else { KernelOutcome::Nonconforms },
                    claimed: i % 3 == 0,
                    declared_input: i % 5 == 0,
                    uncharacterized_input: false,
                }),
                data_digest: fid_kci::kci::sha256_digest(&i.to_le_bytes()),
            });
        }
        let doc = Document::new(elems).unwrap();
        let (g, out) = SceneGraph::project(&reg, &doc).unwrap();
        assert_eq!(g.len(), 780);
        assert_eq!(out.batch.added.len(), 780);

        let serial = g.serialise().unwrap();
        let expected = fid_kci::kci::sha256_digest(serial.as_bytes());
        assert_eq!(g.digest().unwrap(), expected);
        assert_eq!(g.digest_fast_sha256(), expected);
        #[cfg(not(target_arch = "wasm32"))]
        {
            assert_eq!(g.digest_ring_serial(), expected);
            assert_eq!(g.digest_ring_pipelined().unwrap(), Some(expected));
        }

        // Verify reverse entity lookup matches RenderIds in document tree order.
        for (pos, el) in doc.elements().iter().enumerate() {
            let rids = g.render_ids(el.entity);
            assert_eq!(rids.len(), 3);
            let base_raw = u32::try_from(pos * 3 + 1).unwrap();
            assert_eq!(rids[0].get(), base_raw);
            assert_eq!(rids[1].get(), base_raw + 1);
            assert_eq!(rids[2].get(), base_raw + 2);
        }
    }
}
