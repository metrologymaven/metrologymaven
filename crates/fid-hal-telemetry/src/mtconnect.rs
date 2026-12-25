//! Clean-room MTConnect v2.x Devices & Streams XML pull decoder built atop `fid-xml`.
//!
//! Security and metrology invariants:
//! - Runs strictly inside [`fid_xml::XmlReader`] + [`fid_io_reg::Budget`]: DOCTYPE, entity
//!   declarations, custom entity references, and XInclude fail closed with
//!   `xml_forbidden_construct` before resolution (zero XXE / billion-laughs surface).
//! - Every XML text node and attribute string taken from the wire is stored as
//!   [`UntrustedText`] (`CONSTITUTION C6`).
//! - `"UNAVAILABLE"` is preserved explicitly as [`SampleReading::Unavailable`] and is NEVER
//!   silently coerced to `0.0`.
//! - Standard MTConnect physical units normalize via exact decimal divisors (`/ 1000.0`,
//!   `/ 1_000_000.0`) into validated [`fid_hal_idl::units::Quantity`] or explicit
//!   [`DerivedSiUnit`]; samples lacking declared unit metadata remain [`SampleValue::Raw`] so
//!   millimetres are never mistaken for metres.
//! - Unknown unit names, non-finite numbers, invalid timestamps, duplicate headers, and
//!   per-`dataItemId` sequence regressions fail closed.

use std::collections::BTreeMap;

use fid_hal_idl::units::{Quantity, SiUnit};
use fid_io_reg::{BoundedSource, Budget, LimitRequest, Principal, UntrustedText};
use fid_xml::{Element, EventKind, XmlOptions, XmlReader};

use crate::error::{sanitize_detail, TelemetryError};
use crate::time::parse_rfc3339_ns;

/// Default maximum XML payload size (4 MiB).
pub const MAX_XML_BYTES: u64 = 4 * 1024 * 1024;
/// Default maximum XML element count per document.
pub const MAX_XML_ELEMENTS: u64 = 131_072;
/// Default maximum XML tracked allocation budget (16 MiB).
pub const MAX_XML_ALLOC: u64 = 16 * 1024 * 1024;
/// Default maximum XML nesting depth for MTConnect documents.
pub const MAX_XML_DEPTH: u32 = 32;
/// Maximum number of observations decoded from a single `MTConnectStreams` response.
pub const MAX_OBSERVATIONS: usize = 65_536;
/// Maximum number of `<DataItem>` declarations decoded from `MTConnectDevices`.
pub const MAX_DATA_ITEMS: usize = 4_096;
/// Maximum character buffer length for a single observation text payload.
pub const MAX_OBS_TEXT_BYTES: usize = 4_096;
/// Maximum length for an identifier/attribute key such as `dataItemId`.
pub const MAX_ID_BYTES: usize = 256;

/// Derived SI unit outside `fid-hal-idl`'s 6 base [`SiUnit`]s (`m`, `rad`, `s`, `K`, `Pa`, `1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DerivedSiUnit {
    /// Linear speed (`m/s`).
    MetrePerSecond,
    /// Angular speed (`rad/s`).
    RadianPerSecond,
    /// Frequency (`Hz = 1/s`).
    Hertz,
    /// Force (`N`).
    Newton,
    /// Power (`W`).
    Watt,
}

impl DerivedSiUnit {
    /// Stable canonical SI wire symbol.
    pub fn as_str(self) -> &'static str {
        match self {
            DerivedSiUnit::MetrePerSecond => "m/s",
            DerivedSiUnit::RadianPerSecond => "rad/s",
            DerivedSiUnit::Hertz => "Hz",
            DerivedSiUnit::Newton => "N",
            DerivedSiUnit::Watt => "W",
        }
    }
}

/// Normalized physical value of an MTConnect numeric sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SampleValue {
    /// Converted into one of `fid-hal-idl`'s 6 canonical SI base units.
    Si(Quantity),
    /// Converted into an explicit derived SI unit (never conflated with dimensionless `1`).
    Derived { value: f64, unit: DerivedSiUnit },
    /// Finite numeric value whose unit was neither attached to the sample nor declared in
    /// `MTConnectDevices`; callers must not assume SI metres.
    Raw { value: f64 },
}

/// Reading state of an MTConnect `<Samples>` observation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SampleReading {
    /// Valid finite observation.
    Value(SampleValue),
    /// Explicit MTConnect `"UNAVAILABLE"` sentinel (never coerced to `0.0`).
    Unavailable,
}

/// MTConnect `<Conditions>` severity state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConditionLevel {
    Normal,
    Warning,
    Fault,
    Unavailable,
}

impl ConditionLevel {
    /// Stable wire representation.
    pub fn as_str(self) -> &'static str {
        match self {
            ConditionLevel::Normal => "NORMAL",
            ConditionLevel::Warning => "WARNING",
            ConditionLevel::Fault => "FAULT",
            ConditionLevel::Unavailable => "UNAVAILABLE",
        }
    }
}

/// Common `<Header>` metadata of an MTConnect document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtConnectHeader {
    pub creation_time_ns: i64,
    pub sender: UntrustedText,
    pub instance_id: u64,
    pub version: UntrustedText,
    pub buffer_size: Option<u64>,
    pub next_sequence: Option<u64>,
    pub first_sequence: Option<u64>,
    pub last_sequence: Option<u64>,
}

