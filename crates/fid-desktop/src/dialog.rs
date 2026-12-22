//! The command palette and the argument forms, shown over the window (`VIZ.SHELL.PALETTE`).
//! Every command of the registry can be run from here; the bus decides what it allows.
use crate::input::{Key, Mods};
use crate::DesktopError;
use fid_canon::CValue;
use fid_registry::{pred::Value, Catalogue};
use fid_shell::{
    palette::{PreconditionEvaluator, PreconditionFailure},
    prefill_command_form, CommandForm, CommandPalette, ContextGeneration, DockArea, FieldKind, FieldValue,
    FormFieldSpec, FormPreconditionEvaluator, FormSubmitOutcome, MessageId, PaletteCommandDef, PaletteExecution,
    PaletteIndex, PaletteScope, PanelDecl, PanelId, QuantityCatalog, RecencyList, ShellBus, StaticSelectionSource,
    UiStyleToken, UiText,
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

/// What a dialog asks the session to do.
#[derive(Debug)]
pub(crate) enum Step {
    /// The dialog changed, or nothing happened.
    Stay,
    Close,
    /// The palette closed for a form.
    Form,
    /// The form is wrong or was refused, and says why.
    Refused,
    /// The bus answered; the dialog is done.
    Done(Box<Envelope>),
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
}

use crate::session::lock;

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

    pub fn open_palette(&mut self, text: &dyn UiText) {
        let evaluator = Gate { inner: self.evaluator.with_context(&self.context), read_only: self.read_only };
        lock(&self.palette).open(ContextGeneration::new(self.generation), &evaluator, text);
    }

    /// Opens the form of a command, with some arguments filled in. An error is a command that is
    /// not in the registry, or one whose parameters no form can hold.
    pub fn open_form(&mut self, command: &CommandId, args: &BTreeMap<String, CValue>) -> Result<(), DesktopError> {
        let palette = lock(&self.palette);
        let def = palette
            .index()
            .get(command)
            .ok_or_else(|| DesktopError::Shell(format!("{command} is not a command of this version")))?;
        let mut form = CommandForm::from_command_def(def, self.quantities.clone())
            .map_err(|e| DesktopError::Shell(e.to_string()))?;
        // What the window knows: its viewport, and the selected elements for a list of entities.
        let mut known = args.clone();
        known.entry("viewport".into()).or_insert_with(|| CValue::Str(crate::session::VIEWPORT.into()));
        let picked: Vec<CValue> =
            fid_shell::SelectionSource::current(&self.selection).into_iter().map(|e| CValue::Str(e.id)).collect();
        if !picked.is_empty() {
            known.entry("entities".into()).or_insert(CValue::Arr(picked));
        }
        prefill_command_form(&mut form, &known);
        drop(palette);
        *lock(&self.form) = Some(form);
        Ok(())
    }

    /// The name of a command in words, or its ID.
    pub fn title(&self, command: &CommandId, text: &dyn UiText) -> String {
        let _ = text;
        let palette = lock(&self.palette);
        palette.index().get(command).map_or_else(|| command.to_string(), |def| def.fallback_title.clone())
    }

    /// Shows in the form why the bus refused it.
    pub fn refused(&self, reply: &Envelope, text: &dyn UiText) {
        if let Some(form) = lock(&self.form).as_mut() {
            form.apply_bus_envelope(reply, text);
        }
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

    /// Runs a command of the palette, or opens its form when it takes arguments.
    pub fn run(&mut self, command: &CommandId, bus: &mut ShellBus) -> Result<Step, DesktopError> {
        let done = lock(&self.palette).execute_command(command, bus).map_err(|e| DesktopError::Shell(e.to_string()))?;
        match done {
            PaletteExecution::Submitted(reply) => Ok(Step::Done(Box::new(reply))),
            // The palette shows why a command is disabled.
            PaletteExecution::Disabled { .. } => Ok(Step::Stay),
            PaletteExecution::NeedsForm { command, .. } => {
                self.open_form(&command, &BTreeMap::new())?;
                Ok(Step::Form)
            }
        }
    }

    // ------------------------------------------------------------------ the form

    pub fn submit(&mut self, bus: &mut ShellBus, text: &dyn UiText) -> Result<Step, DesktopError> {
        let evaluator = Gate { inner: self.evaluator.with_context(&self.context), read_only: self.read_only };
        let mut form = lock(&self.form);
        let Some(form) = form.as_mut() else { return Ok(Step::Close) };
        let mut palette = lock(&self.palette);
        let sent = form.submit_via_palette(&mut palette, bus, text, Some(&self.selection), Some(&evaluator));
        Ok(match sent.map_err(|e| DesktopError::Shell(e.to_string()))? {
            FormSubmitOutcome::Submitted(reply) => Step::Done(Box::new(reply)),
            // The form shows what is wrong with it and stays open.
            _ => Step::Refused,
        })
    }

    /// Checks an edited form without showing what is still missing, so that its Run button can be
    /// pressed as soon as the arguments are complete.
    pub fn check(&self, text: &dyn UiText) {
        let evaluator = Gate { inner: self.evaluator.with_context(&self.context), read_only: self.read_only };
        let mut form = lock(&self.form);
        let Some(now) = form.as_mut() else { return };
        let mut tried = now.clone();
        if tried.validate(text, Some(&self.selection), Some(&evaluator)).is_ok() {
            *now = tried;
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
        let within = format!("{}/", form.command());
        let (what, path) = match part.split_once(&within) {
            Some((what, path)) => (what.trim_end_matches('/'), path),
            None => return Ok(Step::Stay),
        };
        // An edit that does not fit the field leaves it as it was.
        let _ = match what {
            "" => toggle(form, path, &self.selection),
            "unit" => next_unit(form, path),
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
        let mut form = lock(&self.form);
        let Some(form) = form.as_mut() else { return Ok(Step::Close) };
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

/// What a press on a field does: switch it, choose the next option, or take the selection.
fn toggle(form: &mut CommandForm, path: &str, selection: &StaticSelectionSource) -> Edit {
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
        (FieldKind::Enum { options, .. }, FieldValue::Enum(at)) => {
            let next = at.map_or(0, |i| (i + 1) % options.len().max(1));
            form.set_enum_index(path, next)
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
