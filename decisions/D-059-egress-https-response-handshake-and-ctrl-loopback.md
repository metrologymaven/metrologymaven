---
id: D-059
title: Egress HTTPS transport policy, D-035 bounded responses, R0 handshake permit and fid-ctrl loopback exception
status: accepted
raised_by: CORE.BUS.POL.EGRESS Part 2 preparation
amends: [D-035]
blocks: []
decide_by: 2026-12-02
updated: 2026-12-02
---

# D-059: Egress HTTPS transport policy, D-035 bounded responses, R0 handshake permit and fid-ctrl loopback exception

**Status: ACCEPTED 2026-12-02, autonomous under founder delegation and D-052.** Amends `D-035` (proposals #3 and #7 concrete bounds, permit shape, and transport policy for `CORE.BUS.POL.EGRESS`).

## Question

Before `CORE.BUS.POL.EGRESS` Part 2 ships the `https` egress transport and `net_guard_suite`, what exact normative rules govern:

1. HTTPS TLS verification, bounded timeouts and cancellation, HTTP status handling, host pinning, DNS-rebinding defense, and redirect refusal;
2. `D-035` #3 bounded response headers and bodies, wire-length budgets, and empty-payload `GET` fetches on `egress.send@1`;
3. `D-035` #7 / `D-023` scoped R0 read-only driver-host handshake permits (including multi-host checks);
4. `fid-ctrl`'s loopback-only local IPC sockets (`server.rs` and `client.rs`) relative to `REQ-CORE.BUS.POL.EGRESS-004` and `CORE.BUS.LINT` REQ-004; and
5. Cross-platform OS sandbox verification for `AC-4` (`net_guard_suite`) across Linux, macOS, and Windows?

## Context

- `spec/core/bus/pol/egress/NODE.md` Part 1 (PR `#336` + hardening PR) established `egress.send@1` (`X1`, `determinism: N`), `Destinations` from A0 machine settings, `EgressApproval`, `NetPermit<'s>` (`X1 | I1 | D1`), `NetworkRootTransport`, and `fid_net::connect_tcp`, but explicitly gated shipping the `https` transport on promoting redirect refusal and DNS/host-pinning rules into formal requirements and settling `D-035`, `fid-ctrl`, and cross-platform `AC-4`.
- **`D-035` #3 & #7 (`CONSTITUTION §3.1`, `§8`):** Accepted 2026-11-17, requiring `egress.send@1` to return a bounded, size-capped untrusted (`C6`) response body (with pure fetches using an empty payload — required by `ECO.REL.UPD` [`REQ-002`/`REQ-009`/`AC-7`: 15 s timeout, 1 MiB response cap] and `UNC.RDL.TRACIM.RUN`), requiring hostile I/O parsers and timeouts to be strictly bounded and fail closed (`CONSTITUTION §8`), and requiring a scoped read-only socket permit for the `D-023` R0 driver-host handshake (`PLAT.DOCTOR.HOSTCHK.HOSTS` `REQ-001`–`REQ-003`: sequential check of each configured host, 5 s deadline per host, configured hosts only, no scanning, handshake message only).
- **Workspace socket audit & `CORE.BUS.LINT` REQ-004:** Across all non-test product crates in the workspace, only two crates open sockets via `std::net`: `fid-net` (`crates/fid-net/src/lib.rs:45–49`, behind `&NetPermit`) and `fid-ctrl` (`crates/fid-ctrl/src/server.rs:191` `TcpListener::bind` and `crates/fid-ctrl/src/client.rs:414` `TcpStream::connect_timeout`). Both `fid-ctrl` sites already enforce exact `127.0.0.1` or `::1` loopback before socket creation (`server.rs:130–136,176–179`; `client.rs:191–196,406–408`) and verify loopback peer addresses after accept/connect (`server.rs:320`; `client.rs:421–425`) with zero DNS resolution and HMAC-SHA256 mutual authentication (`AUTO.CTRL.AUTH`). `fid-ctrl` is a surface crate (`AUTO.CTRL`), whereas `fid-net` depends on `fid-bus` (`[core]` crate in `lint-allowlist.toml:32`); linking `fid-ctrl` to `fid-net` would create `fid-ctrl -> fid-net -> fid-bus`, violating `CORE.BUS.LINT` REQ-004 (`CONSTITUTION C3`), and neither startup listening nor `CtrlClient` diagnostics run inside an executing X1/I1/D1 command.
- **Supply-chain & architectural boundaries:** `fid-net` and `fid-bus` are both `engine`-layer crates (`layers.toml`), with `fid-net` depending on `fid-bus` (never vice versa). All dependencies must satisfy `deny.toml`, `house-rules/spdx-allowlist.toml`, zero new advisory ignores, workspace MSRV `1.89`, and `unsafe_code = "forbid"` (`CONSTITUTION §8`).
- **Cross-platform OS sandboxing:** CI (`.github/workflows/rust.yml:158,543,546,549`) enforces kernel-level network isolation on Linux (`unshare --net`) and macOS (`sandbox-exec -p '(version 1)(allow default)(deny network*)'`), while unprivileged non-`unsafe` Windows test runs have no equivalent CLI kernel socket sandbox.

## Options

| Option | For | Against |
|---|---|---|
| A. Defer host-pinning/DNS rules to transport prose, widen `permits_network(R0) = true`, and route `fid-ctrl` through `fid-net` | Fewer distinct permit types | Leaves `NODE.md` redirect/DNS gap unresolved; lets any R0 handler open unconstrained TCP/egress sockets (breaking `REQ-CORE.BUS.POL-008`); breaks `CORE.BUS.LINT` REQ-004 (`fid-ctrl -> fid-net -> fid-bus`) |
| B. Require a general-purpose third-party HTTP/TLS stack inside `fid-bus`, allow redirects/proxies by default, and skip OS sandboxing outside Linux | Fast initial wiring | Violates acyclic `fid-net -> fid-bus` split; exposes proxy/redirect/rebinding SSRF side doors; leaves `D-035` response caps, HTTPS deadlines, and macOS/Windows `AC-4` behavior unspecified |
| C. **Enforce strict TLS/host-pinning/no-redirect, bounded HTTPS timeouts (`15 s` default) and response header caps in `fid-net` (crypto-provider-agnostic), bound `D-035` responses at 1 MiB with empty-payload `GET`, add a distinct bounded allowlist-pinned R0 `HandshakePermit<'s>`, carve out `fid-ctrl`'s loopback-only IPC sockets with five binding invariants, and lock cross-platform `AC-4` verification** (Accepted) | Closes every normative spec gate in `CORE.BUS.POL.EGRESS` cleanly; preserves `permits_network` (`X1\|I1\|D1`), `CORE.BUS.LINT` REQ-004, `C6`, `C7`, and `§8`; keeps `D-059` independent of any specific TLS crypto provider; unblocks `ECO.REL.UPD` (`15 s` timeout, 1 MiB cap), `UNC.RDL.TRACIM.RUN`, multi-host `PLAT.DOCTOR.HOSTCHK.HOSTS`, and `CORE.BUS.PIPE.STAGE` | Adds one dedicated permit type (`HandshakePermit<'s>`) and documents Windows `AC-4` honestly as compile-time + static audit until an AppContainer CI step lands |

## Decision

**Accepted (option C), 2026-12-02, autonomous under founder delegation and D-052.**

### 1. HTTPS TLS Verification, Bounded Timeouts, HTTP Statuses, Host Pinning, DNS Rebinding & No-Redirect

1. **TLS verification & session hygiene:** Every `https` send negotiates TLS 1.2 or higher with TLS session resumption disabled, verifying the server certificate chain and hostname strictly against the configured URL's host (`ServerName`) using platform/OS trust roots (or an explicit test CA root in test harnesses). Certificate or hostname verification shall never be disabled.
2. **Explicit HTTP status semantics & strict no-redirect:**
   - HTTP **`2xx`** responses (subject to bounded header and body checks in §2) record outcome **`sent`**.
   - HTTP **`3xx`** responses are never followed: the transport immediately closes the socket without reading or acting on `Location` and records outcome **`failed`**.
   - Any other non-`2xx` status (**`4xx`**, **`5xx`**, or unexpected **`1xx`**) immediately closes the socket and records outcome **`failed`** (never retrying).
3. **Single resolution, fail-closed multi-record DNS filter, host pinning & SSRF/DNS-rebinding defense:**
   - Literal IPv4 destinations skip DNS resolution and connect directly (subject to the IP filter below).
   - Non-literal DNS hosts resolve at most once per invocation inside `fid-net` under `&NetPermit`.
   - Before filtering, every resolved or literal `IpAddr` unwraps IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d`) to their embedded IPv4 address so IPv4-mapped IPv6 cannot bypass IPv4 rules.
   - The filter **always** rejects unspecified / "this network" (`0.0.0.0/8` where `octets[0] == 0`, and `::`), broadcast (`255.255.255.255`), multicast (`224.0.0.0/4`, `ff00::/8`), and link-local (`169.254.0.0/16`, `fe80::/10` — cloud metadata SSRF) addresses before opening any socket.
   - Loopback (`127.0.0.0/8`, `::1`) is rejected by default. Even under an explicit loopback-allow test mode, loopback is permitted **only** when the configured URL host is literally `"127.0.0.1"` or `"localhost"` (blocking DNS-rebinding attacks such as `evil.example -> 127.0.0.1` or `evil.example -> ::ffff:127.0.0.1` even in test mode).
   - RFC 1918 private intranet addresses (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) remain permitted for administrator-configured on-premises servers.
   - **Multi-record DNS fail-closed rule:** The filter checks **every** IP address returned by the DNS lookup and **fails closed for the entire send if any resolved IP address is forbidden** (preventing mixed-record SSRF answers such as `[169.254.169.254, 93.184.216.34]` from slipping past). When all resolved addresses are permitted, the transport pins one deterministically (preferring IPv4) and opens at most one TCP connection.
   - The pinned `(SocketAddr, ServerName)` pair is used for the entire TCP, TLS, and HTTP exchange without opening a second connection or contacting any other host or port.
   - The transport ignores proxy environment variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`), sends no cookies, performs no connection reuse across invocations, and never retries automatically (`REQ-CORE.BUS.POL.EGRESS-006`).
4. **Bounded HTTPS timeouts & prompt cancellation (`ECO.REL.UPD`, `CONSTITUTION §8`):**
   - `HttpsTransport` enforces a bounded total deadline across TCP connect + TLS handshake + request write + response read, defaulting to **`15 s`** (`DEFAULT_HTTPS_TOTAL_TIMEOUT = 15 s`, satisfying `ECO.REL.UPD` `REQ-002`/`REQ-009`/`AC-7`), with connect timeout bounded by the total deadline (default `10 s`), configurable within a hard ceiling of **`1..=60 s`**.
   - Blocking socket I/O uses bounded slice timeouts (`<= 250 ms`) so `CancelToken` cancellation is observed promptly (closing the socket and returning `cancelled`).
   - Exceeding the total deadline immediately closes the socket and records outcome `failed` (never retrying).
5. **Crypto-provider-agnostic crate & supply-chain boundary:** All TLS and HTTPS transport code lives exclusively in `crates/fid-net` (zero TLS or socket dependencies in `fid-bus`). Any selected TLS stack and trust-root loader MUST comply with `deny.toml` and `house-rules/spdx-allowlist.toml` with zero new advisory ignores, workspace MSRV `1.89`, and `unsafe_code = "forbid"` in all first-party crates.

### 2. D-035 Bounded Response Headers & Body, Wire Budget & Empty-Payload `GET` (`D-035` #3, `CONSTITUTION §3.1`, `§8`)

1. **`GET` method & empty-artifact rule:** `HttpMethod::Get` is added alongside `PUT` and `POST` for `https` destinations (`bus.egress_destinations` schema enum `["PUT", "POST", "GET"]`). A `GET` destination accepts **only** the empty artifact (`b""`, SHA-256 `sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`); any non-empty artifact is refused with `validation/bad_artifact` before any socket opens.
2. **Bounded HTTP response headers & strict framing (`CONSTITUTION §8`):** Response status lines and headers are bounded to **`MAX_RESPONSE_HEADER_BYTES = 16_384` (16 KiB)** and **`MAX_RESPONSE_HEADERS = 64`** headers. Malformed status lines, bare CR or NUL bytes, obs-fold line continuations, oversized headers, or conflicting `Transfer-Encoding` + `Content-Length` headers (HTTP request/response smuggling) immediately close the socket and record outcome `failed`.
3. **Fail-closed response body cap:** Response bodies are bounded by a hard ceiling `MAX_RESPONSE_BYTES = 1_048_576` (1 MiB) and an optional caller-supplied parameter `max_response_bytes` (`0..=1_048_576`, defaulting to `1_048_576`; any out-of-range value returns `validation/schema`). Reading stops at `limit + 1` bytes and never pre-allocates from an untrusted `Content-Length` header. If the response exceeds the limit, the transport immediately closes the socket, discards partial bytes, and records outcome `failed` (never silently truncating).
4. **Untrusted typing, base64 wire-length clarity & journal redaction (`CONSTITUTION C6`):** Every received response body is typed as untrusted data (`Untrusted<Vec<u8>>`). The `egress.send@1` command result returns `{ outcome, bytes, remote_receipt?, response_bytes?, response_digest?, response_body_b64? }` with `response_body_b64` marked `x-untrusted: true` and schema **`maxLength = 1_398_104`** (exact RFC 4648 base64 expansion of `MAX_RESPONSE_BYTES = 1_048_576`). Callers traversing 1 MiB surface/control JSON envelopes (`fid-surface::MAX_ENVELOPE_BYTES` / `fid-ctrl::MAX_MESSAGE_BYTES`) pass a smaller `max_response_bytes` (`<= 750_000`), while in-process callers (`ECO.REL.UPD`, `UNC.RDL.TRACIM.RUN`) consume `Untrusted<Vec<u8>>` / `fid-canon` directly up to the full 1 MiB cap. The Record Journal `EgressSend` event records **only** `response_bytes` and `response_digest` (when a response body was received) and never raw response payload bytes.

### 3. D-035 / D-023 Scoped R0 Driver-Host Handshake Permit (`D-035` #7, `CONSTITUTION §3.1`)

1. **`NetPermit` unchanged:** `permits_network(SideEffect::R0)` remains `false`, and `NetPermit<'s>` remains strictly restricted to `X1 | I1 | D1`.
2. **Distinct bounded-allowlist `HandshakePermit<'s>`:** `fid-bus` introduces a separate, narrower, non-cloneable, lifetime-bound `HandshakePermit<'s>` issued at most once per `PermitScope` **only** to an executing command with `side_effect == SideEffect::R0 && network == Network::Device` (returning `policy/class_forbidden` otherwise or on duplicate issuance). To support multi-host checks such as `PLAT.DOCTOR.HOSTCHK.HOSTS` (`REQ-001`, `REQ-002`) within one command execution while preserving at-most-one permit per `PermitScope`, `HandshakePermit<'s>` is pinned to a **bounded, non-empty allowlist of administrator-configured pure-data `HostEndpoint` values (`1..=MAX_HANDSHAKE_ENDPOINTS`, with `MAX_HANDSHAKE_ENDPOINTS = 64` matching `MAX_DESTINATIONS`)** representing IPv4/IPv6 addresses and non-zero ports (zero DNS resolution and zero `std::net` imports inside `fid-bus`). Empty or oversize allowlists and port `0` are rejected (`policy/class_forbidden` or `validation/schema`), a single-endpoint convenience constructor is provided, and `permit.allows(target)` checks membership.
3. **Bounded read-only handshake API:** `HandshakePermit<'s>` unlocks **only** `fid_net::connect_host_handshake(permit: &HandshakePermit<'_>, target: HostEndpoint, timeout: Duration)`. Before opening any socket, `connect_host_handshake` verifies `permit.allows(target)` and fails closed with `PermissionDenied` for any endpoint not in the allowlist (zero DNS, zero network scanning). Per handshake, it enforces a hard 5 s maximum timeout (`MAX_HANDSHAKE_TIMEOUT`), 4 KiB maximum write (`MAX_HANDSHAKE_WRITE_BYTES`), and 64 KiB maximum read (`MAX_HANDSHAKE_READ_BYTES`). Passing a `HandshakePermit` to `fid_net::connect_tcp` or `EgressSender::send` fails to compile.