/// Declared metadata for one `<DataItem>` from `MTConnectDevices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataItemMeta {
    pub id: UntrustedText,
    pub name: Option<UntrustedText>,
    pub category: UntrustedText,
    pub item_type: UntrustedText,
    pub sub_type: Option<UntrustedText>,
    pub units: Option<String>,
    pub device_uuid: UntrustedText,
}

/// Decoded `MTConnectDevices` probe document (maps `dataItemId` -> declared metadata/units).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtConnectDevices {
    pub header: MtConnectHeader,
    pub data_items: BTreeMap<String, DataItemMeta>,
}

impl MtConnectDevices {
    /// Looks up declared MTConnect `units` for a `dataItemId`.
    pub fn units_for(&self, data_item_id: &str) -> Option<&str> {
        self.data_items.get(data_item_id).and_then(|m| m.units.as_deref())
    }
}

/// One decoded MTConnect `<Samples>` observation.
#[derive(Debug, Clone, PartialEq)]
pub struct MtConnectSample {
    pub device_name: UntrustedText,
    pub device_uuid: UntrustedText,
    pub component: UntrustedText,
    pub component_id: UntrustedText,
    pub sample_type: UntrustedText,
    pub data_item_id: UntrustedText,
    pub name: Option<UntrustedText>,
    pub sub_type: Option<UntrustedText>,
    pub sequence: u64,
    pub timestamp_ns: i64,
    pub source_unit: Option<String>,
    pub reading: SampleReading,
}

/// One decoded MTConnect `<Events>` observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtConnectEvent {
    pub device_name: UntrustedText,
    pub device_uuid: UntrustedText,
    pub component: UntrustedText,
    pub component_id: UntrustedText,
    pub event_type: UntrustedText,
    pub data_item_id: UntrustedText,
    pub name: Option<UntrustedText>,
    pub sub_type: Option<UntrustedText>,
    pub sequence: u64,
    pub timestamp_ns: i64,
    pub unavailable: bool,
    pub value: UntrustedText,
}

/// One decoded MTConnect `<Conditions>` observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtConnectCondition {
    pub device_name: UntrustedText,
    pub device_uuid: UntrustedText,
    pub component: UntrustedText,
    pub component_id: UntrustedText,
    pub level: ConditionLevel,
    pub condition_type: UntrustedText,
    pub data_item_id: UntrustedText,
    pub sequence: u64,
    pub timestamp_ns: i64,
    pub native_code: Option<UntrustedText>,
    pub native_severity: Option<UntrustedText>,
    pub message: UntrustedText,
}

/// Unified observation enum preserving document order within `MTConnectStreams`.
#[derive(Debug, Clone, PartialEq)]
pub enum MtConnectObservation {
    Sample(MtConnectSample),
    Event(MtConnectEvent),
    Condition(MtConnectCondition),
}

impl MtConnectObservation {
    /// MTConnect positive sequence number of this observation.
    pub fn sequence(&self) -> u64 {
        match self {
            MtConnectObservation::Sample(s) => s.sequence,
            MtConnectObservation::Event(e) => e.sequence,
            MtConnectObservation::Condition(c) => c.sequence,
        }
    }

    /// Device-reported UTC timestamp in UNIX nanoseconds.
    pub fn timestamp_ns(&self) -> i64 {
        match self {
            MtConnectObservation::Sample(s) => s.timestamp_ns,
            MtConnectObservation::Event(e) => e.timestamp_ns,
            MtConnectObservation::Condition(c) => c.timestamp_ns,
        }
    }
}

/// Decoded `MTConnectStreams` response.
#[derive(Debug, Clone, PartialEq)]
pub struct MtConnectStreams {
    pub header: MtConnectHeader,
    pub observations: Vec<MtConnectObservation>,
}

