//! Mandatory `H1` cryptographic human motion-gate authority and deterministic machine-envelope /
//! swept-trajectory collision interlock (`CONSTITUTION H1`, `D-049`).
//!
//! Every physical CMM motion command (`Home`, `ChangeTool`, `GoTo`, `PtMeas`, `ScanOnCircle`,
//! `ScanOnLine`) MUST present a valid, single-use [`MotionGateToken`] bound to:
//! 1. The active CMM session UUID;
//! 2. The exact I++ DME 5-digit `command_tag`;
//! 3. The exact canonical digest of the parsed [`IppCommand`];
//! 4. The exact SHA-256 digest of the collision-checked [`MachineEnvelope`]; and
//! 5. The authorizing human operator identifier.
//!
//! Tokens cannot be reused across tags, cannot authorize a modified target/speed/tool, and
//! cannot override a machine-envelope or keep-out fixture collision check.

use fid_hal_idl::UntrustedText;
use fid_kci::kci::Sha256;
use fid_types::Digest;
use fid_uuid::Uuid;

use crate::error::IppError;
use crate::wire::TaggedCommand;

/// Domain tag for machine working-envelope + keep-out collision digests.
pub const ENVELOPE_DIGEST_TAG: &[u8; 8] = b"FIDENV01";
/// Domain tag for `H1` motion-gate keyed MAC commitments.
pub const MOTION_GATE_MAC_TAG: &[u8; 11] = b"FIDH1GATE01";
/// Maximum number of keep-out collision boxes in a machine envelope.
pub const MAX_COLLISION_ZONES: usize = 64;

/// Axis-aligned keep-out obstacle box in MachineCsy (metres) — e.g. fixture clamp or rotary table.
#[derive(Debug, Clone, PartialEq)]
pub struct CollisionZone {
    pub id: String,
    pub min_m: [f64; 3],
    pub max_m: [f64; 3],
}

impl CollisionZone {
    /// Validates finite, non-empty box coordinates (`min < max`).
    pub fn validate(&self) -> Result<(), IppError> {
        if self.id.is_empty() || self.id.len() > 64 {
            return Err(IppError::InvalidArgument {
                field: "collision_zone.id",
                detail: "id must be 1..=64 bytes".to_owned(),
            });
        }
        for k in 0..3 {
            if !self.min_m[k].is_finite() || !self.max_m[k].is_finite() || self.min_m[k] >= self.max_m[k] {
                return Err(IppError::InvalidArgument {
                    field: "collision_zone.bounds",
                    detail: "bounds must be finite and satisfy min < max".to_owned(),
                });
            }
        }
        Ok(())
    }
}

/// Deterministic CMM working envelope, speed limits, and keep-out collision zones (SI metres, m/s).
#[derive(Debug, Clone, PartialEq)]
pub struct MachineEnvelope {
    pub min_m: [f64; 3],
    pub max_m: [f64; 3],
    pub home_m: [f64; 3],
    pub max_goto_speed_m_s: f64,
    pub max_meas_speed_m_s: f64,
    pub collision_zones: Vec<CollisionZone>,
}

impl MachineEnvelope {
    /// Validates envelope bounds, home point containment, positive speed caps, and collision zones.
    pub fn validate(&self) -> Result<(), IppError> {
        for k in 0..3 {
            if !self.min_m[k].is_finite() || !self.max_m[k].is_finite() || self.min_m[k] >= self.max_m[k] {
                return Err(IppError::InvalidArgument {
                    field: "envelope.bounds",
                    detail: "working volume bounds must be finite and satisfy min < max".to_owned(),
                });
            }
            if !self.home_m[k].is_finite() || self.home_m[k] < self.min_m[k] || self.home_m[k] > self.max_m[k] {
                return Err(IppError::InvalidArgument {
                    field: "envelope.home",
                    detail: "home position must lie inside working volume".to_owned(),
                });
            }
        }
        if !self.max_goto_speed_m_s.is_finite()
            || self.max_goto_speed_m_s <= 0.0
            || !self.max_meas_speed_m_s.is_finite()
            || self.max_meas_speed_m_s <= 0.0
        {
            return Err(IppError::InvalidArgument {
                field: "envelope.speed",
                detail: "speed caps must be finite and > 0".to_owned(),
            });
        }
        if self.collision_zones.len() > MAX_COLLISION_ZONES {
            return Err(IppError::InvalidArgument {
                field: "envelope.collision_zones",
                detail: "exceeds MAX_COLLISION_ZONES".to_owned(),
            });
        }
        for z in &self.collision_zones {
            z.validate()?;
            if point_in_aabb(self.home_m, z.min_m, z.max_m) {
                return Err(IppError::CollisionDetected { zone_id: z.id.clone() });
            }
        }
        Ok(())
    }

