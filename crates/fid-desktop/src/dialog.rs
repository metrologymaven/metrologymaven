//! The command palette and the argument forms, shown over the window (`VIZ.SHELL.PALETTE`).
//! Every command of the registry can be run from here; the bus decides what it allows.
use crate::guide::{Fitted, Offered};
use crate::input::{Key, Mods};
use crate::plain::plain;
use crate::{scale, DesktopError};
use fid_canon::CValue;
use fid_registry::{pred::Value, Catalogue};
use fid_shell::{
    palette::{PreconditionEvaluator, PreconditionFailure},
    prefill_command_form, CommandForm, CommandPalette, ContextGeneration, DisplayUnitPrefs, DockArea, FieldKind,
    FieldValue, FormFieldSpec, FormPreconditionEvaluator, FormPrincipalPolicy, FormSpec, FormSubmitOutcome, MessageId,
    PaletteCommandDef, PaletteExecution, PaletteIndex, PaletteScope, PanelDecl, PanelId, QuantityCatalog, RecencyList,
    ShellBus, StaticSelectionSource, UiStyleToken, UiText,
};
use fid_surface::Envelope;
use fid_types::{CommandId, SideEffect};
use fid_view_cmd::palette::{
    palette_default_context_types, BoundPreconditionEvaluator, MapPredContext, RegistryPreconditionEvaluator,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The panel IDs of the two dialogs.
pub const PALETTE: &str = fid_shell::PALETTE_PANEL_ID;
pub const FORM: &str = "viz.palette.form";
/// Commands that the palette shows at once.
const PALETTE_ROWS: usize = 12;
const NAMELESS_FIT: &str = "Check: this fit does not say which parts it was made for.";
const OTHER_FIT: &str = "This fit was made for other parts, so it cannot be used here. Choose another one, or None";
const ROUGH_FIT: &str = "Only a rough position: the distances have its error too. Better fit the scan first";
const KIN_FIT: &str = "This fit was made for another part of the same scan.";
const UNMOVED: &str =
    "The scan is compared where its file has it, not where it is shown now. Choose its fit to compare it here";
const UNFITTED: &str =
    "The scan is compared where its file has it, not where it is shown now. Better fit it to this target first";
const SAME: &str = "Check: the scan and its target are the same element here.";

/// What a dialog asks the session to do.
#[derive(Debug)]
pub(crate) enum Step {
    /// The dialog changed, or nothing happened.
    Stay,
    Close,
    /// The palette closes for the form of a command.
    Form(CommandId),
    /// The form is wrong or was refused, and says why.
    Refused,
    /// Something was chosen for this widget, which has the focus again.
    Focus(String),
    /// The bus answered; the dialog is done.
    Done(Box<Envelope>),
}

/// Whether a fit could not even begin, because too little of the scan lies near its target.
pub(crate) fn lies_too_far(reply: &Envelope) -> bool {
    let codes = ["unobservable_step", "insufficient_correspondences", "singular_step"];
    reply.command_id.starts_with("align.run_bestfit")
        && reply.error.as_ref().is_some_and(|e| codes.iter().any(|code| e.message.contains(code)))
}

/// Says why a file was not taken in, in words and at its field. Every other refusal keeps the words that it has.
fn explain(form: &mut CommandForm, reply: &Envelope, names: &[(String, String)], text: &dyn UiText) {
    use fid_surface::ErrorCode;
    if reply.error.as_ref().is_some_and(|e| {
        ["export_exists", "target already exists", "the folder has a file "].iter().any(|w| e.message.contains(w))
    }) {
        let words = crate::names::say(text, "desktop.export.exists", &fid_shell::Args::new());
        form.explain_refusal("name", &words);
        return;
    }
    if lies_too_far(reply) {
        form.explain_refusal("", &crate::names::say(text, "desktop.fit.too_far", &fid_shell::Args::new()));
        return;
    }
    if !form.command().name().starts_with("import.")
        && reply.error.as_ref().is_some_and(|e| e.message.contains("id_collision"))
    {
        let words = crate::names::say(text, "desktop.exists_already", &fid_shell::Args::new());
        form.explain_refusal("", &words);
        return;
    }
    let Some(error) = reply.error.as_ref().filter(|_| form.command().name().starts_with("import.")) else { return };
    let said = |words: &str| error.message.contains(words);
    let id = match error.code {
        _ if said("id_collision") => "already_there",
        _ if said("does not exist") => "no_file",
        // "the root `x` is not configured": the policy names the folder that was asked for.
        _ if said("the root ") && said(" is not configured") => "no_folder",
        _ if said("extension is not allowed") => "ending",
        _ if error.message == "malformed" => "malformed",
        ErrorCode::RawPathRefused | ErrorCode::RootEscape => "path",
        _ if said("handle names no file") => "path",
        _ => return,
    };
    // The element that the file made before, by the name that the person knows.
    let typed = typed(form, "source");
    let file = typed.as_deref().and_then(|t| t.rsplit('/').next()).unwrap_or_default().to_string();
    let known = names.iter().find(|(of, name)| id == "already_there" && (error.message.contains(of) || *name == file));
    let words = match known {
        Some((_, name)) => {
            crate::names::say(text, "desktop.import.already_there_as", &fid_shell::Args::new().with_text("name", name))
        }
        None => crate::names::say(text, &format!("desktop.import.{id}"), &fid_shell::Args::new()),
    };
    form.explain_refusal("source", &words);
}

/// The bus records every such call, and refuses it in a project that is open only for reading.
fn does_more_than_read(class: SideEffect) -> bool {
    !matches!(class, SideEffect::R0 | SideEffect::R1)
}

/// The preconditions of the registry, and before them whether the project can change at all.
struct Gate<'a> {
    inner: BoundPreconditionEvaluator<'a>,
    read_only: bool,
}
impl Gate<'_> {
    fn open(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure> {
        if self.read_only && does_more_than_read(command.class) {
            return Err(PreconditionFailure::Unsatisfied { message_key: "desktop.read_only.reason".into() });
        }
        Ok(())
    }
}
impl PreconditionEvaluator for Gate<'_> {
    fn evaluate(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure> {
        self.open(command).and_then(|()| self.inner.evaluate(command))
    }
}
impl FormPreconditionEvaluator for Gate<'_> {
    fn evaluate_with_params(&self, command: &PaletteCommandDef, params: &CValue) -> Result<(), PreconditionFailure> {
        self.open(command).and_then(|()| self.inner.evaluate_with_params(command, params))
    }
}