/// Normalizes a finite MTConnect sample value and standard MTConnect unit name into SI.
///
/// Uses exact decimal division (`/ 1000.0`, `/ 1_000_000.0`) rather than inexact binary64
/// decimal multipliers, and rejects physically impossible temperatures `< 0.0 K` as well as
/// non-finite results or unrecognized unit strings.
pub fn normalize_mtconnect_unit(raw_value: f64, unit_name: &str) -> Result<SampleValue, TelemetryError> {
    if !raw_value.is_finite() {
        return Err(TelemetryError::InvalidNumber { field: "sample_value", detail: "non-finite value".to_owned() });
    }
    let u = unit_name.trim();
    let res = match u {
        "METER" => SampleValue::Si(mk_quantity(raw_value, SiUnit::Metre)?),
        "MILLIMETER" => SampleValue::Si(mk_quantity(raw_value / 1000.0, SiUnit::Metre)?),
        "MICROMETER" => SampleValue::Si(mk_quantity(raw_value / 1_000_000.0, SiUnit::Metre)?),
        "INCH" => SampleValue::Si(mk_quantity(raw_value * 0.0254, SiUnit::Metre)?),
        "RADIAN" => SampleValue::Si(mk_quantity(raw_value, SiUnit::Radian)?),
        "DEGREE" => SampleValue::Si(mk_quantity(raw_value * (core::f64::consts::PI / 180.0), SiUnit::Radian)?),
        "SECOND" => SampleValue::Si(mk_quantity(raw_value, SiUnit::Second)?),
        "MILLISECOND" => SampleValue::Si(mk_quantity(raw_value / 1000.0, SiUnit::Second)?),
        "KELVIN" => {
            if raw_value < 0.0 {
                return Err(TelemetryError::InvalidNumber {
                    field: "temperature_k",
                    detail: "kelvin below absolute zero".to_owned(),
                });
            }
            SampleValue::Si(mk_quantity(raw_value, SiUnit::Kelvin)?)
        }
        "CELSIUS" => {
            let k = raw_value + 273.15;
            if !k.is_finite() || k < 0.0 {
                return Err(TelemetryError::InvalidNumber {
                    field: "temperature_c",
                    detail: "celsius below absolute zero or non-finite".to_owned(),
                });
            }
            SampleValue::Si(mk_quantity(k, SiUnit::Kelvin)?)
        }
        "FAHRENHEIT" => {
            let k = ((raw_value - 32.0) * 5.0) / 9.0 + 273.15;
            if !k.is_finite() || k < 0.0 {
                return Err(TelemetryError::InvalidNumber {
                    field: "temperature_f",
                    detail: "fahrenheit below absolute zero or non-finite".to_owned(),
                });
            }
            SampleValue::Si(mk_quantity(k, SiUnit::Kelvin)?)
        }
        "PASCAL" => SampleValue::Si(mk_quantity(raw_value, SiUnit::Pascal)?),
        "KILOPASCAL" => SampleValue::Si(mk_quantity(raw_value * 1000.0, SiUnit::Pascal)?),
        "BAR" => SampleValue::Si(mk_quantity(raw_value * 100_000.0, SiUnit::Pascal)?),
        "PERCENT" => SampleValue::Si(mk_quantity(raw_value / 100.0, SiUnit::One)?),
        "COUNT" | "UNITLESS" => SampleValue::Si(mk_quantity(raw_value, SiUnit::One)?),
        "METER/SECOND" => {
            SampleValue::Derived { value: ensure_finite(raw_value)?, unit: DerivedSiUnit::MetrePerSecond }
        }
        "MILLIMETER/SECOND" => {
            SampleValue::Derived { value: ensure_finite(raw_value / 1000.0)?, unit: DerivedSiUnit::MetrePerSecond }
        }
        "REVOLUTION/MINUTE" => SampleValue::Derived {
            value: ensure_finite(raw_value * (core::f64::consts::TAU / 60.0))?,
            unit: DerivedSiUnit::RadianPerSecond,
        },
        "DEGREE/SECOND" => SampleValue::Derived {
            value: ensure_finite(raw_value * (core::f64::consts::PI / 180.0))?,
            unit: DerivedSiUnit::RadianPerSecond,
        },
        "HERTZ" => SampleValue::Derived { value: ensure_finite(raw_value)?, unit: DerivedSiUnit::Hertz },
        "NEWTON" => SampleValue::Derived { value: ensure_finite(raw_value)?, unit: DerivedSiUnit::Newton },
        "WATT" => SampleValue::Derived { value: ensure_finite(raw_value)?, unit: DerivedSiUnit::Watt },
        other => return Err(TelemetryError::UnsupportedUnit { unit: sanitize_detail(other) }),
    };
    Ok(res)
}

fn mk_quantity(val: f64, unit: SiUnit) -> Result<Quantity, TelemetryError> {
    Quantity::new(val, unit).map_err(|_| TelemetryError::InvalidNumber {
        field: "quantity",
        detail: "non-finite normalized SI quantity".to_owned(),
    })
}

fn ensure_finite(val: f64) -> Result<f64, TelemetryError> {
    if !val.is_finite() {
        return Err(TelemetryError::InvalidNumber {
            field: "derived_quantity",
            detail: "non-finite derived SI quantity".to_owned(),
        });
    }
    Ok(val)
}

fn make_xml_budget() -> Result<Budget, TelemetryError> {
    let req = LimitRequest::default()
        .bytes(MAX_XML_BYTES)
        .elements(MAX_XML_ELEMENTS)
        .depth(MAX_XML_DEPTH)
        .alloc(MAX_XML_ALLOC);
    Budget::new(Principal::Script, &req).map_err(|_| TelemetryError::BudgetExceeded { reason: "xml_budget_init" })
}

fn map_xml_err(e: fid_xml::XmlError) -> TelemetryError {
    TelemetryError::Xml { code: e.code(), detail: sanitize_detail(&e.to_string()) }
}

fn find_attr<'a>(el: &'a Element, local_name: &str) -> Option<&'a str> {
    el.attrs.iter().find(|a| a.name.ns.is_none() && a.name.local == local_name).map(|a| a.value.raw())
}

fn opt_bounded_attr<'a>(
    el: &'a Element,
    local_name: &'static str,
    context: &'static str,
) -> Result<Option<&'a str>, TelemetryError> {
    let Some(v) = find_attr(el, local_name) else {
        return Ok(None);
    };
    if v.len() > MAX_ID_BYTES {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "mtconnect",
            reason: "invalid_attribute_length",
            detail: format!("{context}.{local_name} exceeds {MAX_ID_BYTES} bytes"),
        });
    }
    Ok(Some(v))
}

