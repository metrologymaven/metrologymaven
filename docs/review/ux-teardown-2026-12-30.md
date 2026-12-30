# UX tear-down and Surgical UX Reset Spec (2026-12-30)

Audience: Antigravity, the primary builder. Reviewed: live site at `f9705065`, desktop [PR 1007](https://github.com/metrologymaven/metrologymaven/pull/1007).

## Verdict

**Do not promote this to anyone yet. The clutter is embarrassing, but it is not the worst problem: the product currently tells people bad parts are good.** Fix section 1 before moving a single button.

After that, the diagnosis is simple. The site shows people the *repository* (crates, digests, decision numbers, 44 kernel demos) when they came to do one *job*: compare a scan with CAD and send someone the picture. That job can't be done today in the browser or on the desktop.

| Persona | Score |
|---|---|
| 1. Shop-floor quality technician | **1/10** |
| 2. Scanning and mesh specialist | **2/10** |
| 3. Graphics and CAD UI designer | **2/10** |
| 4. CMM programmer | **2/10** |
| 5. Cold community visitor | **3/10** |

`node tools/tests/ux_audit.js` scores the live site and PR 1007 **0 of 22**.

Line numbers for `session.rs`, `window.rs` and `cli.rs` (all in `crates/fid-desktop-host/src/`) are from the PR 1007 branch. The rest are from `main`.

### How this was tested, and what was not

Tested: the live site in Chromium at 1440x900 and 390x844, with synthetic STL, XYZ and STEP files; PR 1007 built in release mode and run through its headless path; `fid-slice` ballooning on the repo's sample drawing.

Not tested, so treat as open:
- **WebGPU shading.** The test machine had no GPU, so the browser used its Canvas2D fallback. Real visitors without WebGPU see the same thing. Comments on GPU rendering come from reading the code.
- **The live desktop window.** Images came from `--headless-smoke`. Mouse, HiDPI and Esc comments come from reading `window.rs`.
- **Real customer files**, and STEP assemblies in particular.
- **Real people.** These personas are simulated. Before launch, watch five real technicians use it without helping them.

---

## 1. Stop-ship: things that are false, not just ugly

| # | What happens | Evidence | Required behaviour |
|---|---|---|---|
| **T1** | **Scan-to-CAD ignores everything after row 600.** A 6,000-point scan with 90% of its points 5 mm off reads **"IN TOLERANCE 100.0% (600/600 within ±25 µm)"**. | Reproduced live. `site/src/workbench.js:1476`, `.slice(0, 600)`. The kernel has the same cap (`crates/fid-guide-wasm/src/workbench/scan.rs:34`). The label says "(600 pts)" and never mentions the 5,400 dropped. | Evaluate every point. If a limit is unavoidable, sample across the whole scan, say "used 600 of 6,000", and never show a pass. |
| **T2** | **Desktop passes any mesh.** Pressing `I` on a scan with a 0.35 mm dent, no CAD and no tolerance shows **"3/3 CONFORM"** and writes a Form 3 CSV saying `Conforms`. | Reproduced. `session.rs:765` and `:779` pass the measured size as its own nominal, with no limits. This code is already on `main`; PR 1007 puts it one keypress away. | No reference or no tolerance means **no verdict**. Show "Size only. Add CAD to check this part." Write no Form 3. |
| **T3** | **The "Deviation" colours are not deviation.** On a user's file, "Radial Dev LUT" colours by distance from the bounding-box centre and the default colours by height. Both use the same blue-green-red scale as a real deviation map. | `workbench-webgpu.js`, `buildUserScene`, `:1823`. The exported PNG carries the colour bar with no numbers or units. | Delete `radial_lut`. Use the deviation palette only for a computed scan-to-CAD result, with numbered limits in mm or inches. |
| **T4** | **Screenshots carry a digest of a different computation.** The bore cloud is generated in JavaScript, while the stamped `D0 sha256:38e57f…` belongs to the `manifold_pass` bracket inspection. Two different samples show the same digest. | Reproduced. `workbench-webgpu.js:2228`, `:2669`. | Stamp only the digest of the data on screen, or nothing. For a project selling verifiability, this is the most quotable failure. |
| **T5** | **The problem reporter leaks scan coordinates and part numbers into a public GitHub issue,** under text promising "never your CAD or scan coordinates". | Reproduced with `ACME-88213-RevC-turbine_blade.xyz`: the first 64 bytes of an XYZ file *are* coordinates. `workbench-webgpu.js:2050-2052`, `:2326`. | Send type, size and error code only. File name and header bytes are opt-in, off by default, and never offered for text formats. |
| **T6** | **The shared 3D file destroys the part.** A 129,600-triangle bushing exports as floating rings: **6% of its surface survives**. | Reproduced. `workbench-webgpu.js:1908` keeps every 18th triangle. The viewer does the same above 160,000 triangles, so a 1M-triangle scan loses 86%. | Decimate properly (vertex clustering or quadric) so the surface stays closed. Never skip triangles. |

---

## 2. The five personas

### Persona 1: shop-floor quality technician

**Score: 1/10.** "It told me a scrap part was good. I'm not showing this to anyone."

**First 30 seconds**
1. *0 s.* Home page. The button says "Launch 3D WebGPU Studio (44 tools)". I don't know what WebGPU is and I don't want 44 tools. No picture of a part anywhere.
2. *5 s.* The Workbench opens on a headline, a paragraph about "pure-Rust… SE(3) ICP… cryptographic Result Package", then a green pill reading `sha256:a729aa54e001…`. Is that an error?
3. *10 s.* A wall of 44 numbered buttons. Which one is "check my part"? 1? 2? 5? 44? The first screen contains **0% 3D view**; the part is 1,841 px down.
4. *18 s.* I scroll, find the drop box and drop my STL. It loads fast. **This is the only good moment.** It turns rainbow. Red at the top must be bad, right? No. Red means *tall*.
5. *25 s.* Where is pass/fail? There isn't one. The panel says "Local File SHA-256" and "Determinism Class: C1/C2: Visual N". Smaller files also get an "Euler" number; bigger ones get "GPU Stride Cap". Tab closed.
6. *If I had persisted:* tab 2 hides file loading in a collapsed drawer, rejects my 6 MB file ("File exceeds 512 KiB browser WASM limit"), and accepts a scan only as `.xyz`, `.csv`, `.txt` or `.asc`. **My STL scan can never be compared with CAD.**

Clicks to first useful result: **impossible today.** Target: one drop for the picture, two for the verdict.

**Kill / hide**
- All 44 tab numbers, the "Discipline" bar, and the WASM, Worker and RAM pills.
- `D0`, `KNP-1`, `UEC`, `Euler`, `sha256`, `D-045`, "Frame: 16.20 ms", "Kernel Latency", "GPU Stride Cap".
- The CLI box under the viewer. It prints a command for the *demo* part even when my own file is open.
- Outcome words `NOT_DECIDABLE` and `INDETERMINATE` as headline text.

**Top 3 fixes**
1. **One drop area for CAD and scan** that takes STL, OBJ, PLY and XYZ for either, guesses which is which, and offers a one-click "Swap".
2. **One big answer:** "FAIL. 9.8% within ±0.10 mm. Worst: −0.35 mm", with a pin on the worst spot.
3. **"Send to machinist":** one button producing a PNG with part name, tolerance, numbered colour scale and verdict.

### Persona 2: 3D scanning and mesh specialist

**Score: 2/10.** "I'd be laughed out of r/Metrology if I posted that ring thing."

**First 30 seconds**
1. *0 s.* The default sample is a loose cloud of dots. The headline scan-to-CAD demo is **195 dots around a wireframe box**. My scanner makes millions of points.
2. *8 s.* I load my mesh. Without a GPU I get a see-through net: `workbench-webgpu.js:908` draws every second triangle. There is no solid surface to judge.
3. *14 s.* I want to section through the bore. The only section is a Z slider. No X, no Y, no drag handle, no section outline, no dimension on the cut.
4. *20 s.* I change the colour mode on the sample. **Nothing happens** (`:2571` only responds after a user file is loaded).
5. *25 s.* No colour-scale editor, no tolerance band, no histogram beside the part, no click-to-probe callout. That is the whole job.
6. *Desktop:* solid shading, which is better, but every mesh vertex is drawn as a coloured dot on top, so a scan looks like it has a rash. The label font is an all-capitals bitmap face straight out of a DOS game. My screenshot reads "CPU-ORACLE 152MS".

Would I post it? **No.** The PNG has a colour bar without numbers, a hash and a renderer name. It looks like a debug capture.

**Kill / hide**
- "Reversed-Z", "Studio GGX", "circular instanced point splats", "LUT", "OKLab SSAO", `CPU-ORACLE`.
- Point-count buttons (2,000 to 250,000) and "Pt 3.2px". Choose these automatically.
- ICP condition number, weakest degree of freedom and the convergence chart. Move to "Alignment details".
- Vertex dots over meshes in the desktop renderer.

**Top 3 fixes**
1. **A real deviation map on the full mesh:** solid shaded surface, stepped scale with editable ± limits, green in-tolerance band, grey for no data, histogram next to the scale.
2. **Click to probe:** pin callouts with deviation values that stay in exports. This is what makes a screenshot worth posting.
3. **Proper sectioning:** X, Y, Z or three-point plane, a drag handle, and the CAD and scan outlines overlaid with exaggerated deviation.

### Persona 3: senior graphics and CAD UI designer

**Score: 2/10.** "This is an admin panel for a test suite with a 3D canvas stuck to the bottom."

**First 30 seconds**
1. *0 s.* 11 navigation links in two rows, then 5 competing hero buttons, then a warning box. No product image. Nothing is primary because everything is.
2. *6 s.* The Workbench stacks **at least eight horizontal bars above the canvas:** status, utilities, discipline, tabs, drop zone, share, samples, renderer info. They push the only thing that matters to the second screen, and on a phone to 4,293 px.
3. *12 s.* **87 visible controls.** Everything is a bordered rectangle at the same weight, so a theme switch looks as important as opening a file. Mono, bold and capitals are used as decoration.
4. *20 s.* The same tab is called "Workbench", "Live Workbench", "Browser metrology workspace", "WebGPU 3D Studio" and "44.". Pick one.
5. *26 s.* Desktop has **no menu, no toolbar and no Open button.** It is keyboard only: `[I] [S] [O] [T] [/]`. Double-clicking the program prints command-line usage and exits (`cli.rs:45`). **Esc quits the app** (`window.rs:986`), and Esc means "cancel" in every CAD tool ever made.
6. *Desktop panels:* the exported `shell.png` is one 3,331 px column where each table cell is its own box and the "3D Viewport" is a **drawing of a blue ring**. The interactive window doesn't show those panels at all.

**Kill / hide**
- The whole tab wall. A numbered list of features is not navigation.
- The Workbench hero, status bar, "Browser metrology workspace" heading and CLI section from any page with a canvas.
- Five theme buttons. Follow the system and put the rest in Settings.
- Pin Snapshot, JSON Runner, History, Search and Shortcuts. All belong in the Lab.
- The feature-control-frame motif used as a page badge (`▶ | INTERACTIVE | D0 KERNEL`). To this audience that symbol means something specific.

**Top 3 fixes**
1. **Full-window canvas app.** The 3D view takes the screen, one slim top bar, one contextual panel. The page never scrolls.
2. **Three states, not 44 tabs:** Empty, Part loaded, Compared. Each state reveals only its next step.
3. **One product on two surfaces.** Desktop and browser share the same layout, labels, icons and colours. Until desktop has visible controls, don't call it a Studio.

### Persona 4: CMM programmer and fixture engineer

**Score: 2/10.** "The one feature I'd pay for is hidden behind a command line."

**First 30 seconds**
1. *0 s.* I have a STEP file with PMI. I drop it. A red message says ".step is supported natively via the fid-desktop CLI today", then **vanishes after 4.2 seconds** and leaves me looking at raw JSON.
2. *10 s.* I look for that desktop program. No download and no releases. The Quickstart wants `git clone` and a Rust toolchain. Dead end.
3. *15 s.* I try the PDF drawing. The browser has no drawing input at all.
4. *20 s.* Tab 1 looks like inspection, but it is a fixed demo bracket with sliders for "Bore X Shift" that *invent* the error. I can paste bore points for that bracket only. I can't choose datums or features.
5. *28 s.* Desktop with a STEP file containing one flatness callout reports **"0/1 CONFORM"**. Nothing was measured, but that reads as a fail. One file fills the only slot (`session.rs:497`), so CAD and measured data can never be open together.

**The buried gem.** `fid-slice --balloon drawing.pdf` read the sample drawing and correctly proposed Ø12.00 +0.02/−0.01, 2X Ø6.50 ±0.05, position with Ⓜ and A|B|C, perpendicularity and flatness, and *refused* to guess at two unclear numbers. That is honest, useful, and invisible to anyone without a terminal. I tested one sample drawing, not real ones.

**Kill / hide**
- "Dialect Mapping Table", "PLTZF/FRTZF" as a tab name, "KCI Console", "Device HAL IDL", "NLLS Multi-Start", "QPId".
- Error-inventing sliders anywhere that looks like real inspection. Label them "Demo" in the Lab.
- "0/1 conform" for unmeasured items. Say "1 to measure".
- Any instruction in the consumer app that mentions a CLI.

**Top 3 fixes**
1. **"Drawing to Form 3" as the second front door:** drop a PDF, see balloons on the drawing, tick or correct each, type or import measurements, export the ballooned PDF and Form 3.
2. **STEP with PMI in the Studio:** open it, list the callouts in a panel, click one to highlight its faces, show "to measure" until data arrives.
3. **Visible datum setup:** click a face, choose A, B or C, and see the coordinate frame appear. Show the 3-2-1 result in words: "A stops 3, B stops 2, C stops 1".

### Persona 5: skeptical community visitor

**Score: 3/10.** "Honest status box, real code. No picture, no people, no download. Probably AI slop. Back to Reddit."

**First 30 seconds**
1. *0 s.* The link I clicked had **no preview image** (`og:image` is missing).
2. *3 s.* The headline is actually clear: "Open-source inspection software for scanners, CMMs and laser trackers". **Keep it.** Then the next paragraph says "QIF-native" and "People and AI agents drive it through the same typed commands", and I'm out.
3. *8 s.* No screenshot, video or 3D view on the whole home page.
4. *12 s.* "813 of 1,449 work orders", "167 Rust crates", "2,183 spec nodes". These are the builder's numbers, not mine. They read as volume, not quality.
5. *18 s.* GitHub README: "**Nothing is usable for measurement yet.**" The site: "run the real inspection… right now". Pick one. 1 star, 0 forks, no releases.
6. *25 s.* The issue templates are `design-proposal`, `expand-node`, `expert-offer` and `verify-seed`. None is "Report a bug". The in-app reporter needs a GitHub account and pre-fills a title starting `[W1-M2]`.

**Kill / hide**
- Work orders, crates, spec nodes, "8 disciplines", "Moonshots" and "Zero-Human Benchmarks" from the home page.
- Benchmarks, Status, Roadmap, How it works and Company from the top navigation. Footer only.
- "Agents first" as one of four selling points. It is a reason for machinists to leave.
- Internal codes such as `[W1-M2]` in public issue titles.

**Top 3 fixes**
1. **Put the product in the hero:** a real scan-versus-CAD colour map with one button, "Try it with a sample part".
2. **Make the shared file the advert.** The 3D HTML must open looking like the Studio, with verdict, scale and pins, plus a small "Made with Metrology Maven. Check your own part" link. This only works once T6 is fixed.
3. **Earn trust in plain words:** "Your files stay on your computer. Free, MIT/Apache. Early version: don't use it for final sign-off yet." Then link one page showing results against public reference data.

---

## 3. Surgical UX Reset Spec

### 3.1 The one job

> **Drop a CAD file and a scan. See where the part is off. Send someone the picture.**

If a control doesn't serve that sentence, it isn't in the default Studio.

### 3.2 Site structure

| Surface | Route | For | Contains |
|---|---|---|---|
| **Home** | `/` | Everyone | One pitch, one image, two buttons |
| **Studio** | `/studio/` (new) | Consumers | Full-window app from 3.3. No marketing, no footer |
| **Learn** | `/guide/` | Curious users | The 10 field guide chapters |
| **Lab** | `/lab/` | Engineers, contributors | All 44 kernel demos, JSON runner, CLI snippets, digests, unchanged |
| **Project** | Footer | Contributors | Status, crates, benchmarks, roadmap, MCP, company |

- Top navigation: **Studio, Drawings (when built), Learn, GitHub.** Nothing else.
- `/guide/workbench/#tab` must redirect to `/lab/#tab` so existing links survive. Preserve the hash.
- `site/worker.js:31` allows scripts only under `/guide/`. `/studio/` and `/lab/` need the same policy.
- The Lab groups its tools under the existing 8 headings as a searchable list, without numbers, headed "Engineering demos. Not for inspecting parts."
- The Studio never imports Lab navigation. It may link to the Lab once, under "More".

### 3.3 Studio layout

```text
+--------------------------------------------------------------------------+
| Metrology Maven    bushing.stl vs scan.stl        [ Open ]  [ Share v ]  |  48 px
+--------------------------------------------------------------+-----------+
|                                                              |   FAIL    |
|                                                              |  9.8% in  |
|                                                         +0.10| tolerance |
|                 3D VIEW (full bleed)                     |g| |           |
|                                                          |r| | Worst     |
|            pin: -0.35 mm                                 |e| | -0.35 mm  |
|                                                          |e| | [Show me] |
|                                                          |n| |           |
|                                                         -0.10| Tolerance |
|                                                              | +/- 0.10  |
|                                                              | [mm | in] |
|                                                              |           |
|   [ Fit ]  [ Section ]  [ Pin ]                              | Details > |
+--------------------------------------------------------------+-----------+
```

**Seven primary controls, total:** Open, Tolerance, Fit, Section, Pin, Share, More. View cube in the corner for orientation.

**More** holds alignment method, colour scale, units, theme, mesh health, report a problem, and "Engineering demos".

**Details**, collapsed by default, holds RMS, P5/P95, histogram, alignment quality, points used, decision rule and digest. Nothing is lost for experts. It is one click away instead of in everyone's face.

### 3.4 Three states

| State | Screen | Primary action |
|---|---|---|
| **Empty** | A sample comparison is already open and rotating slowly until touched. Centre card: "Drop your CAD and scan here", with `Open files` and `Keep exploring the sample`. | Open files |
| **One file** | Neutral grey shaded part. Size shown with units. Panel: "Add the CAD file to check this part." **No rainbow and no verdict.** | Add CAD |
| **Compared** | Colour map, verdict, worst point already pinned. Alignment ran automatically, with "Looks wrong? Realign". | Share |

Behaviour rules:
- Drop works **anywhere** in the window. Today a drop outside the box makes the browser leave the app.
- Two files dropped together start the comparison immediately. Ask which is CAD only when unsure.
- Guess units from size, say so ("Read as mm. Change?") and never assume silently. Desktop currently assumes mm for every STL (`window.rs:614`).
- Errors stay until dismissed and offer a next step. No four-second toasts for failures.
- Show progress for anything over half a second, with Cancel.

### 3.5 Verdict rules (not negotiable)

1. **PASS or FAIL needs all three:** a reference, a tolerance the user has seen, and enough coverage of the part.
2. Otherwise show **CAN'T TELL** with the reason: "Only 41% of the part was scanned".
3. Always show coverage: "Compared 412,000 of 412,000 points".
4. A default tolerance is labelled "Default, change to match your drawing" until the user confirms it, and no PASS appears before then.
5. The status line under every verdict and export reads: "Early version. Not for final sign-off."
6. Outcome codes in exported records don't change. Only the words on screen do.

### 3.6 Samples: three, all real-looking

| Name | Shows | Verdict |
|---|---|---|
| **Machined bracket** | Clean part with one bad bore | FAIL, worst point pinned |
| **Sheet-metal panel** | Springback at the edges, the classic colour map | FAIL |
| **Turned bushing** | A good part | PASS |

Each is a solid CAD mesh plus a dense scan (at least 100,000 triangles), run through the **same kernel path as user files.** No JavaScript-painted deviations. The project can author these itself.

### 3.7 Share

One button with three choices: **Picture** (PNG), **3D file** (HTML), **Report** (PDF). Copy to clipboard is the default action for Picture. Video moves under More.

Every export carries part name, verdict, tolerance, numbered scale with units, date and "Made with Metrology Maven". No hash, renderer name or frame time on the image; keep the digest in file metadata.

### 3.8 Report a problem

Plain form: "What went wrong?" plus an exact preview of what will be sent. Defaults to file type, size and error only. Offer **Copy text** and **Email** beside GitHub, because machinists don't have GitHub accounts. Add a `bug-report.yml` issue template. For unsupported formats: "We can't open .catpart yet. [Ask for it]. Exporting STEP or STL from your CAD system works today." Say STEP only once the Studio opens it.

### 3.9 Desktop

PR 1007 is a decent technical base: it loads files, renders solid geometry and saves images. It is not yet a consumer app. Before it is called one:

1. Fix T2.
2. No arguments opens the window with the Empty state. Usage text only for `--help`.
3. Esc cancels. Ctrl/Cmd+Q quits.
4. Visible toolbar with the same seven controls, plus an Open dialog. Keys are shortcuts, never the only way.
5. Hold CAD and scan at the same time. The desktop crate doesn't currently depend on `fid-scan-cmp`.
6. A real antialiased font and scale-factor support. The window ignores it, so text will be tiny on HiDPI screens.
7. Save dialog, or a Pictures default. Files now go to the working directory, and `-001.png` is overwritten each session (`window.rs:460`).
8. Signed downloads for Windows and macOS. **Without an installer, desktop doesn't exist for this audience.**

Changing the windowing approach is a human decision under `factory.toml` (`ui_windowing`). Items 1 to 4 don't need one.

### 3.10 Words

| Never in Home or Studio | Say |
|---|---|
| WebGPU, Canvas2D, WASM, Rust, crate, kernel | (nothing) |
| SE(3) ICP, point-to-plane | Align |
| Deviation LUT, Z-Clip | Colour map, Section |
| Watertight, Euler, open loops | "Mesh has 3 holes" |
| CONFORMS / INDETERMINATE / NOT_DECIDABLE | PASS / CAN'T TELL |
| D0, KNP-1, REP-1, UEC, D-045, sha256 | Details panel or Lab only |
| Zero upload, 100% client-side RAM | "Your files stay on your computer" |

### 3.11 Home page copy

> **See where your part is off.**
> Compare a 3D scan with CAD in your browser. Free and open source. Your files stay on your computer.
> **[ Try a sample part ]**  [ Open my files ]
> *Early version. Not for final sign-off yet.*

Below: the live or recorded colour map, three pictures (Compare, Section, Share), one trust line, GitHub link. End of page. Add `og:image`. Don't publish this copy until the Studio actually does it.

### 3.12 Build order

Each row is its own PR. Don't start a row until the one above is merged.

| PR | Scope | Done when |
|---|---|---|
| **1. Truth** | T1 to T6 | `flow.false_accept`, `flow.report_privacy`, `flow.share_html_surface_pct`, `trust.*` and `desktop.no_pass_without_tolerance` pass |
| **2. Demote** | Move 44 tabs to `/lab/`, cut navigation to four links, remove numbers | `home.nav_links` passes; old deep links still work |
| **3. Studio shell** | `/studio/` with three states, full-window view, drop anywhere, samples | All `studio.*`, `mobile.*`, `flow.drop_anywhere` pass |
| **4. Compare** | STL, OBJ, PLY and XYZ on both sides, up to 100 MB; full-mesh colour map; tolerance; verdict; pins | Two dropped files to verdict in under 30 s on a mid-range laptop |
| **5. Share and home** | Picture, 3D file, report, new home page, `og:image` | All 20 browser checks pass |
| **6. Drawings** | Ballooning in the browser, then STEP with PMI | A PDF becomes a ballooned PDF and Form 3 without a terminal |
| **7. Desktop** | 3.9 | A non-developer installs it and gets a verdict unaided |

**Freeze new tools until PR 5 ships.** Tool 45 makes this product worse.

PR 4 is the hard one. The kernel currently caps requests at 1.5 MB of JSON (`crates/fid-guide-wasm/src/lib.rs:17`), and scans at 600 points (`workbench/scan.rs:34`), so large meshes need binary transfer to the worker. Design that first.

### 3.13 The gate

```bash
node tools/tests/ux_audit.js --studio /studio/ --scan /studio/ --desktop target/release/fid-desktop
```

It drives a real browser through the flows above using synthetic parts, in about 15 seconds. New UI should expose the `data-ux` hooks listed at the top of that file. A missing hook reports ERROR, never a pass. Loosening a budget needs a stated reason in the PR.

Passing it means the known failures are gone. It doesn't mean the product is good: it can't judge beauty, and it can't replace watching a real technician.
