---
id: VIZ.SHELL.DOCK.WINDOW
title: Desktop window, viewport compositor and application executable
level: 4
parent: VIZ.SHELL.DOCK
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-VIZ.SHELL.DOCK-001, REQ-VIZ.SHELL.DOCK-006]
covers: []
depends_on: [VIZ.SHELL.DOCK.PAINT, VIZ.SHELL.DOCK.HOST, VIZ.SHELL.TREE.RESULTS, VIZ.SHELL.TREE.PROBLEMS, VIZ.RENDER.HEADLESS, VIZ.VIEW.CAMERA.NAV, AUTO.SURF.COMPOSE]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# VIZ.SHELL.DOCK.WINDOW: Desktop window, viewport compositor and application executable

## Purpose

The application a person starts. It opens a project through the composition root, shows the element tree, the 3D viewport, the results and the problems panel in an OS window, and turns pointer and key input into navigation, selection and registry commands. It also runs without a display and writes the same frame to an image, which is how it is tested. Per-app entry points (`ECO.APPS.*`) start this host with their own manifest.

## Scope

**In:** crate `fid-desktop` and its executable; the project session (`fid-compose` host, `ShellBus`, panels); the scene shown in the viewport, with deviation colours; OS window, event loop and input; presentation through the shared `wgpu` device or a CPU surface; headless frame export; the AccessKit bridge.
**Out:** drawing of panels (`VIZ.SHELL.DOCK.PAINT`); the 3D passes (`VIZ.RENDER`); app manifests (`ECO.APPS`); torn-off secondary windows (`VIZ.SHELL.DOCK.HOST` model, shown later); file dialogs and installers (`PLAT`, `ECO.REL`).

## Requirements