fn req_attr<'a>(el: &'a Element, local_name: &'static str, context: &'static str) -> Result<&'a str, TelemetryError> {
    let v = find_attr(el, local_name).ok_or_else(|| TelemetryError::ProtocolViolation {
        protocol: "mtconnect",
        reason: "missing_attribute",
        detail: format!("{context} missing required attribute '{local_name}'"),
    })?;
    if v.is_empty() || v.len() > MAX_ID_BYTES {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "mtconnect",
            reason: "invalid_attribute_length",
            detail: format!("{context}.{local_name} empty or exceeds {MAX_ID_BYTES} bytes"),
        });
    }
    Ok(v)
}

fn parse_strict_u64(s: &str, local_name: &'static str, context: &'static str) -> Result<u64, TelemetryError> {
    let trimmed = s.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "mtconnect",
            reason: "invalid_u64_attribute",
            detail: format!("{context}.{local_name} = '{}'", sanitize_detail(s)),
        });
    }
    trimmed.parse::<u64>().map_err(|_| TelemetryError::ProtocolViolation {
        protocol: "mtconnect",
        reason: "invalid_u64_attribute",
        detail: format!("{context}.{local_name} = '{}'", sanitize_detail(s)),
    })
}

fn parse_u64_attr(el: &Element, local_name: &'static str, context: &'static str) -> Result<u64, TelemetryError> {
    let s = req_attr(el, local_name, context)?;
    parse_strict_u64(s, local_name, context)
}

fn parse_opt_u64_attr(
    el: &Element,
    local_name: &'static str,
    context: &'static str,
) -> Result<Option<u64>, TelemetryError> {
    let Some(s) = opt_bounded_attr(el, local_name, context)? else {
        return Ok(None);
    };
    Ok(Some(parse_strict_u64(s, local_name, context)?))
}

fn parse_header(el: &Element, require_sequences: bool) -> Result<MtConnectHeader, TelemetryError> {
    let creation_raw = req_attr(el, "creationTime", "Header")?;
    let creation_time_ns = parse_rfc3339_ns(creation_raw)?;
    let sender = UntrustedText::new(req_attr(el, "sender", "Header")?);
    let instance_id = parse_u64_attr(el, "instanceId", "Header")?;
    let version = UntrustedText::new(req_attr(el, "version", "Header")?);
    let buffer_size = parse_opt_u64_attr(el, "bufferSize", "Header")?;
    let next_sequence = if require_sequences {
        Some(parse_u64_attr(el, "nextSequence", "Header")?)
    } else {
        parse_opt_u64_attr(el, "nextSequence", "Header")?
    };
    let first_sequence = if require_sequences {
        Some(parse_u64_attr(el, "firstSequence", "Header")?)
    } else {
        parse_opt_u64_attr(el, "firstSequence", "Header")?
    };
    let last_sequence = if require_sequences {
        Some(parse_u64_attr(el, "lastSequence", "Header")?)
    } else {
        parse_opt_u64_attr(el, "lastSequence", "Header")?
    };

    if let (Some(first), Some(last), Some(next)) = (first_sequence, last_sequence, next_sequence) {
        if last > 0 && first > last {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "mtconnect",
                reason: "header_sequence_bounds",
                detail: format!("firstSequence ({first}) > lastSequence ({last})"),
            });
        }
        if next < first {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "mtconnect",
                reason: "header_sequence_bounds",
                detail: format!("nextSequence ({next}) < firstSequence ({first})"),
            });
        }
    }

    Ok(MtConnectHeader {
        creation_time_ns,
        sender,
        instance_id,
        version,
        buffer_size,
        next_sequence,
        first_sequence,
        last_sequence,
    })
}

