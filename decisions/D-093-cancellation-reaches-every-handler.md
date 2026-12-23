---
id: D-093
title: A cancellation reaches the handler that is running
status: accepted
raised_by: AUTO.MCP.SESS and AUTO.CTRL.EXEC
blocks: []
decide_by:
updated: 2026-12-22
---

# D-093: A cancellation reaches the handler that is running

**Status: ACCEPTED 2026-12-22, autonomous under D-052.**

## Question

A handler already gets a `CancelToken` (`HandlerCtx::cancel`), and many look at it. But a call through a port gets `CancelToken::never()`, so nobody can set it. A command that has begun runs to its end, and closing the app, `fid mcp` or a control connection waits for it. How does a caller cancel a call that is under way, without a second way for each surface?

## The interface

1. **One token.** A handler reads `fid_bus::CancelToken`, as before. `CancelSource` stays what sets it, once and for good. `fid-jobs` keeps its token, which already gives out the bus token for the same flag.
2. **The caller brings the flag.** `fid_bus_api::BusPort` gets a fifth operation:

   ```rust
   /// Runs one call that `cancel` can stop.
   fn call_cancellable(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply;

   /// Whether the caller wants the call to stop. Read from the thread of the handler.
   pub trait CancelFlag: Send + Sync {
       fn is_cancelled(&self) -> bool;
   }
   ```

   `fid-bus-api` may not link `fid-bus`, hence a trait there. `CancelSource` and `AtomicBool` implement it. The flag is owned (`Arc`), because the token outlives the borrow of a call, and reading it takes no lock. The bus asks it also under its commit lock, so a flag must not wait for anything. One that panics counts as set.
   An implementation has to write `call_cancellable`; there is no default that ignores the flag, because such a port would look as if it could stop. `call` is provided: it is the same with a flag that is never set.
   The flag belongs to one call and can be set before the call begins. A handle that stops "whatever the port runs now" loses a request that comes a moment too early.
   Inside `fid-bus` the token goes with the channel of the call (`Channel::cancel`, never set unless the channel says otherwise). `run_handlers_as_system` takes it from there too. Jobs use the token of the scheduler.
3. **Where it counts.** The bus looks at the token
   - while the call waits for the writer ticket of its branch. A call that gives up leaves the queue, and those behind it keep their order;
   - before it starts the handler;
   - for the last time under the commit lock, directly before the append. This holds for calls and for filed requests. From the append on, the call is `committed`, and says so.

   Between the last two, only the handler can stop. **A job** has its last look in the scheduler, which ends it as `succeeded` or `cancelled` under one lock before anything is committed.
   **What was done outside the project is always recorded.** A handler that has done something there that the entry reports says so with `HandlerCtx::acted_outside()`. From then on the last look is skipped. The bus says it itself for every command of the classes X1, I1, D1, M1, S1 and A0, once its handler has succeeded: data that has left the computer and a machine that has moved are not undone by leaving out the entry. **For jobs this is open:** the scheduler throws away what a cancelled job gives, so a command that acts outside the project cannot run as a job until `CORE.JOB` can keep such a result. No command of today does both.
   Among the W1 commands the settings commands need it, whose value is in the settings file before the commit, and `job.cancel_job@1`, whose job is already asked to stop.
4. **What a handler owes.** It looks at the token at least every 100 ms of its own work [unverified for each handler], and between two items of a loop over input. It then returns `HandlerError::Cancelled` and leaves nothing behind that anybody can see: no exported file, no reserved ID in use, no partial event. Blobs that no entry refers to may stay, because scan and import store them before the commit; clearing them up is the store's work. Files that a command has prepared are discarded by the bus. A handler that cannot stop, because it is inside one library call, says so in its node. A handler that has called `acted_outside` does not return `Cancelled` any more.
5. **What the caller sees.** The reply is the bus error `cancelled`, which every surface already turns into the outcome `cancelled` with no error. A cancellation that came too late is no error either: the caller gets the real result.
6. **Who may cancel.** Whoever holds the token, which is the surface that made the call. The token gives no access to the call of another principal; `job.cancel_job@1` keeps its own rule (REQ-CORE.JOB.CMD-002). An agent can stop its own calls only.
7. **Replay.** `journal.replay_exact@1` passes its own token on to each command that it runs again. If that command is cancelled, the replay is cancelled. The entry counts as not reached; it is never a difference.

