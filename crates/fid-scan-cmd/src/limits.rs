//! Limits for the deviations of a comparison (spec node `SCAN.CMP.BAND`, REQ-007 to REQ-011): a lower and an upper one,
//! of which one can be missing. A project keeps them beside the comparison, whose values they never change, and counts
//! the points above, below and within them whenever it is asked. That is a statement about points and decides nothing
//! about the part (D-130).
use super::*;
use fid_scan_cmp::DevStatus;

pub const SPECS: &[Spec] = &[
    Spec {
        id: "compare.set_limits",
        title: "Set the limits of a comparison and count the points outside",
        fields: &[("field", "id"), ("lower?", "number"), ("upper?", "number")],
    },
    Spec { id: "compare.remove_limits", title: "Remove the limits of a comparison", fields: &[("field", "id")] },
    Spec {
        id: "compare.show_limits",
        title: "Show the limits of a comparison and the points outside",
        fields: &[("field", "id")],
    },
];

/// How the points are counted.
pub const ALGORITHM: &str = "scan.cmp_limits.count@1.0.0";

/// The lower and the upper limit of a deviation in metres; at least one is there, and they do not cross.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    lower: Option<f64>,
    upper: Option<f64>,
}
impl Band {
    pub fn new(lower: Option<f64>, upper: Option<f64>) -> Result<Band> {
        let refused = |why: &str| Err(Error::with("scan.cmp.invalid_limits", why.into()));
        if [lower, upper].into_iter().flatten().any(|x| !x.is_finite()) {
            return refused("a limit has to be a finite length");
        }
        match (lower, upper) {
            (None, None) => refused("give --lower, --upper or both, each with its unit, such as --upper 0.1mm"),
            (Some(l), Some(u)) if l > u => refused("--lower is above --upper"),
            // One zero, whatever its sign.
            _ => Ok(Band { lower: lower.map(|x| x + 0.), upper: upper.map(|x| x + 0.) }),
        }
    }
    /// The limits as a person reads them: "-0.1 to +0.1 mm", or the one that there is.
    pub fn words(&self) -> String {
        match (self.lower, self.upper) {
            (Some(l), Some(u)) => format!("{} to {} mm", millimetres(l), millimetres(u)),
            (one, other) => one.or(other).map_or_else(String::new, |x| format!("{} mm", millimetres(x))),
        }
    }
    /// The same for a table, where nothing else says which one it is.
    pub fn stated(&self) -> String {
        match (self.lower, self.upper) {
            (Some(_), None) => format!("at least {}", self.words()),
            (None, Some(_)) => format!("at most {}", self.words()),
            _ => self.words(),
        }
    }
    /// What falls away when `new` takes the place of these limits, as sentences.
    fn lost(&self, new: Option<&Band>) -> Vec<String> {
        let limits = |b: Option<&Band>| b.map_or([None; 2], |b| [b.lower, b.upper]);
        let both = [("lower", self.lower), ("upper", self.upper)].into_iter().zip(limits(new));
        let gone = both.filter_map(|((name, was), now)| was.filter(|_| now.is_none()).map(|x| (name, x)));
        gone.map(|(name, x)| format!("The {name} limit {} mm was removed.", millimetres(x))).collect()
    }
    pub fn lower(&self) -> Option<f64> {
        self.lower
    }
    pub fn upper(&self) -> Option<f64> {
        self.upper
    }
}

