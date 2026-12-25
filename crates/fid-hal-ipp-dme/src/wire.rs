//! Clean-room bounded I++ DME v1.4+ ASCII wire command parser and response encoder.
//!
//! Wire format overview (clean-room implementation of I++ DME ASCII framing):
//! - Client command: `<5-digit-tag> <CommandName>(<args>)` (e.g. `00001 StartSession()`,
//!   `00004 PtMeas(X(10.0), Y(20.0), Z(5.0), IJK(0, 0, 1))`).
//! - Server responses:
//!   - `<tag:05> &` (Acknowledge)
//!   - `<tag:05> # <data>` (Data record)
//!   - `<tag:05> %` (Command complete)
//!   - `<tag:05> ! Error(<sev>, <code:04>, "<msg>")` (Error)
//!
//! All coordinates on the I++ DME wire are in millimetres (`mm`) and speeds in `mm/s`;
//! [`TaggedCommand`] records the canonical wire values and helper methods convert to SI
//! metres (`m`, `m/s`) deterministically.

use fid_hal_idl::UntrustedText;
use fid_kci::kci::Sha256;
use fid_types::Digest;

use crate::error::IppError;

/// Maximum accepted ASCII command line length (4 KiB).
pub const MAX_LINE_BYTES: usize = 4096;
/// Maximum accepted string argument length inside a command (128 bytes).
pub const MAX_ARG_STRING_BYTES: usize = 128;
/// Maximum scan points permitted in a single `ScanOnCircle` or `ScanOnLine` command.
pub const MAX_SCAN_POINTS: usize = 4096;
/// Domain tag for canonical I++ DME command digests bound into `H1` motion-gate tokens.
pub const COMMAND_DIGEST_TAG: &[u8; 8] = b"FIDCMD01";

/// Coordinate system selector for `SetCoordSystem`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordSystem {
    MachineCsy,
    PartCsy,
}

impl CoordSystem {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MachineCsy => "MachineCsy",
            Self::PartCsy => "PartCsy",
        }
    }
}

/// Supported CMM controller property keys for `GetProp` / `SetProp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PropKey {
    GoToSpeedMmS,
    PtMeasSpeedMmS,
    PtMeasApproachMm,
    PtMeasSearchMm,
    PtMeasRetractMm,
}

impl PropKey {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "Tool.GoToPar.Speed" => Some(Self::GoToSpeedMmS),
            "Tool.PtMeasPar.Speed" => Some(Self::PtMeasSpeedMmS),
            "Tool.PtMeasPar.Approach" => Some(Self::PtMeasApproachMm),
            "Tool.PtMeasPar.Search" => Some(Self::PtMeasSearchMm),
            "Tool.PtMeasPar.Retract" => Some(Self::PtMeasRetractMm),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GoToSpeedMmS => "Tool.GoToPar.Speed",
            Self::PtMeasSpeedMmS => "Tool.PtMeasPar.Speed",
            Self::PtMeasApproachMm => "Tool.PtMeasPar.Approach",
            Self::PtMeasSearchMm => "Tool.PtMeasPar.Search",
            Self::PtMeasRetractMm => "Tool.PtMeasPar.Retract",
        }
    }
}

/// Parsed I++ DME v1.4+ client command verb and typed parameters (wire units: mm, mm/s, deg).
#[derive(Debug, Clone, PartialEq)]
pub enum IppCommand {
    StartSession,
    EndSession,
    Home,
    ClearAllErrors,
    EnumTools,
    ChangeTool {
        tip_id: UntrustedText,
    },
    SetCoordSystem {
        csy: CoordSystem,
    },
    SetCsyTransformation {
        /// Part CSY origin in MachineCsy (mm).
        origin_mm: [f64; 3],
        /// ZYX Euler rotation angles in degrees (`theta`, `psi`, `phi`).
        angles_deg: [f64; 3],
    },
    OnMoveReportE {
        report_x: bool,
        report_y: bool,
        report_z: bool,
        report_ijk: bool,
    },
    GoTo {
        x_mm: Option<f64>,
        y_mm: Option<f64>,
        z_mm: Option<f64>,
    },
    PtMeas {
        x_mm: f64,
        y_mm: f64,
        z_mm: f64,
        /// Outward surface normal / approach unit vector `[i, j, k]`.
        ijk: [f64; 3],
    },
    ScanOnCircle {
        center_mm: [f64; 3],
        start_mm: [f64; 3],
        axis_ijk: [f64; 3],
        /// Total angular sweep in degrees (non-zero, `|delta_deg| <= 360.0`).
        delta_deg: f64,
        /// Step spacing along circumference in mm (`> 0`).
        step_w_mm: f64,
    },
    ScanOnLine {
        start_mm: [f64; 3],
        end_mm: [f64; 3],
        /// Outward surface normal / approach unit vector `[i, j, k]`.
        approach_ijk: [f64; 3],
        /// Step spacing along line in mm (`> 0`).
        step_w_mm: f64,
    },
    GetProp {
        keys: Vec<PropKey>,
    },
    SetProp {
        entries: Vec<(PropKey, f64)>,
    },
}

