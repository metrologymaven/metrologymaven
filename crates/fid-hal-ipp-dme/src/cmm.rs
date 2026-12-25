//! Deterministic I++ DME CMM state machine and analytical [`VirtualCmm`] simulator emitting
//! validated `fid-hal-idl` [`ProbePoint`] records under mandatory `H1` motion-gate control.

use std::collections::BTreeSet;

use fid_hal_idl::base::error::DeviceText;
use fid_hal_idl::caps::tactile::{select_tip, ProbePoint, TipInfo};
use fid_hal_idl::units::{Frame, FrameId, FrameKind, Quantity, SiUnit, UnitVector3};
use fid_kci::kci::Sha256;
use fid_types::Digest;
use fid_uuid::Uuid;

use crate::error::IppError;
use crate::gate::{MachineEnvelope, MotionGateAuthority, MotionGateToken};
use crate::wire::{parse_command_line, CoordSystem, IppCommand, IppResponse, PropKey, TaggedCommand, MAX_SCAN_POINTS};

/// Domain tag for the canonical session transcript SHA-256 digest.
pub const TRANSCRIPT_DIGEST_TAG: &[u8; 8] = b"FIDIPP01";
/// Maximum characters stored for an escaped `operator_id` inside a [`TranscriptEntry`].
const MAX_OPERATOR_DISPLAY_CHARS: usize = 256;
/// Maximum valid 5-digit I++ DME client tag.
const MAX_CLIENT_TAG: u32 = 99_999;

/// Deterministic CMM lifecycle state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// No active I++ DME session.
    Idle,
    /// Session opened (`StartSession`), awaiting `Home`.
    SessionOpen,
    /// Axes homed (`Home`), awaiting qualified stylus selection (`ChangeTool`).
    Homed,
    /// Qualified stylus active and ready for motion & tactile probing.
    ToolReady,
    /// Safety fault (e.g. collision interlock); requires `ClearAllErrors()` to recover.
    Faulted,
}

impl SessionState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::SessionOpen => "session_open",
            Self::Homed => "homed",
            Self::ToolReady => "tool_ready",
            Self::Faulted => "faulted",
        }
    }
}

/// Analytical virtual workpiece geometry in MachineCsy (SI metres) for deterministic CMM simulation.
#[derive(Debug, Clone, PartialEq)]
pub enum VirtualTarget {
    Plane { point_m: [f64; 3], normal: [f64; 3] },
    Sphere { center_m: [f64; 3], radius_m: f64 },
    Cylinder { point_m: [f64; 3], axis: [f64; 3], radius_m: f64 },
}

impl VirtualTarget {
    /// Validates finite geometry and normalizes unit axes/normals.
    pub fn validated(self) -> Result<Self, IppError> {
        match self {
            Self::Plane { point_m, normal } => {
                if !finite3(point_m) || !finite3(normal) {
                    return Err(IppError::InvalidArgument { field: "target.plane", detail: "non-finite".to_owned() });
                }
                let n = normalize3(normal).ok_or_else(|| IppError::InvalidArgument {
                    field: "target.plane.normal",
                    detail: "zero normal".to_owned(),
                })?;
                Ok(Self::Plane { point_m, normal: n })
            }
            Self::Sphere { center_m, radius_m } => {
                if !finite3(center_m) || !radius_m.is_finite() || radius_m <= 0.0 {
                    return Err(IppError::InvalidArgument {
                        field: "target.sphere",
                        detail: "require finite center and radius_m > 0".to_owned(),
                    });
                }
                Ok(Self::Sphere { center_m, radius_m })
            }
            Self::Cylinder { point_m, axis, radius_m } => {
                if !finite3(point_m) || !finite3(axis) || !radius_m.is_finite() || radius_m <= 0.0 {
                    return Err(IppError::InvalidArgument {
                        field: "target.cylinder",
                        detail: "require finite point, axis, and radius_m > 0".to_owned(),
                    });
                }
                let d = normalize3(axis).ok_or_else(|| IppError::InvalidArgument {
                    field: "target.cylinder.axis",
                    detail: "zero axis".to_owned(),
                })?;
                Ok(Self::Cylinder { point_m, axis: d, radius_m })
            }
        }
    }

