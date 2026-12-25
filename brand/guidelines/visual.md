# {{FAMILY_NAME}} visual guidelines

Start with the reader's task. Give each page a single heading and a short explanation of the decision the reader can make. Align titles, figures and their captions on one grid. Keep related controls together and leave whitespace between steps. At narrow widths, stack the steps in reading order.

## Colour and type

Use the active theme's semantic roles from the [design tokens](../../design/tokens/). Set body copy in `sem.text.primary` on `sem.surface.base`. Use `sem.text.secondary` for captions and `sem.surface.raised` for panels. Use one accent per page, `sem.brand.accent`, with `sem.brand.on-accent` for the label. Keep the `sem.focus.ring` visible.

Status colours are locked. Use `sem.status.conforms` only for a conforming result and `sem.status.nonconforms` only for a nonconforming result. Preserve each state's glyph and words. Never use a status colour as decoration or as the only cue.

Use the matching theme's type family for each role. For example, a light page uses `type.heading.1.light`, `type.body.light` and `type.code.light`. A dark page uses `type.heading.1.dark`, `type.body.dark` and `type.code.dark`. Keep units next to their values. Use the original product icons from UX.ICONS on their 16 or 24 pixel grids. Preserve the stroke, corner treatment and meaning of each icon.

## Logo variants

The [variant manifest](../assets/logo/variants.toml) specifies raster sizes of 32, 64, 128, 256, 512 px for both light and dark themes. Select the theme that matches the background. Follow the [name and logo guide](name-and-logo.md) for clear space and minimum display sizes.

## Screenshots

Show only {{FAMILY_NAME}} software running on sample data. Never use a screenshot of a competitor's product. Capture with `capture.take_screenshot@1`. Keep the original image intact, including its status indicators. Never crop away a warning, status, unit or uncertainty.

Store each PNG, JPEG or WebP under `screenshots/`. Beside `view.png`, write `view.png.capture.json` with the capture result's `command`, `journal_entry_hash`, `sha256` of the original file and `app_version`. Use SHA-256 digests with the `sha256:` prefix and 64 lowercase hexadecimal digits. Run `fid-outreach shot-check --root . --json` before review. A reviewer must still verify what the image shows against the recording project.
