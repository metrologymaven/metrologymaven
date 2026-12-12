//! Target manifest (`benchmarks/targets.toml`), monotonic baseline ratchet
//! (`benchmarks/baseline.json`), and canonical JSON + Markdown scoreboard rendering
//! (pillar P7, spec node `PLAT.HW.SUITE.NSTAR`, D-056).

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};

/// Largest TOML, JSON, or prose file accepted by the harness (4 MiB).
pub const MAX_CONFIG_BYTES: usize = 4 * 1024 * 1024;
/// Maximum JSON nesting depth accepted.
pub const MAX_JSON_DEPTH: usize = 32;
/// Scoreboard JSON schema version.
pub const SCOREBOARD_SCHEMA: u32 = 1;
/// Baseline JSON schema version.
pub const BASELINE_SCHEMA: u32 = 1;

/// Typed harness errors with stable `NS-*` codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NorthStarError {
    pub code: &'static str,
    pub message: String,
}

impl NorthStarError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl fmt::Display for NorthStarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for NorthStarError {}

/// Optimisation direction for a benchmark metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    LowerIsBetter,
    HigherIsBetter,
}

impl Direction {
    pub fn parse(s: &str) -> Result<Self, NorthStarError> {
        match s {
            "lower" => Ok(Self::LowerIsBetter),
            "higher" => Ok(Self::HigherIsBetter),
            other => Err(NorthStarError::new(
                "NS-CONFIG",
                format!("unknown direction '{other}'; expected 'lower' or 'higher'"),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LowerIsBetter => "lower",
            Self::HigherIsBetter => "higher",
        }
    }

    /// Returns true when `value` satisfies or beats `bound`.
    pub fn meets(self, value: f64, bound: f64) -> bool {
        if !value.is_finite() || !bound.is_finite() {
            return false;
        }
        match self {
            Self::LowerIsBetter => value <= bound + 1e-12,
            Self::HigherIsBetter => value + 1e-12 >= bound,
        }
    }

    /// Returns true when `candidate` is strictly better than `existing`.
    pub fn strictly_better(self, candidate: f64, existing: f64) -> bool {
        if !candidate.is_finite() || !existing.is_finite() {
            return false;
        }
        match self {
            Self::LowerIsBetter => candidate < existing - 1e-12,
            Self::HigherIsBetter => candidate > existing + 1e-12,
        }
    }

    /// Computes percentage gap from `value` to `moonshot` relative to the declared manifest
    /// `manifest_floor` (`0.0` when Moonshot is met).
    pub fn moonshot_gap_pct(self, value: f64, manifest_floor: f64, moonshot: f64) -> f64 {
        if !value.is_finite() || !manifest_floor.is_finite() || !moonshot.is_finite() {
            return 100.0;
        }
        if self.meets(value, moonshot) {
            return 0.0;
        }
        let span = (manifest_floor - moonshot).abs();
        if span > 1e-12 {
            let rem = match self {
                Self::LowerIsBetter => (value - moonshot).max(0.0),
                Self::HigherIsBetter => (moonshot - value).max(0.0),
            };
            round2((rem / span) * 100.0)
        } else {
            let denom = moonshot.abs().max(1.0);
            let rem = match self {
                Self::LowerIsBetter => (value - moonshot).max(0.0),
                Self::HigherIsBetter => (moonshot - value).max(0.0),
            };
            round2((rem / denom) * 100.0)
        }
    }
}

/// Evaluation verdict for one metric against its Floor and Moonshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetricStatus {
    MoonshotMet,
    FloorMet,
    FloorFailed,
}

impl MetricStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MoonshotMet => "MOONSHOT",
            Self::FloorMet => "FLOOR_OK",
            Self::FloorFailed => "FLOOR_FAIL",
        }
    }
}

/// One metric definition loaded from `benchmarks/targets.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetSpec {
    pub id: String,
    pub pillar: String,
    pub title: String,
    pub unit: String,
    pub direction: Direction,
    pub floor: f64,
    pub moonshot: f64,
    pub ci_gated: bool,
    pub anti_gaming: String,
}