- **REQ-VIZ.SHELL.DOCK.WINDOW-001** When started with a project, the application shall open it through `fid-compose` and shall read and change it only by registry commands submitted through `ShellBus`.
- **REQ-VIZ.SHELL.DOCK.WINDOW-002** While a project is open, the window shall show the element tree, a 3D viewport, the results and the problems panel, with content read from that project.
- **REQ-VIZ.SHELL.DOCK.WINDOW-003** If the project cannot be opened, then the application shall show the error code and detail and shall exit with a non-zero status in headless mode.
- **REQ-VIZ.SHELL.DOCK.WINDOW-004** Where a `wgpu` adapter can present to the window, the application shall sample the 3D texture on the device that rendered it, with no GPU-to-CPU copy on the interactive path.
- **REQ-VIZ.SHELL.DOCK.WINDOW-005** Where no such adapter exists, the application shall draw the viewport on the CPU and present the whole frame through a CPU surface, and shall say so in the window.
- **REQ-VIZ.SHELL.DOCK.WINDOW-006** When only the panels change, the application shall run no 3D render pass.
- **REQ-VIZ.SHELL.DOCK.WINDOW-007** When run with the headless option, the application shall write one frame as a PNG without opening a window.
- **REQ-VIZ.SHELL.DOCK.WINDOW-008** When the pointer is dragged or the wheel is turned over the viewport, the application shall move the camera through `VIZ.VIEW.CAMERA.NAV` and shall journal nothing.
- **REQ-VIZ.SHELL.DOCK.WINDOW-009** Where the project holds a deviation field, the viewport shall colour the measured surface by the bins of its colour map, and by the usual scale of its values while nobody has set a map.
- **REQ-VIZ.SHELL.DOCK.WINDOW-010** On Windows and macOS, the application shall give the shell's accessibility tree to the platform through AccessKit.
- **REQ-VIZ.SHELL.DOCK.WINDOW-011** When started without a project, the application shall show a start screen, and nothing else, that creates a project in an approved folder by `project.create_project@1` and opens a recent one of `project.list_projects@1`.
- **REQ-VIZ.SHELL.DOCK.WINDOW-012** If a project does not open in a window, then the start screen shall say why in a plain sentence with what the person can do, shall keep the code and detail behind a control that is closed at first and names no path, and shall offer to open it for reading where that can help.
- **REQ-VIZ.SHELL.DOCK.WINDOW-015** If the cause does not show for certain that the project is damaged, then the start screen shall advise to leave the project as it is, and shall not advise to replace it by a copy.
- **REQ-VIZ.SHELL.DOCK.WINDOW-016** When something that a person just asked for is refused, has to wait or fails in the window of a project, the window shall say so in a plain sentence at the control that asked for it, or at the focus, over everything else and until the next action, and shall announce it to assistive technology; after a fault of the program it shall say that it is not certain whether it was done. What it says of something that was done shall not cover the buttons of the view.
- **REQ-VIZ.SHELL.DOCK.WINDOW-017** If the system has no screen, or lacks a library or an ability of the screen server that the window needs, then the application shall end without a fault and with a sentence that names what is missing and how to install it, on the terminal and, when it was not started from one, in a message of the desktop where one can be shown.
- **REQ-VIZ.SHELL.DOCK.WINDOW-018** When started with `--exit-after-first-frame`, the application shall give its first picture to the window system, print the time that this took and end with success.
- **REQ-VIZ.SHELL.DOCK.WINDOW-019** For one selected element with a shape, the details shall name its size in millimetres and, where the project knows them, its number of points and triangles, and shall leave out every field without a source.
- **REQ-VIZ.SHELL.DOCK.WINDOW-020** The window shall draw the sign of a status as a shape and not as characters in brackets, and shall not do so for a name that comes from a project.
- **REQ-VIZ.SHELL.DOCK.WINDOW-021** When an input changes the panels and the last picture of the same elements in the same size took longer than 80 ms, the window shall show the panels over that picture before it draws the next one, without any mark that was placed for another camera.
- **REQ-VIZ.SHELL.DOCK.WINDOW-022** When the project holds a shape that is not hidden and that the view cannot draw, the window shall say so in the view, by name.
- **REQ-VIZ.SHELL.DOCK.WINDOW-023** When the host has something to tell that no answer says, the window shall show a control with the number of such messages, and their whole text when it is pressed, without stopping the person.
- **REQ-VIZ.SHELL.DOCK.WINDOW-024** Where a listed result has a mark or a decision that this version does not know, the window shall show its numbers and say so, and shall show no good decision beside them.
- **REQ-VIZ.SHELL.DOCK.WINDOW-025** Where an element was read from a file and has no name of its own, the window shall call it by the name of that file in the tree, the forms, the key and the messages, and the details shall name the file of every such element.
- **REQ-VIZ.SHELL.DOCK.WINDOW-026** When an alignment is made, the window shall list it under the element that it moves, say what was moved onto what and how far off it is, offer it first to the next comparison, and show the moved element in its new place without changing the project; an alignment that a comparison would refuse shall move nothing and be said to have failed. An alignment that names no parts shall be said to name none, and move nothing.
- **REQ-VIZ.SHELL.DOCK.WINDOW-032** The window shall draw a coloured element where its comparison put it, and any other where the newest usable alignment or comparison of the same scan put it, each on what it was put onto wherever that stands itself; of two elements that were put onto each other the newer alignment or comparison shall say which stands still. Where an alignment is newer than the comparison on show, the window shall say that the picture is older and shall not say that the element was moved.
- **REQ-VIZ.SHELL.DOCK.WINDOW-033** The form of a comparison shall never fill in another scan than the selected one, and shall say it when the chosen alignment names no parts. When its scan or target is changed, the form shall take the newest alignment of the two; an alignment that was made for other parts shall not be sent.
- **REQ-VIZ.SHELL.DOCK.WINDOW-034** When a person presses on a part, or the Enter key while the 3D view has the focus, the window shall mark the measured point that is read there and say its deviation with sign and unit, whether that is inside or outside the limits or that there are none, and that the uncertainty is not considered; for a place without a value it shall say why there is none. The numbers shall be those of `view.get_readout@1`, and the details of the part shall keep them with the coordinates until something changes.
- **REQ-VIZ.SHELL.DOCK.WINDOW-035** The form of a fit shall begin where the window shows the scan, name that in words, and fill in the scan and the target that were moved roughly last; the form of the rough move shall fill in those of the last fit that failed, unless another element was selected since. When a file has been imported, the next step shall mean what came from it. That shall be selected too, except beside a comparison, where the colour of a selection looks like a finding. A place that was found for another scan shall not be sent as the beginning.
- **REQ-VIZ.SHELL.DOCK.WINDOW-036** Where nearly all of the surface of a scan that is switched on is there again, with the same side out, in scans that were fitted or compared later, the window shall leave it out, and it shall draw nothing without colours on most of the surface of a coloured element; no other measured surface shall go from the picture. What has just been imported is always shown, and what is switched on comes in the place of what lay there, of a group at least one scan and its target only where it holds nothing else, until something is fitted or compared again, also when the project was closed between: that is kept on the computer of the person and not in the project. The window shall say which elements went from the view for that and why. Opposite sides of a part, and a body beside it or under it, are not on its surface. A scan that lies on its target with the wrong side out is inside out: it counts as if it had the right side out, and the window shall say so once, with the command that turns it.
- **REQ-VIZ.SHELL.DOCK.WINDOW-037** Comparisons with one target shall have one colour scale until each has been given its own; a body without a comparison beside a coloured one shall have a colour that is in no scale, which the key names, and says whether that is the target. It shall name the colour of a selection beside them too.
- **REQ-VIZ.SHELL.DOCK.WINDOW-038** Where a name of the project is cut, what is left shall differ from every other name that is cut there, and the pointer on it shall show the whole name. Where two coloured scans have one name, the key shall name the group of the one it belongs to, also while only that one is on show.
- **REQ-VIZ.SHELL.DOCK.WINDOW-039** A fit that failed shall be called so in the list of elements and be a problem until a later fit of the same scan to the same target succeeds; a rough move is no fit; what is said of it shall not claim more than its status, and give the distances where it stopped. A rough move shall not be advised where the distances were small already; where one has made them larger, the window shall say so and name undo as the next step.
- **REQ-VIZ.SHELL.DOCK.WINDOW-040** The last step of the bar shall lead to a report in a file without an ID or the handle of a folder to type: the title is filled in with the name of the project; when the report is made, the window shall list it and open the form that saves it as PDF, with the report, an approved folder and a file name that was not used yet filled in; and when the file is written, it shall name the file and its folder.
- **REQ-VIZ.SHELL.DOCK.WINDOW-041** Where the registry has the commands for it, the window shall offer to remove the selected elements, by the Delete key and beside their details. It shall name what else the project says would go with them before it removes anything, say why where it is not possible, and say after it how it comes back.
- **REQ-VIZ.SHELL.DOCK.WINDOW-043** Where nothing in the project says which of several parts is the scan, the form of a fit or a comparison shall ask it with the parts listed, choose none of them beforehand, and then take the only other part as the target or ask for that too. Where the scan is more than a quarter larger across than its target or less than a twentieth of it, or a fit left them further apart than a hundredth of its size, the form shall say so with the numbers in place of calling itself ready.
- **REQ-VIZ.SHELL.DOCK.WINDOW-044** The start screen shall lead to every project that was opened here and to every one that lies in a folder that was approved for projects, in pages and by a part of its name, and to a folder that is chosen in the dialog of the system.
- **REQ-VIZ.SHELL.DOCK.WINDOW-045** The window of a project shall lead back to the start screen, which closes the project; a command that makes or opens a project shall lead into that project, and one that closes the project back to the start screen.
- **REQ-VIZ.SHELL.DOCK.WINDOW-046** Where the system has a dialog for files, the first step shall offer it for every format that this version imports, and bring in all files that were chosen, one after the other. The window shall turn each place into the handle of an approved folder, and shall say of a file or folder outside of them its name, not its place, and where to put it (D-137).
- **REQ-VIZ.SHELL.DOCK.WINDOW-047** The steps of the bar shall count every part that was brought in: one part alone is half an import; a scan without a fit that was not compared either leaves the fit and the comparison partly done; a report is done when it was written into a file, and out of date after a later comparison.
- **REQ-VIZ.SHELL.DOCK.WINDOW-048** The results shall list the last comparison of every scan with its highest and lowest value, the number of its points, its limits or that there are none, and its fit or that there was none, also when it is not in the view; a press on one shall show it.
- **REQ-VIZ.SHELL.DOCK.WINDOW-049** The usual colour scale of a target shall follow the last comparison of each scan, and shall leave out those that were made without a fit while another one has one.
- **REQ-VIZ.SHELL.DOCK.WINDOW-050** The Details panel shall say that the surface of an element points inwards as long as that is so.
- **REQ-VIZ.SHELL.DOCK.WINDOW-051** When a step fails and another step of the window helps, the message shall have a button that opens that step with the same parts filled in.
- **REQ-VIZ.SHELL.DOCK.WINDOW-052** The names of the steps of the workflow bar and their states shall stay where they are when a state changes, and the buttons of a form shall stay where they are when its message changes.
- **REQ-VIZ.SHELL.DOCK.WINDOW-053** Every name, entry and refusal of a command that the window shows shall be in plain words without identifiers of the specification or of commands, with the original in the hint under the pointer. In a refusal, a word that can be a name of the person shall stay as it is.
- **REQ-VIZ.SHELL.DOCK.WINDOW-054** The Details panel shall show identifiers, fingerprints and commands only after a press on its control for support.
- **REQ-VIZ.SHELL.DOCK.WINDOW-055** The 3D view shall have a control that takes back the last change, and it shall not be there where the project is open for reading.
- **REQ-VIZ.SHELL.DOCK.WINDOW-056** When a file was saved, the message shall have a button that opens its folder.
- **REQ-VIZ.SHELL.DOCK.WINDOW-057** When an element that was just added lies outside the picture, the view shall be fitted to all that is shown.
- **REQ-VIZ.SHELL.DOCK.WINDOW-058** While nobody turned the view since it was fitted, it shall be fitted again when a colour key comes to cover a part of it, so that the part stands beside the key; one key that takes less than two fifths of the width shall keep all its colours.
- **REQ-VIZ.SHELL.DOCK.WINDOW-059** While the project has one part only, the 3D view shall say that the other one, the scan or its target, comes next.
- **REQ-VIZ.SHELL.DOCK.WINDOW-060** The hint at the steps for the fit and for the comparison shall name the scans for which they are still to do.
- **REQ-VIZ.SHELL.DOCK.WINDOW-061** While the pointer rests on a part, a hint beside it shall give the deviation at that place, or its coordinates where the part was not compared, without selecting or writing anything; it shall end when the pointer moves or the view changes, and shall give way to every command.
- **REQ-VIZ.SHELL.DOCK.WINDOW-062** When a file whose lengths are not in millimetres was imported, the window shall say the unit and the longest side of the part in both units, and the details of the part shall keep the unit.
- **REQ-VIZ.SHELL.DOCK.WINDOW-063** When an import ends without bringing in its file, the window shall name the chosen files that were still to come, and shall not import them later unasked; a file that no command reads shall not keep back the others.
- **REQ-VIZ.SHELL.DOCK.WINDOW-064** Whatever is painted over the 3D view shall take the pointer there: a press on a message, on its button or on a colour key shall never reach the view behind it.
- **REQ-VIZ.SHELL.DOCK.WINDOW-065** The button in a message shall be the first that the Tab key leads to, and the message shall stay until it was pressed or something else was done.
- **REQ-VIZ.SHELL.DOCK.WINDOW-066** The dialog of the system for files shall show all files of a folder unless a person limits it to a kind, shall name the kinds that can be read, and shall open where files were chosen last; a file of another kind shall be refused with these kinds.
- **REQ-VIZ.SHELL.DOCK.WINDOW-067** While a dialog is open, the wheel shall scroll it, and nothing under it.
- **REQ-VIZ.SHELL.DOCK.WINDOW-068** A colour key shall not get wider for the names in its title.
- **REQ-VIZ.SHELL.DOCK.WINDOW-069** In a project without a comparison the step for the report shall say what comes first and make none, and the step shall not count as done.
- **REQ-VIZ.SHELL.DOCK.WINDOW-070** Where the last step cannot be taken back, the window shall say so in words and list no problem.
- **REQ-VIZ.SHELL.DOCK.WINDOW-071** Where the graphics allow it, the 3D view shall offer the realistic look (D-135) as one of its ways to draw, keep the choice for the project on this computer, and begin with the measuring look.
- **REQ-VIZ.SHELL.DOCK.WINDOW-072** While the realistic look is chosen, the key shall say so and which band is shown as metal, and where the measuring look is drawn in its place the window shall say why.
- **REQ-VIZ.SHELL.DOCK.WINDOW-073** Where a frame of the realistic look takes longer than a person waits, the measuring look shall be drawn while the part is turned, and the realistic one when it stands still.
- **REQ-VIZ.SHELL.DOCK.WINDOW-074** While a scan that points inwards has a comparison, the results and the problems shall say that its values can be wrong, and the message that finds it shall offer to turn it.
- **REQ-VIZ.SHELL.DOCK.WINDOW-075** A scan that was turned round shall take the place of the first one in the view and in the next forms, and that its fit was made with the first one shall be no doubt about its comparison.
- **REQ-VIZ.SHELL.DOCK.WINDOW-076** After an undo or a redo the window shall name the step where it was taken in this window, with the other direction as a button.
- **REQ-VIZ.SHELL.DOCK.WINDOW-077** The parts of a project without a comparison shall have colours that tell them apart, none of which is that of a selection or stands for a judgement.
- **REQ-VIZ.SHELL.DOCK.WINDOW-078** The step that makes a surface shall say that there is nothing to do where no scan is only points, and the table of characteristics shall be offered only when it has a row.
- **REQ-VIZ.SHELL.DOCK.WINDOW-079** Where a scan has less than a tenth of the triangles or points of its target and the two were not fitted before, the form shall ask whether they are the right way round.
- **REQ-VIZ.SHELL.DOCK.WINDOW-080** What was refused shall be listed as a warning until another step was taken.
- **REQ-VIZ.SHELL.DOCK.WINDOW-081** Entries of a form that belong together shall stand below their common name, each with its own name and in the width of the form.
- **REQ-VIZ.SHELL.DOCK.WINDOW-027** When the colour scale is to be changed, the form shall ask for its limit and its number of colours, filled in with those of the map on show, also where the project has others, and for nothing else.
- **REQ-VIZ.SHELL.DOCK.WINDOW-028** The key of a comparison shall say what plus and minus mean; where it would cover more than three tenths of the view, or several together more than 45 percent, it shall leave out counts and notes first, then the bands between the ends and the middle, then the names, and at last all but these bands and the number of points that are not judged. It shall say where the sign means nothing because what was compared with is an open surface, and that its scale is its own when another key on show has another scale. Whatever it leaves out, it shall name the band in which most samples lie, and say it where the parts were compared without an alignment.
- **REQ-VIZ.SHELL.DOCK.WINDOW-029** When an undo or a redo is done, the window shall take the colours of the view away until it has read the project again.
- **REQ-VIZ.SHELL.DOCK.WINDOW-030** If a file is refused by an import, then the form shall say why in words at the field of the file, and keep what was typed.
- **REQ-VIZ.SHELL.DOCK.WINDOW-031** Where points of a comparison found no matching surface of the target within the search distance and angle, the key shall say in a view of any size how many are not judged, the details and a key with room shall say how far was looked and what to do, and the key shall call its extremes the judged ones.
- **REQ-VIZ.SHELL.DOCK.WINDOW-014** While a project is open only for reading, the window shall show a lasting sign of it, also in its title and in the accessibility tree, and shall offer every command that writes as disabled with that reason.
- **REQ-VIZ.SHELL.DOCK.WINDOW-013** When the first step of the workflow is pressed, the application shall list the files of an approved import folder from `import.list_files@1`, where this version has that command, by handle and never by path.

