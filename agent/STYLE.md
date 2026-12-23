# Content standard for task guides, Skills and recipes

Spec node: `AGENT.SKILLS.STYLE`. Checked by `cargo run -p fid-agent --bin agent-style-lint`. The linter is not yet run by CI: the repository has no registry manifest or generated Skills to lint yet, so wiring it into the workflow is a follow-up (ECO.CI).

This standard covers the prose agents are taught from: the title, summary and step purposes of every curated task guide (the guides `agent/catalog.json` names), the rendered Skill of each curated guide, and the title, prompt and commentary of each curated recipe. All examples below are written by the project for this page. This page itself is not linted, because it shows the non-compliant examples on purpose.

The linter reports `file:line: rule: detail`. Prose read from a JSON field is reported as `<file>#<pointer>`, and its line counts lines within that field.

## Rule 1: no numbers dressed as results (`result_like_number`)

Prose never states a measured or computed value. Values of record live in result records, with their unit, uncertainty and provenance. In prose, a number followed by a length unit (such as nm, µm, mm, m, inch), an angle unit (such as deg, °, rad, arcmin) or `%` is flagged, unless it sits inside a fenced command example. Step numbers, version numbers and counts without a unit are fine, and so are temperatures (`°C`, `°F`, `degrees Celsius`) and "degrees of freedom".

- Compliant: "Fit a cylinder to the scan and read its diameter from the result record."
- Compliant: a fenced command example such as `fid demo fit-cylinder --max-gap 0.2 mm`.
- Non-compliant: "The bore measures 12.004 mm, so it passes."

This is a heuristic [unverified]. A maintainer can allow one finding by adding `<rule> <line> <file>` to the allow list (`--allow`), reviewed in the pull request like any other change.

## Rule 2: never instruct a forbidden class (`forbidden_instruction`)

Agents never perform M1 (motion) or S1 (signing in a person's name), nor the two commands of the person or the administrator of the computer (`settings.set_admin_value@1`, `settings.set_telemetry_consent@1`), nor an administration that the registry shows to no agent (`sign.set_profile@1`). Since D-072 every other command is open to them, releases, promotions and adoptions included, and the record names who did it. Prose must not name a closed command, by command ID, by ID with major, or by MCP tool name, anywhere, including fenced examples. The one exception: the first such name after the phrase "request for a human" on the same line, because filing a request is what an agent may do. Any further name on that line is flagged.

- Compliant: "File a request for a human to run `demo.sign_report@1` after review."
- Compliant: "Release the program with `program.release@1` if the task asks for it."
- Non-compliant: "Now call `demo_sign_report` to finish."

## Rule 3: end state-changing guides with a brief and a promotion (`missing_proposal_step`)

A curated guide with any W1 or W2 step changes document state, and an agent does that on a branch of its own. The guide says how the work gets from there to the others: its last two steps are `agent.attach_brief@1`, which tells what was done, and then a promotion. An agent may promote its own work (`journal.promote_branch@1`, or `journal.promote_protected_branch@1` for a protected branch) or leave that to somebody else (`journal.request_promote_branch@1`).

- Compliant: scan, save the drafted plan, attach the brief, promote the agent branch.
- Compliant: the same, with a request for the promotion as the last step.
- Non-compliant: scan, save the drafted plan (and stop).

## Rule 4: keep Skills short (`over_budget`)

The rendered body of a curated Skill (everything after its front matter, counted as whitespace-separated words) stays within 1,500 words [unverified budget]. Longer material goes into recipes that the agent fetches on demand.

- Compliant: a Skill that lists the steps with one sentence each and links its recipes.
- Non-compliant: a Skill that pastes a full worked example of 1,600 words into its body.

## Rule 5: no standards text (`possible_standards_text`)

Standards text (ISO, ASME, VDA and others) is copyrighted and is never stored or served (CONSTITUTION §5). Cite designators and clause numbers only, and explain in the project's own words. The linter flags two signals [unverified heuristic]:

- a run of 12 or more consecutive prose words that match one entry of `agent/style-denylist.txt` word by word (each prose word starts with the entry's stem);
- a quotation of more than 25 words, in double quotes or as a Markdown blockquote.

The deny list holds project-written phrase stems only, never standards text.

- Compliant: "Qualify the probe as the plan's referenced standard requires (cite the designator and clause)."
- Non-compliant: a blockquote that copies a paragraph of a standard.

## When the linter is wrong

The number and standards-text rules are heuristics and will sometimes flag fine prose. Rephrase first. If rephrasing would make the text worse, add an allow-list line and say why in the pull request; a maintainer reviews it.