    /// Intersects ray `origin + t * dir` (`t in [0, max_t]`) with this surface.
    /// Returns `(t, hit_point_m, outward_unit_normal_aligned_with_approach)`.
    fn intersect(
        &self,
        origin: [f64; 3],
        dir: [f64; 3],
        approach_ijk: [f64; 3],
        max_t: f64,
    ) -> Option<(f64, [f64; 3], [f64; 3])> {
        match *self {
            Self::Plane { point_m, normal } => {
                let denom = dot3(dir, normal);
                if denom.abs() < 1e-12 {
                    return None;
                }
                let t = dot3(sub3(point_m, origin), normal) / denom;
                if !t.is_finite() || t < 0.0 || t > max_t {
                    return None;
                }
                let hit = add3(origin, scale3(dir, t));
                let n = if dot3(normal, approach_ijk) >= 0.0 { normal } else { scale3(normal, -1.0) };
                Some((t, hit, n))
            }
            Self::Sphere { center_m, radius_m } => {
                let oc = sub3(origin, center_m);
                let b = dot3(oc, dir);
                let c = dot3(oc, oc) - radius_m * radius_m;
                let disc = b * b - c;
                if !disc.is_finite() || disc < 0.0 {
                    return None;
                }
                let s = disc.sqrt();
                let t0 = -b - s;
                let t1 = -b + s;
                let t = if t0 >= 0.0 && t0 <= max_t {
                    t0
                } else if t1 >= 0.0 && t1 <= max_t {
                    t1
                } else {
                    return None;
                };
                let hit = add3(origin, scale3(dir, t));
                let raw_n = normalize3(sub3(hit, center_m))?;
                let n = if dot3(raw_n, approach_ijk) >= 0.0 { raw_n } else { scale3(raw_n, -1.0) };
                Some((t, hit, n))
            }
            Self::Cylinder { point_m, axis, radius_m } => {
                let oc = sub3(origin, point_m);
                let d_par = dot3(dir, axis);
                let oc_par = dot3(oc, axis);
                let d_perp = sub3(dir, scale3(axis, d_par));
                let oc_perp = sub3(oc, scale3(axis, oc_par));
                let a = dot3(d_perp, d_perp);
                if a < 1e-15 {
                    return None;
                }
                let b = dot3(oc_perp, d_perp);
                let c = dot3(oc_perp, oc_perp) - radius_m * radius_m;
                let disc = b * b - a * c;
                if !disc.is_finite() || disc < 0.0 {
                    return None;
                }
                let s = disc.sqrt();
                let t0 = (-b - s) / a;
                let t1 = (-b + s) / a;
                let t = if t0 >= 0.0 && t0 <= max_t {
                    t0
                } else if t1 >= 0.0 && t1 <= max_t {
                    t1
                } else {
                    return None;
                };
                let hit = add3(origin, scale3(dir, t));
                let w = sub3(hit, point_m);
                let radial = sub3(w, scale3(axis, dot3(w, axis)));
                let raw_n = normalize3(radial)?;
                let n = if dot3(raw_n, approach_ijk) >= 0.0 { raw_n } else { scale3(raw_n, -1.0) };
                Some((t, hit, n))
            }
        }
    }
}

/// Audit record for one executed or denied I++ DME wire command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptEntry {
    pub tag: u32,
    pub command_name: &'static str,
    pub command_digest: Digest,
    pub motion_gated: bool,
    pub gate_verdict: &'static str,
    pub operator_id: Option<String>,
    pub accepted: bool,
    pub error_code: Option<&'static str>,
    pub wire_responses: Vec<String>,
}

/// Controller motion & probing parameters (SI metres & m/s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControllerProps {
    pub goto_speed_m_s: f64,
    pub ptmeas_speed_m_s: f64,
    pub approach_m: f64,
    pub search_m: f64,
    pub retract_m: f64,
}

impl Default for ControllerProps {
    fn default() -> Self {
        Self {
            goto_speed_m_s: 0.100,   // 100 mm/s
            ptmeas_speed_m_s: 0.010, // 10 mm/s
            approach_m: 0.005,       // 5 mm
            search_m: 0.010,         // 10 mm
            retract_m: 0.005,        // 5 mm
        }
    }
}

/// Configuration for initializing a deterministic [`VirtualCmm`].
#[derive(Debug, Clone)]
pub struct VirtualCmmConfig {
    pub session_id: Uuid,
    pub envelope: MachineEnvelope,
    pub tips: Vec<TipInfo>,
    pub targets: Vec<VirtualTarget>,
    pub initial_clock_ns: i64,
    pub clock_step_ns: i64,
}

/// Deterministic clean-room I++ DME CMM state machine & virtual tactile probe simulator.
#[derive(Debug, Clone)]
pub struct VirtualCmm {
    session_id: Uuid,
    machine_frame: Frame,
    envelope: MachineEnvelope,
    envelope_digest: Digest,
    authority: MotionGateAuthority,
    tips: Vec<TipInfo>,
    targets: Vec<VirtualTarget>,
    state: SessionState,
    pre_fault_state: SessionState,
    active_csy: CoordSystem,
    part_origin_m: [f64; 3],
    part_rot: [[f64; 3]; 3],
    props: ControllerProps,
    report_mask: (bool, bool, bool, bool),
    head_pos_m: [f64; 3],
    active_tip: Option<TipInfo>,
    last_tag: u32,
    spent_tags: BTreeSet<u32>,
    clock_ns: i64,
    clock_step_ns: i64,
    probe_points: Vec<ProbePoint>,
    transcript: Vec<TranscriptEntry>,
    denied_motion_count: u64,
}