/// The palette and the form behind it.
pub(crate) struct Dialogs {
    palette: Arc<Mutex<CommandPalette>>,
    form: Arc<Mutex<Option<CommandForm>>>,
    evaluator: RegistryPreconditionEvaluator,
    quantities: QuantityCatalog,
    context: MapPredContext,
    selection: StaticSelectionSource,
    generation: u64,
    read_only: bool,
    /// The commands of this version.
    known: std::collections::BTreeSet<CommandId>,
    /// Those of them that do more than read.
    writing: std::collections::BTreeSet<CommandId>,
    /// The alignments of the project when the form was opened.
    fits: Vec<Fitted>,
    /// The elements of the project then, with their names.
    names: Vec<(String, String)>,
    /// The scan and the target of the form for which its alignment was chosen last.
    pair: Mutex<Option<[Option<String>; 2]>>,
    /// How far across the elements are in metres, and the unit that lengths are said in.
    sizes: BTreeMap<String, f64>,
    /// How many triangles or points they have.
    samples: BTreeMap<String, usize>,
    unit: Option<String>,
    /// The form asks which part is the scan and which its target, as nothing says it.
    asks: bool,
    /// What stood in the form that is open, by the plain words shown for it.
    was: BTreeMap<String, String>,
    /// The commands whose own name has technical words.
    technical: Vec<CommandId>,
}

use crate::session::lock;

