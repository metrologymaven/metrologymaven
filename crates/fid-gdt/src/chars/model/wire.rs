//! The one description of each model type: struct, strict JSON reader, canonical writer and JSON
//! Schema 2020-12 come from the same macro call, so they cannot drift apart.

use super::ModelError;
use crate::chars::dprof::{CharId, SemVer};
use crate::drf::datum::RefId;
use fid_canon::CValue;
use fid_geo_frame::units::{AngleUnit, AuthoredQuantity, LengthUnit, Unit};
use std::collections::BTreeMap;

/// Longest text field, in characters.
pub const MAX_TEXT_CHARS: usize = 1024;
/// Longest note, in characters.
pub const MAX_NOTE_CHARS: usize = 16_384;
/// Most entries in one list.
pub const MAX_LIST: usize = 4096;

/// Named schemas (`$defs`) collected while a schema is built.
pub type Defs = BTreeMap<String, CValue>;
pub(super) type Map = BTreeMap<String, CValue>;

/// A value with one strict JSON form.
pub trait Wire: Sized {
    /// The JSON form.
    fn to_value(&self) -> CValue;
    /// Reads the JSON form; unknown or missing members are refused.
    fn from_value(v: &CValue) -> Result<Self, ModelError>;
    /// The JSON Schema of the form; named types go to `defs` and are referenced.
    fn schema(defs: &mut Defs) -> CValue;
}