## Acceptance criteria

- **AC-1** Given a project with two point sets, when the application runs headless, then the element tree shows both names, the viewport image has pixels of both, and the project journal is unchanged.
- **AC-2** (error path) Given a handle that names no project, then the headless run exits non-zero and prints the bus error code.
- **AC-3** Given a virtual display, when the application opens a window, then a screenshot of the display contains the element tree, viewport, results and problems panels.
- **AC-4** Given a software Vulkan adapter, when 50 panel-only frames follow a camera move, then the 3D pass count does not change and the interactive readback count is 0.
- **AC-5** Given no adapter, then the frame still shows the scene, drawn on the CPU, and the window states the CPU fallback.
- **AC-6** Given a pointer drag over the viewport, then the camera changes and the journal does not.
- **AC-7** Given a mesh comparison against a nominal, when its field has a colour map, then the viewport holds at least two distinct bin colours of that map.
- **AC-8** Given the built accessibility tree, when it is converted for AccessKit, then every node keeps its role, name and bounds, and the focus names a node in the tree.
- **AC-9** Given an approved folder and no project, when a name is typed and confirmed, then the project is created and shown, and the next start offers it first.
- **AC-10** (error path) Given a project that another process holds open, when it is chosen on the start screen, then the screen names it as in use, and opening it for reading succeeds.
- **AC-11** Given a list with a file of a known kind, one of a kind without an import command and one of an unknown kind, then only the first can be chosen, and choosing it imports it.
- **AC-12** Given a project open only for reading, then its sign is in view, a command that writes is disabled in the command search with the reason, and the project is unchanged after a tried write.
- **AC-13** (error path) Given a missing, a damaged, an unapproved and an already taken place, then each has its own sentence without a code or a path, and only a project that can perhaps be read is offered for reading.
- **AC-14** (error path) Given a sound project whose folder or format file may not be read, whose empty folder `tmp` is missing, or with a stray journal file beside its database, when it is chosen, then nothing on the screen advises a copy from a backup, and with the cause removed it opens.
- **AC-15** (error path) Given a project open only for reading, when a greyed action is pressed, then the whole reason stands beside that action, nothing under it takes the pointer, and the next press or key ends it.
- **AC-16** (error path) Given no screen, one that does not answer, or a system without one of the libraries, when the application starts, then it ends with an exit code of 1 and the sentence, and a missing graphics driver only makes it draw on the CPU.
- **AC-17** Given a virtual screen, when it starts with `--exit-after-first-frame`, then it prints one line with the time and ends with 0.
- **AC-18** Given a selected imported mesh, then the details name its size and its number of triangles, and no line says that something is unavailable.
- **AC-19** Given a picture that takes long, when a row of the tree is pressed, then the next frame shows the row as selected over the old picture, and the one after it the new picture; when the elements have changed, then no old picture is shown.
- **AC-20** Given a project whose last program ended without closing it, when it is opened, then the view has the control, and pressing it tells that the lock was taken over.
- **AC-21** Given a result that is said to be in tolerance and has a mark that is not known, then its value and uncertainty are shown with a note and as not decided; one that is out of tolerance stays that; one with an unknown decision shows none, and one that is in tolerance and not decided yet, or only proposed by an agent, is shown as not decided.
- **AC-22** Given a virtual screen and a folder with a target and a scan, when a mouse and a keyboard alone make a project, import both files, fit, compare, go to the highest place, ask to save, close the window and open the project again, then the screen shows the colours and their key without any further command, the highest place in the middle with its ring, and at the end the same view as before.
- **AC-23** Given a fitted scan, when the comparison is opened, then its scan, target and fit are filled in; when the two are given the other way round, then both fields say so.
- **AC-25** (error path) Given a comparison whose search distance is shorter than a bump, then the key names the points that are not judged and the search distance, and calls the largest value the highest judged one.
- **AC-26** Given a target that was first fitted to a scan by mistake, or a scan that was fitted to another fitted scan, when the right fit is made or the two are compared, then all parts lie on the target; and a coloured part does not move when a relative of it is compared elsewhere.
- **AC-27** (error path) Given two scans of which one is fitted, when the other is selected and the comparison opened, then neither scan is filled in; given the fit of the one with the other, then the form says that it was made for other parts.
- **AC-28** Given a comparison on show, when its scan is fitted, then its colours stay, and the message and the key say to compare again; a part of the same scan without colours moves.
- **AC-29** Given a virtual screen, a target, a scan of it that is turned by 180 degrees and lies 150 mm off, and a second scan with another bump, when a mouse and a keyboard alone fit the first, follow the advice of the window after the refusal, compare it, and do the same with the second, then both have their own fit, the highest place of each is that of its shape, and the settings were never opened.
- **AC-30** (error path) Given two fitted scans, when the fit of the one is chosen for the other, then nothing runs and the field says why; when the scan is changed, its own fit follows.
- **AC-31** Given three scans of one part of which each was fitted or compared, when the shown one is hidden, then the next older one is shown alone, and one press shows any of them again in place of the others, also when another one is hidden after it; a group of them shows one, and not its target.
- **AC-32** (error path) Given scans of opposite sides of a part and a fixture round it, when they are fitted and compared, then all of them are shown; a second target in the same place is not, and the window says that it would cover the colours. Views that overlap by two thirds, a thin sheet on a base and a table under it stay.
- **AC-33** Given a scan that is selected again after a fit, or a fit that was taken back, when a form is opened, then it takes that scan and no other one.
- **AC-34** Given a comparison, when a person presses the last step of the bar and twice the Enter key, then a PDF with the numbers of the comparison is in the approved folder and the window names it; a name that is taken is said at its field.
- **AC-35** (error path) Given a scan whose triangles face inwards, when it is fitted to the target of another one, then one of the two is shown at a time, and the window says once that it is inside out.
- **AC-36** (error path) Given a scan of one side of a part whose fit does not settle close to its target, then no rough move is advised.
- **AC-37** Given a scan with a comparison, when Delete is pressed and then the first key, then nothing is removed; when it is asked again and confirmed, then exactly what was named is removed.
- **AC-38** Given a project with two surfaces that were never fitted, when the form of the fit opens, then both are listed under the question which one is the scan, none is chosen, and two keys and Enter choose the second one and make the first its target; with three, the target is asked next.
- **AC-39** (error path) Given a scan one and a half times as large as its target, one in inches that was read as millimetres, or a comparison with a fit of two different parts, when its form opens, then it says the sizes or the distance and does not say that it is ready; a scan of half of the part is not doubted.
- **AC-40** Given a scan that was put in the place of a later one, when the project is closed and opened again, also only for reading, then the same scan is shown; after another comparison the choice is gone.
- **AC-41** Given a compared scan, when its highest place is pressed, then the window says the value that the key has for it, with its sign, and the coordinates in the frame of the target; the Enter key says the same of the middle of the view; the project has no new entry.
- **AC-42** (error path) Given a part that was not compared, or nothing in the middle of the view, when Enter is pressed in the 3D view, then the window says why there is no value.
- **AC-43** Given eleven projects in an approved folder that were never opened here and one that was, when the program starts, then the list has all twelve in two pages with the one that was opened first, and "flange 1" leaves those whose name has a word that begins so; Enter opens the first.
- **AC-44** Given an open project, when its Projects button is pressed, then the start screen shows and the project can be opened again; when a project is made from inside another one, then the window shows the new one.
- **AC-45** (error path) Given a dialog that gives two files of an approved folder, then both are imported; given a file elsewhere, one of an unknown kind, or a system without a dialog, then the window says which and what to do, and no message has a path.
- **AC-46** Given a target alone, then the import is partly done; given two scans of which one was fitted and compared, then the fit and the comparison are partly done; given a report that was not saved, then the report is not done.
- **AC-47** Given a scan that was compared as it lies, then fitted and compared again, and a second scan, then the results have one entry for each scan with the numbers of its key, the scale is that of the fitted ones, and a press on the first entry shows that scan.
- **AC-48** Given a scan whose surface points inwards, then Details says so, and after it was turned Details does not say so any more.
- **AC-49** Given a scan that lies too far away for the fit, then the form closes, the message says why and its button opens the rough move with the same scan and target; given a missing scan, no such button is there.
- **AC-50** Given a project before and after each step, then every button of the bar has the same place and width; given a form with and without a message, then its buttons have the same place.
- **AC-51** Given the usual screens, a refusal and the open form of every command that is offered, then no accessible name, value or description has a word of the list of technical words; the hint of a renamed entry shows its original.
- **AC-52** Given a comparison, then Details names the command that made it by its title and shows no identifier; after a press on the control for support it shows both.
- **AC-53** Given a scan and a target that were fitted, in a window of 1280 by 720, when they are compared, then the key has all its nine colours and the part stands beside it; given that the view was turned before, then it stays as it is.
- **AC-54** Given one part, then the view asks for the other one, and does not when there are two; given a part that is added far outside the picture, then both are in the picture; given a file that was saved, then the message has a button for its folder; given a project that is open for reading, then nothing offers to take a change back.
- **AC-55** Given two scans that were fitted, of which one was compared, then the hint at the comparison names the other one, and the fit has no hint.
- **AC-56** Given a part that was not compared, when the pointer rests on it, then the hint has its name and coordinates; given one that was compared, then the hint has the value at the nearest measured point, the history and the selection are as before, and the next move, a key or an open form leaves no hint.
- **AC-57** Given a part of 60 by 40 by 20 in a file in inches, then the message has inches, 60 and 1524 mm, and Details has the unit; given the same in millimetres, then there is no message.
- **AC-58** Given refusals with names without quotes, with spaces, in capitals or like a technical word, then the names are shown as they are.
- **AC-59** Given a table and a scan that were chosen together, when the form for the table is given up, then the scan is named as not imported and does not come in with a later import; given a text file and a scan, then the scan is imported.
- **AC-60** Given each message with a button, when the pointer presses the middle of the button in the window, then its step opens with its parts, or its folder is shown, and nothing in the view is selected or read; Tab and Enter do the same.
- **AC-61** Given a view with a message and a colour key, then no place on them that takes the pointer is a place of the view.
- **AC-62** Given a form that is longer than a window of 1280 by 720, when the wheel is turned over it, then its last button comes into view.
- **AC-63** Given names of 50 characters and a window of 1280 by 720, then the key has its nine colours in less than two fifths of the width.
- **AC-64** Given an empty project, when the report or undo is pressed, then a sentence says why nothing happens, without an identifier.
- **AC-65** Given a comparison on a software adapter, when the realistic look is chosen, then the picture changes, the element under the pointer and the project do not, the colour of the highest band covers the same places, and the key names the metal; when another way to draw is chosen, then the view is the one from before, to the pixel; when the realistic look is chosen and cannot be drawn, then the view is that of the measuring look to the pixel and the key names no metal; when the comparison is not in the view, then the part that is there is lit; and in a view of any size with a key, the key says that the look is realistic.
- **AC-66** Given a scan whose faces point inwards that was fitted, when the button in the message is pressed and the form run, then the turned scan alone is drawn, the next comparison is filled in with it and the same fit, and has no doubt about its alignment; given a comparison of the first one, then the results and the problems say so.
- **AC-67** Given a fit, when it is undone, done again and undone by the buttons, then each message names it.
- **AC-68** Given three parts that are surfaces, then they have three colours, the surface step opens no form and says why, and there is no table; given a part of twelve triangles as the scan of one of thousands, then the form asks, and the other way round it does not.
- **AC-69** Given a command with nested entries, then every field on the screen is more than 300 pixels wide in a window of 1280 pixels.
- **AC-24** Given a window of 1024 by 768, one of 1416 by 790, and an enlargement of 200 percent, then the key shows the ends and the middle of the scale and covers less than half of the view.

