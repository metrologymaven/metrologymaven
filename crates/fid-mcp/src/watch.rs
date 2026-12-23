//! Notices that nobody reads the answers any more (REQ-AUTO.MCP.SESS-018).
//!
//! A write to a closed pipe fails, but a session with a running job may have nothing to write for hours, and MCP
//! gives a server no message to send in the meantime: progress has to rise, and a line that is no message is not
//! allowed. Without a job it holds the project for nobody. So the session asks the operating system.

use std::fmt;
use std::sync::Arc;

/// Tells whether the client has closed its end of the output. The default never says so.
#[derive(Clone, Default)]
pub struct ClientWatch(Option<Arc<dyn Fn() -> bool + Send + Sync>>);

impl ClientWatch {
    /// Asks `gone`, which must not block.
    pub fn new(gone: impl Fn() -> bool + Send + Sync + 'static) -> ClientWatch {
        ClientWatch(Some(Arc::new(gone)))
    }

    /// Watches the standard output of this process. On Windows it says nothing: there a client that closes only
    /// its end of the output is noticed with the next write.
    pub fn stdout() -> ClientWatch {
        #[cfg(unix)]
        return ClientWatch::new(|| reader_gone(&std::io::stdout()));
        #[cfg(not(unix))]
        ClientWatch::default()
    }

    /// Whether there is anything to ask.
    pub(crate) fn is_on(&self) -> bool {
        self.0.is_some()
    }

    pub fn is_gone(&self) -> bool {
        self.0.as_ref().is_some_and(|gone| gone())
    }
}

impl fmt::Debug for ClientWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() { "ClientWatch(on)" } else { "ClientWatch(off)" })
    }
}

/// Equal when both ask the same.
impl PartialEq for ClientWatch {
    fn eq(&self, other: &ClientWatch) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for ClientWatch {}

/// Whether `out` is a pipe or Unix socket whose other end is closed. A file or a terminal in use never is. A peer
/// that has only stopped receiving, and a TCP peer that closed in order, are noticed with the next write.
#[cfg(unix)]
pub fn reader_gone<F: std::os::fd::AsFd>(out: &F) -> bool {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    // The closed end is reported whatever is asked for, but macOS looks at nothing when nothing is asked for.
    let mut fds = [PollFd::new(out, PollFlags::OUT)];
    let now = Timespec { tv_sec: 0, tv_nsec: 0 };
    poll(&mut fds, Some(&now)).is_ok() && fds.iter().any(|fd| fd.revents().intersects(PollFlags::ERR | PollFlags::HUP))
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_pipe_is_gone_when_its_reader_is() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        assert!(!reader_gone(&writer));
        writer.write_all(b"unread").unwrap();
        assert!(!reader_gone(&writer), "a slow reader is there");
        drop(reader);
        assert!(reader_gone(&writer));
        let file = std::fs::File::open("/dev/null").unwrap();
        assert!(!reader_gone(&file));
        assert!(!ClientWatch::default().is_gone());
    }
}
