//! Decimal metre edges are retained verbatim until the kernel request.
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue as V};
use fid_geo_frame::LengthUnit;
use fid_num::kdec::{cmp_dec, Decimal};
use fid_scan_cmp::band::BandSet;
use fid_types::Digest;
use fid_uuid::{uuid_v5, Uuid};
use std::collections::{BTreeMap, BTreeSet};

pub use fid_view_defs::scan::colormap as command_defs;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NonMonotonicEdges,
    TooManyBins,
    UnknownPalette,
    PaletteStepMismatch,
    BadUnit,
    UnknownField,
    BadSpec,
    ReplayMismatch,
}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Palette {
    pub id: String,
    pub version: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Stepped,
    Continuous,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    ClampHatch,
    Transparent,
    Neutral,
}
/// The distributed CVD palette has nine swatches. The five-bin panel
/// fixture uses its two endpoints, two midpoints, and neutral centre.
/// Neither resolution interpolates colours or alters the design tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Native,
    FiveStepCvd,
}

#[derive(Clone)]
pub struct Catalogue(std::sync::Arc<BTreeMap<Palette, (Mode, Vec<String>)>>);
impl Catalogue {
    fn build_shipped(resolution: Resolution) -> Result<Self> {
        let index = include_bytes!("../../../../design/tokens/palettes/catalogue.json");
        let V::Obj(root) = parse_with_limits(index, 32768, 5).map_err(|_| Error::UnknownPalette)? else {
            return Err(Error::UnknownPalette);
        };
        if root.get("format") != Some(&text("palette-catalogue@1")) {
            return Err(Error::UnknownPalette);
        }
        let Some(V::Arr(entries)) = root.get("palettes") else { return Err(Error::UnknownPalette) };
        let mut table = BTreeMap::new();
        for bytes in [
            include_bytes!("../../../../design/tokens/palettes/pal.step.cvd@1.json").as_slice(),
            include_bytes!("../../../../design/tokens/palettes/pal.step.tol@1.json").as_slice(),
            include_bytes!("../../../../design/tokens/palettes/pal.cont.seq-a@1.json").as_slice(),
            include_bytes!("../../../../design/tokens/palettes/pal.cont.seq-cvd@1.json").as_slice(),
        ] {
            let V::Obj(mut def) = parse_with_limits(bytes, 32768, 5).map_err(|_| Error::UnknownPalette)? else {
                return Err(Error::UnknownPalette);
            };
            let (Some(V::Str(id)), Some(V::Num(1.0)), Some(V::Str(kind)), Some(V::Arr(colors))) =
                (def.remove("id"), def.remove("version"), def.remove("kind"), def.remove("colors"))
            else {
                return Err(Error::UnknownPalette);
            };
            if !entries.contains(&text(&format!("{id}@1"))) {
                return Err(Error::UnknownPalette);
            }
            let mode = match kind.as_str() {
                "stepped" => Mode::Stepped,
                "continuous" => Mode::Continuous,
                _ => return Err(Error::UnknownPalette),
            };
            let mut list = colors
                .into_iter()
                .map(|x| if let V::Str(s) = x { Ok(s) } else { Err(Error::UnknownPalette) })
                .collect::<Result<Vec<_>>>()?;
            if id == "pal.step.cvd" && resolution == Resolution::FiveStepCvd {
                if list.len() != 9 {
                    return Err(Error::PaletteStepMismatch);
                }
                list = list.into_iter().step_by(2).collect();
            }
            table.insert(Palette { id, version: 1 }, (mode, list));
        }
        Ok(Self(std::sync::Arc::new(table)))
    }
    pub fn shipped(resolution: Resolution) -> Result<Self> {
        use std::sync::OnceLock;
        match resolution {
            Resolution::Native => {
                static NATIVE: OnceLock<Result<Catalogue>> = OnceLock::new();
                NATIVE.get_or_init(|| Self::build_shipped(Resolution::Native)).clone()
            }
            Resolution::FiveStepCvd => {
                static FIVE_STEP: OnceLock<Result<Catalogue>> = OnceLock::new();
                FIVE_STEP.get_or_init(|| Self::build_shipped(Resolution::FiveStepCvd)).clone()
            }
        }
    }
    pub fn colours(&self, p: &Palette) -> Option<&[String]> {
        self.0.get(p).map(|(_, c)| c.as_slice())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub mode: Mode,
    pub edges_m: Vec<String>,
    pub display_unit: LengthUnit,
    pub palette: Palette,
    pub out_of_range: Style,
    pub uncertainty_bands: Option<Vec<String>>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ColorMapSpec {
    id: Uuid,
    field: String,
    input: Input,
    canonical: Vec<u8>,
    digest: Digest,
}
impl ColorMapSpec {
    pub fn id(&self) -> Uuid {
        self.id
    }
    pub fn field(&self) -> &str {
        &self.field
    }
    pub fn input(&self) -> &Input {
        &self.input
    }
    pub fn digest(&self) -> Digest {
        self.digest
    }
    pub fn canonical_json(&self) -> &[u8] {
        &self.canonical
    }
}
fn text(s: &str) -> V {
    V::Str(s.into())
}
fn strings(a: &[String]) -> V {
    V::Arr(a.iter().cloned().map(V::Str).collect())
}
fn canonical(field: &str, s: &Input) -> Result<Vec<u8>> {
    let palette = V::Obj(BTreeMap::from([
        ("id".into(), text(&s.palette.id)),
        ("version".into(), V::Num(s.palette.version as f64)),
    ]));
    let mut map = BTreeMap::from([
        ("field".into(), text(field)),
        (
            "mode".into(),
            text(match s.mode {
                Mode::Stepped => "stepped",
                Mode::Continuous => "continuous",
            }),
        ),
        ("edges_m".into(), strings(&s.edges_m)),
        ("display_unit".into(), text(s.display_unit.symbol())),
        ("palette".into(), palette),
        (
            "out_of_range".into(),
            text(match s.out_of_range {
                Style::ClampHatch => "clamp_hatch",
                Style::Transparent => "transparent",
                Style::Neutral => "neutral",
            }),
        ),
    ]);
    if let Some(bands) = &s.uncertainty_bands {
        map.insert("uncertainty_bands".into(), strings(bands));
    }
    to_canonical_bytes(&V::Obj(map)).map_err(|_| Error::BadSpec)
}
fn validate(s: &Input, c: &Catalogue) -> Result<()> {
    if s.edges_m.len() >= 64 {
        return Err(Error::TooManyBins);
    }
    let mut prev = None;
    for edge in &s.edges_m {
        let d = Decimal::parse(edge).map_err(|_| Error::BadSpec)?;
        if prev.is_some_and(|p| !cmp_dec(&p, &d).is_lt()) {
            return Err(Error::NonMonotonicEdges);
        }
        prev = Some(d);
    }
    if let Some(v) = &s.uncertainty_bands {
        if v.len() > 128 {
            return Err(Error::BadSpec);
        }
        for x in v {
            Decimal::parse(x).map_err(|_| Error::BadSpec)?;
        }
    }
    let (mode, swatches) = c.0.get(&s.palette).ok_or(Error::UnknownPalette)?;
    if *mode != s.mode || (*mode == Mode::Stepped && swatches.len() != s.edges_m.len() + 1) {
        return Err(Error::PaletteStepMismatch);
    }
    Ok(())
}
pub fn to_band_set(spec: &ColorMapSpec) -> Result<BandSet> {
    let edges = spec
        .input
        .edges_m
        .iter()
        .map(|s| Decimal::parse(s).and_then(|x| x.to_f64()).map_err(|_| Error::BadSpec))
        .collect::<Result<Vec<_>>>()?;
    BandSet::new(edges, None, None).map_err(|_| Error::NonMonotonicEdges)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub field: String,
    pub input: Input,
    pub spec_id: Uuid,
    pub digest: Digest,
}
pub struct Maps {
    namespace: Uuid,
    fields: BTreeSet<String>,
    catalogue: Catalogue,
    specs: BTreeMap<String, ColorMapSpec>,
    journal: Vec<Entry>,
}
impl Maps {
    pub fn new(namespace: Uuid, fields: BTreeSet<String>, catalogue: Catalogue) -> Self {
        Self { namespace, fields, catalogue, specs: BTreeMap::new(), journal: Vec::new() }
    }
    pub fn get(&self, field: &str) -> Option<&ColorMapSpec> {
        self.specs.get(field)
    }
    pub fn journal(&self) -> &[Entry] {
        &self.journal
    }
    fn prepare(&self, field: &str, input: Input) -> Result<ColorMapSpec> {
        if !self.fields.contains(field) {
            return Err(Error::UnknownField);
        }
        validate(&input, &self.catalogue)?;
        let canonical = canonical(field, &input)?;
        let digest = Digest::from_bytes(digest_bytes(&canonical).0);
        let id = uuid_v5(&self.namespace, format!("view.set_colormap@1/{field}").as_bytes());
        Ok(ColorMapSpec { id, field: field.into(), input, canonical, digest })
    }
    pub fn set_colormap(&mut self, field: &str, input: Input) -> Result<Entry> {
        let s = self.prepare(field, input)?;
        let entry = Entry { field: s.field.clone(), input: s.input.clone(), spec_id: s.id, digest: s.digest };
        self.specs.insert(field.into(), s);
        self.journal.push(entry.clone());
        Ok(entry)
    }
    pub fn replay(&mut self, e: &Entry) -> Result<()> {
        let s = self.prepare(&e.field, e.input.clone())?;
        if s.digest != e.digest || s.id != e.spec_id {
            return Err(Error::ReplayMismatch);
        }
        let entry = Entry { field: s.field.clone(), input: s.input.clone(), spec_id: s.id, digest: s.digest };
        self.specs.insert(e.field.clone(), s);
        self.journal.push(entry);
        Ok(())
    }
    pub fn invoke_mcp(&mut self, tool: &str, params: &[u8]) -> Result<Entry> {
        if tool != "view_set_colormap" {
            return Err(Error::BadSpec);
        }
        let V::Obj(m) = parse_with_limits(params, 131072, 6).map_err(|_| Error::BadSpec)? else {
            return Err(Error::BadSpec);
        };
        let Some(V::Str(field)) = m.get("field") else { return Err(Error::UnknownField) };
        if m.len() != 2 {
            return Err(Error::BadSpec);
        }
        self.set_colormap(field, parse(m.get("spec").ok_or(Error::BadSpec)?)?)
    }
    /// The caller resolves a project-relative input through its file policy.
    pub fn invoke_cli(
        &mut self,
        group: &str,
        command: &str,
        args: &[&str],
        read: impl FnOnce(&str) -> Result<Vec<u8>>,
    ) -> Result<Entry> {
        if (group, command) != ("view", "set-colormap") {
            return Err(Error::BadSpec);
        }
        let (mut field, mut path, mut json) = (None, None, false);
        let mut it = args.iter().copied();
        while let Some(flag) = it.next() {
            match flag {
                "--field" if field.is_none() => field = Some(it.next().ok_or(Error::BadSpec)?),
                "--spec" if path.is_none() => path = Some(it.next().ok_or(Error::BadSpec)?),
                "--json" if !json => json = true,
                _ => return Err(Error::BadSpec),
            }
        }
        self.set_colormap_json(field.ok_or(Error::UnknownField)?, &read(path.ok_or(Error::BadSpec)?)?)
    }
    /// The CLI reads --spec through its file policy before dispatch.
    pub fn set_colormap_json(&mut self, field: &str, bytes: &[u8]) -> Result<Entry> {
        let v = parse_with_limits(bytes, 131072, 5).map_err(|_| Error::BadSpec)?;
        self.set_colormap(field, parse(&v)?)
    }
}
fn parse(v: &V) -> Result<Input> {
    let V::Obj(m) = v else { return Err(Error::BadSpec) };
    if m.keys().any(|k| {
        !matches!(k.as_str(), "mode" | "edges_m" | "display_unit" | "palette" | "out_of_range" | "uncertainty_bands")
    }) {
        return Err(Error::BadSpec);
    }
    let get = |k: &str| match m.get(k) {
        Some(V::Str(s)) => Ok(s.as_str()),
        _ => Err(Error::BadSpec),
    };
    let array = |k: &str| match m.get(k) {
        Some(V::Arr(a)) => a
            .iter()
            .map(|x| match x {
                V::Str(s) => Ok(s.clone()),
                _ => Err(Error::BadSpec),
            })
            .collect::<Result<Vec<_>>>(),
        _ => Err(Error::BadSpec),
    };
    let unit = get("display_unit")?;
    let display_unit = LengthUnit::ALL.into_iter().find(|u| u.symbol() == unit).ok_or(Error::BadUnit)?;
    let Some(V::Obj(p)) = m.get("palette") else { return Err(Error::UnknownPalette) };
    let (Some(V::Str(id)), Some(V::Num(version))) = (p.get("id"), p.get("version")) else {
        return Err(Error::UnknownPalette);
    };
    if p.len() != 2 || version.fract() != 0. || !(1.0..=u32::MAX as f64).contains(version) {
        return Err(Error::UnknownPalette);
    }
    Ok(Input {
        mode: match get("mode")? {
            "stepped" => Mode::Stepped,
            "continuous" => Mode::Continuous,
            _ => return Err(Error::BadSpec),
        },
        edges_m: array("edges_m")?,
        display_unit,
        palette: Palette { id: id.clone(), version: *version as u32 },
        out_of_range: match get("out_of_range")? {
            "clamp_hatch" => Style::ClampHatch,
            "transparent" => Style::Transparent,
            "neutral" => Style::Neutral,
            _ => return Err(Error::BadSpec),
        },
        uncertainty_bands: m.contains_key("uncertainty_bands").then(|| array("uncertainty_bands")).transpose()?,
    })
}

/// Register the immutable view payload used by view.set_colormap.
pub fn register(registry: &mut fid_project::ElementTypeRegistry) -> std::result::Result<(), fid_project::TreeError> {
    let schema = V::Obj(BTreeMap::from([
        ("type".into(), text("object")),
        (
            "required".into(),
            V::Arr(
                ["field", "mode", "edges_m", "display_unit", "palette", "out_of_range"].into_iter().map(text).collect(),
            ),
        ),
    ]));
    registry.register(fid_project::ElementTypeDef::new("view.color_map_spec", schema, "colormap")?)
}