## Design

- **Registry command(s):** none of its own. Uses `project.list_elements@1`, `project.describe_element@1`, `view.highlight@1` (publishes the display frame) and the commands of the panels.
- **Data structures:** `Session { bus, dock, panels, scene, camera }`; `Scene3d`; `Presenter` (GPU or CPU).
- **Algorithm:** `winit` event loop; dirty flags for panels and 3D; on the GPU path draw the 3D texture, then the panel canvas as a texture with the viewport left transparent.
- **Errors:** `DesktopError` (`Open`, `Bus`, `Render`, `Window`, `Font`, `Size`).
- **Determinism:** N.
- **Performance budget:** camera frames under 33 ms for 1 million triangles on the reference profile [unverified].
- **Crate:** `fid-desktop`.

## Test fixtures

Projects created by the tests through the bus; `fixtures/viz/devfield-10k`.

## Build prompt

> Create crate `fid-desktop` (layer `app`, D-068) with an executable of the same name. Open a project with `fid_compose::InProcessHost`, give its port to `fid_shell::ShellBus`, register the element tree, viewport, results and problems panels in a `DockHost`, and read everything through registry commands. Render the scene with `fid-render`; show it in a `winit` window by sampling the texture on the same `wgpu` device under the panel canvas from module `paint`, or through a CPU surface when no adapter can present. Add a headless option that writes the frame as PNG. Drive the camera with `fid_view::nav`. Bridge the accessibility tree with AccessKit on Windows and macOS. Tests AC-1..AC-8 of spec node VIZ.SHELL.DOCK.WINDOW. Rules: CONSTITUTION §8; C3 (no side doors).