impl IppCommand {
    /// True for EVERY command that causes physical CMM axis/probe/rack motion (`H1` gate).
    pub const fn requires_motion_gate(&self) -> bool {
        matches!(
            self,
            Self::Home
                | Self::ChangeTool { .. }
                | Self::GoTo { .. }
                | Self::PtMeas { .. }
                | Self::ScanOnCircle { .. }
                | Self::ScanOnLine { .. }
        )
    }

    /// Canonical command verb name.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::StartSession => "StartSession",
            Self::EndSession => "EndSession",
            Self::Home => "Home",
            Self::ClearAllErrors => "ClearAllErrors",
            Self::EnumTools => "EnumTools",
            Self::ChangeTool { .. } => "ChangeTool",
            Self::SetCoordSystem { .. } => "SetCoordSystem",
            Self::SetCsyTransformation { .. } => "SetCsyTransformation",
            Self::OnMoveReportE { .. } => "OnMoveReportE",
            Self::GoTo { .. } => "GoTo",
            Self::PtMeas { .. } => "PtMeas",
            Self::ScanOnCircle { .. } => "ScanOnCircle",
            Self::ScanOnLine { .. } => "ScanOnLine",
            Self::GetProp { .. } => "GetProp",
            Self::SetProp { .. } => "SetProp",
        }
    }

    /// Deterministic domain-tagged SHA-256 digest of this command's canonical semantics, bound
    /// directly into `H1` [`crate::gate::MotionGateToken`] verification.
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(COMMAND_DIGEST_TAG);
        let name = self.name();
        h.update(&(name.len() as u64).to_le_bytes());
        h.update(name.as_bytes());
        let feed_f64 = |h: &mut Sha256, v: f64| {
            // Normalize -0.0 -> +0.0 for canonical bit representation.
            let norm = if v == 0.0 { 0.0_f64 } else { v };
            h.update(&norm.to_bits().to_le_bytes());
        };
        match self {
            Self::StartSession | Self::EndSession | Self::Home | Self::ClearAllErrors | Self::EnumTools => {}
            Self::ChangeTool { tip_id } => {
                let d = tip_id.as_display();
                h.update(&(d.len() as u64).to_le_bytes());
                h.update(d.as_bytes());
            }
            Self::SetCoordSystem { csy } => h.update(csy.as_str().as_bytes()),
            Self::SetCsyTransformation { origin_mm, angles_deg } => {
                for &v in origin_mm.iter().chain(angles_deg.iter()) {
                    feed_f64(&mut h, v);
                }
            }
            Self::OnMoveReportE { report_x, report_y, report_z, report_ijk } => {
                h.update(&[u8::from(*report_x), u8::from(*report_y), u8::from(*report_z), u8::from(*report_ijk)]);
            }
            Self::GoTo { x_mm, y_mm, z_mm } => {
                for opt in [x_mm, y_mm, z_mm] {
                    match opt {
                        Some(v) => {
                            h.update(&[1]);
                            feed_f64(&mut h, *v);
                        }
                        None => h.update(&[0]),
                    }
                }
            }
            Self::PtMeas { x_mm, y_mm, z_mm, ijk } => {
                for v in [*x_mm, *y_mm, *z_mm, ijk[0], ijk[1], ijk[2]] {
                    feed_f64(&mut h, v);
                }
            }
            Self::ScanOnCircle { center_mm, start_mm, axis_ijk, delta_deg, step_w_mm } => {
                for &v in center_mm.iter().chain(start_mm.iter()).chain(axis_ijk.iter()) {
                    feed_f64(&mut h, v);
                }
                feed_f64(&mut h, *delta_deg);
                feed_f64(&mut h, *step_w_mm);
            }
            Self::ScanOnLine { start_mm, end_mm, approach_ijk, step_w_mm } => {
                for &v in start_mm.iter().chain(end_mm.iter()).chain(approach_ijk.iter()) {
                    feed_f64(&mut h, v);
                }
                feed_f64(&mut h, *step_w_mm);
            }
            Self::GetProp { keys } => {
                h.update(&(keys.len() as u64).to_le_bytes());
                for k in keys {
                    h.update(k.as_str().as_bytes());
                    h.update(&[0]);
                }
            }
            Self::SetProp { entries } => {
                h.update(&(entries.len() as u64).to_le_bytes());
                for (k, v) in entries {
                    h.update(k.as_str().as_bytes());
                    h.update(&[0]);
                    feed_f64(&mut h, *v);
                }
            }
        }
        Digest::from_bytes(h.finish())
    }
}

