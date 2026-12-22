//! `fid-kernel-wasm`: the kernel's WASM reference command (spec node KRN.MAN.WASM).
//! Reads one canonical call on stdin (at most `MAX_CALL_BYTES`), answers it and writes the answer to
//! stdout; see `shim` for the exit codes.

use std::process::ExitCode;

use fid_kernel_wasm::shim::serve;

fn main() -> ExitCode {
    ExitCode::from(serve(std::io::stdin().lock(), std::io::stdout().lock()))
}
