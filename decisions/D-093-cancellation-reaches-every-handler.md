---
id: D-093
title: A cancellation reaches the handler that is running
status: proposed
raised_by: AUTO.MCP.SESS and AUTO.CTRL.EXEC
blocks: []
decide_by:
updated: 2026-12-22
---

# D-093: A cancellation reaches the handler that is running

**Status: PROPOSED. Interface only; `CORE.BUS` and `CORE.JOB` build it.**

## Question

A handler already gets a `CancelToken` (`HandlerCtx::cancel`), and many look at it. But a call through a port gets `CancelToken::never()`, so nobody can set it. A command that has begun runs to its end, and closing the app, `fid mcp` or a control connection waits for it. How does a caller cancel a call that is under way, without a second way for each surface?

## The interface

1. **One type.** `fid_bus::CancelSource` and `CancelToken` stay as they are: one flag, set once, never cleared. `fid-jobs` keeps its token, which already gives out the bus token for the same flag.
2. **The caller brings the token.** `fid_bus_api::BusPort` gets a second operation:

   ```rust
   /// Runs one call that `cancel` can stop. `call` is the same with a token that is never set.
   fn call_cancellable(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply;

   /// Whether the caller wants the call to stop. Read from the thread of the handler.
   pub trait CancelFlag: Send + Sync {
       fn is_cancelled(&self) -> bool;
   }
   ```

   `fid-bus-api` may not link `fid-bus`, hence a trait there, which `CancelSource` implements. The flag is owned (`Arc`), because the token outlives the borrow of a call. `LocalPort` turns it into the token that `HandlerCtx::derive` gets in place of `never()`. Of the three places in `pipeline/mod.rs` that say `never()`, only the one of a direct call (line 1972 at 574ddddd4) serves ports. Jobs use the token of the scheduler. `run_handlers_as_system` gets a parameter for the token of whoever calls it. Reading the flag takes no lock.
   There is no default implementation that ignores the flag: a port that cannot pass it on would look as if it could.
3. **Where it counts.** The bus looks at the token before it starts the handler and for the last time in `commit_common`, under the commit lock and directly before the append. This holds for calls, jobs and filed requests alike. From the append on, the call is not cancelled any more: it is `committed`, and says so. Between the two, only the handler can stop. **One exception:** once data has started to leave the computer (`egress.send@1`), the entry is always committed, whatever the token says; otherwise a disclosure would go unrecorded.
4. **What a handler owes.** It looks at the token at least every 100 ms of its own work [unverified for each handler], and between two items of a loop over input. It then returns `HandlerError::Cancelled` and leaves nothing behind that anybody can see: no exported file, no reserved ID in use, no partial event. Blobs that no entry refers to may stay, because scan and import store them before the commit; clearing them up is the store's work. A handler that cannot, because it is inside one library call, says so in its node.
5. **What the caller sees.** The reply is the bus error `cancelled`, which every surface already turns into the outcome `cancelled` with no error. A cancellation that came too late is no error either: the caller gets the real result.
6. **Who may cancel.** Whoever holds the token, which is the surface that made the call. The token gives no access to the call of another principal; `job.cancel_job@1` keeps its own rule (REQ-CORE.JOB.CMD-002). An agent can stop its own calls only.
7. **Replay.** `journal.replay_exact@1` and other handlers that run commands inside pass their own token on to each inner call. If an inner call is cancelled, the outer one is cancelled too; it is never counted as a difference.

Commands that run as jobs keep the token of the scheduler (`CORE.JOB`). A port refuses them today, so there is nothing to link here.

## What uses it, once it is there

`AUTO.SURF.INPROC` keeps a source for each request and sets it on `Cancel`; `fid_mcp::modes::worker` does so for the command that is inside the send, and on drop, so a stop no longer waits for a long command. The command line sets it on interrupt. These are changes of those nodes, by their owners.

## Options

| Option | For | Against |
|---|---|---|
| A. **A token with the call** (proposed) | The handlers are ready for it; no global state; the caller knows which call it stops | A new operation on a trait with several implementations |
| B. `cancel(session)` on the bus | No change to the trait | Stops whatever runs in the session, also a call that has just begun; needs a table |
| C. End the thread | Works for every handler | Unsafe: leaves locks and files behind |
| D. Every long command as a job | One mechanism | Three areas would have to change their commands first, and short commands that turn out long stay as they are |

## Acceptance

- A handler that loops until it is cancelled ends within 200 ms of the cancellation, with outcome `cancelled` and no journal entry.
- A cancellation before the handler starts runs nothing. One that arrives between the last look and the commit ends as `committed`, with the entry.
- For each of scan, import and align, one long command is cancelled in the middle on a real project: the journal and the export roots are as before, and the blob store holds at most blobs that no entry refers to.
- A cancellation that arrives after `egress.send@1` has begun to send leaves an entry that says so.
- A cancelled replay is `cancelled`, and reports no entry as `DIVERGENT` for it.
- `fid mcp` and `Server::stop` end within 1 s [unverified] while such a command runs.

## Decision

_Open._ `claude/mm-core` builds this after the coordinator has accepted this.
