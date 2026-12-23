//! Reading from a socket so that the end of the connection is noticed on every system.
//!
//! `shutdown` of a socket ends a read that another thread waits in on Linux. Windows does not promise that: there the
//! read may go on until the other side closes too, or until the system gives the half-closed connection up, which takes
//! two minutes. So the reader looks at a flag itself, every [`LOOK`].

use std::io::{self, ErrorKind, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How often a waiting reader looks whether its connection is over.
const LOOK: Duration = Duration::from_millis(100);

/// The end of a connection that can be waited for. Its one implementation, over a socket, is in [`crate::server`]: this
/// module opens none and names none (D-059).
pub(crate) trait Waits: Read {
    /// Waits at most `up_to` for something to read and takes nothing of it. `Ok(0)`: the other side has closed.
    /// `WouldBlock` or `TimedOut`: there was nothing.
    fn wait(&self, up_to: Duration) -> io::Result<usize>;
}

/// Reads into `buf` as soon as there is something. `TimedOut` after `deadline`, `ConnectionAborted` once `over` is set.
///
/// The wait only peeks, so a wait that is given up takes no bytes with it. Windows does not promise what a socket does
/// after a receive that timed out, and may take half a second for a short one; the tests below are what is known of it.
pub(crate) fn read(
    stream: &mut impl Waits,
    buf: &mut [u8],
    deadline: Option<Instant>,
    over: &AtomicBool,
) -> io::Result<usize> {
    loop {
        if over.load(Ordering::SeqCst) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        let left = deadline.map_or(LOOK, |d| d.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        match stream.wait(left.clamp(Duration::from_millis(1), LOOK)) {
            Ok(0) => return Ok(0),
            Ok(_) => return stream.read(buf),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (near, listener.accept().unwrap().0)
    }

    /// Neither side shuts its socket down, as if that woke nobody.
    #[test]
    fn a_waiting_read_ends_by_the_flag_alone() {
        let (mut near, _far) = pair();
        let over = AtomicBool::new(false);
        let start = Instant::now();
        let end = thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(250));
                over.store(true, Ordering::SeqCst);
            });
            read(&mut near, &mut [0; 8], Some(start + Duration::from_secs(60)), &over)
        });
        assert_eq!(end.unwrap_err().kind(), ErrorKind::ConnectionAborted);
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
    }

    #[test]
    fn waits_that_are_given_up_take_nothing_with_them() {
        let (mut near, mut far) = pair();
        let over = AtomicBool::new(false);
        let mut buf = [0; 8];
        let soon = || Some(Instant::now() + Duration::from_millis(30));
        for i in 0..20u8 {
            assert_eq!(read(&mut near, &mut buf, soon(), &over).unwrap_err().kind(), ErrorKind::TimedOut);
            far.write_all(&[i, i + 100]).unwrap();
            assert_eq!(read(&mut near, &mut buf, None, &over).unwrap(), 2);
            assert_eq!(buf[..2], [i, i + 100]);
        }
        drop(far);
        assert_eq!(read(&mut near, &mut buf, None, &over).unwrap(), 0);
    }
}
