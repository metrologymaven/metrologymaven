//! The definitions of the commands.

use fid_canon::CValue;
use fid_fit_cmd::defs::{angle, described, digest, id, length, object, ratio, saying, strs, three, MAX_GIVEN};
use fid_fit_cmd::{num, nums, obj, text};
use fid_registry::{CommandDef, DefError};

fn bounded(schema: CValue, [low, high]: [f64; 2]) -> CValue {
    match schema {
        CValue::Obj(mut o) => {
            o.insert("minimum".to_owned(), num(low));
            o.insert("maximum".to_owned(), num(high));
            CValue::Obj(o)
        }
        other => other,
    }
}

/// A standard uncertainty in metres. Zero is refused by the handler, which says why.
fn uncertainty(d: &str) -> CValue {
    bounded(saying(length(), d), [0.0, MAX_GIVEN])
}

/// A standard uncertainty in radians, at most one.
fn tilt(d: &str) -> CValue {
    bounded(saying(angle(), d), [0.0, 1.0])
}

fn matching(pattern: &str, d: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(pattern)), ("description", text(d))])
}

fn list(d: &str) -> CValue {
    let item = obj([("type", text("string"))]);
    obj([("type", text("array")), ("items", item), ("description", text(d))])
}

fn params_schema() -> CValue {
    // A first call, for the help. The words in capitals stand for the caller's own values.
    let u_point = obj([("unit", text("mm")), ("value", text("0.005"))]);
    let example = obj([("element", text("CIRCLE_ID")), ("name", text("bore-ls")), ("u_point", u_point)]);
    let mut schema = object(
        &["element", "name", "u_point"],
        vec![
            ("element", id("The fitted circle.")),
            ("name", matching("^[a-z0-9][a-z0-9-]{0,63}$", "The name of the new model, for example bore-ls.")),
            ("semver", matching("^[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}$", "The version of the new model, 1.0.0 if left out. A changed model needs a new one.")),
            ("u_common", uncertainty("The standard uncertainty of an error that all points share, outwards or inwards for all of them, for example from the calibration of the stylus. Left out if there is none.")),
            ("u_point", uncertainty("The standard uncertainty of one measured point along the radius, without the part that all points share. Not an expanded uncertainty and not a permissible error of a length.")),
        ],
    );
    if let CValue::Obj(o) = &mut schema {
        o.insert("examples".to_owned(), CValue::Arr(vec![example]));
    }
    schema
}

fn result_schema() -> CValue {
    object(
        &[
            "assumptions",
            "doubts",
            "factor",
            "interpretation",
            "largest_gap",
            "map",
            "model",
            "model_digest",
            "points",
            "reference",
            "u_diameter",
        ],
        vec![
            ("assumptions", list("What the model takes for granted. Read it before you use the model.")),
            ("doubts", list("What speaks against the given uncertainty.")),
            ("factor", saying(ratio(), "The standard uncertainty of the diameter over that of a point, for independent errors. It is large if the points cover a small part of the circle.")),
            ("interpretation", described("string", "provisional: no uncertainty expert has reviewed these rules.")),
            ("largest_gap", saying(angle(), "The largest angle between neighbouring points, seen from the centre.")),
            ("map", list("What to give unc.bind_model@1 as map: the diameter is the measured value.")),
            ("model", described("string", "The text of the model, for unc.create_model@1.")),
            ("model_digest", digest("SHA-256 of the model.")),
            ("out_of_plane", saying(length(), "How far the points lie from the plane of the circle, as a standard deviation. Missing with three points.")),
            ("points", described("integer", "How many points the circle was fitted to.")),
            ("reference", described("string", "What to give unc.bind_model@1 as model, once it is stored.")),
            ("scatter", saying(length(), "How far the points scatter about the circle, as a standard deviation. Missing with three points.")),
            ("u_diameter", saying(length(), "The standard uncertainty of the diameter from this model.")),
        ],
    )
}

/// The parameters that both commands for two features have.
fn pair_params(own: Vec<(&'static str, CValue)>, required: &[&'static str]) -> CValue {
    let mut all = vec![
        ("correlation", bounded(saying(ratio(), "The correlation between the errors of the two features, along the line between them or in the plane of the angle: 0 if they share nothing, close to 1 if they share nearly everything, for example the same setup and frame. The project does not know it, so there is no default."), [-1.0, 1.0])),
        ("first", id("The one feature.")),
        ("name", matching("^[a-z0-9][a-z0-9-]{0,63}$", "The name of the new model, for example hole-distance.")),
        ("second", id("The other feature.")),
        ("semver", matching("^[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}$", "The version of the new model, 1.0.0 if left out. A changed model needs a new one.")),
    ];
    all.extend(own);
    all.sort_by_key(|(key, _)| *key);
    // The correlation is checked by the handler, which says what it depends on.
    object(&[&["first", "name", "second"], required].concat(), all)
}