/// How the points of a comparison lie to its limits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub above: u64,
    pub below: u64,
    /// Also those exactly on a limit.
    pub within: u64,
    /// Compared points without a deviation. They are never within the limits.
    pub no_deviation: u64,
    /// Those of them for which the search for the nearest place had no answer.
    pub no_answer: u64,
    /// Points that a selection kept out; they are in none of the other numbers.
    pub left_out: u64,
}
impl Counts {
    fn of(field: &fid_scan_cmp::DeviationField, band: &Band) -> Counts {
        let mut out = Counts { no_answer: field.not_judged().len() as u64, ..Counts::default() };
        for (value, status) in field.values().iter().zip(field.statuses()) {
            let place = match status {
                DevStatus::Valid if band.upper.is_some_and(|u| *value > u) => &mut out.above,
                DevStatus::Valid if band.lower.is_some_and(|l| *value < l) => &mut out.below,
                DevStatus::Valid => &mut out.within,
                DevStatus::NoMatch => &mut out.no_deviation,
                DevStatus::Excluded => &mut out.left_out,
            };
            *place += 1;
        }
        out
    }
    pub fn outside(&self) -> u64 {
        self.above + self.below
    }
    /// All compared points, also those without a deviation.
    pub fn of_all(&self) -> u64 {
        self.outside() + self.within + self.no_deviation
    }
    fn with_deviation(&self) -> u64 {
        self.outside() + self.within
    }
    /// One line for a report, such as "28 of 31,204 (20 above, 8 below); 3 have no deviation".
    pub fn outside_words(&self) -> String {
        let mut out = format!("{} of {}", grouped(self.outside()), grouped(self.of_all()));
        if self.outside() > 0 {
            out.push_str(&format!(" ({} above, {} below)", grouped(self.above), grouped(self.below)));
        }
        match self.no_deviation {
            0 => {}
            1 => out.push_str("; 1 has no deviation"),
            n => out.push_str(&format!("; {} have no deviation", grouped(n))),
        }
        out
    }
    /// The sentences for a person, with lengths in millimetres. They never say that something is good.
    pub fn words(&self, band: &Band) -> String {
        let (all, outside) = (self.with_deviation(), self.outside());
        let mut out = Vec::new();
        if 2 * all < self.of_all() {
            out.push(format!("Only {} of {} points have a deviation.", grouped(all), grouped(self.of_all())));
        }
        if all > 0 {
            let of = format!("{} {} with a deviation", grouped(all), if all == 1 { "point" } else { "points" });
            let how = match (band.lower, band.upper) {
                (Some(_), None) => "below",
                (None, Some(_)) => "above",
                _ => "outside",
            };
            let mut said = match outside {
                0 => format!("None of the {of} lies {how} {}", band.words()),
                1 => format!("1 of the {of} lies {how} {}", band.words()),
                n => format!("{} of the {of} lie {how} {}", grouped(n), band.words()),
            };
            if how == "outside" && outside > 0 {
                said.push_str(&format!(": {} above, {} below", grouped(self.above), grouped(self.below)));
            }
            out.push(format!("{said}."));
        }
        match self.no_deviation {
            0 => {}
            1 => out.push("1 point has no deviation and is not among those within.".to_owned()),
            n => out.push(format!("{} points have no deviation and are not among those within.", grouped(n))),
        }
        out.push("This counts points; it decides nothing about the part.".to_owned());
        out.join(" ")
    }
}
/// A limit in millimetres with its sign, to a nanometre.
fn millimetres(metres: f64) -> String {
    let shown = format!("{:+.6}", metres * 1e3);
    let shown = shown.trim_end_matches('0').trim_end_matches('.');
    if matches!(shown, "+0" | "-0") { "0" } else { shown }.to_owned()
}
/// With a comma between thousands.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The parameters of a comparison without the limits that were given with it, and the limits. The comparison is the
/// same one with and without them.
pub fn split(params: &CValue) -> (CValue, Option<CValue>) {
    let CValue::Obj(all) = params else { return (params.clone(), None) };
    let mut rest = all.clone();
    let limits: BTreeMap<String, CValue> =
        ["lower", "upper"].into_iter().filter_map(|k| Some((k.to_owned(), rest.remove(k)?))).collect();
    (CValue::Obj(rest), (!limits.is_empty()).then_some(CValue::Obj(limits)))
}
/// Whether a command compares and takes limits with it.
pub fn takes(command: &str) -> bool {
    matches!(command, "compare.surface_cad" | "compare.surface_actual")
}

/// Refuses limits that cannot be, before anything is measured for them.
pub fn check(limits: &BTreeMap<String, CValue>) -> Result<()> {
    let one = |k: &str| match limits.get(k) {
        None => Ok(None),
        Some(CValue::Num(x)) => Ok(Some(*x)),
        Some(_) => Err(Error::new("scan.cmp.invalid_limits")),
    };
    Band::new(one("lower")?, one("upper")?).map(|_| ())
}

/// The limits in the parameters of a command.
pub(super) fn given(a: &Args) -> Result<Band> {
    let one = |k: &str| a.has(k).then(|| a.num(k)).transpose();
    Band::new(one("lower")?, one("upper")?)
}

