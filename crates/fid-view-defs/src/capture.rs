//! Capture command declarations (`VIZ.CAPTURE`): the scripted animation and the internal segment
//! attachment.
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};

pub const RENDER_ANIMATION: &str = "capture.render_animation@1";
pub const TAKE_SCREENSHOT: &str = "capture.take_screenshot@1";
pub const EXPORT_MEDIA: &str = "capture.export_media@1";
pub const ATTACH_SEGMENT: &str = "capture.attach_segment@1";
pub const ATTACH_TRACK: &str = "capture.attach_track_segment@1";
pub const START_RECORDING: &str = "capture.start_recording@1";
pub const STOP_RECORDING: &str = "capture.stop_recording@1";
pub const GET_RECORDING_STATUS: &str = "capture.get_recording_status@1";
pub const VERIFY_MEDIA: &str = "capture.verify_media@1";

fn s(t: &str) -> V {
    V::Str(t.into())
}
fn list(a: &[&str]) -> V {
    V::Arr(a.iter().map(|x| s(x)).collect())
}
fn obj<const N: usize>(fields: [(&str, V); N]) -> V {
    V::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
fn field(kind: &str, about: &str) -> V {
    obj([("type", s(kind)), ("description", s(about))])
}
fn count(min: f64, max: f64, about: &str) -> V {
    obj([("type", s("integer")), ("minimum", V::Num(min)), ("maximum", V::Num(max)), ("description", s(about))])
}
fn record<const N: usize>(required: &[&str], fields: [(&str, V); N]) -> V {
    obj([
        ("type", s("object")),
        ("required", list(required)),
        ("properties", obj(fields)),
        ("additionalProperties", V::Bool(false)),
    ])
}

#[derive(Clone, Copy, PartialEq)]
enum Effect {
    /// Reads only.
    R0,
    /// Writes files into an export root.
    W1,
    /// Changes the project.
    W2,
    /// Changes the project, and only a person decides it. An agent files a request.
    Person,
}
struct Spec {
    id: &'static str,
    title: &'static str,
    about: &'static str,
    determinism: &'static str,
    surfaces: &'static [&'static str],
    effect: Effect,
    params: V,
    result: V,
}
fn def(d: Spec) -> Result<CommandDef, DefError> {
    let projection = match d.effect {
        _ if !d.surfaces.contains(&"mcp") => "never",
        Effect::Person => "request_only",
        _ => "exposed",
    };
    CommandDef::from_value(obj([
        ("id", s(d.id)),
        ("major", V::Num(1.)),
        ("title", s(d.title)),
        ("description", s(d.about)),
        ("determinism", s(d.determinism)),
        (
            "side_effect",
            s(match d.effect {
                Effect::R0 => "R0",
                Effect::W1 => "W1",
                Effect::W2 | Effect::Person => "W2",
            }),
        ),
        ("idempotency", s("none")),
        ("undo", s(if d.effect == Effect::W2 { "head_move" } else { "not_undoable" })),
        ("effects", list(if d.effect == Effect::R0 { &[] } else { &["ProjectOperation"] })),
        ("algorithms", list(&[])),
        ("preconditions", list(&[])),
        ("exposure", list(d.surfaces)),
        ("mcp_projection", s(projection)),
        ("human_only", V::Bool(d.effect == Effect::Person)),
        ("cli_bare", V::Bool(false)),
        ("network", s("none")),
        ("web", s("available")),
        ("fs_effect", s(if d.effect == Effect::W1 { "write_root" } else { "none" })),
        ("params_schema", d.params),
        ("result_schema", d.result),
        ("lifecycle", obj([("since", s("2026-12-22")), ("state", s("active"))])),
    ]))
}

