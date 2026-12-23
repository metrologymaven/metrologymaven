---
id: VIZ.CAPTURE.REC
title: Recording sessions, indicator and governance
level: 3
parent: VIZ.CAPTURE
kind: module
status: split
phase: P1b
size: L
owners: []
claimed_by:
satisfies: [REQ-VIZ.CAPTURE-006, REQ-VIZ.CAPTURE-007, REQ-VIZ.CAPTURE-008, REQ-VIZ.CAPTURE-009]
covers: []
depends_on: [CORE, VIZ.SHELL.DOCK]
cli: [fid capture start-recording, fid capture stop-recording, fid capture get-recording-status]
mcp: [capture_start_recording, capture_stop_recording, capture_get_recording_status]
journal: [capture.start_recording@*, capture.stop_recording@*, capture.get_recording_status@*]
updated: 2026-11-17
---

# VIZ.CAPTURE.REC: Recording sessions, indicator and governance

## Purpose

The recording session that view-track and video capture run inside: start and stop commands, the always-visible recording indicator, org policy (mandate, forbid, allow screenshots only), panel redaction, local-only storage with retention, and the rule that an agent can only propose a recording, never start or stop one, and nobody can hide it.

## Scope

**In:**
- `capture.start_recording@1` and `capture.stop_recording@1`
- Recording policy model in org settings (mandate, forbid, screenshots-only, retention)
- Recording indicator in every app window (hosted by the shell)
- Agent start requests turned into Inbox proposals
- The name of whoever started a recording, in its entry and in the indicator
- Panel redaction rules for captured frames
- Local storage of recorded media in the project store

**Out** (and which node owns it instead):
- View-track sampling (`VIZ.CAPTURE.TRACK`); video readback and segments (`VIZ.CAPTURE.VIDEO`)
- Export of media (`VIZ.CAPTURE.EXPORT`)
- Inbox UI (`VIZ.INBOX`)
- Setting org policy itself (A0, `CORE`)

## Requirements

- **REQ-VIZ.CAPTURE.REC-001** While recording, an indicator shall be visible in every window of the app, and no theme, skin, kiosk layout or agent shall be able to hide it.
- **REQ-VIZ.CAPTURE.REC-002** When an agent principal calls `capture.start_recording@1`, the system shall create a proposal for a human to accept and shall not start recording.
- **REQ-VIZ.CAPTURE.REC-003** If org policy forbids recording, then start shall fail with `PolicyForbidden` and journal nothing.
- **REQ-VIZ.CAPTURE.REC-004** While org policy mandates recording, the system shall start recording at session start and shall refuse stop by non-admin principals.
- **REQ-VIZ.CAPTURE.REC-005** Recorded media shall be stored only in the local project store, and the module shall offer no path that sends media off the machine.
- **REQ-VIZ.CAPTURE.REC-006** Panels marked for redaction shall be blanked in every captured frame before encoding.
- **REQ-VIZ.CAPTURE.REC-007** If the indicator cannot be shown in every open window, then the system shall record no viewport video and no window video.

## Interfaces

- **Offers:** recording session state and policy API used by SHOT, TRACK, VIDEO and OSCAP; `capture.start_recording@1`, `capture.stop_recording@1`.
- **Consumes:** CORE settings, principals and proposals; `VIZ.SHELL.DOCK` indicator host.

## Decomposition hints

SESSION (start, stop, state), POLICY, INDIC (indicator), AGENTREQ (proposal path), REDACT, RETAIN.

## Open questions

- Retention rules may later follow an export-control classification in project metadata (candidate owner `CORE.PRJ.META`); `VIZ.CAPTURE.REC.POLICY` only computes `retain_until`, and payload disposal is TRUST's (per `CORE.STO.CAS`), not yet specified there.
- Split: policy (data), session (commands and the Activity Log recording flag, CONSTITUTION Â§3 D-031), indicator (UI rule) and redaction (frame rule) are independent and each testable alone. Agent start requests use `human_only` and the generic pending-request path (`CORE.BUS.POL.PROJ`), approved in `VIZ.INBOX.ACTIONS.REQS`. D-072 lets agents start most commands; whether that holds for recording what a person does is a safeguard that only the owner of the product can lift, and it is an open question. The same holds for stopping one. Media leaves the machine only through `egress.send@1` (CONSTITUTION Â§3.1).
- `VIZ.SHELL.DOCK` must expose a reserved per-window draw layer and per-frame layout snapshots (requested by INDIC and REDACT).

### Design note: a person records in the app (2026-12-23, plan, nothing of it is built)

- **On hold.** Two questions are with the owner of the product: who may record at all, and how a person is confirmed. No program has a provider of `HumanPresence`, so every session is a script and nobody can start a recording. Nobody builds a provider before that is answered, because it decides about every `human_only` command. The choices are a dialog of the app that only real input of its window answers (another program of the same user can fake that) or a check by the operating system (stronger, and separate work for each system).
- **Sign.** The app draws `IndicatorState` last in every window and implements `RecordingSign`. What a system tells about a covered window has to be tried; where it does not tell, the app does not claim to know.
- **First source: the view track.** The window puts its present view into a shared cell, a small thread samples it, so drawing never waits. The app asks for the status every 2 s, so that segments are attached while nobody does anything.
- **No video in the product.** It has no encoder (D-073), so `viewport_video` and `window_video` stay `SourceUnavailable`.
- **Next after it:** `VIZ.CAPTURE.TRACK.REPLAY`, without which a recording cannot be watched.
- **Closing the window** while a recording runs: the app asks the person to stop first; else the recording is interrupted and a person closes it later.

## Children

| ID | Title | Satisfies | Covers |
|---|---|---|---|
| VIZ.CAPTURE.REC.POLICY | Recording policy keys and policy evaluation (leaf) | 003 004 | none |
| VIZ.CAPTURE.REC.SESSION | Recording session start, stop and status (leaf) | 002 003 004 005 007 | none |
| VIZ.CAPTURE.REC.INDIC | Unsuppressible recording indicator (leaf) | 001 | none |
| VIZ.CAPTURE.REC.REDACT | Panel redaction marks and frame masking (leaf) | 006 | none |