fn pair_result(own: Vec<(&'static str, CValue)>, required: &[&'static str]) -> CValue {
    let mut all = vec![
        ("assumptions", list("What the model takes for granted. Read it before you use the model.")),
        ("doubts", list("What speaks against what was stated.")),
        ("interpretation", described("string", "provisional: no uncertainty expert has reviewed these rules.")),
        (
            "map",
            list(
                "What to give unc.bind_model@1 as map: the distance, the angle or the deviation is the measured value.",
            ),
        ),
        ("model", described("string", "The text of the model, for unc.create_model@1.")),
        ("model_digest", digest("SHA-256 of the model.")),
        ("reference", described("string", "What to give unc.bind_model@1 as model, once it is stored.")),
    ];
    let mut keys: Vec<&str> = all.iter().map(|(key, _)| *key).chain(required.iter().copied()).collect();
    all.extend(own);
    all.sort_by_key(|(key, _)| *key);
    keys.sort_unstable();
    object(&keys, all)
}

fn distance_params() -> CValue {
    let own = vec![
        ("tilt", tilt("The standard uncertainty of the direction of the plane, the second one of two. Needed if the plane is used away from the centre of its points.")),
        ("u_first", uncertainty("The standard uncertainty of the first feature: of the position of a point or centre in any one direction, or of the height of a plane at the centre of its points.")),
        ("u_second", uncertainty("The same of the second feature.")),
    ];
    pair_params(own, &["u_first", "u_second"])
}

fn distance_result() -> CValue {
    let own = vec![
        ("distance", saying(length(), "The distance between the two features in the project. Compare it with the measured value that the model is bound to.")),
        ("lever", saying(length(), "How far from the centre of its points the plane is used. Missing without a plane.")),
        ("u_distance", saying(length(), "The standard uncertainty of the distance from this model.")),
    ];
    pair_result(own, &["distance", "u_distance"])
}

fn angle_params() -> CValue {
    let own = vec![
        (
            "tilt_first",
            tilt("The standard uncertainty of the direction of the first feature, in any one plane through it."),
        ),
        ("tilt_second", tilt("The same of the second feature.")),
    ];
    pair_params(own, &["tilt_first", "tilt_second"])
}

fn angle_result() -> CValue {
    let own = vec![
        ("angle", saying(angle(), "The angle between the two features in the project, 0 to 90 degrees. Compare it with the measured value that the model is bound to.")),
        ("u_angle", saying(angle(), "The standard uncertainty of the angle from this model.")),
    ];
    pair_result(own, &["angle", "u_angle"])
}

fn cmm_params() -> CValue {
    let task = obj([
        ("type", text("string")),
        ("enum", strs(&["length", "diameter"])),
        ("description", text("What is measured.")),
    ]);
    object(
        &["e0", "name", "task", "u_repeat"],
        vec![
            ("at", uncertainty("A length to show the limit and the standard uncertainty for. It changes nothing in the model, which follows the measured value.")),
            ("e0", matching("^[^\\x00-\\x1f]{1,64}$", "The length error E0,MPE as the datasheet has it, with its unit and with L in mm: 1.5 um, 1.5 + L/333 um or 0.0015 + L/333000 mm. Without um or mm it is refused. It is the one for a stylus offset of 0.")),
            ("name", matching("^[a-z0-9][a-z0-9-]{0,63}$", "The name of the new model, for example cmm-2-lengths.")),
            ("p_size", uncertainty("The size error of the single-stylus test, P_Size.Sph.1x25:SS:Tact,MPE. For a diameter only, and needed there.")),
            ("semver", matching("^[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}$", "The version of the new model, 1.0.0 if left out. A changed model needs a new one.")),
            ("source", matching("^[^\\x00-\\x1f]{1,200}$", "Which datasheet or test report the numbers are from.")),
            ("task", task),
            ("u_repeat", uncertainty("The standard uncertainty from repeating the measurement on this part, for example the scatter of ten repetitions.")),
        ],
    )
}