## Open questions

- D-068 (accepted) picks `winit` and `wgpu` for this first host. `PanelUi` keeps the panels independent of it.
- **Principal.** The session is a `script` one. `CORE.BUS.PORT` offers no `gui` port, and D-035 wants an origin token for each input before a GUI call counts as `human`. Until both exist, the application opens projects by `root:` handle only, as the CLI does, and cannot approve or sign.
- **Not listed.** Clouds, meshes, fields and alignments made by scan commands are not in `project.list_elements@1`. The display frame names them, with the command and its inputs, and the tree gives each a row (D-069). The alignments of the project come with it as well, as `align.get_alignment@1` gives them, and the names of the imported files. CAD bodies are not drawn yet (`GEO.CAD.TESS.BODY`, `VIZ.RENDER.SHADE.CAD`).
- **macOS.** The 3D view is drawn on the CPU there, because `fid-render` compiles no Metal backend (D-068). `fid-desktop --help` says so.
- **Not checked.** AC-3, AC-4 and AC-5 ran on Linux with a software Vulkan adapter (llvmpipe) and the CPU path. REQ-010 is checked only as a tree conversion (AC-8): no screen reader has read it, and the Windows and macOS builds have not been run.
- **The usual scale** is no part of the project: it is 1, 2 or 5 times a power of ten, at least as large as 99 of 100 deviations, in nine colours. Whoever needs the same scale for several parts sets one.
- **Choosing a file.** No version has `import.list_files@1` yet (REQ-013), so the walk of AC-22 writes the file into the form of the import.
- **Tests in CI (proposal).** AC-3 and AC-22 run the example `demo`, which `cargo test` does not build: the steps are `cargo build -p fid-desktop --example demo` and then `cargo test -p fid-desktop`, on a system with `Xvfb`, `libxkbcommon-x11-0` and a software Vulkan driver.
- **Package names.** The names of the packages in the sentence of REQ-017 were tried on Ubuntu 22.04 to 26.04, Debian 12 and Fedora 43, in empty containers. Those for Arch are not checked [unverified].
- **Palette scope.** No command names `gui` in its `exposure` yet. The session's port is a command-line one, so the command palette (Ctrl+K) lists the commands declared for `cli`; the bus applies its own policy to each call.
- Results reach the table only through commands that return them. No registry command lists the characteristics of a project yet, so the table is filled from what the bus offers and has no tab otherwise (REQ-078).
- **Tolerances.** The colours are judged against the scale only. `compare.set_limits@1`, `compare.remove_limits@1` and `compare.show_limits@1` have no fields in the steps yet.
- **Units.** The caution about a scan in inches compares sizes only; a part that is small in both units is not noticed.
- **A further folder.** `settings.add_folder` has no "Choose a folder" button.
- **A port of its own.** The window opens its host with `PortKind::Cli`. Another branch has a `Gui` kind, which the window should use once it is in the shared version; see "Principal".
- **CAD.** The drawing of CAD bodies in the background was tried and is not in this version. Two files that the import refuses are therefore still refused in the window.
- **Alignment.** The window judges the fit with a rule of its own on the RMS. The alignment commands get cautions of their own; the window should then show those before the figures and drop its rule.
- **Labels and backs of surfaces.** The labels placed on the part, and the words of the key about the back of a surface, are in the pictures of `capture` and not yet in the window.
- **Reports.** A result cannot be left out of a report from the window (`report.exclude_result`). A report on a scan whose surface was turned still says that the actual is not an imported element.
- **Large scans.** A scan of 880,002 points was not tried in the window. Open are progress while the results are computed again at opening, a thinned mesh while the view turns, and the time that a long command still needs.
- **Scroll bars** show the place and cannot be dragged.
- **Found by a reader, not cured.** A second place on which the pointer rests is not read while the first is still being read, until the pointer moves. A comparison that could not be read again (`Snapshot::unread`) is missing without a word, and where the entry of its colour map is the one that cannot be read, the field gets no usual scale. A file chosen from a projects folder is named by its handle and misses the sentence about project folders. No command gives an `attention` yet.
- **Realistic look.** With tolerance limits a band that straddles a limit is partly metal, and no row of the key says so; no command of the window gives limits yet. The report prints the note about the actual that the window leaves out for a turned scan.
- **The reason during a slow turn.** In a window of 1280 by 800 the line "Measuring view while the part is turned" takes a row of its own, so the view becomes 38 pixels lower and the part jumps at the start and the end of each turn. It belongs over the picture or in the status bar.
- **A scan that is turned after its comparison** is not shown in place of the first one, against REQ-075: `make_room` leaves out pairs that are already set aside. The window says that it is not shown.
- **Compiler.** The crate builds with Rust 1.100. With 1.97 it stops with E0275 (recursion limit) in `start.rs`, as a reader found.
- **Byte limits in forms.** A limit in bytes of UTF-8 is given in plain letters. Accented letters count double or more, which the form does not say.
- **Not run.** Windows, macOS, a real graphics card, the file dialog of a real desktop and a screen reader.

## Children

_Leaf: none._
