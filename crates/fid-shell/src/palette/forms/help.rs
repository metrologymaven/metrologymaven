//! What an application knows about the parameters of a command beyond their schema: the elements that
//! one can take, by name, and what is used without an entry (REQ-VIZ.SHELL.PALETTE.FORMS-007, -008).
use super::{
    lookup_value, unwrap_nullable_and_union, unwrap_nullable_spec, CommandForm, FieldKind, FieldValue, FormError,
    FormFieldSpec,
};
use std::collections::{BTreeMap, BTreeSet};

/// One value that a parameter can take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormChoice {
    /// What is submitted.
    pub value: String,
    /// What is shown.
    pub label: String,
}

/// By the path of a parameter.
#[derive(Debug, Clone, Default)]
pub struct FormHelp {
    /// The values to choose from, in place of typing one.
    pub choices: BTreeMap<String, Vec<FormChoice>>,
    /// What is used without an entry, as text.
    pub defaults: BTreeMap<String, String>,
    /// What is said below a parameter in place of its description, by its path.
    pub hints: BTreeMap<String, String>,
    /// The parameters that come first, in this order.
    pub order: Vec<String>,
    /// What the application has filled in and a person need not see.
    pub given: BTreeSet<String>,
    /// Why the result may not be what is meant although the form can run: said in place of "Ready to run".
    pub caution: Option<String>,
}

/// How a form is shown.
#[derive(Debug, Clone, Default)]
pub(super) struct Shown {
    pub help: FormHelp,
    /// The parameters behind the control for more settings.
    pub folded: BTreeSet<String>,
    pub more: bool,
    /// The parameter whose values are listed now.
    pub choosing: Option<String>,
}

impl CommandForm {
    /// Takes what the application knows. The optional parameters without an entry go behind the control
    /// for more settings, unless nothing but a name is required: then the command needs some of them.
    pub fn set_help(&mut self, help: FormHelp) {
        let fields = self.spec.top_level_fields();
        let named = |name: &str| matches!(name, "name" | "id" | "title" | "label");
        let folds = fields.iter().any(|f| f.required && !named(&f.name));
        let folded = fields.iter().filter(|f| {
            help.given.contains(&f.name) || (folds && !f.required && !self.explicitly_set.contains(&f.name))
        });
        self.shown.folded = folded.map(|f| f.name.clone()).collect();
        self.shown.help = help;
    }

    /// Says something else below a parameter, or its description again.
    pub fn set_hint(&mut self, path: &str, hint: Option<String>) {
        match hint {
            Some(hint) => self.shown.help.hints.insert(path.into(), hint),
            None => self.shown.help.hints.remove(path),
        };
    }

    /// Says a reservation about a form that can run, or takes it back.
    pub fn set_caution(&mut self, caution: Option<String>) {
        self.shown.help.caution = caution;
    }

    /// Shows or hides the parameters that are not needed. One that has an entry by now, or that is wrong,
    /// stays in view: what is submitted is seen.
    pub fn show_more(&mut self, open: bool) {
        self.shown.more = open;
        if open {
            return;
        }
        let wrong: BTreeSet<&str> = self.field_errors.keys().filter_map(|path| path.split('/').next()).collect();
        let entered = |name: &str| {
            let within = |path: &String| path.split('/').next() == Some(name);
            self.explicitly_set.iter().any(|path| within(path) && !self.is_blank(path))
        };
        let (given, folded) = (&self.shown.help.given, &self.shown.folded);
        let stays = |name: &&String| given.contains(*name) || !(wrong.contains(name.as_str()) || entered(name));
        self.shown.folded = folded.iter().filter(stays).cloned().collect();
    }
    /// Whether all parameters are shown. What is wrong with one of them is never hidden.
    pub fn shows_more(&self) -> bool {
        let top = |path: &String| path.split('/').next().is_some_and(|name| self.shown.folded.contains(name));
        self.shown.more || self.field_errors.keys().any(top)
    }
    /// Whether nothing is entered at a path.
    fn is_blank(&self, path: &str) -> bool {
        match lookup_value(&self.values, path).map(unwrap_nullable_and_union) {
            Some(FieldValue::Decimal { text, .. }) => text.is_empty(),
            Some(
                FieldValue::Number(t)
                | FieldValue::Integer(t)
                | FieldValue::Text(t)
                | FieldValue::FileHandle(t)
                | FieldValue::JsonText(t),
            ) => t.is_empty(),
            Some(FieldValue::Bool(None) | FieldValue::Enum(None) | FieldValue::EntityRef { id: None, .. }) | None => {
                true
            }
            Some(FieldValue::EntityRefList(all)) => all.is_empty(),
            Some(FieldValue::Array(all)) => all.is_empty(),
            Some(_) => false,
        }
    }

