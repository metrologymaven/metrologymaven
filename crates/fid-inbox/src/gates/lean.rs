//! Toolkit-neutral, keyboard-operable count and reason dialogs. Neither step is a command.
use super::plan::{GateStep, GateUi, StepOutcome};
use crate::{actions::reject::valid_reason, panel::plain};
use fid_shell::{PanelUi, ShellBus, UiStyleToken as Style};
use fid_types::{PrincipalKind, SideEffect};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Replace(String),
    Confirm,
    Enter,
    Escape,
    WindowClosed,
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    ConfirmCount { n: usize },
    Reason,
    Reject,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    purpose: Purpose,
    classes: BTreeSet<SideEffect>,
    value: String,
}
impl Dialog {
    pub fn purpose(&self) -> &Purpose {
        &self.purpose
    }
    pub fn classes(&self) -> &BTreeSet<SideEffect> {
        &self.classes
    }
    pub fn value(&self) -> &str {
        &self.value
    }
    pub fn can_confirm(&self) -> bool {
        match self.purpose {
            Purpose::ConfirmCount { n } => {
                !self.value.is_empty()
                    && self.value.bytes().all(|b| b.is_ascii_digit())
                    && self.value.parse::<usize>() == Ok(n)
            }
            Purpose::Reason | Purpose::Reject => valid_reason(&self.value),
        }
    }
    fn handle(&mut self, input: Input) -> Option<StepOutcome> {
        match input {
            Input::Replace(value) => {
                // Never truncate a longer invalid number into a passing count.
                self.value = match self.purpose {
                    Purpose::ConfirmCount { .. } if value.len() > 32 => String::new(),
                    Purpose::ConfirmCount { .. } => value,
                    Purpose::Reason | Purpose::Reject => value.chars().take(2000).collect(),
                };
                None
            }
            Input::Confirm | Input::Enter if self.can_confirm() => Some(match self.purpose {
                Purpose::ConfirmCount { .. } => StepOutcome::passed(),
                Purpose::Reason | Purpose::Reject => StepOutcome::passed_with_reason(self.value.clone()),
            }),
            Input::Confirm | Input::Enter => None,
            Input::Cancel | Input::WindowClosed | Input::Escape => Some(StepOutcome::Cancelled),
        }
    }
    pub fn render(&self, ui: &mut PanelUi) {
        let prompt = match self.purpose {
            Purpose::ConfirmCount { n } => format!(
                "Type {n} to confirm · {}",
                self.classes.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ")
            ),
            Purpose::Reason => "Reason for applying".to_owned(),
            Purpose::Reject => "Reason for rejection".to_owned(),
        };
        ui.ax_group("gate", plain("Review"), "modal", |ui| {
            ui.ax_text_field("input", plain(prompt), self.value(), false, false, None);
            if self.can_confirm() {
                ui.button("confirm", plain("Confirm"), None, "enabled");
            } else {
                ui.text("confirm", plain("Confirm (disabled)"), Style::TextMuted, Style::SurfaceRaised);
            }
            ui.button("cancel", plain("Cancel"), None, "escape");
        });
    }
}

/// The active shell's modal event pump. Closing the window, loss of the host, or any
/// dismissal other than explicit confirmation cancels the current gate.
pub trait DialogHost {
    fn next_input(&mut self, dialog: &Dialog) -> Option<Input>;
    fn dismiss(&mut self) {}
    /// Separate, authenticated second-person ceremony supplied by a regulated host.
    fn second_person(&mut self) -> StepOutcome {
        StepOutcome::Failed { reason: "second-person ceremony unavailable".to_owned() }
    }
}

/// Modal bridge to the shell. The host event loop receives the current dialog and
/// can render it via Dialog::render and forward keyboard, text, or close events.
pub struct DockDialogs<'a, F> {
    host: &'a mut fid_shell::DockHost,
    next: F,
    active: bool,
}
impl<'a, F> DockDialogs<'a, F> {
    pub fn new(host: &'a mut fid_shell::DockHost, next: F) -> Self {
        Self { host, next, active: false }
    }
}
impl<F: FnMut(&Dialog) -> Option<Input>> DialogHost for DockDialogs<'_, F> {
    fn next_input(&mut self, dialog: &Dialog) -> Option<Input> {
        if !self.active {
            if self.host.active_dialog().is_some() {
                return None;
            }
            let id = match dialog.purpose {
                Purpose::ConfirmCount { .. } => "inbox.confirm_count",
                Purpose::Reason => "inbox.reason",
                Purpose::Reject => "inbox.reject",
            };
            let title = fid_shell::MessageId::parse(id).ok()?;
            self.host.open_dialog(fid_shell::DialogSpec { id: id.into(), title, modal: true });
            self.active = true;
        }
        (self.next)(dialog)
    }
    fn dismiss(&mut self) {
        if self.active {
            self.host.close_dialog();
            self.active = false;
        }
    }
}

pub struct LeanUi<'a> {
    host: &'a mut dyn DialogHost,
    classes: &'a BTreeSet<SideEffect>,
}
impl<'a> LeanUi<'a> {
    /// Derive the principal from the interactive shell's authenticated port. Dialog
    /// state and the outcome never appear on a bus, CLI or MCP surface.
    pub fn open(bus: &ShellBus, host: &'a mut dyn DialogHost, classes: &'a BTreeSet<SideEffect>) -> Option<Self> {
        (bus.principal_kind() == PrincipalKind::Human).then_some(Self { host, classes })
    }
    pub fn reject_reason(&mut self) -> StepOutcome {
        self.run(Purpose::Reject)
    }
    fn run(&mut self, purpose: Purpose) -> StepOutcome {
        let mut dialog = Dialog { purpose, classes: self.classes.clone(), value: String::new() };
        while let Some(event) = self.host.next_input(&dialog) {
            if let Some(result) = dialog.handle(event) {
                self.host.dismiss();
                return result;
            }
        }
        self.host.dismiss();
        StepOutcome::Cancelled
    }
}
impl GateUi for LeanUi<'_> {
    fn run_step(&mut self, step: &GateStep) -> StepOutcome {
        match *step {
            GateStep::ConfirmCount { n } => self.run(Purpose::ConfirmCount { n }),
            GateStep::Reason => self.run(Purpose::Reason),
            GateStep::SecondPerson => match self.host.second_person() {
                StepOutcome::Passed { .. } => StepOutcome::passed(),
                outcome => outcome,
            },
            GateStep::Signature { .. } => StepOutcome::Failed { reason: "signature ceremony unavailable".into() },
        }
    }
}
