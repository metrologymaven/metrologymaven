//! One operator step as fields a person fills in (spec node `VIZ.KIOSK.STEPS.FORM`).
//!
//! The form keeps what was typed, character by character: a number is handed on as that text with
//! the declared unit and never becomes a binary number (REQ-001). Bounds and units are shown as the
//! program's author wrote them, and there is no choice of unit (REQ-002). A refused answer leaves
//! everything typed in place (REQ-004). Every text of the program is untrusted: a host shows it as
//! plain text.

use fid_canon::CValue;
use fid_program::{validate, FieldError, OperatorDescriptor, ResponseType};
use std::collections::BTreeMap;

/// Longest text in one field, in characters. A step that allows more takes it by another way than
/// a kiosk's keyboard.
pub const MAX_ENTRY_CHARS: usize = 4096;
/// Most keys of a number.
pub const MAX_KEYS: usize = fid_program::oper::MAX_DECIMAL_TEXT;

/// How a field is filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Widget {
    /// One button.
    Acknowledge,
    /// Two buttons.
    YesNo,
    /// The keypad; `point` when a decimal mark is allowed.
    Keypad { point: bool },
    /// Free text.
    Text,
    /// One button per authored choice.
    Choices(Vec<String>),
    /// A pick in the 3D view; the host sets the picked element's reference.
    Pick,
}

/// One field on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormField {
    pub name: String,
    /// The label, or the name if there is none. Untrusted.
    pub label: String,
    pub widget: Widget,
    /// The declared unit symbol.
    pub unit: Option<String>,
    /// Bounds as authored.
    pub min: Option<String>,
    pub max: Option<String>,
    /// What was entered: the text of a number, a choice or a text; `true` or `false`.
    pub entered: Option<String>,
    /// The code of what is wrong with it, from the last try.
    pub error: Option<&'static str>,
}

/// The form of one step.
#[derive(Debug, Clone)]
pub struct Form {
    descriptor: OperatorDescriptor,
    pub fields: Vec<FormField>,
}

impl Form {
    /// The empty form of `descriptor`.
    pub fn new(descriptor: &OperatorDescriptor) -> Form {
        let field = |f: &fid_program::Field| FormField {
            name: f.name.clone(),
            label: f.label.as_ref().map_or_else(|| f.name.clone(), |l| l.as_str().to_owned()),
            widget: match f.response {
                ResponseType::Ack => Widget::Acknowledge,
                ResponseType::Bool => Widget::YesNo,
                ResponseType::Integer => Widget::Keypad { point: false },
                ResponseType::Decimal | ResponseType::Quantity => Widget::Keypad { point: true },
                ResponseType::Text => Widget::Text,
                ResponseType::Choice => Widget::Choices(f.rules.choices.clone()),
                ResponseType::Element => Widget::Pick,
            },
            unit: f.quantity.as_ref().map(|(_, unit)| unit.clone()),
            min: f.rules.min.as_ref().map(|d| d.authored().to_owned()),
            max: f.rules.max.as_ref().map(|d| d.authored().to_owned()),
            entered: None,
            error: None,
        };
        Form { descriptor: descriptor.clone(), fields: descriptor.fields.iter().map(field).collect() }
    }

    /// What the operator is asked. Untrusted.
    pub fn prompt(&self) -> &str {
        self.descriptor.prompt.as_str()
    }

    /// What can hurt the operator or the machine at this step, to be shown apart from the prompt and before
    /// it. Untrusted.
    pub fn warning(&self) -> Option<&str> {
        self.descriptor.warning.as_ref().map(|w| w.as_str())
    }

    fn field(&mut self, name: &str) -> Option<&mut FormField> {
        self.fields.iter_mut().find(|f| f.name == name)
    }

    /// A key of the on-screen keypad: a digit, `.`, `-`, or backspace (`\u{8}`). `false` if the
    /// field takes no such key; a minus sign goes in front only, and there is one point at most.
    pub fn key(&mut self, name: &str, key: char) -> bool {
        let Some(f) = self.field(name) else { return false };
        let Widget::Keypad { point } = f.widget else { return false };
        let entered = f.entered.get_or_insert_with(String::new);
        let fits = match key {
            '\u{8}' => return entered.pop().is_some(),
            '0'..='9' => entered.len() < MAX_KEYS,
            '.' => point && entered.len() < MAX_KEYS && !entered.contains('.'),
            '-' => entered.is_empty(),
            _ => false,
        };
        if fits {
            entered.push(key);
        }
        fits
    }

    /// Sets a field at once: a scanned or typed text, a touched choice, `true` or `false`, a picked
    /// element, or `None` to empty it. `false` if there is no such field or the text is too long.
    pub fn enter(&mut self, name: &str, text: Option<&str>) -> bool {
        if text.is_some_and(|t| t.chars().count() > MAX_ENTRY_CHARS) {
            return false;
        }
        let Some(f) = self.field(name) else { return false };
        f.entered = text.map(str::to_owned);
        true
    }

    /// The answer as typed: the parameters' `answer` of `program.answer_step@1`.
    fn document(&self) -> CValue {
        let text = |t: &str| CValue::Str(t.to_owned());
        let value = |f: &FormField| {
            let t = f.entered.as_deref()?;
            // Every key taken back is no number, so the field is missing rather than mistyped.
            if t.is_empty() && matches!(f.widget, Widget::Keypad { .. }) {
                return None;
            }
            Some(match (&f.widget, &f.unit) {
                (Widget::Acknowledge | Widget::YesNo, _) if t == "true" || t == "false" => CValue::Bool(t == "true"),
                (Widget::Keypad { .. }, Some(unit)) => {
                    let pair = [("unit", text(unit)), ("value", text(t))];
                    CValue::Obj(pair.map(|(k, v)| (k.to_owned(), v)).into())
                }
                _ => text(t),
            })
        };
        let given = self.fields.iter().filter_map(|f| Some((f.name.clone(), value(f)?)));
        CValue::Obj(given.collect::<BTreeMap<_, _>>())
    }

    /// The answer to send, if the descriptor accepts it; otherwise every wrong field is marked and
    /// what was typed stays. The command judges it again.
    pub fn submit(&mut self) -> Option<CValue> {
        let answer = self.document();
        let errors = validate(&self.descriptor, &answer).err().unwrap_or_default();
        self.show(&errors);
        errors.is_empty().then_some(answer)
    }

    /// Marks the fields with `errors`, and only those.
    pub fn show(&mut self, errors: &[FieldError]) {
        for f in &mut self.fields {
            f.error = errors.iter().find(|e| e.field.as_deref() == Some(&f.name)).map(FieldError::code);
        }
    }
}