/// The two parameters of a form that takes a scan and its target.
fn places(form: &CommandForm) -> Option<[&'static str; 2]> {
    let of = |names: [&'static str; 2]| names.into_iter().find(|name| !form.choices(name).is_empty());
    Some([of(["actual", "measured"])?, of(["nominal", "reference"])?])
}
/// The one element beside this one that a parameter can take, if there is no third.
fn other(form: &CommandForm, name: &str, than: &str) -> Option<usize> {
    let choices = form.choices(name);
    let mut left = choices.iter().enumerate().filter(|(_, c)| c.value != than).map(|(at, _)| at);
    left.next().filter(|_| left.next().is_none())
}

/// The scan and the target that a form has now.
fn pair(form: &CommandForm) -> [Option<String>; 2] {
    [["actual", "measured"], ["nominal", "reference"]].map(|names| {
        let of = |name: &str| form.choices(name).get(form.chosen(name)?).map(|c| c.value.clone());
        names.into_iter().find_map(of)
    })
}

impl Dialogs {
    pub fn new(manifest: &[u8], units: &Catalogue) -> Result<Self, DesktopError> {
        let context = palette_default_context_types();
        let evaluator = RegistryPreconditionEvaluator::from_manifest_bytes_with_catalogue(manifest, units, &context)
            .map_err(DesktopError::Shell)?;
        let quantities = evaluator.shell_quantity_catalog().map_err(DesktopError::Shell)?;
        // The session's port is a command-line one, and no command names the GUI as a surface yet.
        let shell = |e: &dyn std::fmt::Display| DesktopError::Shell(e.to_string());
        let commands = fid_surface::project(manifest).map_err(|e| shell(&e))?.commands;
        let names = commands.iter().filter_map(|c| c.command_id.name().split('.').next());
        let known = commands.iter().map(|c| c.command_id.clone()).collect();
        let writes = commands.iter().filter(|c| does_more_than_read(c.side_effect));
        let writing = writes.map(|c| c.command_id.clone()).collect();
        let scope = PaletteScope::for_namespaces(names).with_include_cli(true);
        let index = PaletteIndex::from_manifest_bytes(manifest, &scope).map_err(|e| shell(&e))?;
        let offered = index.commands().iter().filter(|c| !crate::guide::WITHHELD.contains(&c.command.name()));
        let offered: Vec<_> = offered.cloned().collect();
        let differs = |c: &&PaletteCommandDef| plain(&c.fallback_title, &|_| None) != c.fallback_title;
        let technical = offered.iter().filter(differs).map(|c| c.command.clone()).collect();
        let index = PaletteIndex::from_commands(index.manifest_digest(), offered, &scope).map_err(|e| shell(&e))?;
        Ok(Self {
            palette: Arc::new(Mutex::new(CommandPalette::new(index, RecencyList::new()))),
            form: Arc::default(),
            evaluator,
            quantities,
            context: MapPredContext::open_doc_empty_selection(),
            selection: StaticSelectionSource::new(),
            generation: 0,
            read_only: false,
            known,
            writing,
            fits: Vec::new(),
            names: Vec::new(),
            pair: Mutex::default(),
            sizes: BTreeMap::new(),
            samples: BTreeMap::new(),
            unit: None,
            asks: false,
            was: BTreeMap::new(),
            technical,
        })
    }

    /// The two panels, to register with the dock host.
    pub fn panels(&self) -> Result<[PanelDecl; 2], DesktopError> {
        let form = Arc::clone(&self.form);
        let hint = MessageId::parse("desktop.form.keys").map_err(|e| DesktopError::Shell(e.to_string()))?;
        let form = PanelDecl {
            id: PanelId::parse(FORM)?,
            owning_crate: "fid-desktop".into(),
            title: MessageId::parse("desktop.form.title").map_err(|e| DesktopError::Shell(e.to_string()))?,
            default_area: DockArea::Top,
            is_viewport: false,
            redact_in_capture: false,
            render: Box::new(move |ui| {
                if let Some(form) = lock(&form).as_ref() {
                    form.render_ui(ui);
                    ui.text("keys", hint.clone(), UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
                }
            }),
        };
        Ok([CommandPalette::panel_decl(Arc::clone(&self.palette), PALETTE_ROWS)?, form])
    }

    /// The commands that a project opened only to look at refuses.
    pub fn writing(&self) -> &std::collections::BTreeSet<CommandId> {
        &self.writing
    }
    /// Whether this version has a command.
    pub fn knows(&self, command: &CommandId) -> bool {
        self.known.contains(command)
    }

    /// What is selected and whether the project can change, for preconditions and pickers.
    pub fn set_context(&mut self, selection: Vec<fid_shell::EntityRef>, read_only: bool) {
        self.read_only = read_only;
        let ids: Vec<Value> = selection.iter().map(|e| Value::Str(e.id.clone())).collect();
        let count = i64::try_from(ids.len()).unwrap_or(i64::MAX);
        self.context = MapPredContext::open_doc_empty_selection()
            .with_int("selection.count", count)
            .with_list("selection.ids", ids)
            .with_bool("doc.read_only", read_only);
        self.selection.set_entities(selection);
        self.generation += 1;
    }

    /// Opens the palette over a project that holds elements of these types.
    pub fn open_palette(&mut self, kinds: &[&str], text: &dyn UiText) {
        lock(&self.palette).set_guide(crate::guide::guide(self.known.iter(), kinds));
        let evaluator = Gate { inner: self.evaluator.with_context(&self.context), read_only: self.read_only };
        lock(&self.palette).open(ContextGeneration::new(self.generation), &evaluator, text);
    }

    /// Opens the form of a command, with some arguments filled in and the elements of the project to
    /// choose from. An error is a command that is not in the registry, or one whose parameters no form
    /// can hold.
    pub fn open_form(
        &mut self,
        command: &CommandId,
        args: &BTreeMap<String, CValue>,
        elements: &[Offered],
        fits: &[Fitted],
        out: &crate::guide::Output,
        units: &DisplayUnitPrefs,
    ) -> Result<(), DesktopError> {
        let palette = lock(&self.palette);
        let def = palette
            .index()
            .get(command)
            .ok_or_else(|| DesktopError::Shell(format!("{command} is not a command of this version")))?;
        let mut spec =
            FormSpec::from_command_def(def, &self.quantities).map_err(|e| DesktopError::Shell(e.to_string()))?;
        if command.name() == scale::COMMAND {
            // Two entries in place of a whole specification.
            let simple = FormSpec::from_schema(command.clone(), &scale::schema(), &self.quantities);
            spec = FormSpec {
                command_fallback_title: spec.command_fallback_title,
                ..simple.map_err(|e| DesktopError::Shell(e.to_string()))?
            };
        }
        self.was.clear();
        let title = |id: &str| {
            let def = palette.index().get(&CommandId::parse(id).ok()?)?;
            Some(plain(&def.fallback_title, &|_| None))
        };
        crate::plain::form(&mut spec.root, &title, &mut self.was);
        let (mut help, mut filled) = crate::guide::help(command, spec.top_level_fields(), elements, fits, args);
        crate::guide::output(command, spec.top_level_fields(), out, args, (&mut help, &mut filled));
        let mut form =
            CommandForm::with_options(spec, self.quantities.clone(), units.clone(), FormPrincipalPolicy::Human);
        // What the window knows: its viewport, and the selected elements for a list of entities.
        let mut known = args.clone();
        known.entry("viewport".into()).or_insert_with(|| CValue::Str(crate::session::VIEWPORT.into()));
        let picked: Vec<CValue> =
            fid_shell::SelectionSource::current(&self.selection).into_iter().map(|e| CValue::Str(e.id)).collect();
        if !picked.is_empty() {
            known.entry("entities".into()).or_insert(CValue::Arr(picked));
        }
        let chosen = filled.clone();
        for (name, id) in filled {
            known.entry(name).or_insert(CValue::Str(id));
        }
        // A length is written in the unit of the form.
        let limit = match known.get("limit").filter(|_| command.name() == scale::COMMAND) {
            Some(CValue::Num(m)) => crate::guide::length(*m, units.get("length")),
            _ => None,
        };
        if limit.is_some() {
            known.remove("limit");
        }
        prefill_command_form(&mut form, &known);
        if let Some(limit) = limit {
            let _ = form.set_text("limit", limit);
        }
        for (name, text) in crate::guide::entries(command, units) {
            if !form.is_entered(name) {
                let _ = form.set_text(name, text);
            }
        }
        form.set_help(help);
        // A folder or a report cannot be filled in as text, but chosen.
        for (name, value) in chosen {
            let at = form.choices(&name).iter().position(|c| c.value == value);
            if let Some(at) = at.filter(|_| form.chosen(&name).is_none()) {
                let _ = form.choose(&name, at);
            }
        }
        self.fits = fits.to_vec();
        self.names = elements.iter().map(|e| (e.id.clone(), e.label.clone())).collect();
        self.sizes = elements.iter().filter_map(|e| Some((e.id.clone(), e.across_m?))).collect();
        self.samples = elements.iter().filter_map(|e| Some((e.id.clone(), e.samples?))).collect();
        self.unit = units.get("length").map(str::to_string);
        *lock(&self.pair) = Some(pair(&form));
        // The parts are shown to choose from; which of them is the scan is never guessed.
        let asked = places(&form).filter(|_| pair(&form) == [None, None]);
        let asked = asked.filter(|[scan, _]| form.choices(scan).len() > 1);
        self.asks = asked.is_some();
        if let Some([scan, _]) = asked {
            form.list_choices(Some(scan));
        }
        self.warn(&mut form);
        drop(palette);
        *lock(&self.form) = Some(form);
        Ok(())
    }

    /// The name of a command in words, or its ID.
    pub fn title(&self, command: &CommandId, text: &dyn UiText) -> String {
        let palette = lock(&self.palette);
        let Some(def) = palette.index().get(command) else {
            // It is not offered here, but can stand in a project or in a refusal.
            let words = plain(&command.name().replace(['.', '_'], " "), &|_| None);
            let mut letters = words.chars();
            return letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        };
        let said = text.message(&def.title_id, &fid_shell::Args::new());
        // A catalogue without the name gives its ID in brackets.
        if said.starts_with('[') {
            return plain(&def.fallback_title, &|_| None);
        }
        said.into_owned()
    }

    /// A refusal in plain words, with commands by their names. `names` are those in the project.
    pub(crate) fn plain(&self, said: &str, names: &[String], text: &dyn UiText) -> String {
        let title = |id: &str| {
            let command = CommandId::parse(id).ok()?;
            lock(&self.palette).index().get(&command)?;
            Some(self.title(&command, text))
        };
        let own = self.names.iter().map(|(_, name)| name.clone());
        let names: Vec<String> = names.iter().cloned().chain(own).collect();
        crate::plain::refusal(said, &names, &title)
    }

    /// The technical words behind the plain ones that the dialogs show now, for the hint under the pointer.
    pub(crate) fn originals(&self, text: &dyn UiText) -> BTreeMap<String, String> {
        let titles = self.technical.iter().filter_map(|command| {
            let was = lock(&self.palette).index().get(command)?.fallback_title.clone();
            Some((self.title(command, text), was))
        });
        self.was.clone().into_iter().chain(titles).collect()
    }

    /// Shows in the form why the bus refused it.
    pub fn refused(&self, reply: &Envelope, names: &[String], text: &dyn UiText) {
        let mut said = reply.clone();
        if let Some(error) = &mut said.error {
            error.message = self.plain(&error.message, names, text);
        }
        if let Some(form) = lock(&self.form).as_mut() {
            form.apply_bus_envelope(&said, text);
            explain(form, reply, &self.names, text);
        }
    }

    /// The scan and the target of the form, as entries for another one.
    pub fn parts(&self) -> BTreeMap<String, CValue> {
        let form = lock(&self.form);
        let names = ["measured", "reference"].map(str::to_string);
        let parts = form.as_ref().map(pair).unwrap_or_default();
        names.into_iter().zip(parts).filter_map(|(name, id)| Some((name, CValue::Str(id?)))).collect()
    }

    pub fn palette_index(&self) -> PaletteIndex {
        lock(&self.palette).index().clone()
    }

    pub fn close(&mut self) {
        lock(&self.palette).close();
        *lock(&self.form) = None;
    }

    // ------------------------------------------------------------------ the palette

    pub fn palette_key(&mut self, key: Key, bus: &mut ShellBus) -> Result<Step, DesktopError> {
        let mut palette = lock(&self.palette);
        match key {
            Key::Escape => return Ok(Step::Close),
            Key::Enter => {
                let chosen = palette.selected_entry().map(|e| e.command.clone());
                drop(palette);
                return chosen.map_or(Ok(Step::Stay), |command| self.run(&command, bus));
            }
            Key::Up => palette.move_selection_up(),
            Key::Down => palette.move_selection_down(),
            Key::PageUp => (0..PALETTE_ROWS).for_each(|_| palette.move_selection_up()),
            Key::PageDown => (0..PALETTE_ROWS).for_each(|_| palette.move_selection_down()),
            Key::Home => palette.move_selection_first(),
            Key::End => palette.move_selection_last(),
            Key::Backspace => palette.pop_char(),
            Key::Char(c) if !c.is_control() => palette.push_char(c),
            _ => {}
        }
        Ok(Step::Stay)
    }

    /// Goes up or down in the list, as the wheel does: the line that is chosen stays in view.
    pub fn scroll_palette(&self, lines: f32) {
        let mut palette = lock(&self.palette);
        for _ in 0..(lines.abs().ceil() as usize).min(PALETTE_ROWS) {
            if lines < 0. {
                palette.move_selection_down();
            } else {
                palette.move_selection_up();
            }
        }
    }

    /// Runs a command of the palette, or opens its form when it takes arguments.
    pub fn run(&mut self, command: &CommandId, bus: &mut ShellBus) -> Result<Step, DesktopError> {
        let done = lock(&self.palette).execute_command(command, bus).map_err(|e| DesktopError::Shell(e.to_string()))?;
        match done {
            PaletteExecution::Submitted(reply) => Ok(Step::Done(Box::new(reply))),
            // The palette shows why a command is disabled.
            PaletteExecution::Disabled { .. } => Ok(Step::Stay),
            PaletteExecution::NeedsForm { command, .. } => Ok(Step::Form(command)),
        }
    }

    // ------------------------------------------------------------------ the form

    pub fn submit(&mut self, bus: &mut ShellBus, text: &dyn UiText) -> Result<Step, DesktopError> {
        let evaluator = Gate { inner: self.evaluator.with_context(&self.context), read_only: self.read_only };
        let mut form = lock(&self.form);
        let Some(form) = form.as_mut() else { return Ok(Step::Close) };
        self.follow(form);
        self.warn(form);
        // Distances in the place of another part look like results.
        if let Some(field) = self.is_of_others(form) {
            return Ok(Step::Focus(format!("{FORM}/{}/{field}", form.command())));
        }
        let mut palette = lock(&self.palette);
        if form.command().name() == scale::COMMAND {
            let Ok(entries) = form.validate(text, Some(&self.selection), Some(&evaluator)) else {
                return Ok(Step::Refused);
            };
            let Some(params) = scale::parameters(&entries) else {
                form.set_hint(
                    "limit",
                    Some("A scale needs a length above zero and up to 1000 m, for example 0.1 mm".into()),
                );
                return Ok(Step::Refused);
            };
            let sent = palette.execute_with_params(&form.command().clone(), params, bus);
            return Ok(match sent.map_err(|e| DesktopError::Shell(e.to_string()))? {
                PaletteExecution::Submitted(reply) if form.apply_bus_envelope(&reply, text).is_none() => {
                    Step::Done(Box::new(reply))
                }
                _ => Step::Refused,
            });
        }
        let sent = form.submit_via_palette(&mut palette, bus, text, Some(&self.selection), Some(&evaluator));
        Ok(match sent.map_err(|e| DesktopError::Shell(e.to_string()))? {
            FormSubmitOutcome::Submitted(reply) => Step::Done(Box::new(reply)),
            FormSubmitOutcome::BusFailed { envelope, .. } => {
                explain(form, &envelope, &self.names, text);
                Step::Refused
            }
            // The form shows what is wrong with it and stays open.
            _ => Step::Refused,
        })
    }

    /// Takes the alignment of the scan and the target that are chosen now, when one of them has changed.
    fn follow(&self, form: &mut CommandForm) {
        let now = pair(form);
        if lock(&self.pair).replace(now.clone()).is_none_or(|before| before == now) {
            return;
        }
        let of = |f: &&Fitted| now[0].as_deref().is_some_and(|s| f.kin.contains(s)) && f.reference == now[1];
        let fit = self.fits.iter().rev().find(of);
        // A list that waits for the person stays open.
        let open = form.choosing().map(str::to_string);
        for name in ["alignment", "parent"] {
            let choices = form.choices(name);
            let chosen = form.chosen(name).and_then(|at| choices.get(at)).map(|c| c.value.clone());
            let nameless = |id: &String| self.fits.iter().any(|f| f.id == *id && f.kin.is_empty());
            // One that names no parts was chosen by hand, and may be of these.
            if choices.is_empty() || chosen.as_ref().is_some_and(nameless) {
                continue;
            }
            let at = |id: &str| choices.iter().position(|c| c.value == id);
            let _ = match fit.and_then(|f| at(&f.id)).or_else(|| at("none")) {
                Some(at) => form.choose(name, at),
                None if chosen.is_some() => form.unchoose(name),
                None => Ok(()),
            };
        }
        form.list_choices(open.as_deref());
        // What was filled in is seen, also where the field was with those that are not needed.
        if !form.shows_more() {
            form.show_more(false);
        }
    }

    /// Goes on after a choice in a form that asks for the scan and its target: where only one other part is there, it
    /// is the target, and otherwise that is asked next. Gives the widget that the keys go to.
    fn go_on(&self, form: &mut CommandForm, path: &str) -> Option<String> {
        let [scan, target] = places(form).filter(|_| self.asks)?;
        let [is_scan, is_target] = pair(form);
        let is_scan = is_scan?;
        if path == scan && is_target.as_ref().is_none_or(|id| *id == is_scan) {
            if let Some(at) = other(form, target, &is_scan) {
                let _ = form.choose(target, at);
            } else {
                // The keys begin above the list, as none of its rows is more likely than another.
                form.list_choices(Some(target));
                return Some(format!("{FORM}/{}/{target}", form.command()));
            }
        }
        form.first_open().is_none().then(|| format!("{FORM}/action/submit"))
    }

    /// The field with an alignment that was made for other parts than the chosen ones. A fit may begin from where
    /// its scan was put onto another target.
    fn is_of_others(&self, form: &CommandForm) -> Option<&'static str> {
        let [scan, target] = pair(form);
        ["alignment", "parent"].into_iter().find(|name| {
            let id = form.chosen(name).and_then(|at| form.choices(name).get(at).map(|c| c.value.clone()));
            let fit =
                self.fits.iter().find(|f| Some(&f.id) == id.as_ref() && !f.kin.is_empty() && f.reference.is_some());
            fit.is_some_and(|f| {
                scan.as_ref().is_some_and(|s| !f.kin.contains(s))
                    || (*name == "alignment" && target.is_some() && f.reference != target)
            })
        })
    }

    /// Says it where the scan and its target seem to have changed places: one of the two was the other in an
    /// alignment of the project.
    fn warn(&self, form: &mut CommandForm) {
        let Some([scan, target]) = places(form) else { return };
        let chosen = |name: &str| {
            let at = form.chosen(name)?;
            form.choices(name).get(at).map(|c| c.value.clone())
        };
        let (is_scan, is_target) = (chosen(scan), chosen(target));
        let was = |id: &Option<String>, of: fn(&Fitted) -> &Option<String>| {
            id.is_some() && self.fits.iter().any(|f| of(f) == id)
        };
        let once =
            |id, of: fn(&Fitted) -> &Option<String>, not: fn(&Fitted) -> &Option<String>| was(id, of) && !was(id, not);
        let swapped = once(&is_scan, |f| &f.reference, |f| &f.measured);
        let swapped_target = once(&is_target, |f| &f.measured, |f| &f.reference);
        let same = is_scan.is_some() && is_scan == is_target;
        let hint = |bad: bool, said: &str, usual: &str| {
            if same {
                SAME
            } else if bad {
                said
            } else {
                usual
            }
            .to_string()
        };
        let fit = chosen("alignment").and_then(|id| self.fits.iter().find(|f| f.id == id));
        let is_of = |f: &Fitted| {
            is_scan.as_ref().is_none_or(|id| f.kin.contains(id)) && (is_target.is_none() || f.reference == is_target)
        };
        let said = match fit {
            Some(f) if f.measured.is_none() || f.reference.is_none() => NAMELESS_FIT,
            Some(f) if !is_of(f) => OTHER_FIT,
            Some(f) if f.coarse => ROUGH_FIT,
            Some(f) if is_scan.is_some() && f.measured != is_scan => KIN_FIT,
            // The picture has the scan where a fit put it, and the comparison would not take that.
            None if is_scan.as_ref().is_some_and(|id| self.fits.iter().any(|f| f.shows.contains(id))) => {
                let of = is_scan.as_deref().zip(is_target.as_deref());
                if of.is_some_and(|(scan, target)| crate::guide::fit_of(&self.fits, scan, target).is_none()) {
                    UNFITTED
                } else {
                    UNMOVED
                }
            }
            _ => crate::guide::FIT_HINT,
        };
        let begin = chosen("parent").and_then(|id| self.fits.iter().find(|f| f.id == id));
        if !form.choices("alignment").is_empty() {
            form.set_hint("alignment", Some(said.into()));
        }
        if !form.choices("parent").is_empty() {
            use crate::guide::{START_ELSEWHERE, START_HINT, START_IN_FILE, START_NAMELESS, START_OTHER};
            let hint = match begin {
                None => START_IN_FILE,
                Some(f) if f.kin.is_empty() => START_NAMELESS,
                Some(f) if is_scan.as_ref().is_some_and(|id| !f.kin.contains(id)) => START_OTHER,
                Some(f) if is_scan.as_ref().is_some_and(|id| !f.shows.contains(id)) => START_ELSEWHERE,
                Some(_) => START_HINT,
            };
            form.set_hint("parent", Some(hint.into()));
        }
        let size = |id: &Option<String>| self.sizes.get(id.as_ref()?).copied();
        let differ = size(&is_scan).zip(size(&is_target));
        let differ = differ.and_then(|(a, b)| crate::guide::sizes_differ(a, b, self.unit.as_deref()));
        let left = fit.filter(|f| is_of(f)).and_then(|f| crate::guide::length_said(f.poor?, self.unit.as_deref()));
        let left = left.map(|usual| {
            format!("But after this fit they are still {usual} apart (RMS). Check that they are the same part")
        });
        let count = |id: &Option<String>| self.samples.get(id.as_ref()?).copied();
        let exchanged = count(&is_scan).zip(count(&is_target));
        // Who fitted the two so before has decided that.
        let is_new =
            !self.fits.iter().any(|f| f.measured.is_some() && f.measured == is_scan && f.reference == is_target);
        let exchanged = exchanged.filter(|_| is_new).and_then(|(a, b)| crate::guide::seems_exchanged(a, b));
        form.set_caution(differ.or(exchanged).or(left));
        let ask = |is_next: bool, asked: &'static str, usual: &'static str| {
            if self.asks && is_next {
                asked
            } else {
                usual
            }
        };
        let which = if form.choices(target).len() == 2 && form.choices(scan).len() == 2 {
            crate::guide::WHICH_OF_TWO
        } else {
            crate::guide::WHICH_SCAN
        };
        form.set_hint(
            scan,
            Some(hint(
                swapped,
                "Check: is this the scan? It was the target when the parts were fitted.",
                ask(is_scan.is_none(), which, "The part as it was measured"),
            )),
        );
        form.set_hint(
            target,
            Some(hint(
                swapped_target,
                "Check: is this the target? It was the scan when the parts were fitted.",
                ask(
                    is_scan.is_some() && is_target.is_none(),
                    crate::guide::WHICH_TARGET,
                    "The shape that it should have",
                ),
            )),
        );
    }

    /// Says something else below a field of the form.
    pub fn hint(&self, path: &str, hint: Option<String>) {
        if let Some(form) = lock(&self.form).as_mut() {
            form.set_hint(path, hint);
        }
    }

    /// The field that the keys begin in: the first one that is wrong or empty, or the button when nothing is.
    pub fn first_open(&self) -> Option<String> {
        let form = lock(&self.form);
        let form = form.as_ref()?;
        let command = form.command();
        // The scale is what one comes to change.
        let limit = || (command.name() == scale::COMMAND).then_some("limit");
        let path = form.first_open().or_else(limit).map(|path| format!("{FORM}/{command}/{path}"));
        Some(path.unwrap_or_else(|| format!("{FORM}/action/submit")))
    }

    /// Checks an edited form without showing what is still missing, so that its Run button can be
    /// pressed as soon as the arguments are complete.
    pub fn check(&self, text: &dyn UiText) {
        let evaluator = Gate { inner: self.evaluator.with_context(&self.context), read_only: self.read_only };
        let mut form = lock(&self.form);
        let Some(now) = form.as_mut() else { return };
        self.follow(now);
        self.warn(now);
        // It cannot run like that, so it is not called ready.
        if self.is_of_others(now).is_some() {
            return;
        }
        let mut tried = now.clone();
        match tried.validate(text, Some(&self.selection), Some(&evaluator)) {
            Ok(_) => *now = tried,
            // What was wrong and is right now is no longer said.
            Err(_) => now.keep_errors_of(&tried),
        }
    }

    /// Acts on a widget of the form: `part` is its ID after the panel.
    pub fn press_form(&mut self, part: &str, bus: &mut ShellBus, text: &dyn UiText) -> Result<Step, DesktopError> {
        match part {
            "action/submit" => return self.submit(bus, text),
            "action/cancel" => return Ok(Step::Close),
            _ => {}
        }
        let mut form = lock(&self.form);
        let Some(form) = form.as_mut() else { return Ok(Step::Close) };
        if part == "ctrl/more" {
            let open = form.shows_more();
            form.show_more(!open);
            return Ok(Step::Stay);
        }
        let within = format!("{}/", form.command());
        let (what, path) = match part.split_once(&within) {
            Some((what, path)) => (what.trim_end_matches('/'), path),
            None => return Ok(Step::Stay),
        };
        // An edit that does not fit the field leaves it as it was.
        let _ = match what {
            "" => {
                let _ = toggle(form, path, &self.selection);
                // The keys go on in the list that has opened.
                if let Some(open) = form.choosing().filter(|open| *open == path) {
                    let at = form.chosen(open).unwrap_or(0);
                    if !form.choices(open).is_empty() {
                        return Ok(Step::Focus(format!("{FORM}/ctrl/choose/{within}{open}/{at}")));
                    }
                }
                Ok(())
            }
            "unit" => next_unit(form, path),
            "ctrl/choose" => {
                let Some((path, at)) = path.rsplit_once('/') else { return Ok(Step::Stay) };
                let _ = match at.parse() {
                    Ok(at) => form.choose(path, at),
                    Err(_) if at == "clear" => form.unchoose(path),
                    // The list itself.
                    Err(_) => return Ok(Step::Stay),
                };
                if let Some(next) = self.go_on(form, path) {
                    return Ok(Step::Focus(next));
                }
                return Ok(Step::Focus(format!("{FORM}/{within}{path}")));
            }
            "ctrl/pick" => form.apply_selection(path, &self.selection).map(|_| ()),
            "ctrl/variant" => next_variant(form, if path == "root" { "" } else { path }),
            "ctrl/add" => form.add_array_item(path).map(|_| ()),
            "ctrl/remove" => match path.rsplit_once('/') {
                Some((list, index)) => index.parse().map_or(Ok(()), |i| form.remove_array_item(list, i)),
                None => Ok(()),
            },
            _ => Ok(()),
        };
        Ok(Step::Stay)
    }

    /// A key for the field with the focus.
    pub fn form_key(
        &mut self,
        key: Key,
        mods: Mods,
        focus: Option<&str>,
        bus: &mut ShellBus,
        text: &dyn UiText,
    ) -> Result<Step, DesktopError> {
        let part = focus.and_then(|id| id.strip_prefix(FORM)).map(|id| id.trim_start_matches('/'));
        if let Some(form) = lock(&self.form).as_mut() {
            if let Some(path) = form.choosing().map(str::to_string) {
                let list = format!("ctrl/choose/{}/{path}/", form.command());
                let row = part.and_then(|p| p.strip_prefix(&list)).map(|row| row.parse::<usize>().unwrap_or(0));
                let last = form.choices(&path).len().saturating_sub(1);
                match (key, row) {
                    // Only the list closes.
                    (Key::Escape, _) => {
                        form.list_choices(None);
                        return Ok(Step::Focus(format!("{FORM}/{}/{path}", form.command())));
                    }
                    (Key::Char('e' | 'E'), _) if mods.command => {
                        let selected = fid_shell::SelectionSource::current(&self.selection);
                        let all = form.choices(&path);
                        if let Some(at) = all.iter().position(|c| selected.iter().any(|e| e.id == c.value)) {
                            let _ = form.choose(&path, at);
                            return Ok(Step::Focus(format!("{FORM}/{}/{path}", form.command())));
                        }
                    }
                    (Key::Down, Some(at)) => return Ok(Step::Focus(format!("{FORM}/{list}{}", (at + 1).min(last)))),
                    // Open, with none of its rows taken yet.
                    (Key::Down | Key::Enter, None) if part == Some(&format!("{}/{path}", form.command())) => {
                        return Ok(Step::Focus(format!("{FORM}/{list}0")));
                    }
                    (Key::Up, Some(at)) => return Ok(Step::Focus(format!("{FORM}/{list}{}", at.saturating_sub(1)))),
                    _ => {}
                }
            }
        }
        match key {
            Key::Escape => return Ok(Step::Close),
            Key::Enter => {
                let button = part.filter(|p| p.starts_with("action/") || p.starts_with("ctrl/"));
                return match button {
                    Some(part) => self.press_form(part, bus, text),
                    None => self.submit(bus, text),
                };
            }
            _ => {}
        }
        let Some(part) = part else { return Ok(Step::Stay) };
        let Some(within) = lock(&self.form).as_ref().map(|f| format!("{}/", f.command())) else {
            return Ok(Step::Close);
        };
        let Some(path) = part.strip_prefix(&within) else {
            return if key == Key::Char(' ') { self.press_form(part, bus, text) } else { Ok(Step::Stay) };
        };
        let mut guard = lock(&self.form);
        let Some(form) = guard.as_mut() else { return Ok(Step::Close) };
        let all = form.choices(path);
        if !all.is_empty() {
            let at = form.chosen(path);
            let next = match key {
                Key::Char(' ') => {
                    drop(guard);
                    return self.press_form(part, bus, text);
                }
                Key::Backspace => {
                    if form.can_clear(path) {
                        let _ = form.unchoose(path);
                    }
                    None
                }
                Key::Char('e' | 'E') if mods.command => {
                    let selected = fid_shell::SelectionSource::current(&self.selection);
                    all.iter().position(|c| selected.iter().any(|e| e.id == c.value))
                }
                Key::Right | Key::Down => Some(at.map_or(0, |at| (at + 1).min(all.len() - 1))),
                Key::Left | Key::Up => Some(at.map_or(0, |at| at.saturating_sub(1))),
                _ => None,
            };
            if let Some(next) = next {
                let _ = form.choose(path, next);
            }
            return Ok(Step::Stay);
        }
        let Some(before) = typed(form, path) else {
            if matches!(key, Key::Char(' ') | Key::Right | Key::Down) {
                let _ = toggle(form, path, &self.selection);
            }
            return Ok(Step::Stay);
        };
        let after = match key {
            Key::Char('e' | 'E') if mods.command => {
                match fid_shell::SelectionSource::current(&self.selection).first() {
                    Some(entity) => entity.id.clone(),
                    None => return Ok(Step::Stay),
                }
            }
            _ if mods.command => return Ok(Step::Stay),
            Key::Char(c) if !c.is_control() => format!("{before}{c}"),
            Key::Backspace => {
                let mut t = before;
                t.pop();
                t
            }
            _ => return Ok(Step::Stay),
        };
        // Text beyond the length limit of a field is not taken.
        let _ = form.set_text(path, after);
        Ok(Step::Stay)
    }

    /// Replaces the text of a field of the open dialog. Returns whether the field took it.
    pub fn set_text(&mut self, widget: &str, value: &str) -> bool {
        if widget == format!("{PALETTE}/query") {
            lock(&self.palette).set_query(value);
            return true;
        }
        let mut form = lock(&self.form);
        let Some(form) = form.as_mut() else { return false };
        let path = widget.strip_prefix(&format!("{FORM}/{}/", form.command()));
        path.is_some_and(|path| typed(form, path).is_some() && form.set_text(path, value).is_ok())
    }

    /// The form, for tests.
    pub fn form(&self) -> Option<CommandForm> {
        lock(&self.form).clone()
    }
}

/// The part of a field that is in use: inside `null`-able fields and the chosen variant.
fn active<'a>(spec: &'a FormFieldSpec, value: &'a FieldValue) -> (&'a FormFieldSpec, &'a FieldValue) {
    match (&spec.kind, value) {
        (FieldKind::Nullable { inner }, FieldValue::Nullable { inner: value, .. }) => active(inner, value),
        (FieldKind::Union { variants, .. }, FieldValue::Union { active: at, value }) => match variants.get(*at) {
            Some(v) => active(&v.field, value),
            None => (spec, value),
        },
        _ => (spec, value),
    }
}