/// A tagged I++ DME client command line.
#[derive(Debug, Clone, PartialEq)]
pub struct TaggedCommand {
    /// Strictly positive 5-digit tag (`1..=99_999`).
    pub tag: u32,
    pub command: IppCommand,
}

/// Encoded I++ DME server response frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IppResponse {
    Ack { tag: u32 },
    Data { tag: u32, payload: String },
    Complete { tag: u32 },
    Error { tag: u32, severity: u8, code: u16, message: String },
}

impl IppResponse {
    /// Formats one I++ DME ASCII wire response line (without trailing CRLF).
    pub fn to_wire_line(&self) -> String {
        match self {
            Self::Ack { tag } => format!("{tag:05} &"),
            Self::Data { tag, payload } => format!("{tag:05} # {payload}"),
            Self::Complete { tag } => format!("{tag:05} %"),
            Self::Error { tag, severity, code, message } => {
                let escaped = UntrustedText::new(message).as_display().replace('"', "'");
                format!("{tag:05} ! Error({severity}, {code:04}, \"{escaped}\")")
            }
        }
    }
}

/// Splits `s` on top-level commas (outside parentheses and double quotes).
fn split_top_level(s: &str) -> Result<Vec<&str>, IppError> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut in_quotes = false;
    let mut start = 0usize;
    for (i, b) in trimmed.bytes().enumerate() {
        match b {
            b'"' => in_quotes = !in_quotes,
            b'(' if !in_quotes => depth += 1,
            b')' if !in_quotes => {
                depth -= 1;
                if depth < 0 {
                    return Err(IppError::Syntax { detail: "unmatched ')'".to_owned() });
                }
            }
            b',' if !in_quotes && depth == 0 => {
                parts.push(trimmed[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if in_quotes || depth != 0 {
        return Err(IppError::Syntax { detail: "unclosed parenthesis or quote".to_owned() });
    }
    parts.push(trimmed[start..].trim());
    Ok(parts)
}

fn parse_finite_f64(tok: &str, field: &'static str) -> Result<f64, IppError> {
    let v: f64 = tok
        .trim()
        .parse()
        .map_err(|_| IppError::InvalidArgument { field, detail: "not a valid finite number".to_owned() })?;
    if !v.is_finite() {
        return Err(IppError::InvalidArgument { field, detail: "must be finite".to_owned() });
    }
    Ok(v)
}

fn parse_quoted_string(tok: &str, field: &'static str) -> Result<String, IppError> {
    let t = tok.trim();
    if t.len() < 2 || !t.starts_with('"') || !t.ends_with('"') {
        return Err(IppError::InvalidArgument { field, detail: "expected double-quoted string".to_owned() });
    }
    let inner = &t[1..t.len() - 1];
    if inner.is_empty() || inner.len() > MAX_ARG_STRING_BYTES || inner.contains('"') {
        return Err(IppError::InvalidArgument {
            field,
            detail: "quoted string empty, oversized, or contains unescaped quote".to_owned(),
        });
    }
    Ok(inner.to_owned())
}

fn split_call(expr: &str) -> Result<(&str, &str), IppError> {
    let t = expr.trim();
    let Some(open) = t.find('(') else {
        return Err(IppError::Syntax { detail: "expected 'Name(args)'".to_owned() });
    };
    if !t.ends_with(')') {
        return Err(IppError::Syntax { detail: "missing closing ')'".to_owned() });
    }
    let name = t[..open].trim();
    let args = &t[open + 1..t.len() - 1];
    if name.is_empty() {
        return Err(IppError::Syntax { detail: "empty call name".to_owned() });
    }
    Ok((name, args))
}

fn check_unit_ijk(ijk: [f64; 3]) -> Result<[f64; 3], IppError> {
    let n2 = (ijk[0] * ijk[0] + ijk[1] * ijk[1]) + ijk[2] * ijk[2];
    let n = n2.sqrt();
    if !n.is_finite() || (n - 1.0).abs() > 1e-6 {
        return Err(IppError::InvalidArgument {
            field: "IJK",
            detail: "direction vector must be unit length".to_owned(),
        });
    }
    Ok([ijk[0] / n, ijk[1] / n, ijk[2] / n])
}

/// Parses one bounded I++ DME ASCII client command line (`<tag:05> <Command>(<args>)`).
pub fn parse_command_line(line: &str) -> Result<TaggedCommand, IppError> {
    if line.len() > MAX_LINE_BYTES + 2 {
        return Err(IppError::LineTooLong { bytes: line.len(), max: MAX_LINE_BYTES });
    }
    let stripped = line.strip_suffix("\r\n").or_else(|| line.strip_suffix('\n')).unwrap_or(line);
    if stripped.len() > MAX_LINE_BYTES {
        return Err(IppError::LineTooLong { bytes: stripped.len(), max: MAX_LINE_BYTES });
    }
    if stripped.is_empty() || !stripped.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(IppError::InvalidCharacter);
    }
    let trimmed = stripped.trim();
    let Some((tag_str, rest)) = trimmed.split_once(' ') else {
        return Err(IppError::BadTag { reason: "expected '<5-digit-tag> <Command>(...)'" });
    };
    if tag_str.len() != 5 || !tag_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(IppError::BadTag { reason: "tag must be exactly 5 ASCII digits (00001..99999)" });
    }
    let tag: u32 = tag_str.parse().map_err(|_| IppError::BadTag { reason: "tag parse failed" })?;
    if tag == 0 {
        return Err(IppError::BadTag { reason: "tag 00000 is reserved; client tags must be >= 00001" });
    }

    let (verb, args_str) = split_call(rest)?;
    let args = split_top_level(args_str)?;

    let command = match verb {
        "StartSession" => {
            if !args.is_empty() {
                return Err(IppError::InvalidArgument {
                    field: "args",
                    detail: "StartSession takes 0 args".to_owned(),
                });
            }
            IppCommand::StartSession
        }
        "EndSession" => {
            if !args.is_empty() {
                return Err(IppError::InvalidArgument { field: "args", detail: "EndSession takes 0 args".to_owned() });
            }
            IppCommand::EndSession
        }
        "Home" => {
            if !args.is_empty() {
                return Err(IppError::InvalidArgument { field: "args", detail: "Home takes 0 args".to_owned() });
            }
            IppCommand::Home
        }
        "ClearAllErrors" => {
            if !args.is_empty() {
                return Err(IppError::InvalidArgument {
                    field: "args",
                    detail: "ClearAllErrors takes 0 args".to_owned(),
                });
            }
            IppCommand::ClearAllErrors
        }
        "EnumTools" => {
            if !args.is_empty() {
                return Err(IppError::InvalidArgument { field: "args", detail: "EnumTools takes 0 args".to_owned() });
            }
            IppCommand::EnumTools
        }
        "ChangeTool" => {
            if args.len() != 1 {
                return Err(IppError::InvalidArgument {
                    field: "tip_id",
                    detail: "ChangeTool requires exactly 1 quoted tool name".to_owned(),
                });
            }
            let name = parse_quoted_string(args[0], "tip_id")?;
            IppCommand::ChangeTool { tip_id: UntrustedText::new(&name) }
        }
        "SetCoordSystem" => {
            if args.len() != 1 {
                return Err(IppError::InvalidArgument {
                    field: "csy",
                    detail: "SetCoordSystem requires MachineCsy or PartCsy".to_owned(),
                });
            }
            let csy = match args[0] {
                "MachineCsy" => CoordSystem::MachineCsy,
                "PartCsy" => CoordSystem::PartCsy,
                _ => {
                    return Err(IppError::InvalidArgument {
                        field: "csy",
                        detail: "unsupported coordinate system (expected MachineCsy or PartCsy)".to_owned(),
                    });
                }
            };
            IppCommand::SetCoordSystem { csy }
        }
        "SetCsyTransformation" => {
            if args.len() != 7 || args[0] != "PartCsy" {
                return Err(IppError::InvalidArgument {
                    field: "SetCsyTransformation",
                    detail: "expected (PartCsy, x0, y0, z0, theta, psi, phi)".to_owned(),
                });
            }
            let origin_mm =
                [parse_finite_f64(args[1], "x0")?, parse_finite_f64(args[2], "y0")?, parse_finite_f64(args[3], "z0")?];
            let angles_deg = [
                parse_finite_f64(args[4], "theta")?,
                parse_finite_f64(args[5], "psi")?,
                parse_finite_f64(args[6], "phi")?,
            ];
            IppCommand::SetCsyTransformation { origin_mm, angles_deg }
        }
        "OnMoveReportE" => {
            if args.is_empty() || args.len() > 4 {
                return Err(IppError::InvalidArgument {
                    field: "OnMoveReportE",
                    detail: "must specify 1..=4 unique reported items".to_owned(),
                });
            }
            let (mut rx, mut ry, mut rz, mut rijk) = (false, false, false, false);
            for a in args {
                let (k, inner) = split_call(a)?;
                if !inner.trim().is_empty() {
                    return Err(IppError::InvalidArgument {
                        field: "OnMoveReportE",
                        detail: "report selectors take no arguments".to_owned(),
                    });
                }
                match k {
                    "X" if !rx => rx = true,
                    "Y" if !ry => ry = true,
                    "Z" if !rz => rz = true,
                    "IJK" if !rijk => rijk = true,
                    _ => {
                        return Err(IppError::InvalidArgument {
                            field: "OnMoveReportE",
                            detail: format!("duplicate or unsupported selector '{k}'"),
                        });
                    }
                }
            }
            IppCommand::OnMoveReportE { report_x: rx, report_y: ry, report_z: rz, report_ijk: rijk }
        }
        "GoTo" => {
            if args.is_empty() || args.len() > 3 {
                return Err(IppError::InvalidArgument {
                    field: "GoTo",
                    detail: "expected 1..=3 axis terms X(v), Y(v), Z(v)".to_owned(),
                });
            }
            let (mut x_mm, mut y_mm, mut z_mm) = (None, None, None);
            for a in args {
                let (k, inner) = split_call(a)?;
                match k {
                    "X" if x_mm.is_none() => x_mm = Some(parse_finite_f64(inner, "X")?),
                    "Y" if y_mm.is_none() => y_mm = Some(parse_finite_f64(inner, "Y")?),
                    "Z" if z_mm.is_none() => z_mm = Some(parse_finite_f64(inner, "Z")?),
                    _ => {
                        return Err(IppError::InvalidArgument {
                            field: "GoTo",
                            detail: "duplicate or unknown axis argument".to_owned(),
                        });
                    }
                }
            }
            IppCommand::GoTo { x_mm, y_mm, z_mm }
        }
        "PtMeas" => {
            if args.len() != 4 {
                return Err(IppError::InvalidArgument {
                    field: "PtMeas",
                    detail: "expected X(v), Y(v), Z(v), IJK(i, j, k)".to_owned(),
                });
            }
            let (mut x_mm, mut y_mm, mut z_mm, mut ijk) = (None, None, None, None);
            for a in args {
                let (k, inner) = split_call(a)?;
                match k {
                    "X" if x_mm.is_none() => x_mm = Some(parse_finite_f64(inner, "X")?),
                    "Y" if y_mm.is_none() => y_mm = Some(parse_finite_f64(inner, "Y")?),
                    "Z" if z_mm.is_none() => z_mm = Some(parse_finite_f64(inner, "Z")?),
                    "IJK" if ijk.is_none() => {
                        let iv = split_top_level(inner)?;
                        if iv.len() != 3 {
                            return Err(IppError::InvalidArgument {
                                field: "IJK",
                                detail: "IJK requires exactly 3 components".to_owned(),
                            });
                        }
                        let raw = [
                            parse_finite_f64(iv[0], "I")?,
                            parse_finite_f64(iv[1], "J")?,
                            parse_finite_f64(iv[2], "K")?,
                        ];
                        ijk = Some(check_unit_ijk(raw)?);
                    }
                    _ => {
                        return Err(IppError::InvalidArgument {
                            field: "PtMeas",
                            detail: "duplicate or unknown PtMeas argument".to_owned(),
                        });
                    }
                }
            }
            match (x_mm, y_mm, z_mm, ijk) {
                (Some(x_mm), Some(y_mm), Some(z_mm), Some(ijk)) => IppCommand::PtMeas { x_mm, y_mm, z_mm, ijk },
                _ => {
                    return Err(IppError::InvalidArgument {
                        field: "PtMeas",
                        detail: "PtMeas requires X, Y, Z, and IJK".to_owned(),
                    });
                }
            }
        }
        "ScanOnCircle" => {
            if args.len() != 11 {
                return Err(IppError::InvalidArgument {
                    field: "ScanOnCircle",
                    detail: "expected (cx, cy, cz, sx, sy, sz, i, j, k, delta_deg, step_w_mm)".to_owned(),
                });
            }
            let center_mm =
                [parse_finite_f64(args[0], "cx")?, parse_finite_f64(args[1], "cy")?, parse_finite_f64(args[2], "cz")?];
            let start_mm =
                [parse_finite_f64(args[3], "sx")?, parse_finite_f64(args[4], "sy")?, parse_finite_f64(args[5], "sz")?];
            let axis_ijk = check_unit_ijk([
                parse_finite_f64(args[6], "i")?,
                parse_finite_f64(args[7], "j")?,
                parse_finite_f64(args[8], "k")?,
            ])?;
            let delta_deg = parse_finite_f64(args[9], "delta_deg")?;
            let step_w_mm = parse_finite_f64(args[10], "step_w_mm")?;
            if delta_deg == 0.0 || delta_deg.abs() > 360.0 || step_w_mm <= 0.0 {
                return Err(IppError::InvalidArgument {
                    field: "ScanOnCircle",
                    detail: "require 0 < |delta_deg| <= 360 and step_w_mm > 0".to_owned(),
                });
            }
            IppCommand::ScanOnCircle { center_mm, start_mm, axis_ijk, delta_deg, step_w_mm }
        }
        "ScanOnLine" => {
            if args.len() != 10 {
                return Err(IppError::InvalidArgument {
                    field: "ScanOnLine",
                    detail: "expected (sx, sy, sz, ex, ey, ez, i, j, k, step_w_mm)".to_owned(),
                });
            }
            let start_mm =
                [parse_finite_f64(args[0], "sx")?, parse_finite_f64(args[1], "sy")?, parse_finite_f64(args[2], "sz")?];
            let end_mm =
                [parse_finite_f64(args[3], "ex")?, parse_finite_f64(args[4], "ey")?, parse_finite_f64(args[5], "ez")?];
            let approach_ijk = check_unit_ijk([
                parse_finite_f64(args[6], "i")?,
                parse_finite_f64(args[7], "j")?,
                parse_finite_f64(args[8], "k")?,
            ])?;
            let step_w_mm = parse_finite_f64(args[9], "step_w_mm")?;
            if step_w_mm <= 0.0 {
                return Err(IppError::InvalidArgument {
                    field: "ScanOnLine",
                    detail: "step_w_mm must be > 0".to_owned(),
                });
            }
            IppCommand::ScanOnLine { start_mm, end_mm, approach_ijk, step_w_mm }
        }
        "GetProp" => {
            if args.is_empty() || args.len() > 16 {
                return Err(IppError::InvalidArgument {
                    field: "GetProp",
                    detail: "expected 1..=16 property selectors".to_owned(),
                });
            }
            let mut keys = Vec::with_capacity(args.len());
            for a in args {
                let (k_str, inner) = split_call(a)?;
                if !inner.trim().is_empty() {
                    return Err(IppError::InvalidArgument {
                        field: "GetProp",
                        detail: "GetProp property selectors take empty '()'".to_owned(),
                    });
                }
                let key = PropKey::parse(k_str).ok_or_else(|| IppError::InvalidArgument {
                    field: "GetProp",
                    detail: format!("unknown property '{k_str}'"),
                })?;
                keys.push(key);
            }
            IppCommand::GetProp { keys }
        }
        "SetProp" => {
            if args.is_empty() || args.len() > 16 {
                return Err(IppError::InvalidArgument {
                    field: "SetProp",
                    detail: "expected 1..=16 property assignments".to_owned(),
                });
            }
            let mut entries = Vec::with_capacity(args.len());
            for a in args {
                let (k_str, inner) = split_call(a)?;
                let key = PropKey::parse(k_str).ok_or_else(|| IppError::InvalidArgument {
                    field: "SetProp",
                    detail: format!("unknown property '{k_str}'"),
                })?;
                let val = parse_finite_f64(inner, "prop_value")?;
                if val <= 0.0 {
                    return Err(IppError::InvalidArgument {
                        field: "SetProp",
                        detail: "controller speed/distance property must be > 0".to_owned(),
                    });
                }
                entries.push((key, val));
            }
            IppCommand::SetProp { entries }
        }
        other => return Err(IppError::UnknownCommand { name: other.to_owned() }),
    };

    Ok(TaggedCommand { tag, command })
}
