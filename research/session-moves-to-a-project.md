# An MCP session moves into the project that it creates or opens

Design, not built. Code places are those of claude/mm-agentio `c03d16d9f`; it is built when that is in the shared version. Wanted: a person says "make a project from this scan and evaluate it", and the assistant does both in one session (D-072).

## What happens

`project.create_project@1` and `project.open_project@1` of an agent over `fid mcp --headless` do their work first, as today. If they succeed, the host moves the session, before the answer is written:

1. Refuse to begin while a job of this session runs (`precondition/job_running`). Nothing is created then.
2. Open the target for writing, or for reading as at the start (another program holds the lock, or an import root).
3. Attach the port to the new bus, close the old project with its `close` checkpoint, and release its lock.
4. Answer with `session: "moved"`, the handle, the branch and the access. `next` and `settings_line` (REQ-015) remain for the case that it stays.

If step 2 or 3 fails, the session stays in the old project and keeps its lock, and the answer says that the command has worked, that the session has not moved, and why. It is never in no project by accident. If the target is already its own project, nothing changes and the answer says so.

**Calls that wait** behind the move were meant for the old project. They are not run: `precondition/project_changed`, with the name of the new one.

**An entry in both.** Old project: `session_left` with the ID of the new one, on the branch of the agent, and only if the session has written there; otherwise a visit would leave a branch in a project that was only read. New project: `session_entered` with the ID and head of the old one, directly before the first entry of the session, because opening alone writes nothing.

## Places

| Where | Change |
|---|---|
| `fid-compose/src/host.rs`: `InProcessHost::open_project`, `split`, `HostTransport` | The transport keeps what opening needs (roots, composition, user). `open_project` refuses a second project today; the new `move_to` opens first and releases afterwards. `ScopedPort` changes `ordinary` and `open` with it |
| `fid-bus/src/port.rs`: `LocalPort::attach` | Used as it is |
| `fid-compose/src/lifecycle.rs`: `create`, `open` | Say which folder it was. Create releases its lock before the host takes it; the short gap is closed by handing over the open project |
| `fid-mcp/src/modes/worker.rs` | After a move, answers the queued commands without sending them |
| `fid-mcp/src/modes/mod.rs`: `ModeTransport.access` | Read-only or not, from the new project |
| `fid-mcp/src/session/mod.rs`: `McpTransport`, `Session.branch` | A method that gives the move once; the session takes the new branch, tells it in the answer, and drops the `notice` that no project is open |
| Texts: `NO_PROJECT` in `headless.rs`, both tool descriptions, `docs/cli/connect-an-agent.md` | Say that the session moves |
| Spec: HEADLESS REQ-004, LIFE REQ-015, SESS | One new requirement each |

**Announced again:** the tool list does not depend on the project (HEADLESS REQ-002), and this server has no resources. `notifications/tools/list_changed` is still sent, as asked, for clients that show the project beside the tools; it costs one more `tools/list`.

## To decide

1. **Several chats over one process.** A desktop client may use one `fid mcp` for all its chats [unverified]. If one chat moves, the next call of another would go to the wrong project. My proposal: every answer names the project, and a call that changes something may name the project it is meant for in `_meta`; if that is not the present one, it is refused. For clients of 2026-07-28 this is needed anyway: by D-070 no answer may depend on an earlier request, so they have to name it after a move.
2. **`fid mcp --bridge` and the app's control channel** do not move: the project there is what the person has on the screen. They keep `next` and `settings_line`.
3. **A text in a project that tells the agent to go elsewhere** can do no more than now: the allowed folders, the agent's own branch, nothing replaced. The record shows the way.

## Tests

The real program: create, import, list and undo in one session; the old lock is free for a second program; a locked target gives reading; a target that vanished leaves the session where it was; a queued call is refused; both entries are there after a restart, and none in a project that was only read; the same from a session without a project; an open project named twice.