fn cmm_result() -> CValue {
    let own = vec![
        ("at", saying(length(), "The length of the numbers beside it. Missing if none was given.")),
        ("limit", saying(length(), "The limit of the length error there.")),
        ("terms", list("What the length error is at 100 mm, then each term of the datasheet with its clause and what is assumed about it.")),
        ("u", saying(length(), "The standard uncertainty there.")),
    ];
    pair_result(own, &["terms"])
}

fn stack_params() -> CValue {
    let one_of = |all: &[&str], d: &str| obj([("type", text("string")), ("enum", strs(all)), ("description", text(d))]);
    let whole = |d: &str, low: f64, high: f64| {
        obj([("type", text("integer")), ("minimum", num(low)), ("maximum", num(high)), ("description", text(d))])
    };
    let limit = |d: &str| matching("^ *[+-]?[0-9.]{1,20} *$", d);
    let mut chain = described("string", "The dimensions, separated by semicolons or line ends. Each is a sign, a name, the nominal value and the deviations: + housing 50 +0.2 -0; - ring 20 +-0.1. There are only + and - and no factors: name a dimension twice as a1 and a2. A word at the end, normal or rectangular, is the distribution of that one.");
    if let CValue::Obj(o) = &mut chain {
        o.insert("minLength".to_owned(), num(1.0));
        o.insert("maxLength".to_owned(), num(8000.0));
    }
    object(
        &["chain", "unit"],
        vec![
            ("chain", chain),
            ("distribution", one_of(&["normal", "rectangular"], "The distribution of every dimension without a word of its own. By default normal, with three standard deviations to each end of the tolerance.")),
            ("lower", limit("The lower limit of the sum, in unit.")),
            ("seed", whole("The seed of the trials, by default 1. The same seed gives the same answer.", 0.0, 4_294_967_295.0)),
            ("trials", whole("How many trials, by default 100000.", 10_000.0, 1_000_000.0)),
            ("unit", one_of(&["mm", "um", "m", "in"], "The unit of all numbers of the chain and of the limits.")),
            ("upper", limit("The upper limit of the sum, in unit.")),
        ],
    )
}

fn stack_result() -> CValue {
    let range = |d: &str| {
        let within = described("boolean", "Whether the whole range is within the limits. Missing without limits, and for trials that are too close to a limit to say.");
        let ends = vec![
            ("high", saying(length(), "The highest value.")),
            ("low", saying(length(), "The lowest value.")),
            ("within_limits", within),
        ];
        saying(object(&["high", "low"], ends), d)
    };
    let row = object(
        &["name", "variance_part", "worst_case_part"],
        vec![
            ("name", described("string", "The dimension.")),
            ("variance_part", saying(ratio(), "Its part of the variance of the sum, 1 for all of it.")),
            ("worst_case_part", saying(ratio(), "Its part of the width of the worst case.")),
        ],
    );
    let many = |item: CValue, d: &str| obj([("type", text("array")), ("items", item), ("description", text(d))]);
    object(
        &[
            "assumptions",
            "dimensions",
            "interpretation",
            "limits",
            "middle",
            "nominal",
            "printout",
            "rss",
            "seed",
            "trials",
            "trials_made",
            "worst_case",
        ],
        vec![
            ("assumptions", list("What each way takes for granted.")),
            ("dimensions", many(row, "How much each dimension matters.")),
            ("interpretation", described("string", "provisional: no expert has reviewed these rules.")),
            ("limits", many(length(), "The limits that were given, the lower one first.")),
            ("middle", saying(length(), "The sum of the middles of the tolerances.")),
            ("nominal", saying(length(), "The sum of the nominal values.")),
            (
                "outside",
                saying(
                    ratio(),
                    "The part of the trials outside the limits. Missing without limits and if there is none.",
                ),
            ),
            (
                "outside_at_most",
                saying(ratio(), "If no trial is outside: the bound that their number allows, at 95 %."),
            ),
            (
                "outside_at_least",
                saying(ratio(), "If every trial is outside: the bound that their number allows, at 95 %."),
            ),
            ("outside_u", saying(ratio(), "The standard uncertainty of that part, from the number of trials.")),
            ("printout", list("The answer as a table in the unit of the call.")),
            ("rss", range("By root sum of squares.")),
            ("seed", described("integer", "The seed of the trials.")),
            ("trials", range("99.73 % of the trials.")),
            ("trials_made", described("integer", "How many trials.")),
            ("worst_case", range("By worst case.")),
        ],
    )
}

