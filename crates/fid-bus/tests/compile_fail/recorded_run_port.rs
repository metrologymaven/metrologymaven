// D-107: one of a pair of doctests on `fid_bus::recorded_run`. In `recorded_run_port.rs` a port gets
// a run and must not build; in `recorded_run_port_control.rs` it gets a bus and must build. A test
// asserts the two files differ only in that type.
use fid_bus::port::{CallParts, LocalBus};
use std::sync::Arc;

fn attach(bus: fid_bus::recorded_run::RecordedRun, parts: Arc<dyn CallParts>) -> LocalBus {
    LocalBus::new(bus, parts, None)
}

fn main() {}
