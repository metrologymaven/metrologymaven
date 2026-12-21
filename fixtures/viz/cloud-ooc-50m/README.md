# Out-of-core streaming fixture

The cloud_ooc_50m integration test in crates/fid-render/tests/streaming.rs writes 50,000,000 points in [0,1] cubed through GEO's spill writer, using seed 37 and the recurrence x = 1664525 x + 1013904223 modulo 2^32. The renderer consumes real verified chunks and a real GEO display hierarchy. After hierarchy construction, the first leaf is overwritten to test the damaged-chunk fallback. A 256 MiB device-memory shim limits uploads to 8 MiB per frame. Run the ignored test in release mode on a machine with space for the full fixture.
