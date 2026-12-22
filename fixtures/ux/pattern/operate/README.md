# Operator prompt and confirmation examples

UX.PATTERN.OPERATE AC-2. Original examples, CC-BY-4.0.

`labels.jsonl` exports the two example tables in
[Operator prompt](../../../../design/patterns/operator-prompt.md) and
[Confirm a controlled action](../../../../design/patterns/confirm.md).
Each message ID occurs once. The S1 notice is shared signing copy. Its
`trust.sign.` prefix permits the signing terminology under the production rules.

`reserved-words.json` keeps all five rules from `design/reserved-words.json`
and adds case-insensitive checks for **OK** and **Cancel**. Only `prompt.` IDs
are exempt from the two additional rules in this fixture. All confirmation
buttons use `confirm.` IDs.

Run these checks from the repository root. Both should return 0 for the example export.

```sh
fid-design words-check --copy fixtures/ux/pattern/operate/labels.jsonl
fid-design words-check --copy fixtures/ux/pattern/operate/labels.jsonl --words fixtures/ux/pattern/operate/reserved-words.json
```

The negative example must return 1 with two `WORD-RESERVED` findings, one for
`confirm.test.primary` and one for `confirm.test.secondary`.

```sh
fid-design words-check --copy fixtures/ux/pattern/operate/generic-bad.jsonl --words fixtures/ux/pattern/operate/reserved-words.json
```