    /// The first parameter on show that is wrong, or that needs an entry and has none.
    pub fn first_open(&self) -> Option<&str> {
        let fields = self.spec.top_level_fields();
        let shown = || fields.iter().filter(|f| !self.shown.folded.contains(&f.name) && !f.read_only);
        let wrong = |f: &&FormFieldSpec| self.field_errors.keys().any(|p| p.split('/').next() == Some(f.name.as_str()));
        let open = |f: &&FormFieldSpec| f.required && self.is_blank(&f.name);
        shown().find(wrong).or_else(|| shown().find(open)).map(|f| f.name.as_str())
    }
    /// Whether something was entered for a parameter, by a person or beforehand.
    pub fn is_entered(&self, path: &str) -> bool {
        self.explicitly_set.contains(path) && !self.is_blank(path)
    }

    /// Says a refusal of the bus in words of the application, at the field that has to change. Returns whether
    /// there was one.
    pub fn explain_refusal(&mut self, path: &str, words: &str) -> bool {
        let is_one = |e: &super::FormValidationError| matches!(e.kind, super::FormValidationKind::BusRejected { .. });
        let Some(at) = self.form_errors.iter().rposition(is_one) else { return false };
        let mut error = self.form_errors.remove(at);
        words.clone_into(&mut error.message);
        if self.spec.field_at(path).is_some() {
            path.clone_into(&mut error.path);
            self.field_errors.insert(path.into(), error);
        } else {
            self.form_errors.push(error);
        }
        true
    }

    /// Leaves of the errors on show those that a later check of the same form has too.
    pub fn keep_errors_of(&mut self, later: &Self) {
        // A field does not go from under the hands of whoever corrects it.
        self.shown.more = self.shows_more();
        self.field_errors.retain(|path, _| later.field_errors.contains_key(path));
        for (path, error) in &mut self.field_errors {
            if let Some(now) = later.field_errors.get(path) {
                error.clone_from(now);
            }
        }
    }

    /// The values that a parameter can take, when it is chosen and not typed.
    pub fn choices(&self, path: &str) -> Vec<FormChoice> {
        if let Some(given) = self.shown.help.choices.get(path) {
            return given.clone();
        }
        let kind = self.spec.field_at(path).map(|f| &unwrap_nullable_spec(f).kind);
        let Some(FieldKind::Enum { labels, .. }) = kind else { return Vec::new() };
        labels.iter().map(|l| FormChoice { value: l.clone(), label: l.clone() }).collect()
    }
    /// Which of them is chosen.
    pub fn chosen(&self, path: &str) -> Option<usize> {
        let mut value = lookup_value(&self.values, path)?;
        while let FieldValue::Nullable { inner, explicit_null: false } = value {
            value = inner;
        }
        let id = match value {
            FieldValue::Enum(at) => return *at,
            FieldValue::Text(t) | FieldValue::FileHandle(t) => t.as_str(),
            FieldValue::EntityRef { id, .. } => id.as_deref()?,
            _ => return None,
        };
        self.shown.help.choices.get(path)?.iter().position(|c| c.value == id)
    }
    /// Chooses one, and closes the list.
    pub fn choose(&mut self, path: &str, at: usize) -> Result<(), FormError> {
        self.shown.choosing = None;
        let given = self.shown.help.choices.get(path).map(|all| all.get(at).map(|c| c.value.clone()));
        match given {
            Some(Some(value)) => self.set_text(path, value),
            Some(None) => Ok(()),
            None => self.set_enum_index(path, at),
        }
    }
    /// Whether a parameter can be without a choice, and has one now.
    pub fn can_clear(&self, path: &str) -> bool {
        self.spec.field_at(path).is_some_and(|f| !f.required && !f.read_only) && self.chosen(path).is_some()
    }
    /// Takes a choice back, and closes the list.
    pub fn unchoose(&mut self, path: &str) -> Result<(), FormError> {
        self.shown.choosing = None;
        self.clear_optional(path)
    }
    /// The parameter whose values are listed now.
    pub fn choosing(&self) -> Option<&str> {
        self.shown.choosing.as_deref()
    }
    /// Lists the values of a parameter below it, or of none.
    pub fn list_choices(&mut self, path: Option<&str>) {
        self.shown.choosing = path.map(str::to_string);
    }
}