/// Decodes an `MTConnectDevices` XML document via the hardened streaming [`XmlReader`].
///
/// Collects `<DataItem>` declarations (including `units`) into a deterministic `BTreeMap`
/// keyed by `dataItemId` so subsequent [`decode_mtconnect_streams`] calls can normalize
/// samples even when `<Samples>` tags omit redundant `units` attributes.
pub fn decode_mtconnect_devices(xml: &[u8]) -> Result<MtConnectDevices, TelemetryError> {
    if xml.len() as u64 > MAX_XML_BYTES {
        return Err(TelemetryError::BudgetExceeded { reason: "mtconnect_xml_bytes" });
    }
    let budget = make_xml_budget()?;
    let mut reader = XmlReader::with_options(BoundedSource::new(xml, budget), XmlOptions::default());

    let mut depth: usize = 0;
    let mut saw_root = false;
    let mut in_devices = false;
    let mut saw_devices = false;
    let mut header: Option<MtConnectHeader> = None;
    let mut active_device_uuid: Option<(usize, UntrustedText)> = None;
    let mut data_items: BTreeMap<String, DataItemMeta> = BTreeMap::new();

    while let Some(ev) = reader.next_event().map_err(map_xml_err)? {
        match ev.kind {
            EventKind::Start(el) => {
                depth += 1;
                if depth == 1 {
                    if el.name.local != "MTConnectDevices" {
                        return Err(TelemetryError::ProtocolViolation {
                            protocol: "mtconnect",
                            reason: "unexpected_root",
                            detail: format!("expected MTConnectDevices, got {}", sanitize_detail(&el.name.local)),
                        });
                    }
                    saw_root = true;
                } else if depth == 2 {
                    match el.name.local.as_str() {
                        "Header" => {
                            if header.is_some() {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "duplicate_header",
                                    detail: "multiple Header elements in MTConnectDevices".to_owned(),
                                });
                            }
                            if saw_devices {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "header_after_devices",
                                    detail: "Header must precede Devices in MTConnectDevices".to_owned(),
                                });
                            }
                            header = Some(parse_header(&el, false)?);
                        }
                        "Devices" => {
                            if header.is_none() {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "missing_header",
                                    detail: "Devices encountered before Header in MTConnectDevices".to_owned(),
                                });
                            }
                            if saw_devices {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "duplicate_devices",
                                    detail: "multiple Devices elements in MTConnectDevices".to_owned(),
                                });
                            }
                            saw_devices = true;
                            in_devices = true;
                        }
                        other => {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "unexpected_element",
                                detail: format!(
                                    "unexpected element <{}> under MTConnectDevices",
                                    sanitize_detail(other)
                                ),
                            });
                        }
                    }
                } else if depth == 3 && in_devices {
                    if el.name.local != "Device" {
                        return Err(TelemetryError::ProtocolViolation {
                            protocol: "mtconnect",
                            reason: "unexpected_element",
                            detail: format!("expected Device under Devices, got <{}>", sanitize_detail(&el.name.local)),
                        });
                    }
                    let uuid = req_attr(&el, "uuid", "Device")?;
                    active_device_uuid = Some((depth, UntrustedText::new(uuid)));
                } else if el.name.local == "Device" {
                    return Err(TelemetryError::ProtocolViolation {
                        protocol: "mtconnect",
                        reason: "orphan_device",
                        detail: "Device element outside Devices container".to_owned(),
                    });
                } else if el.name.local == "DataItem" {
                    let Some((_, ref dev_uuid)) = active_device_uuid else {
                        return Err(TelemetryError::ProtocolViolation {
                            protocol: "mtconnect",
                            reason: "orphan_data_item",
                            detail: "DataItem outside Device".to_owned(),
                        });
                    };
                    if data_items.len() >= MAX_DATA_ITEMS {
                        return Err(TelemetryError::BudgetExceeded { reason: "mtconnect_data_items" });
                    }
                    let id = req_attr(&el, "id", "DataItem")?;
                    let category = UntrustedText::new(req_attr(&el, "category", "DataItem")?);
                    let item_type = UntrustedText::new(req_attr(&el, "type", "DataItem")?);
                    let name = opt_bounded_attr(&el, "name", "DataItem")?.map(UntrustedText::new);
                    let sub_type = opt_bounded_attr(&el, "subType", "DataItem")?.map(UntrustedText::new);
                    let units = match opt_bounded_attr(&el, "units", "DataItem")? {
                        Some(u) if !u.trim().is_empty() => {
                            let trimmed = u.trim();
                            // Validate declared unit upfront against the clean-room unit table.
                            let _ = normalize_mtconnect_unit(0.0, trimmed)?;
                            Some(trimmed.to_owned())
                        }
                        _ => None,
                    };
                    if data_items.contains_key(id) {
                        return Err(TelemetryError::ProtocolViolation {
                            protocol: "mtconnect",
                            reason: "duplicate_data_item_id",
                            detail: format!("duplicate DataItem id '{}'", sanitize_detail(id)),
                        });
                    }
                    data_items.insert(
                        id.to_owned(),
                        DataItemMeta {
                            id: UntrustedText::new(id),
                            name,
                            category,
                            item_type,
                            sub_type,
                            units,
                            device_uuid: dev_uuid.clone(),
                        },
                    );
                }
            }
            EventKind::End { .. } => {
                if let Some((dev_depth, _)) = &active_device_uuid {
                    if *dev_depth == depth {
                        active_device_uuid = None;
                    }
                }
                if depth == 2 {
                    in_devices = false;
                }
                depth = depth.saturating_sub(1);
            }
            EventKind::Text(_) | EventKind::CData(_) | EventKind::Comment(_) | EventKind::Pi { .. } => {}
        }
    }

    if !saw_root {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "mtconnect",
            reason: "empty_document",
            detail: "no root element".to_owned(),
        });
    }
    let header = header.ok_or_else(|| TelemetryError::ProtocolViolation {
        protocol: "mtconnect",
        reason: "missing_header",
        detail: "MTConnectDevices missing Header".to_owned(),
    })?;
    Ok(MtConnectDevices { header, data_items })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SectionKind {
    Samples,
    Events,
    Conditions,
}

struct PendingObservation {
    section: SectionKind,
    tag_name: String,
    data_item_id_raw: String,
    name: Option<UntrustedText>,
    sub_type: Option<UntrustedText>,
    sequence: u64,
    timestamp_ns: i64,
    units_attr: Option<String>,
    condition_type: Option<UntrustedText>,
    native_code: Option<UntrustedText>,
    native_severity: Option<UntrustedText>,
    text_buf: String,
}

