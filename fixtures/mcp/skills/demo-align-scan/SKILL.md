---
# generated, do not edit
# manifest sha256:d5c69b1fe82214dbe534d0c4004ca961e3c1a68ea419b0004f635787a562cbd7
# generator fid-surface-gen 1
name: demo-align-scan
description: "Align a \"raw\" scan to its CAD model, then release the plan."
manifest_digest: sha256:d5c69b1fe82214dbe534d0c4004ca961e3c1a68ea419b0004f635787a562cbd7
---
# Align a scan to CAD

Align a "raw" scan to its CAD model, then release the plan.

## Steps

These are tools of the server profile `core`. Look up their parameters with `tools_describe_tool`, and enable a tool that is not listed with `tools_enable_tools`.

1. Call `demo_load_scan`: Bring the scan into the project.
2. Call `demo_fit_scan`: Find the placement that fits it to the nominal model best.
3. Call `demo_release_plan`: Have the plan released once the fit is good.
4. Leave a request with `request_file_request`: Or leave the release for somebody else to decide.

A request does nothing by itself: somebody decides on it. Do not repeat it, and do not act as if it had been approved.
