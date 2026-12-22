//! Capture command declarations (`VIZ.CAPTURE`): the scripted animation and the internal segment
//! attachment.
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};

pub const RENDER_ANIMATION: &str = "capture.render_animation@1";
pub const TAKE_SCREENSHOT: &str = "capture.take_screenshot@1";
pub const EXPORT_MEDIA: &str = "capture.export_media@1";
pub const ATTACH_SEGMENT: &str = "capture.attach_segment@1";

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

struct Spec {
    id: &'static str,
    title: &'static str,
    about: &'static str,
    determinism: &'static str,
    surfaces: &'static [&'static str],
    /// Writes files into an export root (W1); otherwise a project change (W2).
    exports: bool,
    params: V,
    result: V,
}
fn def(d: Spec) -> Result<CommandDef, DefError> {
    let projection = if d.surfaces.contains(&"mcp") { "exposed" } else { "never" };
    CommandDef::from_value(obj([
        ("id", s(d.id)),
        ("major", V::Num(1.)),
        ("title", s(d.title)),
        ("description", s(d.about)),
        ("determinism", s(d.determinism)),
        ("side_effect", s(if d.exports { "W1" } else { "W2" })),
        ("idempotency", s("none")),
        ("undo", s(if d.exports { "not_undoable" } else { "head_move" })),
        ("effects", list(&["ProjectOperation"])),
        ("algorithms", list(&[])),
        ("preconditions", list(&[])),
        ("exposure", list(d.surfaces)),
        ("mcp_projection", s(projection)),
        ("human_only", V::Bool(false)),
        ("cli_bare", V::Bool(false)),
        ("network", s("none")),
        ("web", s("available")),
        ("fs_effect", s(if d.exports { "write_root" } else { "none" })),
        ("params_schema", d.params),
        ("result_schema", d.result),
        ("lifecycle", obj([("since", s("2026-12-22")), ("state", s("active"))])),
    ]))
}

fn animation() -> Spec {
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
        exports: false,
        params: record(
            &["width", "height"],
            [
                ("turntable", field("boolean", "Turn the start view about an axis.")),
                ("axis", field("string", "Turntable axis in metres as x,y,z:dx,dy,dz.")),
                ("angle", field("string", "Total turntable angle in decimal degrees.")),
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
                    ]),
                ),
                ("frames_per_segment", count(2., 1e9, "Frames from one view of the path to the next.")),
                ("width", count(1., 65536., "Image width in pixels, 16 to 8192.")),
                ("height", count(1., 65536., "Image height in pixels, 16 to 8192.")),
                ("background", field("string", "theme, transparent or solid:#rrggbb. Default theme.")),
                ("supersample", count(1., 4., "Render this many times larger and average down. Default 1.")),
                (
                    "field",
                    field("string", "Show the actual geometry of this deviation field in its committed colour map."),
                ),
                ("legend", field("boolean", "Draw the legend of the colour map. Needs field.")),
                (
                    "video_fps",
                    count(1., 60., "Also encode the frames at this rate and attach the video segments to the journal."),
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
            ],
        ),
    }
}
fn screenshot() -> Spec {
    let overlays = obj([
        ("type", s("object")),
        ("additionalProperties", V::Bool(false)),
        ("description", s("What is drawn over the geometry. The legend needs field.")),
        (
            "properties",
            obj([
                ("legend", field("boolean", "Draw the legend of the colour map.")),
                ("labels", field("boolean", "Draw the active labels.")),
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
        exports: false,
        params: record(
            &["width", "height"],
            [
                ("view", field("string", "Viewport, named view or fit:<standard view>. Default main.")),
                ("width", count(1., 65536., "Image width in pixels, 16 to 8192.")),
                ("height", count(1., 65536., "Image height in pixels, 16 to 8192.")),
                ("background", field("string", "theme, transparent or solid:#rrggbb. Default theme.")),
                ("supersample", count(1., 4., "Render this many times larger and average down. Default 1.")),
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
        about: "Internal: written by the video pipeline for every stored segment. Never invoked by a surface.",
        determinism: "D0",
        surfaces: &[],
        exports: false,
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
        exports: true,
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
            [(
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
            )],
        ),
    }
}
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    [animation(), attach(), export(), screenshot()].into_iter().map(def).collect()
}