/// Raw measurement produced by a pillar runner before target scoring.
#[derive(Debug, Clone, PartialEq)]
pub struct RawMetric {
    pub id: String,
    pub value: f64,
    pub unit: String,
    pub digest: String,
    pub detail: String,
}

/// Evaluated metric row in the final scoreboard.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedMetric {
    pub id: String,
    pub pillar: String,
    pub title: String,
    pub unit: String,
    pub direction: Direction,
    pub value: f64,
    pub manifest_floor: f64,
    pub effective_floor: f64,
    pub moonshot: f64,
    pub ci_gated: bool,
    pub status: MetricStatus,
    pub moonshot_gap_pct: f64,
    pub digest: String,
    pub detail: String,
    pub anti_gaming: String,
}

/// Monotonic ratcheted floors stored in `benchmarks/baseline.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Baseline {
    pub floors: BTreeMap<String, f64>,
}

/// Complete North Star scoreboard across all evaluated metrics.
#[derive(Debug, Clone, PartialEq)]
pub struct Scoreboard {
    pub schema: u32,
    pub metrics: Vec<EvaluatedMetric>,
    pub ci_failures: Vec<String>,
    pub all_failures: Vec<String>,
    pub moonshots_met: usize,
    pub floors_met: usize,
    pub digest: String,
}

/// Rounds a finite `f64` to 2 decimal places; preserves non-finite values so callers never mask NaN/Inf.
pub fn round2(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let scaled = (x * 100.0).round();
    if scaled == 0.0 {
        0.0
    } else {
        scaled / 100.0
    }
}

/// Rounds a finite `f64` to 4 decimal places; preserves non-finite values so callers never mask NaN/Inf.
pub fn round4(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let scaled = (x * 10_000.0).round();
    if scaled == 0.0 {
        0.0
    } else {
        scaled / 10_000.0
    }
}

/// Reads and parses `benchmarks/targets.toml` with a strict size bound.
pub fn load_targets(path: &Path) -> Result<Vec<TargetSpec>, NorthStarError> {
    let text = read_bounded_utf8(path, "targets")?;
    parse_targets_toml(&text)
}

/// Parses `benchmarks/targets.toml` from TOML source text.
pub fn parse_targets_toml(text: &str) -> Result<Vec<TargetSpec>, NorthStarError> {
    let table: toml::Table =
        text.parse().map_err(|e| NorthStarError::new("NS-CONFIG", format!("failed to parse targets TOML: {e}")))?;

    let schema = table.get("schema").and_then(toml::Value::as_integer).unwrap_or(0);
    if schema != i64::from(SCOREBOARD_SCHEMA) {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            format!("targets.toml schema must be {SCOREBOARD_SCHEMA}, got {schema}"),
        ));
    }

    let arr = table
        .get("target")
        .and_then(toml::Value::as_array)
        .ok_or_else(|| NorthStarError::new("NS-CONFIG", "targets.toml missing [[target]] array"))?;

    let mut out = Vec::with_capacity(arr.len());
    let mut seen = BTreeMap::<String, usize>::new();

    for (idx, item) in arr.iter().enumerate() {
        let t = item
            .as_table()
            .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("target[{idx}] is not a TOML table")))?;
        let id = req_str(t, "id", idx)?;
        if seen.insert(id.clone(), idx).is_some() {
            return Err(NorthStarError::new("NS-CONFIG", format!("duplicate target id '{id}'")));
        }
        let pillar = req_str(t, "pillar", idx)?;
        let title = req_str(t, "title", idx)?;
        let unit = req_str(t, "unit", idx)?;
        let dir_s = req_str(t, "direction", idx)?;
        let direction = Direction::parse(&dir_s)?;
        let floor = req_f64(t, "floor", idx)?;
        let moonshot = req_f64(t, "moonshot", idx)?;
        let ci_gated = t
            .get("ci_gated")
            .and_then(toml::Value::as_bool)
            .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("target[{idx}] ({id}) missing bool 'ci_gated'")))?;
        let anti_gaming = req_str(t, "anti_gaming", idx)?;

        if !direction.meets(moonshot, floor) {
            return Err(NorthStarError::new(
                "NS-CONFIG",
                format!(
                    "target '{id}' moonshot ({moonshot}) is looser than floor ({floor}) for direction {}",
                    direction.as_str()
                ),
            ));
        }

        out.push(TargetSpec { id, pillar, title, unit, direction, floor, moonshot, ci_gated, anti_gaming });
    }

    if out.is_empty() {
        return Err(NorthStarError::new("NS-CONFIG", "targets.toml declares zero targets"));
    }

    Ok(out)
}

