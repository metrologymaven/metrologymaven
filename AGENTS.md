# AGENTS.md: rules for coding agents

This file applies to every coding agent working in this repository (Claude Code, Codex, Cursor, Aider, and others). People should read it too.

## What this repository is

The **Metrology Maven public monorepo** ([D-039](decisions/D-039-metrology-maven-name-and-public-home.md)): the specification tree (`spec/`, `seeds/`, `decisions/`), the Rust workspace (`crates/`, `fixtures/`, `tools/`), and the static website (`site/`).

## The two jobs

Never mix a spec expansion and a code implementation in the same PR.

- **Spec expansion** (given an `open` node `spec/.../NODE.md`): follow [prompts/expand-node.md](prompts/expand-node.md) exactly and write **no implementation code**. Do exactly one of:
  1. **Split** the node into 2–9 children (3–7 is typical);
  2. **Finish** it as a leaf; or
  3. **Block** it on a decision.
- **Leaf implementation** (given a `leaf` node's Build prompt): implement it in its named crate (`crates/`) or tool path (`tools/`), obey [CONSTITUTION §8](spec/CONSTITUTION.md#8-engineering-rules-binding-on-implementation-specs-must-not-contradict-them) (no panics, no `unsafe` outside named exceptions, layer rules in `layers.toml`), add `built_in:` and `built_pr:` to the leaf's frontmatter, and run `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check`, and `python tools/scope.py check` (do not commit regenerated `generated/` files; see D-042).

## Hard rules

1. **Stay in your lane.**
   - In a **spec expansion**, write only the target node, its new child folders, the target's `## Children` section, and new files under `decisions/`. Never edit sibling, ancestor or unrelated nodes; record problems in the target's `## Open questions` or open a decision.
   - In a **leaf implementation**, change only the crates/tools/fixtures needed for that leaf plus the leaf's `built_in:`/`built_pr:` frontmatter (and `layers.toml`/`Cargo.lock` if adding a crate).
2. **The constitution wins.** [spec/CONSTITUTION.md](spec/CONSTITUTION.md) defines naming, side-effect classes, determinism, units and the data model. Never contradict it. If it blocks you, open a decision.
3. **Requirements are testable.** One `shall` per requirement, in EARS style ("When <trigger>, the system shall <response>"). No implementation detail above the leaf level unless the constitution mandates it.
4. **Trace everything.**
   - Every child lists the parent requirements it satisfies (`satisfies:`), and every parent requirement must be satisfied by at least one child.
   - Every competitor feature the parent covers (`covers:`) must be covered by at least one child.
5. **Never paste standards text.** ISO, ASME and VDA text is copyrighted. Cite designators and clause numbers only, and paraphrase in your own words. Don't send standards text to any external service.
6. **Mark uncertainty.** Claims about competitor behaviour, standards details or performance numbers you haven't verified get a trailing `[unverified]`.
7. **Record architecture decisions (D-052).** Architectural, solver, UI, rendering, spec-structure and milestone choices are authorized to proceed autonomously under [D-052](decisions/D-052-autonomous-zero-human-bottlenecks.md): record non-local choices in `decisions/D-NNN-*.md` and never stall on external expert or legal outreach. Only external account/credential/financial/licence changes stay outside code commits.
8. **Review gates (D-037 P2 as amended by D-052).** All spec splits, leaves, architectural decisions and implementation PRs are reviewed by an **independent agent reviewer** (a different model or a fresh session without the author's context, which must run `scope.py check`) plus required CI gates. An agent never reviews its own work.
9. **Keep files small and regular.** Use the templates in [templates/](templates/). Frontmatter lists are single-line `[a, b, c]`, and list items must not contain commas.

10. **Research-risk nodes (D-036 rule 4, D-049).** Nodes under KRN.MAN.VAL, UNC.PROP, UNC.MODEL.SUBST, UNC.ORS, TRUST.REPLAY, AGENT.REDTEAM and CMM.STRAT.PROC state acceptance criteria as **measurable hypotheses against project-authored or public mathematical reference data**: "H-n: method X achieves ≤ Y against reference set Z, measured by W".
11. **Open-core & private commercial boundary (D-036 rule 3, D-053).** Never move a capability the open apps need behind a paid service. Nodes whose implementation belongs to the private commercial repository (`metrologymaven-enterprise`) declare `commercial_repo: metrologymaven-enterprise` (inherited by descendants: `ENT.*`, `IND.AIRFOIL.*`, `IND.GEAR.*`, `IND.SHEET.*`, `IND.GAPFL.*`, `IND.TUBE.*`, `IND.PATTERN.*`, `IND.PORT.*`). **Never expand or build `commercial_repo` nodes in this public MIT/Apache-2.0 repository** (`scope.py open` skips them and `scope.py check` rejects `built_in:` on them). Paid service nodes still mark `service` in their Purpose.
12. **Optional private context.** If `../docs/funding-strategy.md` exists, read it for context before expanding ECO, TRUST, QUAL, OUTR, KRN, GDT, UNC or AGENT nodes. Never copy its contents into this repository. Public contributors won't have it, and that's fine.
13. **Domain-critical nodes & provisional honesty (D-045, D-052).** Do not add `needs_expert:` blocks or wait on external expert outreach. Agents expand and implement GD&T, uncertainty and CNC nodes autonomously using clean-room mathematics, standard clause citations (never pasted standards text) and independent arbitrary-precision oracles, while marking any unreviewed interpretation `interpretation: provisional` (or `[unverified]`) so unverified rules are never presented as settled.
14. **Shared types (code).** Crates use `fid-types` for determinism classes, side-effect classes, `sha256:` digests and command IDs (`name@major`) and never redefine them. Add a concept there only when two or more crates need it. Known exception: `fid-canon`'s `Digest` until it converts.

## Working rules (adapted from the Craft family's house rules)

1. **A person is accountable** for everything an agent opens or comments. The PR description names the agent tool that generated content (D-036 rule 2), and every commit is DCO signed-off.
2. **Check, then claim.** Before expanding a node, search open PRs and issues for its ID, and check `claimed_by:`. Claim it before writing, and release the claim if you stop.
3. **Verify before you cite.** Open a node, seed or decision before referring to it. Treat notes in Open questions as hypotheses.
4. **Report only what ran.** Say whether `scope.py check` passed. Never claim a check you didn't run.
5. **Ask only for high-stakes actions:** licensing, publishing, pushing to a new remote, secrets, spending money, destructive git. Otherwise keep working.
6. **`main` is PR-only.** CI and tooling changes go in their own PRs, never mixed with spec expansions.
7. **Keep this file under 10 KB.** Agents may not follow links, so put essential rules here.

## Dependencies (CONSTITUTION §2.1, D-034)

- Depend on specific nodes (level 2 or 3), not whole domains, and only on the same or lower layers.
- When a leaf is implemented, its PR adds `built_in: [crate]` (or a repo path such as `tools/<package>` for non-crate code) (and `built_pr: N`) to the leaf's frontmatter and runs `python tools/scope.py check` to confirm 0 errors. It does not commit the regenerated `generated/` files; those are refreshed on main by a regeneration PR (D-042).
- If you only read a file or format another node publishes (a test suite, manifest, report, token file), use `uses_artifacts: [NODE.ID]` instead of `depends_on`. Never leave a dependency as a prose "interface note".
- Do not declare `human_only`: no command waits for a person, and the record names the true actor (D-072).

## IDs and paths

- Node ID: dotted uppercase segments, e.g. `ALN.RPS.ITER`. Folder: `spec/aln/rps/iter/NODE.md` (lowercase last segment).
- Requirement ID: `REQ-<node id>-NNN`, e.g. `REQ-ALN.RPS-003`.
- Registry command, MCP tool and journal names follow [CONSTITUTION §3](spec/CONSTITUTION.md#3-commands-cli-mcp-and-journal-names).

## Sizes

| Size | Meaning (implementation effort, for a leaf) |
|---|---|
| S | Up to ~200 lines of code plus tests, less than half a day of agent work |
| M | Up to ~600 lines of code plus tests, one PR, about a day |
| L / XL / XXL | Too big for a leaf: split |

## Commit messages

`spec(<NODE.ID>): split into N children`, `spec(<NODE.ID>): leaf`, `spec(<NODE.ID>): blocked on D-NNN`, `seeds(<prefix>): ...`, `tools: ...`.
