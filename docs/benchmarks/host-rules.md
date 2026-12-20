# Benchmark host rules

Before each run, leave the machine idle for at least 10 minutes. Pause OS
updates for the run and verify that no other workload is running or scheduled.
Record the idle interval, workload check and update status with the run. If any
check fails, record `host_busy` and postpone the run. Resume updates afterwards.
Enforcement on rented machines is [unverified].

Update the machine registry with a dated change for every change to hardware,
instance type, OS version or driver. Regenerate the machines page with
`cargo xtask plat-hw machines-page`. Keep each release's result JSON documents
in one directory with a `release-date.txt` containing its ISO calendar date
(YYYY-MM-DD). The result schema does not include dates. The comparison uses
the sidecar so that copying the directory never changes the verdicts.