/// Loads `benchmarks/baseline.json`, failing closed if the file does not exist.
pub fn load_baseline_strict(path: &Path) -> Result<Baseline, NorthStarError> {
    let bytes = read_bounded_bytes(path, "baseline")?;
    parse_baseline_json(&bytes)
}

/// Loads `benchmarks/baseline.json` if present, or returns an empty baseline (for initial `ratchet`).
pub fn load_baseline_or_empty(path: &Path) -> Result<Baseline, NorthStarError> {
    if !path.exists() {
        return Ok(Baseline::default());
    }
    load_baseline_strict(path)
}

/// Parses canonical `baseline.json` bytes.
pub fn parse_baseline_json(bytes: &[u8]) -> Result<Baseline, NorthStarError> {
    let val = parse_with_limits(bytes, MAX_CONFIG_BYTES, MAX_JSON_DEPTH)
        .map_err(|e| NorthStarError::new("NS-CONFIG", format!("invalid baseline JSON: {e}")))?;
    let CValue::Obj(obj) = val else {
        return Err(NorthStarError::new("NS-CONFIG", "baseline.json root must be a JSON object"));
    };
    let schema = match obj.get("schema") {
        Some(CValue::Num(n)) => *n,
        _ => 0.0,
    };
    if (schema - f64::from(BASELINE_SCHEMA)).abs() > 1e-9 {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            format!("baseline.json schema must be {BASELINE_SCHEMA}, got {schema}"),
        ));
    }
    let Some(CValue::Obj(floors_obj)) = obj.get("floors") else {
        return Err(NorthStarError::new("NS-CONFIG", "baseline.json missing 'floors' object"));
    };
    let mut floors = BTreeMap::new();
    for (k, v) in floors_obj {
        let CValue::Num(num) = v else {
            return Err(NorthStarError::new("NS-CONFIG", format!("baseline floor '{k}' must be numeric")));
        };
        if !num.is_finite() {
            return Err(NorthStarError::new("NS-CONFIG", format!("baseline floor '{k}' is non-finite")));
        }
        floors.insert(k.clone(), *num);
    }
    Ok(Baseline { floors })
}

/// Serialises a [`Baseline`] into canonical RFC 8785 JSON bytes.
pub fn baseline_to_canonical_json(baseline: &Baseline) -> Result<Vec<u8>, NorthStarError> {
    let mut floor_map = BTreeMap::new();
    for (k, v) in &baseline.floors {
        if !v.is_finite() {
            return Err(NorthStarError::new("NS-CONFIG", format!("cannot serialise non-finite floor for '{k}'")));
        }
        floor_map.insert(k.clone(), CValue::Num(round4(*v)));
    }
    let mut root = BTreeMap::new();
    root.insert("floors".to_owned(), CValue::Obj(floor_map));
    root.insert("schema".to_owned(), CValue::Num(f64::from(BASELINE_SCHEMA)));
    to_canonical_bytes(&CValue::Obj(root))
        .map_err(|e| NorthStarError::new("NS-IO", format!("canonicalising baseline failed: {e}")))
}

