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

    /// Transfer the pending events once to the next stamp or, if stopping, the stop summary.
    /// The sink owns assembly of the enclosing sequence range.
    pub fn take_pending_gaps(&mut self) -> Vec<Gap> {
        if let Some(last) = self.pending_gaps.last() {
            self.drained_through = Some(last.to);
        }
        std::mem::take(&mut self.pending_gaps)
    }

    /// A retry replaces provisional losses from its first sequence onward.
    /// Previously admitted ranges and their preceding gaps are always earlier.
    fn clip_at(&mut self, first: u64) {
        while self.pending_gaps.last().is_some_and(|gap| gap.from >= first) {
            self.pending_gaps.pop();
        }
        if let Some(last) = self.pending_gaps.last_mut() {
            // last.from < first, so the subtraction is defined.
            last.to = last.to.min(first - 1);
        }
    }

    /// An explicit rejection supersedes any inferred jump it overlaps. Preserve
    /// the reasons on both sides, with at most two extra entries after splitting.
    fn record_rejection(&mut self, mut gap: Gap) {
        if let Some(to) = self.drained_through {
            if gap.to <= to {
                return;
            }
            gap.from = gap.from.max(to + 1);
        }
        let gaps = &mut self.pending_gaps;
        let start = gaps.partition_point(|g| g.to < gap.from);
        if start == gaps.len() {
            gaps.push(gap);
            return;
        }
        let end = gaps.partition_point(|g| g.from <= gap.to);
        let prefix = gaps.get(start).filter(|g| g.from < gap.from).map(|g| Gap { to: gap.from - 1, ..*g });
        let suffix =
            gaps.get(..end).and_then(|s| s.last()).filter(|g| g.to > gap.to).map(|g| Gap { from: gap.to + 1, ..*g });
        gaps.splice(start..end, prefix.into_iter().chain([gap]).chain(suffix));
    }

    /// Check one header after the sink checks [`Self::needs_drain`]. A forward jump
    /// uses the most recent session event, if any.
    /// Only an admission advances the successor. A size or schema rejection records
    /// a provisional gap so a valid retry can recover the data. Overlaps with prior
    /// admissions and reversed ranges cannot mark received data as missing.
    pub fn check(&mut self, h: &BatchHeader, events: &[SessionEvent], negotiated: &NegotiationResult) -> Admission {
        let rejected = Gap { from: h.seq_from, to: h.seq_to, reason: GapReason::Rejected };
        if h.seq_from > h.seq_to {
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
            self.record_rejection(rejected);
            return Admission::Reject(rejected);
        }
        self.clip_at(h.seq_from);
        self.expected = h.seq_to.checked_add(1);
        self.drained_through = None;
        Admission::Admit
    }
}
