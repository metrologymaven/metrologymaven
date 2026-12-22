---
# generated, do not edit
# manifest sha256:810730c6f0cf9adcfbcd0c8ab40f0e402949f6c61669e97292eca1d134dafa26
# generator fid-surface-gen 1
name: demo-align-scan
description: "Align a \"raw\" scan to its CAD model, then ask for the release of the plan."
manifest_digest: sha256:810730c6f0cf9adcfbcd0c8ab40f0e402949f6c61669e97292eca1d134dafa26
---
# Align a scan to CAD

Align a "raw" scan to its CAD model, then ask for the release of the plan.

## Steps

These are tools of the server profile `core`. Look up their parameters with `tools_describe_tool`, and enable a tool that is not listed with `tools_enable_tools`.

1. Call `demo_load_scan`: Bring the scan into the project.
2. Call `demo_fit_scan`: Find the placement that fits it to the nominal model best.
3. File a request for a human with `demo_release_plan`: Have the plan released once the fit is good.

A request does nothing by itself: a person decides on it. Do not repeat it, and do not act as if it had been approved.