/// Evaluates raw pillar measurements against `targets` and an optional ratcheted `baseline`.
pub fn evaluate_scoreboard(
    targets: &[TargetSpec],
    raw: &[RawMetric],
    baseline: &Baseline,
) -> Result<Scoreboard, NorthStarError> {
    let mut by_id = BTreeMap::<&str, &RawMetric>::new();
    for m in raw {
        if by_id.insert(m.id.as_str(), m).is_some() {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("duplicate measurement emitted for '{}'", m.id)));
        }
    }

    let mut evaluated = Vec::with_capacity(targets.len());
    let mut ci_failures = Vec::new();
    let mut all_failures = Vec::new();
    let mut moonshots_met = 0usize;
    let mut floors_met = 0usize;

    for t in targets {
        let m = by_id
            .get(t.id.as_str())
            .ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", format!("missing measurement for target '{}'", t.id)))?;
        if !m.value.is_finite() {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("non-finite measurement for target '{}'", t.id)));
        }
        if m.digest.trim().is_empty() {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("empty oracle digest for target '{}'", t.id)));
        }
        if m.unit != t.unit {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("unit mismatch for target '{}': emitted '{}', expected '{}'", t.id, m.unit, t.unit),
            ));
        }

        // Canonical 4-decimal representation used consistently across evaluation and ratcheting.
        let value_r = round4(m.value);
        let manifest_floor_r = round4(t.floor);
        let moonshot_r = round4(t.moonshot);

        // Effective floor is the tighter of targets.toml floor and baseline.json floor.
        let effective_floor = match baseline.floors.get(&t.id) {
            Some(&b) if t.direction.strictly_better(round4(b), manifest_floor_r) => round4(b),
            _ => manifest_floor_r,
        };

        let status = if t.direction.meets(value_r, moonshot_r) {
            moonshots_met += 1;
            floors_met += 1;
            MetricStatus::MoonshotMet
        } else if t.direction.meets(value_r, effective_floor) {
            floors_met += 1;
            MetricStatus::FloorMet
        } else {
            all_failures.push(t.id.clone());
            if t.ci_gated {
                ci_failures.push(t.id.clone());
            }
            MetricStatus::FloorFailed
        };

        // Rank gap against the declared manifest floor so ratcheting a floor never resets gap to 100%.
        let gap_pct = t.direction.moonshot_gap_pct(value_r, manifest_floor_r, moonshot_r);

        evaluated.push(EvaluatedMetric {
            id: t.id.clone(),
            pillar: t.pillar.clone(),
            title: t.title.clone(),
            unit: t.unit.clone(),
            direction: t.direction,
            value: value_r,
            manifest_floor: manifest_floor_r,
            effective_floor,
            moonshot: moonshot_r,
            ci_gated: t.ci_gated,
            status,
            moonshot_gap_pct: gap_pct,
            digest: m.digest.clone(),
            detail: m.detail.clone(),
            anti_gaming: t.anti_gaming.clone(),
        });
    }

    let mut board = Scoreboard {
        schema: SCOREBOARD_SCHEMA,
        metrics: evaluated,
        ci_failures,
        all_failures,
        moonshots_met,
        floors_met,
        digest: String::new(),
    };
    let canonical = scoreboard_to_canonical_json(&board)?;
    board.digest = digest_bytes(&canonical).to_string();
    Ok(board)
}

/// Monotonically tightens `baseline` Floors from a verified `scoreboard`.
///
/// Refuses to ratchet if any CI-gated Floor failed; never loosens an existing Floor; only ratchets
/// deterministic CI-gated metrics so hardware timing jitter cannot freeze flaky Floors.
pub fn ratchet_baseline(
    targets: &[TargetSpec],
    board: &Scoreboard,
    current: &Baseline,
) -> Result<(Baseline, Vec<String>), NorthStarError> {
    if !board.ci_failures.is_empty() {
        return Err(NorthStarError::new(
            "NS-FLOOR-FAIL",
            format!("cannot ratchet while CI-gated floors fail: {}", board.ci_failures.join(", ")),
        ));
    }

    let target_map: BTreeMap<&str, &TargetSpec> = targets.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut next = current.clone();
    let mut tightened = Vec::new();

    for m in &board.metrics {
        let Some(spec) = target_map.get(m.id.as_str()) else {
            continue;
        };
        if !spec.ci_gated {
            continue;
        }
        // Prior floor is the tighter of current baseline and declared manifest floor.
        let spec_floor = round4(spec.floor);
        let prior = match next.floors.get(&m.id).copied() {
            Some(b) if spec.direction.strictly_better(round4(b), spec_floor) => round4(b),
            _ => spec_floor,
        };
        // Clamp ratcheted floor so it never overshoots past moonshot.
        let clamped_val = match spec.direction {
            Direction::LowerIsBetter => m.value.max(round4(spec.moonshot)),
            Direction::HigherIsBetter => m.value.min(round4(spec.moonshot)),
        };
        let clamped_r = round4(clamped_val);
        if spec.direction.strictly_better(clamped_r, prior) {
            next.floors.insert(m.id.clone(), clamped_r);
            tightened.push(format!("{}: {} -> {}", m.id, prior, clamped_r));
        } else {
            next.floors.insert(m.id.clone(), prior);
        }
    }

    Ok((next, tightened))
}