/// The text of a field that takes typing.
fn typed(form: &CommandForm, path: &str) -> Option<String> {
    let (spec, value) = active(form.spec().field_at(path)?, form.value_at(path)?);
    if spec.read_only {
        return None;
    }
    match value {
        FieldValue::Decimal { text, .. }
        | FieldValue::Number(text)
        | FieldValue::Integer(text)
        | FieldValue::Text(text)
        | FieldValue::FileHandle(text)
        | FieldValue::JsonText(text) => Some(text.clone()),
        _ => None,
    }
}

type Edit = Result<(), fid_shell::FormError>;

/// What a press on a field does: switch it, list what it can be, or take the selection.
fn toggle(form: &mut CommandForm, path: &str, selection: &StaticSelectionSource) -> Edit {
    let read_only = form.spec().field_at(path).is_some_and(|f| f.read_only);
    if !read_only && !form.choices(path).is_empty() {
        let open = form.choosing() == Some(path);
        form.list_choices((!open).then_some(path));
        return Ok(());
    }
    let Some((spec, value)) = form.spec().field_at(path).zip(form.value_at(path)) else { return Ok(()) };
    if matches!(value, FieldValue::Nullable { explicit_null: true, .. }) {
        return form.set_nullable_explicit_null(path, false);
    }
    let (spec, value) = active(spec, value);
    match (&spec.kind, value) {
        _ if spec.read_only => Ok(()),
        (_, FieldValue::Bool(on)) => {
            let on = *on;
            form.set_bool(path, on != Some(true))
        }
        (FieldKind::EntityRef { .. } | FieldKind::EntityRefList { .. }, _) => {
            form.apply_selection(path, selection).map(|_| ())
        }
        _ => Ok(()),
    }
}

fn next_unit(form: &mut CommandForm, path: &str) -> Edit {
    let Some((spec, value)) = form.spec().field_at(path).zip(form.value_at(path)) else { return Ok(()) };
    let (FieldKind::Quantity { allowed_units, .. }, FieldValue::Decimal { unit, .. }) = active_kind(spec, value) else {
        return Ok(());
    };
    let at = allowed_units.iter().position(|u| u == unit).map_or(0, |i| (i + 1) % allowed_units.len());
    match allowed_units.get(at).cloned() {
        Some(unit) => form.set_unit(path, unit),
        None => Ok(()),
    }
}
fn active_kind<'a>(spec: &'a FormFieldSpec, value: &'a FieldValue) -> (&'a FieldKind, &'a FieldValue) {
    let (spec, value) = active(spec, value);
    (&spec.kind, value)
}

fn next_variant(form: &mut CommandForm, path: &str) -> Edit {
    let Some((spec, value)) = form.spec().field_at(path).zip(form.value_at(path)) else { return Ok(()) };
    let (FieldKind::Union { variants, .. }, FieldValue::Union { active, .. }) = (&spec.kind, value) else {
        return Ok(());
    };
    let next = (active + 1) % variants.len().max(1);
    form.set_union_variant(path, next)
}