/// Decodes an `MTConnectStreams` XML document via the hardened streaming [`XmlReader`].
///
/// - Enforces strict MTConnect document hierarchy (`MTConnectStreams` -> `Header` then `Streams`
///   -> `DeviceStream` -> `ComponentStream` -> `Samples|Events|Conditions` -> observations),
///   failing closed on orphan or unexpected structural tags.
/// - When `devices` is provided, samples lacking an inline `units` attribute inherit the
///   declared `units` from `MTConnectDevices` by `dataItemId`.
/// - When `min_next_sequence` is provided (from a previous poll's `header.next_sequence`),
///   both `header.next_sequence` and every decoded observation sequence MUST be
///   `>= min_next_sequence`, failing closed with [`TelemetryError::SequenceRegression`] otherwise.
/// - Every observation sequence MUST lie within the declared `<Header>` window
///   (`firstSequence <= sequence <= lastSequence`, `sequence < nextSequence`), and per-
///   `(deviceUuid, dataItemId)` sequences within a stream MUST be strictly increasing.
pub fn decode_mtconnect_streams(
    xml: &[u8],
    devices: Option<&MtConnectDevices>,
    min_next_sequence: Option<u64>,
) -> Result<MtConnectStreams, TelemetryError> {
    if xml.len() as u64 > MAX_XML_BYTES {
        return Err(TelemetryError::BudgetExceeded { reason: "mtconnect_xml_bytes" });
    }
    let budget = make_xml_budget()?;
    let mut reader = XmlReader::with_options(BoundedSource::new(xml, budget), XmlOptions::default());

    let mut depth: usize = 0;
    let mut saw_root = false;
    let mut in_streams = false;
    let mut saw_streams = false;
    let mut header: Option<MtConnectHeader> = None;
    let mut active_device: Option<(UntrustedText, UntrustedText, String)> = None;
    let mut active_component: Option<(UntrustedText, UntrustedText)> = None;
    let mut active_section: Option<SectionKind> = None;
    let mut pending: Option<PendingObservation> = None;

    let mut last_seq_by_item: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut observations: Vec<MtConnectObservation> = Vec::new();

    while let Some(ev) = reader.next_event().map_err(map_xml_err)? {
        match ev.kind {
            EventKind::Start(el) => {
                depth += 1;
                if pending.is_some() {
                    return Err(TelemetryError::ProtocolViolation {
                        protocol: "mtconnect",
                        reason: "nested_observation_element",
                        detail: format!(
                            "unexpected child <{}> inside scalar observation",
                            sanitize_detail(&el.name.local)
                        ),
                    });
                }
                match depth {
                    1 => {
                        if el.name.local != "MTConnectStreams" {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "unexpected_root",
                                detail: format!("expected MTConnectStreams, got {}", sanitize_detail(&el.name.local)),
                            });
                        }
                        saw_root = true;
                    }
                    2 => match el.name.local.as_str() {
                        "Header" => {
                            if header.is_some() {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "duplicate_header",
                                    detail: "multiple Header elements in MTConnectStreams".to_owned(),
                                });
                            }
                            if saw_streams {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "header_after_streams",
                                    detail: "Header must precede Streams in MTConnectStreams".to_owned(),
                                });
                            }
                            let h = parse_header(&el, true)?;
                            if let (Some(min_seq), Some(next_seq)) = (min_next_sequence, h.next_sequence) {
                                if next_seq < min_seq {
                                    return Err(TelemetryError::SequenceRegression { prev: min_seq, got: next_seq });
                                }
                            }
                            header = Some(h);
                        }
                        "Streams" => {
                            if header.is_none() {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "missing_header",
                                    detail: "Streams encountered before Header in MTConnectStreams".to_owned(),
                                });
                            }
                            if saw_streams {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "duplicate_streams",
                                    detail: "multiple Streams elements in MTConnectStreams".to_owned(),
                                });
                            }
                            saw_streams = true;
                            in_streams = true;
                        }
                        other => {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "unexpected_element",
                                detail: format!(
                                    "unexpected element <{}> under MTConnectStreams",
                                    sanitize_detail(other)
                                ),
                            });
                        }
                    },
                    3 => {
                        if !in_streams {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "unexpected_element",
                                detail: format!(
                                    "unexpected depth-3 element <{}> outside Streams",
                                    sanitize_detail(&el.name.local)
                                ),
                            });
                        }
                        if el.name.local != "DeviceStream" {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "unexpected_element",
                                detail: format!(
                                    "expected DeviceStream under Streams, got <{}>",
                                    sanitize_detail(&el.name.local)
                                ),
                            });
                        }
                        let name = UntrustedText::new(req_attr(&el, "name", "DeviceStream")?);
                        let uuid_raw = req_attr(&el, "uuid", "DeviceStream")?;
                        active_device = Some((name, UntrustedText::new(uuid_raw), uuid_raw.to_owned()));
                    }
                    4 => {
                        if active_device.is_none() || el.name.local != "ComponentStream" {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "unexpected_element",
                                detail: format!(
                                    "expected ComponentStream under DeviceStream, got <{}>",
                                    sanitize_detail(&el.name.local)
                                ),
                            });
                        }
                        let comp = UntrustedText::new(req_attr(&el, "component", "ComponentStream")?);
                        let comp_id = UntrustedText::new(req_attr(&el, "componentId", "ComponentStream")?);
                        active_component = Some((comp, comp_id));
                    }
                    5 => {
                        if active_component.is_none() {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "missing_component_context",
                                detail: format!(
                                    "unexpected element <{}> without ComponentStream",
                                    sanitize_detail(&el.name.local)
                                ),
                            });
                        }
                        active_section = match el.name.local.as_str() {
                            "Samples" => Some(SectionKind::Samples),
                            "Events" => Some(SectionKind::Events),
                            "Conditions" => Some(SectionKind::Conditions),
                            other => {
                                return Err(TelemetryError::ProtocolViolation {
                                    protocol: "mtconnect",
                                    reason: "unknown_stream_section",
                                    detail: format!("unexpected section <{}>", sanitize_detail(other)),
                                });
                            }
                        };
                    }
                    6 => {
                        let Some(section) = active_section else {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "missing_section_context",
                                detail: format!(
                                    "unexpected observation <{}> outside Samples/Events/Conditions",
                                    sanitize_detail(&el.name.local)
                                ),
                            });
                        };
                        if observations.len() >= MAX_OBSERVATIONS {
                            return Err(TelemetryError::BudgetExceeded { reason: "mtconnect_observations" });
                        }
                        let data_item_id_raw = req_attr(&el, "dataItemId", "Observation")?.to_owned();
                        let sequence = parse_u64_attr(&el, "sequence", "Observation")?;
                        if sequence == 0 {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "zero_sequence",
                                detail: "MTConnect observation sequence must be >= 1".to_owned(),
                            });
                        }
                        if let Some(ref hdr) = header {
                            if let (Some(first), Some(last), Some(next)) =
                                (hdr.first_sequence, hdr.last_sequence, hdr.next_sequence)
                            {
                                if sequence < first || (last > 0 && sequence > last) || sequence >= next {
                                    return Err(TelemetryError::ProtocolViolation {
                                        protocol: "mtconnect",
                                        reason: "sequence_outside_header_window",
                                        detail: format!(
                                            "sequence {sequence} outside header window [{first}..={last}], next={next}"
                                        ),
                                    });
                                }
                            }
                        }
                        if let Some(min_seq) = min_next_sequence {
                            if sequence < min_seq {
                                return Err(TelemetryError::SequenceRegression { prev: min_seq, got: sequence });
                            }
                        }
                        let dev_key = active_device.as_ref().map(|(_, _, raw)| raw.clone()).unwrap_or_default();
                        let item_key = (dev_key, data_item_id_raw.clone());
                        if let Some(&prev_seq) = last_seq_by_item.get(&item_key) {
                            if sequence <= prev_seq {
                                return Err(TelemetryError::SequenceRegression { prev: prev_seq, got: sequence });
                            }
                        }
                        last_seq_by_item.insert(item_key, sequence);

                        let timestamp_ns = parse_rfc3339_ns(req_attr(&el, "timestamp", "Observation")?)?;
                        let name = opt_bounded_attr(&el, "name", "Observation")?.map(UntrustedText::new);
                        let sub_type = opt_bounded_attr(&el, "subType", "Observation")?.map(UntrustedText::new);
                        let units_attr = opt_bounded_attr(&el, "units", "Observation")?
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned);
                        let condition_type = if section == SectionKind::Conditions {
                            Some(UntrustedText::new(req_attr(&el, "type", "Condition")?))
                        } else {
                            None
                        };
                        let native_code = opt_bounded_attr(&el, "nativeCode", "Condition")?.map(UntrustedText::new);
                        let native_severity =
                            opt_bounded_attr(&el, "nativeSeverity", "Condition")?.map(UntrustedText::new);

                        pending = Some(PendingObservation {
                            section,
                            tag_name: el.name.local,
                            data_item_id_raw,
                            name,
                            sub_type,
                            sequence,
                            timestamp_ns,
                            units_attr,
                            condition_type,
                            native_code,
                            native_severity,
                            text_buf: String::new(),
                        });
                    }
                    _ => {
                        return Err(TelemetryError::ProtocolViolation {
                            protocol: "mtconnect",
                            reason: "unexpected_nesting_depth",
                            detail: format!(
                                "unexpected element <{}> at depth {depth}",
                                sanitize_detail(&el.name.local)
                            ),
                        });
                    }
                }
            }
            EventKind::Text(t) | EventKind::CData(t) => {
                if let Some(obs) = pending.as_mut() {
                    if obs.text_buf.len().saturating_add(t.len()) > MAX_OBS_TEXT_BYTES {
                        return Err(TelemetryError::BudgetExceeded { reason: "mtconnect_observation_text" });
                    }
                    obs.text_buf.push_str(t.raw());
                }
            }
            EventKind::End { .. } => {
                if depth == 6 {
                    if let Some(obs) = pending.take() {
                        let Some((ref dev_name, ref dev_uuid, _)) = active_device else {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "missing_device_context",
                                detail: "observation closed without active DeviceStream".to_owned(),
                            });
                        };
                        let Some((ref comp, ref comp_id)) = active_component else {
                            return Err(TelemetryError::ProtocolViolation {
                                protocol: "mtconnect",
                                reason: "missing_component_context",
                                detail: "observation closed without active ComponentStream".to_owned(),
                            });
                        };
                        let built = finish_observation(obs, dev_name, dev_uuid, comp, comp_id, devices)?;
                        observations.push(built);
                    }
                } else if depth == 5 {
                    active_section = None;
                } else if depth == 4 {
                    active_component = None;
                } else if depth == 3 {
                    active_device = None;
                } else if depth == 2 {
                    in_streams = false;
                }
                depth = depth.saturating_sub(1);
            }
            EventKind::Comment(_) | EventKind::Pi { .. } => {}
        }
    }

    if !saw_root {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "mtconnect",
            reason: "empty_document",
            detail: "no root element".to_owned(),
        });
    }
    let header = header.ok_or_else(|| TelemetryError::ProtocolViolation {
        protocol: "mtconnect",
        reason: "missing_header",
        detail: "MTConnectStreams missing Header".to_owned(),
    })?;
    Ok(MtConnectStreams { header, observations })
}