impl VirtualCmm {
    /// Creates a validated `VirtualCmm` bound to an `H1` [`MotionGateAuthority`].
    /// Fails closed if `authority` is not bound to the exact `(cfg.session_id, cfg.envelope.digest())`.
    pub fn new(cfg: VirtualCmmConfig, authority: MotionGateAuthority) -> Result<Self, IppError> {
        cfg.envelope.validate()?;
        if cfg.clock_step_ns <= 0 {
            return Err(IppError::InvalidArgument {
                field: "clock_step_ns",
                detail: "clock_step_ns must be > 0".to_owned(),
            });
        }
        let envelope_digest = cfg.envelope.digest();
        if authority.session_id() != cfg.session_id {
            return Err(IppError::MotionGateDenied { reason: "authority_session_mismatch" });
        }
        if authority.envelope_digest() != envelope_digest {
            return Err(IppError::MotionGateDenied { reason: "authority_envelope_mismatch" });
        }
        let mut validated_targets = Vec::with_capacity(cfg.targets.len());
        for t in cfg.targets {
            validated_targets.push(t.validated()?);
        }
        let machine_frame = Frame { id: FrameId::derive(&cfg.session_id, "machine-csy"), kind: FrameKind::Machine };
        let mut props = ControllerProps::default();
        if props.goto_speed_m_s > cfg.envelope.max_goto_speed_m_s {
            props.goto_speed_m_s = cfg.envelope.max_goto_speed_m_s;
        }
        if props.ptmeas_speed_m_s > cfg.envelope.max_meas_speed_m_s {
            props.ptmeas_speed_m_s = cfg.envelope.max_meas_speed_m_s;
        }
        let home_m = cfg.envelope.home_m;
        Ok(Self {
            session_id: cfg.session_id,
            machine_frame,
            envelope: cfg.envelope,
            envelope_digest,
            authority,
            tips: cfg.tips,
            targets: validated_targets,
            state: SessionState::Idle,
            pre_fault_state: SessionState::Idle,
            active_csy: CoordSystem::MachineCsy,
            part_origin_m: [0.0; 3],
            part_rot: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            props,
            report_mask: (true, true, true, true),
            head_pos_m: home_m,
            active_tip: None,
            last_tag: 0,
            spent_tags: BTreeSet::new(),
            clock_ns: cfg.initial_clock_ns,
            clock_step_ns: cfg.clock_step_ns,
            probe_points: Vec::new(),
            transcript: Vec::new(),
            denied_motion_count: 0,
        })
    }