/// Serialises a [`Scoreboard`] to canonical RFC 8785 JSON bytes.
pub fn scoreboard_to_canonical_json(board: &Scoreboard) -> Result<Vec<u8>, NorthStarError> {
    let mut metrics_arr = Vec::with_capacity(board.metrics.len());
    for m in &board.metrics {
        let mut obj = BTreeMap::new();
        obj.insert("anti_gaming".to_owned(), CValue::Str(m.anti_gaming.clone()));
        obj.insert("ci_gated".to_owned(), CValue::Bool(m.ci_gated));
        obj.insert("detail".to_owned(), CValue::Str(m.detail.clone()));
        obj.insert("digest".to_owned(), CValue::Str(m.digest.clone()));
        obj.insert("direction".to_owned(), CValue::Str(m.direction.as_str().to_owned()));
        obj.insert("effective_floor".to_owned(), CValue::Num(m.effective_floor));
        obj.insert("id".to_owned(), CValue::Str(m.id.clone()));
        obj.insert("manifest_floor".to_owned(), CValue::Num(m.manifest_floor));
        obj.insert("moonshot".to_owned(), CValue::Num(m.moonshot));
        obj.insert("moonshot_gap_pct".to_owned(), CValue::Num(m.moonshot_gap_pct));
        obj.insert("pillar".to_owned(), CValue::Str(m.pillar.clone()));
        obj.insert("status".to_owned(), CValue::Str(m.status.as_str().to_owned()));
        obj.insert("title".to_owned(), CValue::Str(m.title.clone()));
        obj.insert("unit".to_owned(), CValue::Str(m.unit.clone()));
        obj.insert("value".to_owned(), CValue::Num(m.value));
        metrics_arr.push(CValue::Obj(obj));
    }

    let mut ranked = ranked_moonshot_gaps(board);
    let ranked_arr = ranked
        .drain(..)
        .map(|m| {
            let mut o = BTreeMap::new();
            o.insert("gap_pct".to_owned(), CValue::Num(m.moonshot_gap_pct));
            o.insert("id".to_owned(), CValue::Str(m.id));
            o.insert("pillar".to_owned(), CValue::Str(m.pillar));
            CValue::Obj(o)
        })
        .collect();

    let mut root = BTreeMap::new();
    root.insert("all_failures".to_owned(), CValue::Arr(board.all_failures.iter().cloned().map(CValue::Str).collect()));
    root.insert("ci_failures".to_owned(), CValue::Arr(board.ci_failures.iter().cloned().map(CValue::Str).collect()));
    root.insert("floors_met".to_owned(), CValue::Num(board.floors_met as f64));
    root.insert("metrics".to_owned(), CValue::Arr(metrics_arr));
    root.insert("moonshots_met".to_owned(), CValue::Num(board.moonshots_met as f64));
    root.insert("ranked_gaps".to_owned(), CValue::Arr(ranked_arr));
    root.insert("schema".to_owned(), CValue::Num(f64::from(board.schema)));

    to_canonical_bytes(&CValue::Obj(root))
        .map_err(|e| NorthStarError::new("NS-IO", format!("canonicalising scoreboard failed: {e}")))
}

/// Returns all metrics not yet meeting Moonshot, sorted deterministically by descending gap.
pub fn ranked_moonshot_gaps(board: &Scoreboard) -> Vec<EvaluatedMetric> {
    let mut gaps: Vec<EvaluatedMetric> =
        board.metrics.iter().filter(|m| m.status != MetricStatus::MoonshotMet).cloned().collect();
    gaps.sort_by(|a, b| b.moonshot_gap_pct.total_cmp(&a.moonshot_gap_pct).then_with(|| a.id.cmp(&b.id)));
    gaps
}

