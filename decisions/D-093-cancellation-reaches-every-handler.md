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
   fn call_cancellable(&mut self, call: &BusCall, cancel: &dyn CancelFlag) -> ApiReply;

   /// Whether the caller wants the call to stop. Read from the thread of the handler.
   pub trait CancelFlag: Send + Sync {
       fn is_cancelled(&self) -> bool;
   }
   ```

   `fid-bus-api` may not link `fid-bus`, hence a trait there, which `CancelSource` implements. `LocalPort` turns it into the token it hands to `HandlerCtx::derive`, in place of `never()`, at all three places in `pipeline/mod.rs`. `CancelToken` therefore holds an `Arc<dyn CancelFlag>` or takes the source's flag; which one is the builder's choice, as long as reading it takes no lock.
   There is no default implementation that ignores the flag: a port that cannot pass it on would look as if it could.
3. **Where it counts.** The bus looks at the token before it starts the handler and once more just before the commit. From the commit on, the call is not cancelled any more: it is `committed`, and says so. Between the two, only the handler can stop.
4. **What a handler owes.** It looks at the token at least every 100 ms of its own work [unverified for each handler], and between two items of a loop over input. It then returns `HandlerError::Cancelled` and leaves nothing behind: no file, no reserved ID in use, no partial event. A handler that cannot, because it is inside one library call, says so in its node.
5. **What the caller sees.** The reply is the bus error `cancelled`, which every surface already turns into the outcome `cancelled` with no error. A cancellation that came too late is no error either: the caller gets the real result.
6. **Who may cancel.** Whoever holds the token, which is the surface that made the call. The token gives no access to the call of another principal; `job.cancel_job@1` keeps its own rule (REQ-CORE.JOB.CMD-002). An agent can stop its own calls only.
7. **Jobs.** A command that runs as a job gets the job's token by the same path. A port that hands a call over to a job links the two: cancelling the call cancels the job, until the caller was told `accepted`.
8. **Replay.** `journal.replay_exact@1` and other handlers that run commands inside pass their own token on to each inner call.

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
- For each of scan, import and align, one long command is cancelled in the middle on a real project: the journal, the blob store and the export roots are as before.
- `fid mcp` and `Server::stop` end within 1 s [unverified] while such a command runs.

## Decision

_Open._ `claude/mm-core` builds points 1 to 5, 7 and 8 after the coordinator has accepted this.