    pub fn session_id(&self) -> Uuid {
        self.session_id
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn envelope_digest(&self) -> Digest {
        self.envelope_digest
    }

    pub fn props(&self) -> ControllerProps {
        self.props
    }

    pub fn head_pos_m(&self) -> [f64; 3] {
        self.head_pos_m
    }

    pub fn probe_points(&self) -> &[ProbePoint] {
        &self.probe_points
    }

    pub fn transcript(&self) -> &[TranscriptEntry] {
        &self.transcript
    }

    pub fn denied_motion_count(&self) -> u64 {
        self.denied_motion_count
    }

    /// Computes a deterministic SHA-256 digest (`FIDIPP01`) over the entire wire transcript
    /// (including `operator_id` and length-prefixed `wire_responses`) and all emitted validated
    /// `ProbePoint` canonical JSON bytes.
    pub fn transcript_digest(&self) -> Result<Digest, IppError> {
        let mut h = Sha256::new();
        h.update(TRANSCRIPT_DIGEST_TAG);
        h.update(self.session_id.as_bytes());
        h.update(&self.envelope_digest.to_bytes());
        h.update(&(self.transcript.len() as u64).to_le_bytes());
        for e in &self.transcript {
            h.update(&e.tag.to_le_bytes());
            h.update(&e.command_digest.to_bytes());
            h.update(&[u8::from(e.motion_gated), u8::from(e.accepted)]);
            h.update(&(e.gate_verdict.len() as u64).to_le_bytes());
            h.update(e.gate_verdict.as_bytes());
            match &e.operator_id {
                Some(op) => {
                    h.update(&[1]);
                    h.update(&(op.len() as u64).to_le_bytes());
                    h.update(op.as_bytes());
                }
                None => h.update(&[0]),
            }
            match e.error_code {
                Some(ec) => {
                    h.update(&[1]);
                    h.update(&(ec.len() as u64).to_le_bytes());
                    h.update(ec.as_bytes());
                }
                None => h.update(&[0]),
            }
            h.update(&(e.wire_responses.len() as u64).to_le_bytes());
            for line in &e.wire_responses {
                h.update(&(line.len() as u64).to_le_bytes());
                h.update(line.as_bytes());
            }
        }
        h.update(&(self.probe_points.len() as u64).to_le_bytes());
        for pt in &self.probe_points {
            let bytes =
                pt.to_json().map_err(|e| IppError::PackageError { detail: format!("probe point encode: {e}") })?;
            h.update(&(bytes.len() as u64).to_le_bytes());
            h.update(&bytes);
        }
        Ok(Digest::from_bytes(h.finish()))
    }

    /// Parses and executes one raw ASCII I++ DME wire line with optional `H1` [`MotionGateToken`].
    pub fn execute_wire_line(
        &mut self,
        line: &str,
        gate_token: Option<&MotionGateToken>,
    ) -> Result<Vec<IppResponse>, IppError> {
        let cmd = parse_command_line(line)?;
        Ok(self.execute(&cmd, gate_token))
    }

    /// Executes one parsed [`TaggedCommand`] with optional `H1` [`MotionGateToken`], returning
    /// the ordered I++ DME server response frames (`&`, `#`, `%`, or `! Error(...)`).
    pub fn execute(&mut self, cmd: &TaggedCommand, gate_token: Option<&MotionGateToken>) -> Vec<IppResponse> {
        let tag = cmd.tag;
        let cmd_digest = cmd.command.canonical_digest();
        let motion_gated = cmd.command.requires_motion_gate();
        let op_display = gate_token.map(|t| {
            let s = t.operator_id.as_display();
            s.chars().take(MAX_OPERATOR_DISPLAY_CHARS).collect::<String>()
        });

        // Enforce 5-digit tag range `1..=99_999` and strictly monotonic, never-reused client tags.
        if tag == 0 || tag > MAX_CLIENT_TAG || tag <= self.last_tag || self.spent_tags.contains(&tag) {
            let err =
                IppError::BadTag { reason: "command tag must be in 1..=99999, strictly increasing, and never reused" };
            if motion_gated {
                self.denied_motion_count += 1;
            }
            return self.record_error(tag, &cmd.command, cmd_digest, motion_gated, "tag_rejected", op_display, &err);
        }
        self.last_tag = tag;
        self.spent_tags.insert(tag);

        // Mandatory H1 motion gate BEFORE any physical axis/probe/rack action!
        let gate_verdict = if motion_gated {
            match gate_token {
                None => {
                    self.denied_motion_count += 1;
                    let err = IppError::MotionGateDenied { reason: "missing_h1_motion_token" };
                    return self.record_error(tag, &cmd.command, cmd_digest, true, "denied_missing", None, &err);
                }
                Some(tok) => {
                    if let Err(err) = self.authority.verify(tok, cmd) {
                        self.denied_motion_count += 1;
                        return self.record_error(
                            tag,
                            &cmd.command,
                            cmd_digest,
                            true,
                            "denied_invalid",
                            op_display,
                            &err,
                        );
                    }
                    "authorized"
                }
            }
        } else {
            "not_required"
        };

        // Dispatch command under strict CMM state machine.
        match self.dispatch(tag, &cmd.command) {
            Ok(responses) => {
                let wire_responses: Vec<String> = responses.iter().map(IppResponse::to_wire_line).collect();
                self.transcript.push(TranscriptEntry {
                    tag,
                    command_name: cmd.command.name(),
                    command_digest: cmd_digest,
                    motion_gated,
                    gate_verdict,
                    operator_id: op_display,
                    accepted: true,
                    error_code: None,
                    wire_responses,
                });
                responses
            }
            Err(err) => {
                if matches!(err, IppError::CollisionDetected { .. }) && self.state != SessionState::Faulted {
                    self.pre_fault_state = self.state;
                    self.state = SessionState::Faulted;
                }
                if motion_gated {
                    self.denied_motion_count += 1;
                }
                self.record_error(tag, &cmd.command, cmd_digest, motion_gated, gate_verdict, op_display, &err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_error(
        &mut self,
        tag: u32,
        cmd: &IppCommand,
        cmd_digest: Digest,
        motion_gated: bool,
        gate_verdict: &'static str,
        operator_id: Option<String>,
        err: &IppError,
    ) -> Vec<IppResponse> {
        let resp =
            IppResponse::Error { tag, severity: err.ipp_severity(), code: err.ipp_code(), message: err.to_string() };
        let wire_responses = vec![resp.to_wire_line()];
        self.transcript.push(TranscriptEntry {
            tag,
            command_name: cmd.name(),
            command_digest: cmd_digest,
            motion_gated,
            gate_verdict,
            operator_id,
            accepted: false,
            error_code: Some(err.code()),
            wire_responses,
        });
        vec![resp]
    }

    fn dispatch(&mut self, tag: u32, cmd: &IppCommand) -> Result<Vec<IppResponse>, IppError> {
        // Only ClearAllErrors or EndSession are allowed while Faulted.
        if self.state == SessionState::Faulted && !matches!(cmd, IppCommand::ClearAllErrors | IppCommand::EndSession) {
            return Err(IppError::StateViolation {
                state: self.state.as_str(),
                detail: "CMM is faulted; execute ClearAllErrors() first",
            });
        }

        match cmd {
            IppCommand::StartSession => {
                if self.state != SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "StartSession requires Idle state",
                    });
                }
                self.state = SessionState::SessionOpen;
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::EndSession => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "no active session to end",
                    });
                }
                self.state = SessionState::Idle;
                self.active_tip = None;
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::ClearAllErrors => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation { state: self.state.as_str(), detail: "session not started" });
                }
                if self.state == SessionState::Faulted {
                    self.state = self.pre_fault_state;
                }
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::Home => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "Home requires an open session",
                    });
                }
                self.envelope.check_segment(self.head_pos_m, self.envelope.home_m)?;
                self.head_pos_m = self.envelope.home_m;
                if self.state == SessionState::SessionOpen {
                    self.state = SessionState::Homed;
                }
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::EnumTools => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "EnumTools requires an open session",
                    });
                }
                let mut resps = vec![IppResponse::Ack { tag }];
                for t in &self.tips {
                    // Match `select_tip` qualification criterion exactly.
                    let q_flag = if t.qualification_ref.as_ref().is_some_and(DeviceText::is_complete_reference) {
                        "Qualified"
                    } else {
                        "Unqualified"
                    };
                    resps.push(IppResponse::Data {
                        tag,
                        payload: format!(
                            "EnumTools(\"{}\", {:.6}, \"{}\")",
                            t.tip_id.as_display().replace('"', "'"),
                            t.radius.value() * 1000.0,
                            q_flag
                        ),
                    });
                }
                resps.push(IppResponse::Complete { tag });
                Ok(resps)
            }
            IppCommand::ChangeTool { tip_id } => {
                if !matches!(self.state, SessionState::Homed | SessionState::ToolReady) {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "ChangeTool requires Homed or ToolReady state",
                    });
                }
                let selected = select_tip(&self.tips, tip_id)
                    .map_err(|_| IppError::TipNotQualified { tip_id: tip_id.as_display() })?
                    .clone();
                self.active_tip = Some(selected);
                self.state = SessionState::ToolReady;
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::SetCoordSystem { csy } => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "SetCoordSystem requires an open session",
                    });
                }
                self.active_csy = *csy;
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::SetCsyTransformation { origin_mm, angles_deg } => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "SetCsyTransformation requires an open session",
                    });
                }
                if !finite3(*origin_mm) || !finite3(*angles_deg) {
                    return Err(IppError::InvalidArgument {
                        field: "SetCsyTransformation",
                        detail: "origin_mm and angles_deg must be finite".to_owned(),
                    });
                }
                self.part_origin_m = mm3_to_m(*origin_mm);
                self.part_rot = euler_zyx_deg(*angles_deg);
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::OnMoveReportE { report_x, report_y, report_z, report_ijk } => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "OnMoveReportE requires an open session",
                    });
                }
                self.report_mask = (*report_x, *report_y, *report_z, *report_ijk);
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::GetProp { keys } => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "GetProp requires an open session",
                    });
                }
                let mut items = Vec::with_capacity(keys.len());
                for k in keys {
                    let val_mm = match k {
                        PropKey::GoToSpeedMmS => self.props.goto_speed_m_s * 1000.0,
                        PropKey::PtMeasSpeedMmS => self.props.ptmeas_speed_m_s * 1000.0,
                        PropKey::PtMeasApproachMm => self.props.approach_m * 1000.0,
                        PropKey::PtMeasSearchMm => self.props.search_m * 1000.0,
                        PropKey::PtMeasRetractMm => self.props.retract_m * 1000.0,
                    };
                    items.push(format!("{}({val_mm:.6})", k.as_str()));
                }
                Ok(vec![
                    IppResponse::Ack { tag },
                    IppResponse::Data { tag, payload: items.join(", ") },
                    IppResponse::Complete { tag },
                ])
            }
            IppCommand::SetProp { entries } => {
                if self.state == SessionState::Idle {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "SetProp requires an open session",
                    });
                }
                if entries.is_empty() {
                    return Err(IppError::InvalidArgument {
                        field: "SetProp",
                        detail: "must provide at least one property entry".to_owned(),
                    });
                }
                let mut next = self.props;
                for &(k, val_mm) in entries {
                    if !val_mm.is_finite() || val_mm <= 0.0 {
                        return Err(IppError::InvalidArgument {
                            field: "SetProp",
                            detail: "property value must be finite and > 0".to_owned(),
                        });
                    }
                    let val_m = val_mm / 1000.0;
                    if !val_m.is_finite() || val_m <= 0.0 {
                        return Err(IppError::InvalidArgument {
                            field: "SetProp",
                            detail: "property value underflows or overflows SI metres".to_owned(),
                        });
                    }
                    match k {
                        PropKey::GoToSpeedMmS => {
                            if val_m > self.envelope.max_goto_speed_m_s {
                                return Err(IppError::EnvelopeExceeded {
                                    detail: format!(
                                        "GoTo speed {val_m:.4} m/s exceeds cap {:.4} m/s",
                                        self.envelope.max_goto_speed_m_s
                                    ),
                                });
                            }
                            next.goto_speed_m_s = val_m;
                        }
                        PropKey::PtMeasSpeedMmS => {
                            if val_m > self.envelope.max_meas_speed_m_s {
                                return Err(IppError::EnvelopeExceeded {
                                    detail: format!(
                                        "PtMeas speed {val_m:.4} m/s exceeds cap {:.4} m/s",
                                        self.envelope.max_meas_speed_m_s
                                    ),
                                });
                            }
                            next.ptmeas_speed_m_s = val_m;
                        }
                        PropKey::PtMeasApproachMm => next.approach_m = val_m,
                        PropKey::PtMeasSearchMm => next.search_m = val_m,
                        PropKey::PtMeasRetractMm => next.retract_m = val_m,
                    }
                }
                self.props = next;
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::GoTo { x_mm, y_mm, z_mm } => {
                if self.state != SessionState::ToolReady {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "GoTo requires ToolReady state",
                    });
                }
                for opt in [x_mm, y_mm, z_mm] {
                    if opt.is_some_and(|v| !v.is_finite()) {
                        return Err(IppError::InvalidArgument {
                            field: "GoTo",
                            detail: "target coordinate must be finite".to_owned(),
                        });
                    }
                }
                let cur_active = self.machine_to_active_m(self.head_pos_m);
                let target_active = [
                    x_mm.map_or(cur_active[0], |v| v / 1000.0),
                    y_mm.map_or(cur_active[1], |v| v / 1000.0),
                    z_mm.map_or(cur_active[2], |v| v / 1000.0),
                ];
                let target_machine = self.active_to_machine_m(target_active);
                self.envelope.check_segment(self.head_pos_m, target_machine)?;
                self.head_pos_m = target_machine;
                Ok(vec![IppResponse::Ack { tag }, IppResponse::Complete { tag }])
            }
            IppCommand::PtMeas { x_mm, y_mm, z_mm, ijk } => {
                if self.state != SessionState::ToolReady {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "PtMeas requires ToolReady state",
                    });
                }
                if !finite3([*x_mm, *y_mm, *z_mm]) || !finite3(*ijk) {
                    return Err(IppError::InvalidArgument {
                        field: "PtMeas",
                        detail: "target and IJK must be finite".to_owned(),
                    });
                }
                let nom_m = self.active_to_machine_m(mm3_to_m([*x_mm, *y_mm, *z_mm]));
                let ijk_m = self.active_dir_to_machine(*ijk);
                let (pt, hit_m, hit_n_m) = self.measure_single_point(nom_m, ijk_m)?;
                self.probe_points.push(pt);
                let data = self.format_point_report(hit_m, hit_n_m);
                Ok(vec![
                    IppResponse::Ack { tag },
                    IppResponse::Data { tag, payload: data },
                    IppResponse::Complete { tag },
                ])
            }
            IppCommand::ScanOnCircle { center_mm, start_mm, axis_ijk, delta_deg, step_w_mm } => {
                if self.state != SessionState::ToolReady {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "ScanOnCircle requires ToolReady state",
                    });
                }
                if !finite3(*center_mm)
                    || !finite3(*start_mm)
                    || !finite3(*axis_ijk)
                    || !delta_deg.is_finite()
                    || *delta_deg == 0.0
                    || delta_deg.abs() > 360.0
                    || !step_w_mm.is_finite()
                    || *step_w_mm <= 0.0
                {
                    return Err(IppError::InvalidArgument {
                        field: "ScanOnCircle",
                        detail: "invalid scan geometry, delta_deg, or step_w_mm".to_owned(),
                    });
                }
                let center_m = self.active_to_machine_m(mm3_to_m(*center_mm));
                let start_m = self.active_to_machine_m(mm3_to_m(*start_mm));
                let axis = normalize3(self.active_dir_to_machine(*axis_ijk)).ok_or_else(|| {
                    IppError::InvalidArgument { field: "ScanOnCircle.axis", detail: "degenerate axis".to_owned() }
                })?;
                let rel = sub3(start_m, center_m);
                let radial0 = sub3(rel, scale3(axis, dot3(rel, axis)));
                let r = norm3(radial0);
                if !r.is_finite() || r < 1e-6 {
                    return Err(IppError::InvalidArgument {
                        field: "ScanOnCircle.start",
                        detail: "start point coincides with scan axis".to_owned(),
                    });
                }
                let e1 = scale3(radial0, 1.0 / r);
                let e2 = normalize3(cross3(axis, e1)).ok_or_else(|| IppError::InvalidArgument {
                    field: "ScanOnCircle.axis",
                    detail: "degenerate scan plane".to_owned(),
                })?;
                let delta_rad = delta_deg.to_radians();
                let arc_len_mm = (r * 1000.0) * delta_rad.abs();
                let full_circle = delta_deg.abs() >= 360.0 - 1e-9;
                let (n_steps, n_pts) = checked_scan_counts(arc_len_mm, *step_w_mm, !full_circle)?;

                let mut resps = vec![IppResponse::Ack { tag }];
                let mut new_pts = Vec::with_capacity(n_pts);
                let saved_head = self.head_pos_m;
                let saved_clock = self.clock_ns;
                for k in 0..n_pts {
                    let frac = if full_circle { (k as f64) / (n_pts as f64) } else { (k as f64) / (n_steps as f64) };
                    let th = delta_rad * frac;
                    let u_rad = add3(scale3(e1, th.cos()), scale3(e2, th.sin()));
                    let nom_m = add3(center_m, scale3(u_rad, r));
                    let probe_res = match self.measure_single_point(nom_m, u_rad) {
                        Ok(res) => Ok(res),
                        Err(IppError::TargetMiss { .. }) => self.measure_single_point(nom_m, scale3(u_rad, -1.0)),
                        Err(e) => Err(e),
                    };
                    match probe_res {
                        Ok((pt, hit_m, hit_n_m)) => {
                            resps.push(IppResponse::Data { tag, payload: self.format_point_report(hit_m, hit_n_m) });
                            new_pts.push(pt);
                        }
                        Err(e) => {
                            self.head_pos_m = saved_head;
                            self.clock_ns = saved_clock;
                            return Err(e);
                        }
                    }
                }
                self.probe_points.extend(new_pts);
                resps.push(IppResponse::Complete { tag });
                Ok(resps)
            }
            IppCommand::ScanOnLine { start_mm, end_mm, approach_ijk, step_w_mm } => {
                if self.state != SessionState::ToolReady {
                    return Err(IppError::StateViolation {
                        state: self.state.as_str(),
                        detail: "ScanOnLine requires ToolReady state",
                    });
                }
                if !finite3(*start_mm)
                    || !finite3(*end_mm)
                    || !finite3(*approach_ijk)
                    || !step_w_mm.is_finite()
                    || *step_w_mm <= 0.0
                {
                    return Err(IppError::InvalidArgument {
                        field: "ScanOnLine",
                        detail: "invalid scan geometry or step_w_mm".to_owned(),
                    });
                }
                let span_mm = sub3(*end_mm, *start_mm);
                let len_mm = norm3(span_mm);
                if !len_mm.is_finite() || len_mm < 1e-6 {
                    return Err(IppError::InvalidArgument {
                        field: "ScanOnLine",
                        detail: "start and end points are identical or overflow".to_owned(),
                    });
                }
                let (n_steps, n_pts) = checked_scan_counts(len_mm, *step_w_mm, true)?;

                let start_m = self.active_to_machine_m(mm3_to_m(*start_mm));
                let end_m = self.active_to_machine_m(mm3_to_m(*end_mm));
                let ijk_m = normalize3(self.active_dir_to_machine(*approach_ijk)).ok_or_else(|| {
                    IppError::InvalidArgument { field: "ScanOnLine.IJK", detail: "degenerate approach".to_owned() }
                })?;
                let span_m = sub3(end_m, start_m);

                let mut resps = vec![IppResponse::Ack { tag }];
                let mut new_pts = Vec::with_capacity(n_pts);
                let saved_head = self.head_pos_m;
                let saved_clock = self.clock_ns;
                for k in 0..n_pts {
                    let frac = (k as f64) / (n_steps as f64);
                    let nom_m = add3(start_m, scale3(span_m, frac));
                    match self.measure_single_point(nom_m, ijk_m) {
                        Ok((pt, hit_m, hit_n_m)) => {
                            resps.push(IppResponse::Data { tag, payload: self.format_point_report(hit_m, hit_n_m) });
                            new_pts.push(pt);
                        }
                        Err(e) => {
                            self.head_pos_m = saved_head;
                            self.clock_ns = saved_clock;
                            return Err(e);
                        }
                    }
                }
                self.probe_points.extend(new_pts);
                resps.push(IppResponse::Complete { tag });
                Ok(resps)
            }
        }
    }

    fn measure_single_point(
        &mut self,
        nom_m: [f64; 3],
        approach_ijk_m: [f64; 3],
    ) -> Result<(ProbePoint, [f64; 3], [f64; 3]), IppError> {
        let tip = self
            .active_tip
            .as_ref()
            .ok_or(IppError::StateViolation { state: self.state.as_str(), detail: "no active qualified stylus" })?;
        let ijk = normalize3(approach_ijk_m).ok_or_else(|| IppError::InvalidArgument {
            field: "IJK",
            detail: "degenerate approach vector".to_owned(),
        })?;
        let standoff_m = add3(nom_m, scale3(ijk, self.props.approach_m));
        self.envelope.check_segment(self.head_pos_m, standoff_m)?;

        let ray_dir = scale3(ijk, -1.0);
        let max_t = self.props.approach_m + self.props.search_m;

        let mut best: Option<(f64, [f64; 3], [f64; 3])> = None;
        for target in &self.targets {
            if let Some((t, hit, n)) = target.intersect(standoff_m, ray_dir, ijk, max_t) {
                if best.as_ref().is_none_or(|b| t < b.0) {
                    best = Some((t, hit, n));
                }
            }
        }
        let Some((_, hit_m, hit_n_m)) = best else {
            return Err(IppError::TargetMiss {
                detail: "probe ray missed all virtual workpiece surfaces within search distance",
            });
        };
        let retract_m = add3(hit_m, scale3(ijk, self.props.retract_m));
        self.envelope.check_segment(standoff_m, hit_m)?;
        self.envelope.check_segment(hit_m, retract_m)?;

        let unit_n = normalize3(hit_n_m)
            .ok_or_else(|| IppError::PackageError { detail: "non-unit surface normal".to_owned() })?;
        let direction = UnitVector3::new(unit_n[0], unit_n[1], unit_n[2])
            .map_err(|e| IppError::PackageError { detail: format!("UnitVector3: {e}") })?;
        let position = [
            Quantity::new(hit_m[0], SiUnit::Metre).map_err(|e| IppError::PackageError { detail: format!("{e}") })?,
            Quantity::new(hit_m[1], SiUnit::Metre).map_err(|e| IppError::PackageError { detail: format!("{e}") })?,
            Quantity::new(hit_m[2], SiUnit::Metre).map_err(|e| IppError::PackageError { detail: format!("{e}") })?,
        ];

        let next_clock = self.clock_ns.saturating_add(self.clock_step_ns);
        let probe_pt = ProbePoint {
            frame: self.machine_frame,
            position,
            direction,
            tip_id: tip.tip_id.clone(),
            tip_radius: tip.radius,
            t_dev: Some(next_clock),
            t_host: next_clock,
            quality: Some(1.0),
            compensated: true,
        };
        probe_pt.validate().map_err(|e| IppError::PackageError { detail: format!("ProbePoint invalid: {e}") })?;
        self.clock_ns = next_clock;
        self.head_pos_m = retract_m;
        Ok((probe_pt, hit_m, unit_n))
    }

    fn format_point_report(&self, hit_m: [f64; 3], hit_n_m: [f64; 3]) -> String {
        let p_active = self.machine_to_active_m(hit_m);
        let n_active = self.machine_dir_to_active(hit_n_m);
        let (rx, ry, rz, rijk) = self.report_mask;
        let mut fields = Vec::new();
        if rx {
            fields.push(format!("X({:.6})", p_active[0] * 1000.0));
        }
        if ry {
            fields.push(format!("Y({:.6})", p_active[1] * 1000.0));
        }
        if rz {
            fields.push(format!("Z({:.6})", p_active[2] * 1000.0));
        }
        if rijk {
            fields.push(format!("IJK({:.9}, {:.9}, {:.9})", n_active[0], n_active[1], n_active[2]));
        }
        fields.join(", ")
    }

    fn active_to_machine_m(&self, p: [f64; 3]) -> [f64; 3] {
        match self.active_csy {
            CoordSystem::MachineCsy => p,
            CoordSystem::PartCsy => add3(self.part_origin_m, mat_vec(&self.part_rot, p)),
        }
    }

    fn machine_to_active_m(&self, p: [f64; 3]) -> [f64; 3] {
        match self.active_csy {
            CoordSystem::MachineCsy => p,
            CoordSystem::PartCsy => mat_t_vec(&self.part_rot, sub3(p, self.part_origin_m)),
        }
    }

    fn active_dir_to_machine(&self, v: [f64; 3]) -> [f64; 3] {
        match self.active_csy {
            CoordSystem::MachineCsy => v,
            CoordSystem::PartCsy => mat_vec(&self.part_rot, v),
        }
    }

    fn machine_dir_to_active(&self, v: [f64; 3]) -> [f64; 3] {
        match self.active_csy {
            CoordSystem::MachineCsy => v,
            CoordSystem::PartCsy => mat_t_vec(&self.part_rot, v),
        }
    }
}

