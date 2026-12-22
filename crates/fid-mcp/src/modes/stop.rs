//! Ending a session from outside: an input that a signal can close (REQ-AUTO.MCP.MODES.HEADLESS-006).
//!
//! A session waits for its client in a blocking read, which no signal ends in safe Rust. So a
//! thread reads the real input and hands its bytes over a channel, and [`StopHandle::stop`] puts an
//! end on the same channel. The session then starts nothing more, cancels its jobs and releases the
//! project.

use crate::session::STOPPED;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// Blocks of input that wait to be read.
const QUEUE: usize = 4;
/// Largest block of input read at once.
const BLOCK: usize = 64 * 1024;
/// How often a read that waits for input looks whether it was stopped.
const LOOK: Duration = Duration::from_millis(50);

type Block = io::Result<Vec<u8>>;

/// Ends the [`StoppableInput`] it came with. May be used from any thread, more than once.
#[derive(Debug, Clone)]
pub struct StopHandle {
    stopped: Arc<AtomicBool>,
    wake: SyncSender<Block>,
}

impl StopHandle {
    /// Ends the input. True the first time.
    pub fn stop(&self) -> bool {
        let first = !self.stopped.swap(true, Ordering::SeqCst);
        // Only to be quicker: a full queue wakes the reader as well.
        match self.wake.try_send(Ok(Vec::new())) {
            Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
        }
        first
    }
}

/// An input that ends when its source does. When its [`StopHandle`] says so, a read fails once with
/// [`STOPPED`], by which the session tells a stop from a client that has nothing more to ask.
#[derive(Debug)]
pub struct StoppableInput {
    stopped: Arc<AtomicBool>,
    blocks: Receiver<Block>,
    block: Vec<u8>,
    at: usize,
    ended: bool,
}

/// `source` as an input that can be stopped. The thread that reads `source` ends with it, or with
/// the process: nothing can take back a read that has begun.
pub fn stoppable<R: Read + Send + 'static>(mut source: R) -> io::Result<(StoppableInput, StopHandle)> {
    let stopped = Arc::new(AtomicBool::new(false));
    let (tx, blocks) = sync_channel(QUEUE);
    let wake = tx.clone();
    thread::Builder::new().name("fid-mcp-input".into()).spawn(move || {
        let mut buffer = vec![0; BLOCK];
        loop {
            let read = match source.read(&mut buffer) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                read => read.map(|n| buffer.get(..n).unwrap_or_default().to_vec()),
            };
            let last = !matches!(&read, Ok(block) if !block.is_empty());
            if tx.send(read).is_err() || last {
                break;
            }
        }
    })?;
    let input = StoppableInput { stopped: Arc::clone(&stopped), blocks, block: Vec::new(), at: 0, ended: false };
    Ok((input, StopHandle { stopped, wake }))
}

impl Read for StoppableInput {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
        if out.is_empty() {
            return Ok(0);
        }
        while self.at >= self.block.len() {
            if self.ended {
                return Ok(0);
            }
            if self.stopped.load(Ordering::SeqCst) {
                self.ended = true;
                return Err(io::Error::from(STOPPED));
            }
            match self.blocks.recv_timeout(LOOK) {
                // An empty block is the end of the source, or a stop, which the next turn sees.
                Ok(Ok(block)) if block.is_empty() => self.ended = !self.stopped.load(Ordering::SeqCst),
                Ok(Ok(block)) => (self.block, self.at) = (block, 0),
                Ok(Err(e)) => {
                    self.ended = true;
                    return Err(e);
                }
                Err(Timeout) => {}
                Err(Disconnected) => self.ended = true,
            }
        }
        let rest = self.block.get(self.at..).unwrap_or_default();
        let n = rest.len().min(out.len());
        if let (Some(to), Some(from)) = (out.get_mut(..n), rest.get(..n)) {
            to.copy_from_slice(from);
        }
        self.at = self.at.saturating_add(n);
        Ok(n)
    }
}