/// The definitions of the commands.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    [
        command(
            "unc.derive_circle_model",
            "Make the uncertainty model of a fitted circle",
            "Makes the Uncertainty Model of the diameter of a least-squares circle of the project from the points it was fitted to and the standard uncertainty of one point. Returns the text of the model and how to bind it. Nothing is stored. The answer says what is assumed, first of all that the errors of the points are independent.",
            params_schema(),
            result_schema(),
        ),
        command(
            "unc.derive_distance_model",
            "Make the uncertainty model of a distance",
            "Makes the Uncertainty Model of the distance between two features of the project from the standard uncertainty of each and the correlation of their errors, which has to be stated. The features are fitted points, centres of circles and spheres, and least-squares planes. Returns the text of the model and how to bind it. Nothing is stored. A distance close to zero is refused.",
            distance_params(),
            distance_result(),
        ),
        command(
            "unc.derive_angle_model",
            "Make the uncertainty model of an angle",
            "Makes the Uncertainty Model of the angle between two planes, lines or cylinders of the project from the standard uncertainty of each direction and the correlation of their errors, which has to be stated. Returns the text of the model and how to bind it. Nothing is stored. Nearly parallel features are refused.",
            angle_params(),
            angle_result(),
        ),
        command(
            "unc.derive_cmm_model",
            "Make the uncertainty model of a CMM from its datasheet",
            "Makes the Uncertainty Model of a length or a diameter measured on a tactile CMM from the length error in its datasheet and the repeatability on the part. One model serves every length, because the error follows the measured value. Returns the text of the model and how to bind it. Nothing is stored. The limits are claims of the maker, and how they are used is provisional.",
            cmm_params(),
            cmm_result(),
        ),
        command(
            "unc.derive_place_model",
            "Make the uncertainty model of a deviation on a scan",
            "Makes the Uncertainty Model of the deviation along the normal at one place of a scan from what somebody states: the noise there, the uncertainty of the alignment and of a registration, whose shift and turn it carries to the place, and the errors of scanner and surface. Refused if the alignment is not stated, or whether there was a registration, with where to find the numbers. Returns the text of the model and how to bind it. Nothing is stored. The model is for one scan and one alignment.",
            place_params(),
            place_result(),
        ),
        command(
            "unc.compute_stack",
            "Add up a chain of tolerances",
            "Adds up a chain of dimensions with their tolerances, for example the gap that is left between parts, by worst case, by root sum of squares and by random trials side by side, says what each of them assumes and which dimension matters most, and with limits how many of the sums lie outside. Nothing is stored.",
            stack_params(),
            stack_result(),
        ),
    ]
    .into_iter()
    .collect()
}

fn place_params() -> CValue {
    let about = |d: &str| three(length(), d);
    let turned = |d: &str| three(angle(), d);
    let which = |d: &str| matching("^[^\\x00-\\x1f]{1,200}$", d);
    let choice = |all: &[&str], d: &str| obj([("type", text("string")), ("enum", strs(all)), ("description", text(d))]);
    object(
        &["alignment", "name", "normal", "place", "scan"],
        vec![
            ("alignment", which("Which alignment placed the scan, as you call it. It is written down and not looked up. The model is for this one only.")),
            ("centre", about("Where the shift and the turn of the alignment are independent, along the axes of the frame of the nominal geometry; for a best fit about the centre of the points that were aligned. A wrong centre gives a wrong uncertainty without a word.")),
            ("name", matching("^[a-z0-9][a-z0-9-]{0,63}$", "The name of the new model, for example door-p17.")),
            ("normal", three(ratio(), "The direction of the surface there, along which the deviation is. Any length but zero.")),
            ("place", about("The place on the nominal geometry. The model is for this place only: a turn counts more the farther a place is from the centre.")),
            // The handler says what is missing, that it is not zero and where a person finds it.
            ("registration", choice(&["none", "stated"], "Whether the scan was put together from several views. none: it is one view. stated: with registration_centre, registration_shift and registration_turn, for one registration; add the squares of several one after the other first. It has to be said, because it is not zero.")),
            ("registration_centre", about("The same as centre for the registration, also along the axes of the nominal geometry and not of the scanner.")),
            ("registration_shift", about("The same as shift for the registration.")),
            ("registration_turn", turned("The same as turn for the registration.")),
            ("scan", which("Which scan, as you call it. It is written down and not looked up. The model is for this one only.")),
            ("semver", matching("^[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}$", "The version of the new model, 1.0.0 if left out. A changed model needs a new one.")),
            ("shift", about("The standard uncertainty of the position of the aligned scan along each axis, at centre. Without it there is no model, because it is not zero. Scan and align the same part again from the start, ten times or more, and take the standard deviations; with fewer the uncertainty is too small. Aligning the same scan again shows nothing, and the residual of a fit is no uncertainty.")),
            ("turn", turned("The standard uncertainty of its direction about each axis.")),
            ("u_noise", uncertainty("The standard uncertainty of the deviation at this place from the scan alone, for example the scatter of the points about a flat piece. Not divided by their number, unless their errors are independent. An error limit of a datasheet is no standard uncertainty: divide a plus-minus limit by 1.73; one with a length in it needs the length put in first.")),
            ("u_scanner", uncertainty("The standard uncertainty of the scanner over its volume, which neighbouring points share. A datasheet has it as sphere spacing or length error, a limit that is divided by 1.73. If left out, the answer says that it is not in the model.")),
            ("u_surface", uncertainty("The standard uncertainty from the surface, such as the thickness of a layer of spray. If left out, the answer says that it is not in the model.")),
        ],
    )
}