/// Renders a human- and agent-readable `SCOREBOARD.md` from a [`Scoreboard`].
pub fn render_scoreboard_markdown(board: &Scoreboard) -> String {
    let mut md = String::new();
    md.push_str("# Metrology Maven North Star Scoreboard (D-056)\n\n");
    md.push_str("_Generated by `fid-northstar` (`PLAT.HW.SUITE.NSTAR`). Do not hand-edit._\n\n");
    md.push_str(&format!(
        "- **Total metrics:** {}\n- **Floors met:** {} / {}\n- **Moonshots met:** {} / {}\n- **CI-gated failures:** {}\n- **Canonical digest:** `{}`\n\n",
        board.metrics.len(),
        board.floors_met,
        board.metrics.len(),
        board.moonshots_met,
        board.metrics.len(),
        board.ci_failures.len(),
        board.digest
    ));

    md.push_str("## Ranked Moonshot Gaps (Autonomous Agent Priority Queue)\n\n");
    let gaps = ranked_moonshot_gaps(board);
    if gaps.is_empty() {
        md.push_str("All North Star Moonshots met.\n\n");
    } else {
        md.push_str("| Rank | Pillar | Metric | Current | Floor | Moonshot | Gap % | Status |\n");
        md.push_str("|---:|---|---|---:|---:|---:|---:|---|\n");
        for (idx, m) in gaps.iter().enumerate() {
            md.push_str(&format!(
                "| {} | {} | `{}` | {} {} | {} | {} | {:.1}% | {} |\n",
                idx + 1,
                m.pillar,
                m.id,
                m.value,
                m.unit,
                m.effective_floor,
                m.moonshot,
                m.moonshot_gap_pct,
                m.status.as_str()
            ));
        }
        md.push('\n');
    }

    md.push_str("## Full Pillar Breakdown\n\n");
    md.push_str("| Pillar | Metric | Value | Floor | Moonshot | CI Gate | Status | Detail |\n");
    md.push_str("|---|---|---:|---:|---:|---|---|---|\n");
    for m in &board.metrics {
        let gate = if m.ci_gated { "yes" } else { "stretch" };
        md.push_str(&format!(
            "| {} | `{}` | {} {} | {} | {} | {} | **{}** | {} |\n",
            m.pillar,
            m.id,
            m.value,
            m.unit,
            m.effective_floor,
            m.moonshot,
            gate,
            m.status.as_str(),
            m.detail.replace('|', "\\|")
        ));
    }
    md
}

/// Reads a file up to `MAX_CONFIG_BYTES` using a `u64` bound check before allocation.
pub fn read_bounded_bytes(path: &Path, label: &str) -> Result<Vec<u8>, NorthStarError> {
    let meta = fs::metadata(path)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot stat {label} '{}': {e}", path.display())))?;
    if meta.len() > MAX_CONFIG_BYTES as u64 {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            format!("{label} '{}' exceeds {MAX_CONFIG_BYTES} bytes", path.display()),
        ));
    }
    fs::read(path).map_err(|e| NorthStarError::new("NS-IO", format!("cannot read {label} '{}': {e}", path.display())))
}

/// Reads a bounded UTF-8 file up to `MAX_CONFIG_BYTES`.
pub fn read_bounded_utf8(path: &Path, label: &str) -> Result<String, NorthStarError> {
    let bytes = read_bounded_bytes(path, label)?;
    String::from_utf8(bytes)
        .map_err(|e| NorthStarError::new("NS-CONFIG", format!("{label} '{}' is not valid UTF-8: {e}", path.display())))
}

fn req_str(t: &toml::Table, key: &str, idx: usize) -> Result<String, NorthStarError> {
    t.get(key)
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("target[{idx}] missing string '{key}'")))
}

fn req_f64(t: &toml::Table, key: &str, idx: usize) -> Result<f64, NorthStarError> {
    let v =
        t.get(key).ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("target[{idx}] missing numeric '{key}'")))?;
    let num = match v {
        toml::Value::Float(f) => *f,
        toml::Value::Integer(i) => *i as f64,
        _ => return Err(NorthStarError::new("NS-CONFIG", format!("target[{idx}] '{key}' must be numeric"))),
    };
    if !num.is_finite() {
        return Err(NorthStarError::new("NS-CONFIG", format!("target[{idx}] '{key}' must be finite")));
    }
    Ok(num)
}