    /// Canonical SHA-256 digest of the working envelope, speed caps, and collision zones.
    pub fn digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(ENVELOPE_DIGEST_TAG);
        let feed = |h: &mut Sha256, v: f64| {
            let norm = if v == 0.0 { 0.0_f64 } else { v };
            h.update(&norm.to_bits().to_le_bytes());
        };
        for &v in self.min_m.iter().chain(self.max_m.iter()).chain(self.home_m.iter()) {
            feed(&mut h, v);
        }
        feed(&mut h, self.max_goto_speed_m_s);
        feed(&mut h, self.max_meas_speed_m_s);
        h.update(&(self.collision_zones.len() as u64).to_le_bytes());
        for z in &self.collision_zones {
            h.update(&(z.id.len() as u64).to_le_bytes());
            h.update(z.id.as_bytes());
            for &v in z.min_m.iter().chain(z.max_m.iter()) {
                feed(&mut h, v);
            }
        }
        Digest::from_bytes(h.finish())
    }

    /// Verifies that point `p` (metres, MachineCsy) lies inside the working volume and outside
    /// every collision zone.
    pub fn check_point(&self, p: [f64; 3]) -> Result<(), IppError> {
        for k in 0..3 {
            if !p[k].is_finite() || p[k] < self.min_m[k] || p[k] > self.max_m[k] {
                return Err(IppError::EnvelopeExceeded {
                    detail: format!(
                        "axis {k} coordinate {:.6} m outside [{:.6}, {:.6}] m",
                        p[k], self.min_m[k], self.max_m[k]
                    ),
                });
            }
        }
        for z in &self.collision_zones {
            if point_in_aabb(p, z.min_m, z.max_m) {
                return Err(IppError::CollisionDetected { zone_id: z.id.clone() });
            }
        }
        Ok(())
    }

    /// Verifies that the entire swept straight-line trajectory `p0 -> p1` (metres, MachineCsy)
    /// stays inside the working volume and clears every keep-out collision zone.
    pub fn check_segment(&self, p0: [f64; 3], p1: [f64; 3]) -> Result<(), IppError> {
        self.check_point(p0)?;
        self.check_point(p1)?;
        for z in &self.collision_zones {
            if segment_intersects_aabb(p0, p1, z.min_m, z.max_m) {
                return Err(IppError::CollisionDetected { zone_id: z.id.clone() });
            }
        }
        Ok(())
    }
}

fn point_in_aabb(p: [f64; 3], lo: [f64; 3], hi: [f64; 3]) -> bool {
    p[0] >= lo[0] && p[0] <= hi[0] && p[1] >= lo[1] && p[1] <= hi[1] && p[2] >= lo[2] && p[2] <= hi[2]
}

/// Exact Kay-Kajiya slab intersection test for segment `p0 + t*(p1 - p0)`, `t in [0, 1]`,
/// against axis-aligned box `[lo, hi]`. Non-finite coordinates fail closed (`true`).
pub fn segment_intersects_aabb(p0: [f64; 3], p1: [f64; 3], lo: [f64; 3], hi: [f64; 3]) -> bool {
    for k in 0..3 {
        if !(p0[k].is_finite() && p1[k].is_finite() && lo[k].is_finite() && hi[k].is_finite()) {
            return true;
        }
    }
    let mut t_min = 0.0_f64;
    let mut t_max = 1.0_f64;
    for k in 0..3 {
        let d = p1[k] - p0[k];
        if !d.is_finite() {
            return true;
        }
        // Avoid `1.0 / d` overflow on zero or subnormal `d` by testing endpoint interval directly.
        if d.abs() < 1e-300 {
            let seg_lo = if p0[k] < p1[k] { p0[k] } else { p1[k] };
            let seg_hi = if p0[k] > p1[k] { p0[k] } else { p1[k] };
            if seg_hi < lo[k] || seg_lo > hi[k] {
                return false;
            }
        } else {
            let mut t0 = (lo[k] - p0[k]) / d;
            let mut t1 = (hi[k] - p0[k]) / d;
            if !(t0.is_finite() && t1.is_finite()) {
                return true;
            }
            if t0 > t1 {
                core::mem::swap(&mut t0, &mut t1);
            }
            if t0 > t_min {
                t_min = t0;
            }
            if t1 < t_max {
                t_max = t1;
            }
            if t_min > t_max {
                return false;
            }
        }
    }
    true
}

/// Single-use human-authorized `H1` motion-gate token for one tagged I++ DME command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotionGateToken {
    pub operator_id: UntrustedText,
    pub session_id: Uuid,
    pub command_tag: u32,
    pub command_digest: Digest,
    pub envelope_digest: Digest,
    pub mac: Digest,
}

