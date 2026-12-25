//! Per-stream batch admission and gap attribution (`HAL.ACQ.INGEST.SEQ`).
//!
//! Sequence numbers are inclusive. The caller supplies the session events in arrival
//! order and uses a separate checker per stream. No payload reads, clock or driver I/O.

use fid_hal_idl::caps::{environment, gauge, linescan, rotary, tactile};
use fid_hal_idl::stamp::{Gap, GapReason, MAX_GAPS};
use fid_hal_idl::NegotiationResult;

/// 64 MB, in decimal bytes as in the streaming profile. The credit window is independent.
pub const MAX_BATCH_BYTES: u64 = 64_000_000;

/// The part of a source header required for admission, before reading the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchHeader {
    pub seq_from: u64,
    pub seq_to: u64,
    pub bytes: u64,
    pub payload_schema: String,
}

/// An event reported by the session since the previous header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    CommLost,
    DriverRestart,
}

/// Sequence verdict, before credit accounting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Admission {
    Admit,
    /// The entire offered range was rejected. This is a diagnostic, not a gap
    /// for the sink to append. Only the pending list contains actual losses.
    Reject(Gap),
}

impl BatchHeader {
    /// Exact package and wire tag pairs for the implemented major-1 payloads.
    /// Package batch IDs contain dots and cannot go directly into a v0 stamp.
    fn schema(&self) -> Option<(&'static str, &'static str)> {
        Some(match self.payload_schema.as_str() {
            linescan::HEADER_TAG | linescan::BATCH_SCHEMA_ID => (linescan::PACKAGE_NAME, linescan::HEADER_TAG),
            "line-scan-profile/1" => (linescan::PACKAGE_NAME, "line-scan-profile/1"),
            gauge::READING_TAG => (gauge::PACKAGE_NAME, gauge::READING_TAG),
            gauge::BATCH_TAG | gauge::BATCH_SCHEMA_ID | gauge::ANGLE_BATCH_SCHEMA_ID => {
                (gauge::PACKAGE_NAME, gauge::BATCH_TAG)
            }
            environment::READING_TAG => (environment::PACKAGE_NAME, environment::READING_TAG),
            environment::BATCH_TAG | environment::BATCH_SCHEMA_ID => {
                (environment::PACKAGE_NAME, environment::BATCH_TAG)
            }
            tactile::POINT_TAG => (tactile::PACKAGE_NAME, tactile::POINT_TAG),
            tactile::SCAN_TAG | tactile::BATCH_SCHEMA_ID => (tactile::PACKAGE_NAME, tactile::SCAN_TAG),
            rotary::REPORT_TAG => (rotary::PACKAGE_NAME, rotary::REPORT_TAG),
            _ => return None,
        })
    }

    /// Wire ID to use for an admitted payload in both the envelope and its stamp.
    pub fn stamp_schema(&self) -> Option<&'static str> {
        self.schema().map(|(_, tag)| tag)
    }

    fn schema_granted(&self, negotiated: &NegotiationResult) -> bool {
        self.schema().and_then(|(package, _)| negotiated.granted(package)).is_some_and(|grant| grant.major == 1)
    }
}

/// One stream's successor and gap history. The default stream starts at sequence zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqState {
    expected: Option<u64>,
    pending_gaps: Vec<Gap>,
    /// Gaps already handed off during a long run of rejections.
    drained_through: Option<u64>,
}

impl Default for SeqState {
    fn default() -> Self {
        Self::new(0)
    }
}

impl SeqState {
    /// Start at the sequence number advertised when opening the stream.
    pub fn new(expected: u64) -> Self {
        Self { expected: Some(expected), pending_gaps: Vec::new(), drained_through: None }
    }

    /// Successor of the last admission, or `None` after admitting sequence `u64::MAX`.
    pub fn expected(&self) -> Option<u64> {
        self.expected
    }

    /// All undelivered gaps. Entries from the expected successor onward are provisional
    /// until the next admission, or until handed off by [`Self::take_pending_gaps`].
    pub fn pending_gaps(&self) -> &[Gap] {
        &self.pending_gaps
    }