8. **A cancellation of another call does not queue.** `job.cancel_job@1` is a W1 command and would wait for the writer ticket that the command of the job holds, until there is nothing left to cancel. `Handler::ahead` is for such commands: the bus calls it after the preconditions and before the call queues for its branch. The handler asks the job to stop there and says `acted_outside()`; its entry follows when the branch is free, whatever has been committed since. An `expected_head` that does not fit and an idempotency key that is invalid or was used are found before anything is done. A key that somebody else uses in between is left out of the entry. Nothing is done ahead for a call that uses an approval, since another one may have used it first; its `run` does the deed. What can still keep the entry from being written: a right to the branch that a person withdraws in between, a rule of the project that refuses the event, a handler that fails after its deed, and a journal that fails. No other command needs it: what is done ahead cannot use the state of the project at the time of the entry.

Commands that run as jobs keep the token of the scheduler (`CORE.JOB`). A port refuses them today, so there is nothing to link here.

## What uses it, once it is there

`AUTO.SURF.INPROC` keeps a flag for each request and sets it on `Cancel`; `fid_mcp::modes::worker` does so for the command that is inside the send, and on drop, so a stop no longer waits for a long command. The command line sets it on interrupt. These are changes of those nodes, by their owners.

## Options

| Option | For | Against |
|---|---|---|
| A. **A token with the call** (proposed) | The handlers are ready for it; no global state; the caller knows which call it stops | A new operation on a trait with several implementations |
| B. `cancel(session)` on the bus | No change to the trait | Stops whatever runs in the session, also a call that has just begun; needs a table |
| C. End the thread | Works for every handler | Unsafe: leaves locks and files behind |
| D. Every long command as a job | One mechanism | Three areas would have to change their commands first, and short commands that turn out long stay as they are |

## Still open

- **The app window** stops its calls with `LocalPort::canceller`, which asks whatever call the port runs at that moment. It sets the token of that one call, next to the flag of its caller (`CancelToken::either`), and has the weakness that 2 names: a request that comes a moment too early is lost, so the window repeats it. A program run passes the flag of its caller to its steps, but not to the entries that say how the run ended.
- **No other surface cancels yet.** `AUTO.SURF.INPROC`, `fid mcp`, the control server and the command line have to pass the flag, and `job.cancel_job@1` has to use `ahead`. Until then a user can stop nothing with this.
- **Commands that look too rarely.** Alignment looks between the entries that it reads, but not inside its solver. The commands of `fid-catalog`, `fid-report` and `fid-report-forms` look only before they start.
- **A recompute** (`CORE.DEP.RECOMP`) stops between elements: its channel gives no token to the command of an element.

## Acceptance

The items on align, on `fid mcp` and on the shipped `job.cancel_job@1` wait for that.


- A handler that loops until it is cancelled ends within 200 ms of the cancellation, with outcome `cancelled` and no journal entry.
- A cancellation before the handler starts runs nothing. One that arrives after the handler and before the append commits nothing, and the files that the command prepared are gone. One that arrives after it ends as `committed`, with the entry.
- A call that waits for the writer ticket of a branch ends within 200 ms of its cancellation, while the holder still works. The callers behind it are served in their order.
- A flag that was set before the call is seen.
- For each of scan, import and align, one long command is cancelled in the middle on a real project: the journal and the export roots are as before, and the blob store holds at most blobs that no entry refers to.
- A cancellation that arrives after `egress.send@1` has begun to send leaves an entry that says so.
- While one port runs a command that holds the branch, `job.cancel_job@1` from another port stops it: the command ends within 200 ms as `cancelled`, and the journal then holds the entry of the cancellation only.
- The same holds for a command that said `acted_outside`.
- A cancelled replay is `cancelled`, and reports no entry as `DIVERGENT` for it.
- `fid mcp` and `Server::stop` end within 1 s [unverified] while such a command runs.

## Decision

Option A, as described. `claude/mm-app` had built two parts of it at the same time: `Channel::cancel`, which is taken over, and `LocalPort::canceller`, a handle for whatever a port runs. The handle goes away, for the reason in point 2. Its rule to look again before a commit of W1 to W3 only is point 3 without `acted_outside` and outside the lock.