/// Constant-time 32-byte digest comparison.
fn ct_eq_digest(a: Digest, b: Digest) -> bool {
    let ab = a.to_bytes();
    let bb = b.to_bytes();
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Human motion-gate authority (`H1`) issuing and verifying cryptographic per-command tokens.
///
/// The secret key is never serialized, logged, or included in exported Result Packages.
#[derive(Clone)]
pub struct MotionGateAuthority {
    secret_key: [u8; 32],
    session_id: Uuid,
    envelope_digest: Digest,
}

impl core::fmt::Debug for MotionGateAuthority {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MotionGateAuthority")
            .field("session_id", &self.session_id)
            .field("envelope_digest", &self.envelope_digest)
            .field("secret_key", &"<redacted>")
            .finish()
    }
}

impl MotionGateAuthority {
    /// Creates an authority bound to `session_id` and `envelope_digest`. Rejects all-zero keys.
    pub fn new(secret_key: [u8; 32], session_id: Uuid, envelope_digest: Digest) -> Result<Self, IppError> {
        if secret_key.iter().all(|&b| b == 0) {
            return Err(IppError::InvalidArgument {
                field: "secret_key",
                detail: "motion gate key must be non-zero".to_owned(),
            });
        }
        Ok(Self { secret_key, session_id, envelope_digest })
    }

    /// Session UUID this authority is bound to.
    pub fn session_id(&self) -> Uuid {
        self.session_id
    }

    /// Machine working-envelope digest this authority is bound to.
    pub fn envelope_digest(&self) -> Digest {
        self.envelope_digest
    }

    fn compute_mac(
        &self,
        operator_id: &UntrustedText,
        session_id: Uuid,
        command_tag: u32,
        command_digest: Digest,
        envelope_digest: Digest,
    ) -> Digest {
        let mut h = Sha256::new();
        h.update(MOTION_GATE_MAC_TAG);
        h.update(&self.secret_key);
        h.update(session_id.as_bytes());
        h.update(&command_tag.to_le_bytes());
        h.update(&command_digest.to_bytes());
        h.update(&envelope_digest.to_bytes());
        let op = operator_id.as_display();
        h.update(&(op.len() as u64).to_le_bytes());
        h.update(op.as_bytes());
        // Second hash pass (`H(tag || key || inner)`) prevents length-extension attacks.
        let inner = h.finish();
        let mut outer = Sha256::new();
        outer.update(MOTION_GATE_MAC_TAG);
        outer.update(&self.secret_key);
        outer.update(&inner);
        Digest::from_bytes(outer.finish())
    }

    /// Issues an `H1` authorization token for a specific human operator and tagged command.
    pub fn authorize(&self, operator_id: &str, cmd: &TaggedCommand) -> Result<MotionGateToken, IppError> {
        if operator_id.trim().is_empty() || operator_id.len() > 128 {
            return Err(IppError::InvalidArgument {
                field: "operator_id",
                detail: "operator_id must be non-empty and <= 128 bytes".to_owned(),
            });
        }
        let op = UntrustedText::new(operator_id);
        let command_digest = cmd.command.canonical_digest();
        let mac = self.compute_mac(&op, self.session_id, cmd.tag, command_digest, self.envelope_digest);
        Ok(MotionGateToken {
            operator_id: op,
            session_id: self.session_id,
            command_tag: cmd.tag,
            command_digest,
            envelope_digest: self.envelope_digest,
            mac,
        })
    }

    /// Verifies `token` fail-closed against the active session, envelope digest, and exact command.
    pub fn verify(&self, token: &MotionGateToken, cmd: &TaggedCommand) -> Result<(), IppError> {
        if token.session_id != self.session_id {
            return Err(IppError::MotionGateDenied { reason: "session_id_mismatch" });
        }
        if token.envelope_digest != self.envelope_digest {
            return Err(IppError::MotionGateDenied { reason: "envelope_digest_mismatch" });
        }
        if token.command_tag != cmd.tag {
            return Err(IppError::MotionGateDenied { reason: "command_tag_mismatch" });
        }
        let expected_cmd_digest = cmd.command.canonical_digest();
        if token.command_digest != expected_cmd_digest {
            return Err(IppError::MotionGateDenied { reason: "command_digest_mismatch" });
        }
        let expected_mac = self.compute_mac(
            &token.operator_id,
            token.session_id,
            token.command_tag,
            token.command_digest,
            token.envelope_digest,
        );
        if !ct_eq_digest(token.mac, expected_mac) {
            return Err(IppError::MotionGateDenied { reason: "invalid_mac" });
        }
        Ok(())
    }
}
