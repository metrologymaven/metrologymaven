//! The channel description and the port trait (REQ-CORE.BUS.API-008, REQ-CORE.BUS.API-010).

use crate::call::{ApiReply, BusCall};
use crate::error::ApiError;
use fid_types::PrincipalKind;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The kind of channel a port sends on (REQ-CORE.BUS.API-010).
///
/// Exactly the five kinds a port can be opened as (REQ-CORE.BUS.PORT-001). Only `gui` derives `human` without a
/// confirmed upgrade: the program says that a person is at its window, and nothing proves it. Such a person has the
/// rights of a script (REQ-CORE.BUS.PORT-018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PortKind {
    Cli,
    Python,
    Control,
    Mcp,
    /// The window of the app. Only the app opens one.
    Gui,
}

impl PortKind {
    /// Every kind, in declaration order.
    pub const ALL: &'static [PortKind] =
        &[PortKind::Cli, PortKind::Python, PortKind::Control, PortKind::Mcp, PortKind::Gui];

    /// The wire name: `cli`, `python`, `control`, `mcp` or `gui`.
    pub const fn as_str(self) -> &'static str {
        match self {
            PortKind::Cli => "cli",
            PortKind::Python => "python",
            PortKind::Control => "control",
            PortKind::Mcp => "mcp",
            PortKind::Gui => "gui",
        }
    }
}

impl fmt::Display for PortKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A read-only description of the channel a port sends on (REQ-CORE.BUS.API-010).
///
/// Plain data that grants nothing: building or changing a `ChannelInfo` changes no channel,
/// and no operation takes one back. `session` is the session's display label
/// (`<label>#<number>`, CORE.BUS.PRIN), never the session key, which is a `fid-bus`
/// capability and never leaves it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChannelInfo {
    /// The port's channel kind.
    pub kind: PortKind,
    /// The channel's authenticated identity, as the bus shows it.
    pub identity: String,
    /// The session's display label, `<label>#<number>`.
    pub session: String,
}

/// Whether the caller of a call wants it to stop (D-093). The handler reads it from its own thread,
/// often, and also while the bus holds its locks: an implementation takes no lock, waits for nothing and
/// calls no bus. Once it is `true` it stays so. One that panics counts as `true`.
pub trait CancelFlag: Send + Sync {
    fn is_cancelled(&self) -> bool;
}

impl CancelFlag for AtomicBool {
    fn is_cancelled(&self) -> bool {
        self.load(Ordering::Acquire)
    }
}

/// One authenticated connection to a bus, as a surface holds it (REQ-CORE.BUS.API-008).
///
/// The operations take no presence provider, principal, identity, session or upgrade
/// argument: who calls, and whether they are `human`, is the bus's own derivation for the
/// port's channel. `principal_kind` reports that derivation for display; the bus enforces
/// policy on its own derivation at every call, never on this answer. The trait is object safe,
/// so surfaces hold a `Box<dyn BusPort>` or `&mut dyn BusPort`.
pub trait BusPort {
    /// The channel this port sends on.
    fn channel(&self) -> ChannelInfo;

    /// The principal kind the bus derives for this port's channel now.
    fn principal_kind(&self) -> PrincipalKind;

    /// Asks the bus to confirm a person for this session (CORE.BUS.PRIN upgrade). Who is asked,
    /// and how, is the bus's choice; the caller supplies nothing.
    fn confirm_human(&mut self) -> Result<(), ApiError>;

    /// Runs one call on this port's channel.
    fn call(&mut self, call: &BusCall) -> ApiReply {
        self.call_cancellable(call, Arc::new(AtomicBool::new(false)))
    }

    /// Runs one call that `cancel` can stop (REQ-CORE.BUS.API-012). It then fails with the bus code
    /// `cancelled` and has changed nothing. A call that was already committed gives its result.
    fn call_cancellable(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply;
}