/// Computes bounded `(n_steps, n_pts)` safely before any float-to-integer conversion so hostile
/// tiny `step_w_mm` (e.g. `1e-322`) or huge span lengths never overflow or panic.
fn checked_scan_counts(span_mm: f64, step_w_mm: f64, include_endpoint: bool) -> Result<(usize, usize), IppError> {
    if !span_mm.is_finite() || span_mm <= 0.0 || !step_w_mm.is_finite() || step_w_mm <= 0.0 {
        return Err(IppError::InvalidArgument {
            field: "step_w_mm",
            detail: "scan span and step_w_mm must be finite and > 0".to_owned(),
        });
    }
    let ratio = span_mm / step_w_mm;
    if !ratio.is_finite() || ratio > (MAX_SCAN_POINTS as f64) {
        return Err(IppError::InvalidArgument {
            field: "step_w_mm",
            detail: format!("scan point count exceeds MAX_SCAN_POINTS ({MAX_SCAN_POINTS})"),
        });
    }
    let raw_steps = ratio.ceil();
    if !raw_steps.is_finite() || raw_steps > (MAX_SCAN_POINTS as f64) {
        return Err(IppError::InvalidArgument {
            field: "step_w_mm",
            detail: format!("scan point count exceeds MAX_SCAN_POINTS ({MAX_SCAN_POINTS})"),
        });
    }
    let n_steps = (raw_steps as usize).max(1);
    let n_pts = if include_endpoint {
        n_steps.checked_add(1).ok_or_else(|| IppError::InvalidArgument {
            field: "step_w_mm",
            detail: "scan point count overflow".to_owned(),
        })?
    } else {
        n_steps
    };
    if n_pts > MAX_SCAN_POINTS {
        return Err(IppError::InvalidArgument {
            field: "step_w_mm",
            detail: format!("scan requires {n_pts} points, exceeding MAX_SCAN_POINTS ({MAX_SCAN_POINTS})"),
        });
    }
    Ok((n_steps, n_pts))
}