fn place_result() -> CValue {
    let part = |d: &str| saying(length(), d);
    let own = vec![
        ("lever", part("How far the place is from the centre of the alignment.")),
        ("registration_lever", part("How far it is from that of the registration. Missing without one.")),
        ("u_alignment", part("The part of the alignment in the standard uncertainty of the deviation.")),
        ("u_deviation", part("The standard uncertainty of the deviation from this model.")),
        ("u_noise", part("The part of the noise.")),
        ("u_registration", part("The part of the registration. Missing without one.")),
        ("u_scanner", part("The part of the scanner, if it was given.")),
        ("u_surface", part("The part of the surface, if it was given.")),
    ];
    pair_result(own, &["lever", "u_alignment", "u_deviation", "u_noise"])
}

/// A length or an angle with its unit, as a person types it.
fn typed(value: &str, unit: &str) -> CValue {
    obj([("unit", text(unit)), ("value", text(value))])
}

/// A first call, for the help. The words in capitals stand for the caller's own values.
fn example(id: &str) -> CValue {
    let pair = |name: &str, more: [(&str, CValue); 3]| {
        let mut call = vec![("first", text("ELEMENT_ID")), ("name", text(name)), ("second", text("ELEMENT_ID"))];
        call.extend(more);
        CValue::Obj(call.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    };
    match id {
        "unc.derive_circle_model" => {
            obj([("element", text("ELEMENT_ID")), ("name", text("bore-diameter")), ("u_point", typed("1", "um"))])
        }
        "unc.derive_distance_model" => pair(
            "hole-distance",
            [("correlation", num(0.0)), ("u_first", typed("1", "um")), ("u_second", typed("1", "um"))],
        ),
        "unc.derive_angle_model" => pair(
            "face-angle",
            [
                ("correlation", num(0.0)),
                ("tilt_first", typed("0.00001", "rad")),
                ("tilt_second", typed("0.00001", "rad")),
            ],
        ),
        "unc.derive_place_model" => {
            let each = |value: &str, unit: &str| CValue::Arr(vec![typed(value, unit); 3]);
            let at = |x: &str| CValue::Arr([x, "0", "0"].map(|v| typed(v, "mm")).to_vec());
            obj([
                ("alignment", text("best-fit-1")),
                ("centre", at("0")),
                ("name", text("door-p17")),
                ("normal", nums(&[0.0, 0.0, 1.0])),
                ("place", at("200")),
                ("registration", text("none")),
                ("scan", text("door-scan-3")),
                ("shift", each("0.005", "mm")),
                ("turn", each("0.003", "deg")),
                ("u_noise", typed("0.01", "mm")),
            ])
        }
        "unc.compute_stack" => obj([
            ("chain", text("+ housing 50 +0.2 -0; - ring 20 +-0.1; - shaft 29.5 +-0.1")),
            ("lower", text("0.2")),
            ("unit", text("mm")),
        ]),
        _ => obj([
            ("e0", text("1.5 + L/333 um")),
            ("name", text("cmm-length")),
            ("task", text("length")),
            ("u_repeat", typed("0.2", "um")),
        ]),
    }
}

fn command(
    id: &str,
    title: &str,
    description: &str,
    mut params: CValue,
    result: CValue,
) -> Result<CommandDef, DefError> {
    if let CValue::Obj(schema) = &mut params {
        schema.insert("examples".to_owned(), CValue::Arr(vec![example(id)]));
    }
    CommandDef::from_value(obj([
        ("id", text(id)),
        ("major", num(1.0)),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text("R1")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-22"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
    .map(fid_registry::say_units)
}