### 4. Narrow Loopback-Only Local IPC Exception for `fid-ctrl` (`AUTO.CTRL.{WIRE,AUTH,CLIENT}`)

`crates/fid-ctrl/src/server.rs` (`TcpListener::bind`) and `crates/fid-ctrl/src/client.rs` (`TcpStream::connect_timeout`) are explicitly exempted from `REQ-CORE.BUS.POL.EGRESS-004` as authenticated loopback-only local IPC, subject to five binding conditions:

1. **Exclusive scope:** Only `fid-ctrl` is exempted. No other product crate may open sockets outside `fid-net` without its own accepted decision record.
2. **Pre-socket and post-connect loopback checks:** `fid-ctrl` MUST reject any address other than exact `127.0.0.1` or `::1` before socket creation (`loopback_address` in `server.rs:130–136,176–179`; `is_allowed_address` in `client.rs:191–196,406–408`) AND verify a loopback peer address after accept or connect (`server.rs:320`; `client.rs:421–425`).
3. **Zero DNS resolution:** `fid-ctrl` parses literal IP addresses only and performs zero hostname lookup.
4. **Authenticated local control channel:** Every connection requires HMAC-SHA256 mutual authentication backed by an owner-only token file (`AUTO.CTRL.AUTH`, `D-048`).
5. **Surface isolation preserved:** `fid-ctrl` never depends on `fid-net` or `fid-bus`, preserving `CORE.BUS.LINT` REQ-004. Any future socket-crate lint added under `CORE.BUS.LINT` (in its own separate tooling PR) shall allow `fid-net` (the network facade) and `fid-ctrl` (this loopback-IPC exception) only.