/// A member of a record: a value, or an optional one or a list, which are left out when empty.
pub trait Field: Sized {
    /// Writes the member, if there is something to write.
    fn put(&self, key: &str, out: &mut Map);
    /// Reads the member.
    fn take(key: &'static str, from: &Map) -> Result<Self, ModelError>;
    /// The member's schema and whether it is required.
    fn field_schema(defs: &mut Defs) -> (CValue, bool);
}

pub(super) fn invalid(at: &'static str, reason: &'static str) -> ModelError {
    ModelError::InvalidCharacteristic { at, reason }
}

pub(super) fn s(t: &str) -> CValue {
    CValue::Str(t.to_owned())
}

pub(super) fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub(super) fn as_map<'a>(v: &'a CValue, at: &'static str) -> Result<&'a Map, ModelError> {
    match v {
        CValue::Obj(m) => Ok(m),
        _ => Err(invalid(at, "not_an_object")),
    }
}

pub(super) fn as_text<'a>(v: &'a CValue, at: &'static str) -> Result<&'a str, ModelError> {
    match v {
        CValue::Str(t) => Ok(t),
        _ => Err(invalid(at, "not_text")),
    }
}

pub(super) fn reference(name: &str) -> CValue {
    obj([("$ref", s(&format!("#/$defs/{name}")))])
}

/// Adds the schema of a named type once and returns a reference to it.
pub(super) fn define(defs: &mut Defs, name: &str, build: impl FnOnce(&mut Defs) -> CValue) -> CValue {
    if !defs.contains_key(name) {
        // Holds the place, so a type that contains itself ends here.
        defs.insert(name.to_owned(), CValue::Null);
        let schema = build(defs);
        defs.insert(name.to_owned(), schema);
    }
    reference(name)
}

pub(super) fn object_schema(props: Map, required: Vec<CValue>) -> CValue {
    let mut m: Map = [
        ("type".to_owned(), s("object")),
        ("additionalProperties".to_owned(), CValue::Bool(false)),
        ("properties".to_owned(), CValue::Obj(props)),
    ]
    .into();
    if !required.is_empty() {
        m.insert("required".to_owned(), CValue::Arr(required));
    }
    CValue::Obj(m)
}

impl<T: Wire> Field for T {
    fn put(&self, key: &str, out: &mut Map) {
        out.insert(key.to_owned(), self.to_value());
    }
    fn take(key: &'static str, from: &Map) -> Result<Self, ModelError> {
        T::from_value(from.get(key).ok_or_else(|| invalid(key, "missing"))?)
    }
    fn field_schema(defs: &mut Defs) -> (CValue, bool) {
        (T::schema(defs), true)
    }
}

impl<T: Wire> Field for Option<T> {
    fn put(&self, key: &str, out: &mut Map) {
        if let Some(v) = self {
            out.insert(key.to_owned(), v.to_value());
        }
    }
    fn take(key: &'static str, from: &Map) -> Result<Self, ModelError> {
        from.get(key).map(T::from_value).transpose()
    }
    fn field_schema(defs: &mut Defs) -> (CValue, bool) {
        (T::schema(defs), false)
    }
}

impl<T: Wire> Field for Vec<T> {
    fn put(&self, key: &str, out: &mut Map) {
        if !self.is_empty() {
            out.insert(key.to_owned(), CValue::Arr(self.iter().map(Wire::to_value).collect()));
        }
    }
    fn take(key: &'static str, from: &Map) -> Result<Self, ModelError> {
        match from.get(key) {
            None => Ok(Vec::new()),
            Some(CValue::Arr(items)) if items.is_empty() => Err(invalid(key, "empty_list")),
            Some(CValue::Arr(items)) if items.len() > MAX_LIST => Err(invalid(key, "list_too_long")),
            Some(CValue::Arr(items)) => items.iter().map(T::from_value).collect(),
            Some(_) => Err(invalid(key, "not_a_list")),
        }
    }
    fn field_schema(defs: &mut Defs) -> (CValue, bool) {
        let schema = obj([
            ("type", s("array")),
            ("items", T::schema(defs)),
            ("minItems", CValue::Num(1.0)),
            ("maxItems", CValue::Num(MAX_LIST as f64)),
        ]);
        (schema, false)
    }
}

impl Wire for bool {
    fn to_value(&self) -> CValue {
        CValue::Bool(*self)
    }
    fn from_value(v: &CValue) -> Result<Self, ModelError> {
        match v {
            CValue::Bool(b) => Ok(*b),
            _ => Err(invalid("flag", "not_a_boolean")),
        }
    }
    fn schema(_: &mut Defs) -> CValue {
        obj([("type", s("boolean"))])
    }
}

fn text_schema(max: usize) -> CValue {
    obj([("type", s("string")), ("minLength", CValue::Num(1.0)), ("maxLength", CValue::Num(max as f64))])
}

macro_rules! text_type {
    ($(#[$m:meta])* $name:ident, $max:expr, $field:literal, $bad:expr, $ok:expr) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Checks the text: `field_too_long` above the limit, else refused if it does not fit.
            pub fn parse(text: &str) -> Result<$name, ModelError> {
                if text.chars().count() > $max {
                    return Err(ModelError::FieldTooLong { field: $field });
                }
                let ok: fn(&str) -> bool = $ok;
                if text.is_empty() || !ok(text) {
                    return Err($bad);
                }
                Ok($name(text.to_owned()))
            }

            /// The text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Wire for $name {
            fn to_value(&self) -> CValue {
                s(&self.0)
            }
            fn from_value(v: &CValue) -> Result<Self, ModelError> {
                $name::parse(as_text(v, $field)?)
            }
            fn schema(_: &mut Defs) -> CValue {
                text_schema($max)
            }
        }
    };
}

text_type!(
    /// Free text of 1 to [`MAX_TEXT_CHARS`] characters without control characters.
    Text, MAX_TEXT_CHARS, "text", invalid("text", "bad_text"), |t| !t.chars().any(char::is_control)
);
text_type!(
    /// Text of 1 to [`MAX_NOTE_CHARS`] characters that may have line breaks and tabs.
    Note,
    MAX_NOTE_CHARS,
    "note",
    invalid("note", "bad_text"),
    |t| !t.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
);
text_type!(
    /// A datum label as a tolerance frame cites it: 1 to 64 characters without spaces or control
    /// characters (QIF stores it as `xs:NMTOKEN`). Which labels a standard allows is not checked.
    DatumRefLabel,
    64,
    "datum_label",
    ModelError::InvalidFcf { reason: "datum_label" },
    |t| !t.chars().any(|c| c.is_whitespace() || c.is_control())
);
text_type!(
    /// The kind of an extension characteristic: 1 to 64 characters without control characters.
    ExtKind, 64, "extension_kind", invalid("extension_kind", "bad_text"), |t| !t.chars().any(char::is_control)
);
text_type!(
    /// A plain decimal number as authored, for example `-0.5`. It is never converted here.
    Decimal, 64, "decimal", invalid("decimal", "bad_number"), |t| {
        let digits = t.strip_prefix(['-', '+']).unwrap_or(t);
        let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
        !(whole.is_empty() && part.is_empty()) && whole.bytes().chain(part.bytes()).all(|b| b.is_ascii_digit())
    }
);

macro_rules! id_type {
    ($name:ident, $at:literal) => {
        impl Wire for $name {
            fn to_value(&self) -> CValue {
                s(self.as_str())
            }
            fn from_value(v: &CValue) -> Result<Self, ModelError> {
                $name::parse(as_text(v, $at)?).ok_or_else(|| invalid($at, "bad_id"))
            }
            fn schema(_: &mut Defs) -> CValue {
                obj([("type", s("string")), ("pattern", s("^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$"))])
            }
        }
    };
}
id_type!(RefId, "reference");
id_type!(CharId, "id");

impl Wire for SemVer {
    fn to_value(&self) -> CValue {
        s(&self.to_string())
    }
    fn from_value(v: &CValue) -> Result<Self, ModelError> {
        SemVer::parse(as_text(v, "schema_version")?).ok_or_else(|| invalid("schema_version", "bad_version"))
    }
    fn schema(_: &mut Defs) -> CValue {
        let part = "(0|[1-9][0-9]{0,8})";
        obj([("type", s("string")), ("pattern", s(&format!("^{part}\\.{part}\\.{part}$")))])
    }
}

fn quantity_to_value(q: &AuthoredQuantity) -> CValue {
    obj([("text", s(q.text())), ("unit", s(q.unit().symbol()))])
}

fn quantity_from_value(v: &CValue) -> Result<AuthoredQuantity, ModelError> {
    let m = as_map(v, "quantity")?;
    let (Some(text), Some(unit), 2) = (m.get("text"), m.get("unit"), m.len()) else {
        return Err(invalid("quantity", "needs_text_and_unit"));
    };
    let unit = Unit::from_symbol(as_text(unit, "unit")?).ok_or_else(|| invalid("unit", "unknown_unit"))?;
    AuthoredQuantity::parse(as_text(text, "quantity")?, unit).map_err(|_| invalid("quantity", "bad_number"))
}

fn quantity_schema(units: Vec<CValue>) -> CValue {
    let props =
        [("text".to_owned(), text_schema(MAX_TEXT_CHARS)), ("unit".to_owned(), obj([("enum", CValue::Arr(units))]))];
    object_schema(props.into(), vec![s("text"), s("unit")])
}

macro_rules! quantity_type {
    ($(#[$m:meta])* $name:ident, $variant:ident, $units:expr, $reason:literal) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name(AuthoredQuantity);

        impl $name {
            /// Wraps a quantity of the right dimension.
            pub fn new(q: AuthoredQuantity) -> Result<$name, ModelError> {
                match q.unit() {
                    Unit::$variant(_) => Ok($name(q)),
                    _ => Err(invalid("unit", $reason)),
                }
            }

            /// The quantity, with its text and unit as authored.
            pub fn quantity(&self) -> &AuthoredQuantity {
                &self.0
            }
        }

        impl Wire for $name {
            fn to_value(&self) -> CValue {
                quantity_to_value(&self.0)
            }
            fn from_value(v: &CValue) -> Result<Self, ModelError> {
                $name::new(quantity_from_value(v)?)
            }
            fn schema(defs: &mut Defs) -> CValue {
                define(defs, stringify!($name), |_| {
                    quantity_schema($units.iter().map(|u| s(u.symbol())).collect())
                })
            }
        }
    };
}
quantity_type!(
    /// An authored length.
    Length, Length, LengthUnit::ALL, "not_a_length"
);
quantity_type!(
    /// An authored angle.
    Angle, Angle, AngleUnit::ALL, "not_an_angle"
);

/// Defines a record: every member is public data; readers refuse unknown members.
macro_rules! record {
    ($(#[$m:meta])* $name:ident { $($(#[$fm:meta])* $f:ident: $t:ty,)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name { $($(#[$fm])* pub $f: $t,)* }

        impl $crate::chars::model::Wire for $name {
            fn to_value(&self) -> fid_canon::CValue {
                let mut out = std::collections::BTreeMap::new();
                $($crate::chars::model::Field::put(&self.$f, stringify!($f), &mut out);)*
                fid_canon::CValue::Obj(out)
            }
            fn from_value(v: &fid_canon::CValue) -> Result<Self, $crate::chars::model::ModelError> {
                let m = $crate::chars::model::wire::as_map(v, stringify!($name))?;
                if m.keys().any(|k| ![$(stringify!($f)),*].contains(&k.as_str())) {
                    return Err($crate::chars::model::wire::invalid(stringify!($name), "unknown_member"));
                }
                Ok($name { $($f: $crate::chars::model::Field::take(stringify!($f), m)?,)* })
            }
            fn schema(defs: &mut $crate::chars::model::Defs) -> fid_canon::CValue {
                $crate::chars::model::wire::define(defs, stringify!($name), |defs| {
                    let mut props = std::collections::BTreeMap::new();
                    let mut required = Vec::new();
                    $(
                        let (schema, must) = <$t as $crate::chars::model::Field>::field_schema(defs);
                        props.insert(stringify!($f).to_owned(), schema);
                        if must {
                            required.push($crate::chars::model::wire::s(stringify!($f)));
                        }
                    )*
                    $crate::chars::model::wire::object_schema(props, required)
                })
            }
        }
    };
}

/// Defines a tagged choice, written as an object with the one member that names the case.
macro_rules! choice {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident($t:ty) = $key:literal,)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq)]
        pub enum $name { $($(#[$vm])* $v($t),)* }

        impl $crate::chars::model::Wire for $name {
            fn to_value(&self) -> fid_canon::CValue {
                match self {
                    $($name::$v(x) => $crate::chars::model::wire::obj([($key, $crate::chars::model::Wire::to_value(x))]),)*
                }
            }
            fn from_value(v: &fid_canon::CValue) -> Result<Self, $crate::chars::model::ModelError> {
                let m = $crate::chars::model::wire::as_map(v, stringify!($name))?;
                match m.iter().next() {
                    $(Some((k, x)) if k == $key && m.len() == 1 => {
                        <$t as $crate::chars::model::Wire>::from_value(x).map($name::$v)
                    })*
                    _ => Err($crate::chars::model::wire::invalid(stringify!($name), "unknown_case")),
                }
            }
            fn schema(defs: &mut $crate::chars::model::Defs) -> fid_canon::CValue {
                $crate::chars::model::wire::define(defs, stringify!($name), |defs| {
                    let cases = vec![$(
                        $crate::chars::model::wire::object_schema(
                            [($key.to_owned(), <$t as $crate::chars::model::Wire>::schema(defs))].into(),
                            vec![$crate::chars::model::wire::s($key)],
                        ),
                    )*];
                    $crate::chars::model::wire::obj([("oneOf", fid_canon::CValue::Arr(cases))])
                })
            }
        }
    };
}

/// Defines an enumeration with the values of one QIF 3.0 enumeration type.
macro_rules! qif_enum {
    ($(#[$m:meta])* $name:ident = $qif:literal { $($v:ident = $text:literal,)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum $name { $(#[doc = concat!("QIF value `", $text, "`.")] $v,)* }

        impl $name {
            /// The QIF 3.0 enumeration this mirrors.
            pub const QIF_TYPE: &'static str = $qif;
            /// Every value, in schema order.
            pub const ALL: &'static [$name] = &[$($name::$v),*];

            /// The QIF value.
            pub const fn as_str(self) -> &'static str {
                match self { $($name::$v => $text,)* }
            }
        }

        impl $crate::chars::model::Wire for $name {
            fn to_value(&self) -> fid_canon::CValue {
                $crate::chars::model::wire::s(self.as_str())
            }
            fn from_value(v: &fid_canon::CValue) -> Result<Self, $crate::chars::model::ModelError> {
                let t = $crate::chars::model::wire::as_text(v, stringify!($name))?;
                $name::ALL
                    .iter()
                    .copied()
                    .find(|e| e.as_str() == t)
                    .ok_or_else(|| $crate::chars::model::wire::invalid(stringify!($name), "unknown_value"))
            }
            fn schema(defs: &mut $crate::chars::model::Defs) -> fid_canon::CValue {
                $crate::chars::model::wire::define(defs, stringify!($name), |_| {
                    let all = $name::ALL.iter().map(|e| $crate::chars::model::wire::s(e.as_str())).collect();
                    $crate::chars::model::wire::obj([("enum", fid_canon::CValue::Arr(all))])
                })
            }
        }
    };
}