fn mm3_to_m(v_mm: [f64; 3]) -> [f64; 3] {
    [v_mm[0] / 1000.0, v_mm[1] / 1000.0, v_mm[2] / 1000.0]
}

fn finite3(v: [f64; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale3(v: [f64; 3], s: f64) -> [f64; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm3(v: [f64; 3]) -> f64 {
    dot3(v, v).sqrt()
}

fn normalize3(v: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm3(v);
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    let u = [v[0] / n, v[1] / n, v[2] / n];
    if finite3(u) {
        Some(u)
    } else {
        None
    }
}

fn mat_vec(r: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [dot3(r[0], v), dot3(r[1], v), dot3(r[2], v)]
}

fn mat_t_vec(r: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        r[0][0] * v[0] + r[1][0] * v[1] + r[2][0] * v[2],
        r[0][1] * v[0] + r[1][1] * v[1] + r[2][1] * v[2],
        r[0][2] * v[0] + r[1][2] * v[1] + r[2][2] * v[2],
    ]
}

/// Orthonormal ZYX Euler rotation `Rz(phi) * Ry(psi) * Rx(theta)` from degrees.
fn euler_zyx_deg(angles_deg: [f64; 3]) -> [[f64; 3]; 3] {
    let (st, ct) = angles_deg[0].to_radians().sin_cos();
    let (sp, cp) = angles_deg[1].to_radians().sin_cos();
    let (sf, cf) = angles_deg[2].to_radians().sin_cos();
    [
        [cf * cp, cf * sp * st - sf * ct, cf * sp * ct + sf * st],
        [sf * cp, sf * sp * st + cf * ct, sf * sp * ct - cf * st],
        [-sp, cp * st, cp * ct],
    ]
}