    /// Whether the sink must drain before offering another header. The stamp holds
    /// at most [`MAX_GAPS`] entries. Reserve two slots for a jump followed by a
    /// rejected payload. The checker never silently truncates the evidence.
    pub fn needs_drain(&self) -> bool {
        MAX_GAPS.saturating_sub(self.pending_gaps.len()) < 2
    }

    /// Return only gaps up to the last admission. A partial retry can leave a
    /// provisional suffix beyond this stamp. Keep it for a later stamp or stop.
    pub fn take_stamp_gaps(&mut self) -> Vec<Gap> {
        let count = self.pending_gaps.partition_point(|g| self.expected.is_none_or(|n| g.to < n));
        self.pending_gaps.drain(..count).collect()
    }

    /// Finalize all gaps for the stop summary or a full queue handoff. Once
    /// reported missing, those numbers cannot be admitted by a later retry.
    pub fn take_pending_gaps(&mut self) -> Vec<Gap> {
        if let Some(last) = self.pending_gaps.last() {
            self.drained_through = Some(last.to);
        }
        std::mem::take(&mut self.pending_gaps)
    }

    /// Replace only the offered interval in the ordered gap list. An explicit
    /// rejection supersedes inferred loss. An admission recovers those samples.
    /// Unaffected prefixes and suffixes retain their original reason.
    fn reconcile(&mut self, header: &BatchHeader, replacement: Option<Gap>) {
        let gaps = &mut self.pending_gaps;
        let start = gaps.partition_point(|g| g.to < header.seq_from);
        if start == gaps.len() {
            gaps.extend(replacement);
            return;
        }
        let end = gaps.partition_point(|g| g.from <= header.seq_to);
        let prefix =
            gaps.get(start).filter(|g| g.from < header.seq_from).map(|g| Gap { to: header.seq_from - 1, ..*g });
        let suffix = gaps
            .get(..end)
            .and_then(|s| s.last())
            .filter(|g| g.to > header.seq_to)
            .map(|g| Gap { from: header.seq_to + 1, ..*g });
        gaps.splice(start..end, prefix.into_iter().chain(replacement).chain(suffix));
    }

    /// Check one header after the sink checks [`Self::needs_drain`]. A forward jump
    /// uses the most recent session event, if any.
    /// Only an admission advances the successor. A size or schema rejection records
    /// a provisional gap so a valid retry can recover the data. Overlaps with prior
    /// admissions and reversed ranges cannot mark received data as missing.
    pub fn check(&mut self, h: &BatchHeader, events: &[SessionEvent], negotiated: &NegotiationResult) -> Admission {
        let rejected = Gap { from: h.seq_from, to: h.seq_to, reason: GapReason::Rejected };
        if h.seq_from > h.seq_to || self.drained_through.is_some_and(|n| h.seq_from <= n) {
            return Admission::Reject(rejected);
        }
        let Some(expected) = self.expected.filter(|&n| h.seq_from >= n) else {
            return Admission::Reject(rejected);
        };
        // Never report a rejected span twice, even after the sink drained a full queue.
        let through = self.pending_gaps.last().map(|gap| gap.to).or(self.drained_through);
        let uncovered = through.map_or(expected, |to| expected.max(to.saturating_add(1)));
        if h.seq_from > uncovered {
            let reason = match events.last() {
                Some(SessionEvent::CommLost) => GapReason::CommLost,
                Some(SessionEvent::DriverRestart) => GapReason::DriverRestart,
                None => GapReason::DeviceDrop,
            };
            self.pending_gaps.push(Gap { from: uncovered, to: h.seq_from - 1, reason });
        }
        if h.bytes > MAX_BATCH_BYTES || !h.schema_granted(negotiated) {
            self.reconcile(h, Some(rejected));
            return Admission::Reject(rejected);
        }
        self.reconcile(h, None);
        self.expected = h.seq_to.checked_add(1);
        self.drained_through = None;
        Admission::Admit
    }
}