/// Set when the command is done but media of it could not be attached to the journal.
fn unattached() -> V {
    field("string", "Why media could not be attached to the journal. Absent when all of it was.")
}
fn notes() -> V {
    obj([
        ("type", s("array")),
        (
            "description",
            s("What is doubtful about the picture, such as a rough or outdated alignment. It is drawn too."),
        ),
        ("items", field("string", "Note.")),
    ])
}
/// For a grey print, and for those who cannot tell the colours apart.
fn below() -> (&'static str, V) {
    (
        "mark_below_nominal",
        field(
            "boolean",
            "Put level lines on every surface whose band of the key lies below nominal, for a grey print. The colours \
             stay as they are and the key says what the lines are. From 1600 pixels of width on the lines are 0.5 to 1 mm \
             apart in a print 16 cm wide, and wider apart in smaller pictures; a smaller place can be without one. It \
             needs a colour map with bands. Points are too small for lines, and the \
             picture says so. Default false.",
        ),
    )
}
fn look() -> [(&'static str, V); 3] {
    [
        (
            "look",
            obj([
                ("type", s("string")),
                ("enum", list(&["measuring", "realistic"])),
                (
                    "description",
                    s("How it is drawn. realistic: metal in a lit room, to look at and not to measure with. Colours \
                       of a comparison are never lit, and the picture says which look it has. Default measuring."),
                ),
            ]),
        ),
        (
            "all_colours",
            field(
                "boolean",
                "With look realistic: draw every value in the colour of the key. Without it, what lies within the \
                 middle band of the key is metal, and the key says so.",
            ),
        ),
        (
            "contact_shadow",
            field(
                "boolean",
                "With look realistic: a faint shadow on the background under the part. It is not in the data, and the \
                 picture says so. Default: on for a part alone, off where deviations are shown. None from below, \
                 over a transparent background or where a part is cut.",
            ),
        ),
    ]
}
fn animation() -> Spec {
    let [look, all_colours, contact_shadow] = look();
    let segment = record(
        &["seq", "segment", "manifest"],
        [
            ("seq", count(0., 4096., "Position in the recording.")),
            ("segment", field("string", "SHA-256 of the WebM file.")),
            ("manifest", field("string", "SHA-256 of the segment manifest.")),
        ],
    );
    Spec {
        id: "capture.render_animation",
        title: "Render a turntable or a camera path",
        about: "Renders a scripted camera animation headlessly and stores the frames and one manifest in the project. \
                Give either turntable with axis, angle and frames, or views with frames_per_segment.",
        determinism: "D1",
        surfaces: &["cli", "mcp"],
        effect: Effect::W2,
        params: record(
            &["width", "height"],
            [
                ("turntable", field("boolean", "Turn the start view about an axis.")),
                ("axis", field("string", "Turntable axis: a point of it and its direction, for example 10mm,0mm,5mm:0,0,1. Units: m, cm, mm, um, \
                         in. In a stored command a number without a unit is in metres; the command line asks for the unit.")),
                ("angle", field("string", "Total turntable angle in degrees, a number without a unit, for example 360.")),
                ("frames", count(1., 1e9, "Number of turntable frames, at most 3600.")),
                (
                    "start_view",
                    field(
                        "string",
                        "Viewport, named view, or fit:<standard view> to frame what is shown. Default main.",
                    ),
                ),
                (
                    "views",
                    obj([
                        ("type", s("array")),
                        ("items", field("string", "Viewport, named view or fit:<standard view>.")),
                        ("minItems", V::Num(2.)),
                        ("maxItems", V::Num(64.)),
                        ("description", s("The views the camera flies through, in this order.")),
                    ]),
                ),
                ("frames_per_segment", count(2., 1e9, "Frames from one view of the path to the next.")),
                ("width", count(1., 65536., "Image width in pixels, 16 to 8192.")),
                ("height", count(1., 65536., "Image height in pixels, 16 to 8192.")),
                ("background", field("string", "theme, transparent or solid:#rrggbb. Default theme.")),
                ("supersample", count(1., 4., "Render this many times larger and average down. Default 1.")),
                look,
                all_colours,
                contact_shadow,
                below(),
                (
                    "field",
                    field("string", "Show the actual geometry of this deviation field in its committed colour map."),
                ),
                (
                    "fields",
                    obj([
                        ("type", s("array")),
                        ("items", field("string", "Deviation field.")),
                        ("minItems", V::Num(2.)),
                        ("maxItems", V::Num(8.)),
                        ("description", s("Show these deviation fields in turn, each in an equal part of the frames.")),
                    ]),
                ),
                ("legend", field("boolean", "Draw the legend of the colour map. Needs field or fields.")),
                (
                    "video_fps",
                    count(1., 60., "Also encode the frames for playback at this rate and attach the video segments to the journal. Refused by a build without a video encoder."),
                ),
            ],
        ),
        result: record(
            &["manifest_digest", "frame_count"],
            [
                ("manifest_digest", field("string", "SHA-256 of the frame manifest.")),
                ("frame_count", count(1., 3600., "Stored frames.")),
                ("recording_id", field("string", "Recording the video segments belong to.")),
                ("segments", obj([("type", s("array")), ("items", segment)])),
                ("notes", notes()),
                ("unattached", unattached()),
            ],
        ),
    }
}
/// What `fit:best` chose.
fn direction() -> V {
    let place = record(
        &["deviation_m", "field", "sight"],
        [
            ("field", field("string", "Comparison that it belongs to.")),
            (
                "deviation_m",
                obj([
                    ("type", s("number")),
                    ("description", s("Deviation, positive above nominal.")),
                    ("x-quantity", s("length")),
                    ("x-unit", s("m")),
                ]),
            ),
            (
                "sight",
                obj([
                    ("type", s("string")),
                    ("enum", list(&["seen", "far_side", "hidden"])),
                    (
                        "description",
                        s("How it is seen: far_side points away from the viewer, hidden has something in front of it."),
                    ),
                ]),
            ),
        ],
    );
    let mut all = record(
        &["from", "places"],
        [
            ("from", field("string", "Corner where the camera stands, for example +x+y-z.")),
            (
                "places",
                obj([
                    ("type", s("array")),
                    (
                        "description",
                        s("Of each comparison shown the largest deviation above and the largest below nominal, the farthest from nominal first."),
                    ),
                    ("items", place),
                ]),
            ),
        ],
    );
    if let V::Obj(o) = &mut all {
        o.insert("description".into(), s("Only with view fit:best: from where the picture was taken."));
    }
    all
}
fn screenshot() -> Spec {
    let [look, all_colours, contact_shadow] = look();
    let overlays = obj([
        ("type", s("object")),
        ("additionalProperties", V::Bool(false)),
        ("description", s("What is drawn over the geometry. The legend needs field.")),
        (
            "properties",
            obj([
                ("legend", field("boolean", "Draw the legend of the colour map.")),
                (
                    "labels",
                    field(
                        "boolean",
                        "Draw the labels on the field beside the part, each with a line to its point. Needs field. \
                         A label says when a surface hides its point. The points of a cloud hide nothing, so of two \
                         that lie over each other the picture does not say which is in front.",
                    ),
                ),
            ]),
        ),
    ]);
    Spec {
        id: "capture.take_screenshot",
        title: "Take a screenshot",
        about: "Renders a viewport or a saved view headlessly and stores the PNG and a manifest that binds it to the \
                scene, view, colour map and legend it shows.",
        determinism: "D1",
        surfaces: &["cli", "mcp"],
        effect: Effect::W2,
        params: record(
            &["width", "height"],
            [
                (
                    "view",
                    field(
                        "string",
                        "Viewport, named view or fit:<standard view>. fit:best looks from the one of eight corners that \
                         shows the largest deviations above and below nominal and most of the front; the answer says \
                         which one. Where a comparison is shown it needs field. Default main.",
                    ),
                ),
                ("width", count(1., 65536., "Image width in pixels, 16 to 8192.")),
                ("height", count(1., 65536., "Image height in pixels, 16 to 8192.")),
                ("background", field("string", "theme, transparent or solid:#rrggbb. Default theme.")),
                ("supersample", count(1., 4., "Render this many times larger and average down. Default 1.")),
                look,
                all_colours,
                contact_shadow,
                below(),
                (
                    "field",
                    field("string", "Show the actual geometry of this deviation field in its committed colour map."),
                ),
                ("overlays", overlays),
            ],
        ),
        result: record(
            &["image_digest", "manifest_digest", "mono_ns"],
            [
                ("direction", direction()),
                ("unattached", unattached()),
                ("notes", notes()),
                ("image_digest", field("string", "SHA-256 of the stored PNG.")),
                ("manifest_digest", field("string", "SHA-256 of the image manifest.")),
                ("mono_ns", field("string", "Monotonic time of the journal's clock, in nanoseconds.")),
            ],
        ),
    }
}
fn attach() -> Spec {
    Spec {
        id: "capture.attach_segment",
        title: "Attach a video segment",
        about:
            "Internal: the program calls it for every video segment that it stored, of a recording or of a film. It \
                takes nothing that a caller attaches itself.",
        determinism: "D0",
        surfaces: &["mcp"],
        effect: Effect::W2,
        params: record(
            &["recording_id", "seq", "segment", "manifest", "source"],
            [
                ("recording_id", field("string", "Recording the segment belongs to.")),
                ("seq", count(0., 4_294_967_295., "Position in the recording.")),
                ("segment", field("string", "SHA-256 of the WebM file.")),
                ("manifest", field("string", "SHA-256 of the segment manifest.")),
                (
                    "source",
                    obj([
                        ("type", s("string")),
                        ("enum", list(&["viewport", "window", "animation"])),
                        ("description", s("Where the frames came from.")),
                    ]),
                ),
            ],
        ),
        result: record(&["segment"], [("segment", field("string", "SHA-256 of the attached segment."))]),
    }
}
fn attach_track() -> Spec {
    Spec {
        id: "capture.attach_track_segment",
        title: "Attach a view-track segment",
        about: "Internal: written by a recording for every stored segment of its view track. Never invoked by a \
                surface.",
        determinism: "D0",
        surfaces: &[],
        effect: Effect::W2,
        params: record(
            &["recording_id", "viewport", "seq", "segment"],
            [
                ("recording_id", field("string", "Recording the segment belongs to.")),
                ("viewport", field("string", "Viewport that was sampled.")),
                ("seq", count(0., 4_294_967_295., "Position in the track of this viewport.")),
                ("segment", field("string", "SHA-256 of the fid-viewtrack@1 file.")),
            ],
        ),
        result: record(&["segment"], [("segment", field("string", "SHA-256 of the attached segment."))]),
    }
}
fn started_by() -> V {
    obj([
        ("type", s("string")),
        ("enum", list(&["person", "script", "assistant", "policy"])),
        ("description", s("Who started the recording. policy: it is mandated on this computer.")),
    ])
}
fn sources(min: f64) -> V {
    obj([
        ("type", s("array")),
        ("items", obj([("type", s("string")), ("enum", list(&["view_track", "viewport_video", "window_video"]))])),
        ("minItems", V::Num(min)),
        ("maxItems", V::Num(3.)),
        ("description", s("What is recorded.")),
    ])
}
fn start() -> Spec {
    let id = || field("string", "Recording ID.");
    Spec {
        id: "capture.start_recording",
        title: "Start a recording",
        about:
            "Starts recording the named sources into the project, as far as the policy of this computer allows. Only a \
                person starts one; an agent's call becomes a request. Every window shows that it runs, with a \
                place to stop it. Without that sign no pictures are recorded. Only windows of this program, no sound, and \
                nothing leaves this computer.",
        determinism: "D0",
        surfaces: &["cli", "mcp"],
        effect: Effect::Person,
        params: record(
            &["sources"],
            [("sources", sources(1.)), ("viewport", field("string", "Viewport to record. Default: all."))],
        ),
        result: record(
            &["recording_id", "sources", "started_by", "started_mono_ns"],
            [
                ("started_by", started_by()),
                ("assistant", field("string", "Name that the assistant is connected under.")),
                ("unattached", unattached()),
                ("recording_id", id()),
                ("sources", sources(1.)),
                ("viewport", field("string", "Viewport that is recorded.")),
                ("started_mono_ns", field("string", "Monotonic start time of the journal's clock, in nanoseconds.")),
                (
                    "retain_until",
                    field("string", "UTC time until which the recording is kept, if the policy sets one."),
                ),
            ],
        ),
    }
}
fn stop() -> Spec {
    Spec {
        id: "capture.stop_recording",
        title: "Stop the recording",
        about:
            "Stops the active recording and lists every segment attached to it. Only a person stops one, and nobody \
                while the policy of this computer mandates recording.",
        determinism: "D0",
        surfaces: &["cli", "mcp"],
        effect: Effect::Person,
        params: record(&[], []),
        result: record(
            &["recording_id", "segments", "stopped_mono_ns"],
            [
                ("recording_id", field("string", "Recording ID.")),
                (
                    "segments",
                    obj([("type", s("array")), ("items", field("string", "SHA-256 of an attached segment."))]),
                ),
                (
                    "missing",
                    obj([
                        ("type", s("array")),
                        ("description", s("Segments that were recorded and lost.")),
                        (
                            "items",
                            record(
                                &["source", "seq", "why"],
                                [
                                    ("source", field("string", "What was recorded.")),
                                    ("seq", count(0., 4_294_967_295., "Position in the recording.")),
                                    ("why", field("string", "Why it is lost.")),
                                ],
                            ),
                        ),
                    ]),
                ),
                (
                    "missing_total",
                    count(1., 4_294_967_295., "All lost segments. The list names the first thousand of them."),
                ),
                (
                    "unfinished",
                    obj([
                        ("type", s("array")),
                        ("description", s("Sources that did not finish in time. Their last segments may follow.")),
                        ("items", field("string", "Source.")),
                    ]),
                ),
                ("unattached", unattached()),
                ("stopped_mono_ns", field("string", "Monotonic stop time of the journal's clock, in nanoseconds.")),
            ],
        ),
    }
}
fn status() -> Spec {
    Spec {
        id: "capture.get_recording_status",
        title: "Get the recording status",
        about: "Says whether a recording is active, what it records, since when, and whether the policy mandates it.",
        determinism: "D0",
        surfaces: &["cli", "mcp"],
        effect: Effect::R0,
        params: record(&[], []),
        result: record(
            &["active", "sources", "segment_count", "mandated"],
            [
                ("active", field("boolean", "Whether a recording is active.")),
                (
                    "interrupted",
                    field(
                        "string",
                        "Recording that its process never stopped. It is over; stopping it closes its entry.",
                    ),
                ),
                (
                    "stopping",
                    field(
                        "boolean",
                        "Nothing is recorded any more, but segments wait to be stored. Stop it again after that.",
                    ),
                ),
                ("mandated", field("boolean", "Whether the policy mandates recording.")),
                ("not_recorded", field("string", "Why what the policy mandates cannot be recorded now.")),
                ("sources", sources(0.)),
                ("segment_count", count(0., 9e15, "Segments attached so far.")),
                ("started_by", started_by()),
                ("assistant", field("string", "Name that the assistant is connected under.")),
                ("unattached", unattached()),
                ("recording_id", field("string", "Recording ID.")),
                ("started_mono_ns", field("string", "Monotonic start time of the journal's clock, in nanoseconds.")),
            ],
        ),
    }
}
fn verify() -> Spec {
    let state = |about: &str| {
        obj([("type", s("string")), ("enum", list(&["ok", "tampered", "missing"])), ("description", s(about))])
    };
    let rows = |row: V| obj([("type", s("array")), ("items", row)]);
    let seq = || count(0., 4_294_967_295., "Position in the recording.");
    let source = || field("string", "Where the frames came from.");
    Spec {
        id: "capture.verify_media",
        title: "Verify recorded media",
        about: "Checks the journal chain, then every attached segment of a recording and its manifest against the \
                digests in the journal. Reports each as ok, tampered or missing, and missing sequence numbers.",
        determinism: "D0",
        surfaces: &["cli", "mcp"],
        effect: Effect::R0,
        params: record(&["recording"], [("recording", field("string", "Recording ID."))]),
        result: record(
            &["chain", "segments", "gaps"],
            [
                (
                    "chain",
                    obj([
                        ("type", s("string")),
                        ("enum", list(&["ok", "chain_invalid"])),
                        ("description", s("Whether the journal verifies. If not, no segment is reported.")),
                    ]),
                ),
                (
                    "segments",
                    rows(record(
                        &["source", "seq", "segment"],
                        [
                            ("source", source()),
                            ("seq", seq()),
                            ("segment", state("The stored segment.")),
                            ("manifest", state("The stored segment manifest, when the entry names one.")),
                        ],
                    )),
                ),
                ("gaps", rows(record(&["source", "seq"], [("source", source()), ("seq", seq())]))),
            ],
        ),
    }
}
fn export() -> Spec {
    let pattern = |kind: &str, pattern: &str, about: &str| {
        obj([("type", s(kind)), ("pattern", s(pattern)), ("maxLength", V::Num(65536.)), ("description", s(about))])
    };
    Spec {
        id: "capture.export_media",
        title: "Export recorded media",
        about: "Copies stored frames, video segments, their manifests and the journal into an approved local export \
                root. Never overwrites a file.",
        determinism: "D0",
        surfaces: &["cli", "mcp"],
        effect: Effect::W1,
        params: record(
            &["root", "items"],
            [
                ("root", pattern("string", "^[A-Za-z0-9_-]{1,64}$", "ID of an approved export root. Never a path.")),
                (
                    "items",
                    pattern(
                        "string",
                        "^(all|(journal|sha256:[0-9a-f]{64})(,(journal|sha256:[0-9a-f]{64}))*)$",
                        "all, or a comma-separated list of journal, animation manifest digests and segment digests.",
                    ),
                ),
            ],
        ),
        result: record(
            &["files"],
            [
                ("unattached", unattached()),
                (
                    "files",
                    obj([
                        ("type", s("array")),
                        (
                            "items",
                            record(
                                &["name", "digest"],
                                [
                                    ("name", field("string", "File name in the root.")),
                                    ("digest", field("string", "SHA-256 of the file.")),
                                ],
                            ),
                        ),
                    ]),
                ),
            ],
        ),
    }
}
/// A first call of the command, for its help. The words in capitals stand for the caller's own values.
/// Those that no surface offers have none.
fn example(id: &str) -> Option<V> {
    let size = || [("width", V::Num(1280.)), ("height", V::Num(720.))].map(|(k, v)| (k.to_owned(), v));
    let mut call = std::collections::BTreeMap::new();
    let mut set = |name: &str, v: V| call.insert(name.to_owned(), v);
    match id {
        "capture.take_screenshot" => {
            set("view", s("fit:isometric"));
        }
        "capture.render_animation" => {
            set("views", list(&["fit:front", "fit:isometric"]));
            set("frames_per_segment", V::Num(48.));
        }
        "capture.start_recording" => {
            set("sources", list(&["view_track"]));
        }
        "capture.verify_media" => {
            set("recording", s("RECORDING_ID"));
        }
        "capture.export_media" => {
            set("root", s("EXPORT_ROOT"));
            set("items", s("all"));
        }
        "capture.stop_recording" | "capture.get_recording_status" => {}
        _ => return None,
    }
    if ["capture.take_screenshot", "capture.render_animation"].contains(&id) {
        call.extend(size());
    }
    Some(V::Obj(call))
}

pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    [animation(), attach(), export(), screenshot(), verify(), attach_track(), start(), stop(), status()]
        .into_iter()
        .map(|mut spec| {
            if let (V::Obj(params), Some(example)) = (&mut spec.params, example(spec.id)) {
                params.insert("examples".to_owned(), V::Arr(vec![example]));
            }
            def(spec)
        })
        .collect()
}