### 5. Cross-Platform OS Sandbox Verification for AC-4 `net_guard_suite`

1. **Linux:** Kernel-enforced empty network namespace (`unshare -r -n` rootless, falling back to `sudo -n unshare --net` where AppArmor restricts unprivileged user namespaces) with a mandatory negative-control socket-denial probe asserting `ENETUNREACH`, `/proc/net/dev` RX/TX counters equal to `(0, 0)`, and empty `/proc/net/{tcp,tcp6,udp,udp6}` before and after executing all registered non-X1/I1/D1 (`network: "none"`) commands.
2. **macOS:** Kernel-enforced Seatbelt profile `sandbox-exec -p '(version 1)(allow default)(deny network*)'` with a mandatory negative-control socket-denial probe asserting `PermissionDenied` (`EPERM`) before executing the command suite.
3. **Windows:** In-process execution of all registered non-X1/I1/D1 (`network: "none"`) commands plus compile-time `&NetPermit` enforcement and workspace-wide static `std::net`/socket-crate source auditing (verifying only `fid-net` and `fid-ctrl` touch sockets). Unprivileged non-`unsafe` kernel socket sandboxing is enforced on CI Linux and macOS until a Windows AppContainer CI step lands.

## Consequences

- **Pure PR separation preserved:** This decision PR touches only `decisions/D-059-egress-https-response-handshake-and-ctrl-loopback.md` and `spec/core/bus/pol/egress/NODE.md` (zero Rust, Cargo, `deny.toml`, `lint-allowlist.toml`, or CI changes). The `CORE.BUS.POL.EGRESS` Part 2 implementation lands in its own stacked build PR, and any future `CORE.BUS.LINT` socket-crate lint lands in its own tooling PR.
- **No weakening of `CONSTITUTION §3.1`, `C3`, or `§8`:** `permits_network` stays strictly `X1 | I1 | D1`, `fid-bus` remains free of `std::net` and TLS dependencies, `fid-ctrl` remains free of `fid-bus`/`fid-net`, every HTTPS exchange has bounded timeouts (`15 s` default) and bounded headers (`16 KiB` / `64` headers), and every unvetted socket outside `fid-net` stays forbidden.
- **Downstream consumers unblocked:** `ECO.REL.UPD` (empty-payload `GET`, `15 s` default timeout, 1 MiB response cap), `UNC.RDL.TRACIM.RUN` (bounded untrusted responses), `PLAT.DOCTOR.HOSTCHK.HOSTS` (scoped R0 multi-host allowlist `HandshakePermit`, 5 s per-host deadline), and `CORE.BUS.PIPE.STAGE` (pipeline wiring over `fid-bus` + `fid-net`) now have concrete, testable requirements in `CORE.BUS.POL.EGRESS`.
- **Follow-up spec update in this PR:** `spec/core/bus/pol/egress/NODE.md`.
