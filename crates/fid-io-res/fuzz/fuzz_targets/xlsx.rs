#![no_main]
libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    if let Ok(budget) = fid_xml::fuzz_budget() {
        let _ = fid_io_res::csv::xlsx::read(bytes, budget);
    }
});