impl Project {
    fn compared(&self, id: Uuid) -> Result<&fid_scan_cmp::DeviationField> {
        match self.elements.get(&id) {
            Some(Element::Field { field, .. }) => Ok(field),
            _ => Err(Error::with("scan.cmp.field_not_found", format!("the project has no comparison {id}"))),
        }
    }
    /// The limits of a comparison and how its points lie to them; `None` without limits, or without the comparison.
    pub fn within_limits(&self, field: Uuid) -> Option<(Band, Counts)> {
        let band = self.limits.get(&field)?;
        Some((*band, Counts::of(self.compared(field).ok()?, band)))
    }
    fn answer(&self, field: Uuid) -> CValue {
        let id = ("field", text(&field.to_string()));
        let Some((band, n)) = self.within_limits(field) else { return obj([id, ("limits", CValue::Null)]) };
        let num = |n: u64| CValue::Num(n as f64);
        obj([
            id,
            ("limits", obj([("lower", sect::optional(band.lower)), ("upper", sect::optional(band.upper))])),
            (
                "points",
                obj([
                    ("of", num(n.of_all())),
                    ("above", num(n.above)),
                    ("below", num(n.below)),
                    ("outside", num(n.outside())),
                    ("within", num(n.within)),
                    ("no_deviation", num(n.no_deviation)),
                    ("no_answer", num(n.no_answer)),
                    ("left_out", num(n.left_out)),
                ]),
            ),
            ("text", text(&n.words(&band))),
        ])
    }

    /// Sets `limits` for the comparison that `result` made, and says so in its report. The parameters of the command
    /// that does so.
    pub fn limit_result(&mut self, result: &mut CValue, limits: BTreeMap<String, CValue>) -> Result<CValue> {
        let made = || {
            let CValue::Obj(all) = &*result else { return None };
            let CValue::Arr(rows) = all.get("outputs")? else { return None };
            let CValue::Obj(row) = rows.first()? else { return None };
            row.get("element").cloned()
        };
        let mut params = limits;
        params.insert("field".into(), made().ok_or_else(bad)?);
        let params = CValue::Obj(params);
        let spec = SPECS.first().ok_or_else(bad)?;
        let answer = self.run_limits(spec.id, &Args::new(spec, &params)?)?;
        if let CValue::Obj(all) = result {
            if let Some(CValue::Obj(report)) = all.get_mut("report") {
                report.insert("limits".into(), answer);
            }
        }
        Ok(params)
    }

    /// Runs one of [`SPECS`].
    pub(super) fn run_limits(&mut self, id: &str, a: &Args) -> Result<CValue> {
        let field = a.id("field")?;
        self.compared(field)?;
        let before = match id {
            "compare.set_limits" => self.limits.insert(field, given(a)?),
            "compare.remove_limits" => {
                let none = || Error::with("scan.cmp.no_limits", format!("the comparison {field} has no limits"));
                Some(self.limits.remove(&field).ok_or_else(none)?)
            }
            _ => None,
        };
        let mut answer = self.answer(field);
        // Who only wants to change one limit has to see that the other one is gone.
        let lost = before.map_or_else(Vec::new, |b| b.lost(self.limits.get(&field)));
        if let (CValue::Obj(all), false) = (&mut answer, lost.is_empty()) {
            let after = if let Some(CValue::Str(s)) = all.get("text") { Some(s.clone()) } else { None };
            all.insert("text".into(), text(&lost.into_iter().chain(after).collect::<Vec<_>>().join(" ")));
        }
        Ok(answer)
    }

    /// What a recorded command did to the limits, also while its comparison cannot be read: made again it keeps them.
    /// Whether it is one of these commands.
    pub fn restore_limits(&mut self, command: &str, params: &CValue) -> Result<bool> {
        let Some(spec) = SPECS.iter().find(|s| s.id == command && !s.reads()) else { return Ok(false) };
        let a = Args::new(spec, params)?;
        let field = a.id("field")?;
        if spec.id == "compare.set_limits" {
            self.limits.insert(field, given(&a)?);
        } else {
            self.limits.remove(&field);
        }
        Ok(true)
    }
}