fn finish_observation(
    obs: PendingObservation,
    dev_name: &UntrustedText,
    dev_uuid: &UntrustedText,
    comp: &UntrustedText,
    comp_id: &UntrustedText,
    devices: Option<&MtConnectDevices>,
) -> Result<MtConnectObservation, TelemetryError> {
    let trimmed = obs.text_buf.trim();
    match obs.section {
        SectionKind::Samples => {
            let resolved_unit = obs
                .units_attr
                .as_deref()
                .or_else(|| devices.and_then(|d| d.units_for(&obs.data_item_id_raw)))
                .map(ToOwned::to_owned);
            // Always validate any declared unit upfront (even for UNAVAILABLE) so `source_unit`
            // can only hold a clean, validated ASCII unit token and never untrusted raw text.
            if let Some(ref unit_name) = resolved_unit {
                let _ = normalize_mtconnect_unit(0.0, unit_name)?;
            }
            let reading = if trimmed == "UNAVAILABLE" {
                SampleReading::Unavailable
            } else {
                if trimmed.is_empty() {
                    return Err(TelemetryError::InvalidNumber {
                        field: "sample_value",
                        detail: format!("empty sample value for '{}'", sanitize_detail(&obs.data_item_id_raw)),
                    });
                }
                let raw_val = trimmed.parse::<f64>().map_err(|_| TelemetryError::InvalidNumber {
                    field: "sample_value",
                    detail: sanitize_detail(trimmed),
                })?;
                if !raw_val.is_finite() {
                    return Err(TelemetryError::InvalidNumber {
                        field: "sample_value",
                        detail: sanitize_detail(trimmed),
                    });
                }
                let val = match resolved_unit.as_deref() {
                    Some(unit_name) => normalize_mtconnect_unit(raw_val, unit_name)?,
                    None => SampleValue::Raw { value: raw_val },
                };
                SampleReading::Value(val)
            };
            Ok(MtConnectObservation::Sample(MtConnectSample {
                device_name: dev_name.clone(),
                device_uuid: dev_uuid.clone(),
                component: comp.clone(),
                component_id: comp_id.clone(),
                sample_type: UntrustedText::new(&obs.tag_name),
                data_item_id: UntrustedText::new(&obs.data_item_id_raw),
                name: obs.name,
                sub_type: obs.sub_type,
                sequence: obs.sequence,
                timestamp_ns: obs.timestamp_ns,
                source_unit: resolved_unit,
                reading,
            }))
        }
        SectionKind::Events => {
            let unavailable = trimmed == "UNAVAILABLE";
            Ok(MtConnectObservation::Event(MtConnectEvent {
                device_name: dev_name.clone(),
                device_uuid: dev_uuid.clone(),
                component: comp.clone(),
                component_id: comp_id.clone(),
                event_type: UntrustedText::new(&obs.tag_name),
                data_item_id: UntrustedText::new(&obs.data_item_id_raw),
                name: obs.name,
                sub_type: obs.sub_type,
                sequence: obs.sequence,
                timestamp_ns: obs.timestamp_ns,
                unavailable,
                value: UntrustedText::new(trimmed),
            }))
        }
        SectionKind::Conditions => {
            let level = match obs.tag_name.as_str() {
                "Normal" => ConditionLevel::Normal,
                "Warning" => ConditionLevel::Warning,
                "Fault" => ConditionLevel::Fault,
                "Unavailable" => ConditionLevel::Unavailable,
                other => {
                    return Err(TelemetryError::ProtocolViolation {
                        protocol: "mtconnect",
                        reason: "unknown_condition_level",
                        detail: format!("unexpected condition tag <{}>", sanitize_detail(other)),
                    });
                }
            };
            let condition_type = obs.condition_type.ok_or_else(|| TelemetryError::ProtocolViolation {
                protocol: "mtconnect",
                reason: "missing_attribute",
                detail: "Condition missing required attribute 'type'".to_owned(),
            })?;
            Ok(MtConnectObservation::Condition(MtConnectCondition {
                device_name: dev_name.clone(),
                device_uuid: dev_uuid.clone(),
                component: comp.clone(),
                component_id: comp_id.clone(),
                level,
                condition_type,
                data_item_id: UntrustedText::new(&obs.data_item_id_raw),
                sequence: obs.sequence,
                timestamp_ns: obs.timestamp_ns,
                native_code: obs.native_code,
                native_severity: obs.native_severity,
                message: UntrustedText::new(trimmed),
            }))
        }
    }
}
