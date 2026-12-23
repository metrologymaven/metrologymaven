//! Spec leaf VIZ.RENDER.FRAME.GRAPH: backend order and selection against a scripted fake
//! adapter source (AC-2, AC-3, AC-5), the policy reader on the shipped and recorded policy
//! files, pass registration (AC-4), and one real frame of `fixtures/viz/golden-cube` on the
//! software adapter with ID and depth readback (AC-1). Expected pixels, IDs and depths come
//! from `fixtures/viz/golden-cube/make_fixtures.py` (independent Python reference).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_render::frame::graph::{
    crop_rows, instance_backends, order_or_software, padded_bytes_per_row, pick_adapter, policy_order,
    policy_order_from_file, resolve_order, select, select_excluding, AdapterChoice, AdapterSource, Attempt, Backend,
    FrameGraph, FrameTargets, GraphError, Host, Pass, PassContext, PassDecl, PassId, PassList, PolicyError,
    ProbeExclusions, Rect, TargetId, WgpuSource, BACKEND_SETTING, COLOUR, DEPTH, ID, ID_FORMAT, REASON_CHOICE_ABSENT,
    REASON_NOT_COMPILED, REASON_NOT_IN_INSTANCE, REASON_NO_ADAPTER, REASON_NO_BACKEND_FOR_TARGET,
    REASON_NO_CPU_ADAPTER, REASON_ONLY_CPU, REASON_PROBE_FAILED, REASON_PROBE_TIMEOUT,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(p: &str) -> Vec<u8> {
    std::fs::read(root().join(p)).unwrap()
}

fn host(os: &str, arch: &str) -> Host {
    Host { os: os.into(), arch: arch.into() }
}

/// A scripted adapter source: each backend yields its scripted result; unscripted backends
/// have no adapter. Records every request.
struct Fake {
    script: BTreeMap<Backend, Result<&'static str, &'static str>>,
    calls: std::cell::RefCell<Vec<(Backend, Option<AdapterChoice>)>>,
}

impl Fake {
    fn new(script: &[(Backend, Result<&'static str, &'static str>)]) -> Fake {
        Fake { script: script.iter().cloned().collect(), calls: Default::default() }
    }
}

impl AdapterSource for Fake {
    type Adapter = &'static str;
    fn request(&self, b: Backend, c: Option<&AdapterChoice>) -> Result<&'static str, String> {
        self.calls.borrow_mut().push((b, c.cloned()));
        match self.script.get(&b) {
            Some(Ok(a)) => Ok(a),
            Some(Err(e)) => Err((*e).to_string()),
            None => Err("no adapter".into()),
        }
    }
}

#[test]
fn shipped_policy_gives_each_host_its_row() {
    let bytes = fixture("platform/gpu-policy.toml");
    let b = |s: &str| Backend::parse(s).unwrap();
    assert_eq!(policy_order(&bytes, &host("windows", "x86_64")).unwrap(), [b("dx12"), b("vulkan"), b("software")]);
    assert_eq!(policy_order(&bytes, &host("linux", "x86_64")).unwrap(), [b("vulkan"), b("software")]);
    assert_eq!(policy_order(&bytes, &host("linux", "aarch64")).unwrap(), [b("vulkan"), b("software")]);
    assert_eq!(policy_order(&bytes, &host("macos", "aarch64")).unwrap(), [b("metal"), b("software")]);
    let missing = policy_order(&bytes, &host("macos", "x86_64")).unwrap_err();
    assert_eq!(missing, PolicyError::NoRow { os: "macos".into(), arch: "x86_64".into() });
    // Safe default of PLAT.GPU.POLICY: no row (or no valid file) means software only.
    assert_eq!(order_or_software(Err(missing.clone())), (vec![Backend::Software], Some(missing)));
    let from_file = policy_order_from_file(&root().join("platform/gpu-policy.toml"), &host("linux", "x86_64"));
    assert_eq!(from_file.unwrap(), [Backend::Vulkan, Backend::Software]);
    assert!(matches!(policy_order_from_file(&root().join("no/such.toml"), &Host::current()), Err(PolicyError::Io(_))));
}

/// A malformed policy text and the check its error must pass.
type PolicyCase = (&'static str, fn(&PolicyError) -> bool);

/// Review of #368: every row is checked; a backend listed twice and a row not ending in
/// `software` are schema errors (REQ-PLAT.GPU.POLICY-004), so `order_or_software` falls back.
const MORE_CASES: &[PolicyCase] = &[
    (
        "schema_version = 1
[[row]]
os='linux'
arch='x86_64'
backends=['vulkan','vulkan','software']",
        |e| matches!(e, PolicyError::Schema(_)),
    ),
    (
        "schema_version = 1
[[row]]
os='linux'
arch='x86_64'
backends=['vulkan','gl']",
        |e| matches!(e, PolicyError::Schema(_)),
    ),
    (
        "schema_version = 1
[[row]]
os='linux'
arch='x86_64'
backends=['vulkan','software']
[[row]]
os='windows'
arch='x86_64'
backends=['dx13','software']",
        |e| *e == PolicyError::UnknownBackend("dx13".into()),
    ),
    (
        "schema_version = 1
[[row]]
os='linux'
arch='x86_64'
backends=['vulkan','software']
[[row]]
os='windows'
arch='x86_64'
backends=['dx12']",
        |e| matches!(e, PolicyError::Schema(_)),
    ),
];

#[test]
fn malformed_policies_are_refused() {
    let h = host("linux", "x86_64");
    let cases: &[PolicyCase] = &[
        ("schema_version = 2\n[[row]]\nos='linux'\narch='x86_64'\nbackends=['vulkan']", |e| {
            matches!(e, PolicyError::Schema(_))
        }),
        ("[[row]]\nos='linux'\narch='x86_64'\nbackends=['vulkan']", |e| matches!(e, PolicyError::Schema(_))),
        ("schema_version = 1\nschema_version = 1", |e| matches!(e, PolicyError::Parse(_))),
        ("schema_version = 1\n[[row]]\nos='linux'\narch='x86_64'\nbackends=['vulcan','software']", |e| {
            *e == PolicyError::UnknownBackend("vulcan".into())
        }),
        ("schema_version = 1\n[[row]]\nos='linux'\narch='x86_64'\nbackends=[]", |e| {
            matches!(e, PolicyError::Schema(_))
        }),
        ("schema_version = 1\n[[row]]\nos='linux'\nbackends=['gl']", |e| matches!(e, PolicyError::Schema(_))),
        ("schema_version = 1\n[[row]]\nos='linux'\narch='x86_64'\nbackends=[1]", |e| {
            matches!(e, PolicyError::Schema(_))
        }),
    ];
    for (text, ok) in cases.iter().chain(MORE_CASES) {
        let e = policy_order(text.as_bytes(), &h).unwrap_err();
        assert!(ok(&e), "{text}: {e:?}");
    }
    let dup = policy_order(&fixture("fixtures/viz/frame-graph/policy-duplicate-row.toml"), &h).unwrap_err();
    assert_eq!(dup, PolicyError::DuplicateRow { os: "linux".into(), arch: "x86_64".into() });
    let big = vec![b' '; fid_render::frame::graph::backend::MAX_POLICY_BYTES + 1];
    assert_eq!(policy_order(&big, &h).unwrap_err(), PolicyError::TooLarge);
    assert!(matches!(policy_order(&[0xff, 0xfe], &h).unwrap_err(), PolicyError::Parse(_)));
}

/// AC-2: the recorded policy lists [vulkan, gl]; Vulkan has no adapter, so GL is selected and
/// Vulkan's failure reason is recorded.
#[test]
fn ac2_falls_back_to_gl_and_records_the_vulkan_reason() {
    let policy =
        policy_order(&fixture("fixtures/viz/frame-graph/policy-vulkan-gl.toml"), &host("linux", "x86_64")).unwrap();
    assert_eq!(policy, [Backend::Vulkan, Backend::Gl, Backend::Software]);
    let fake = Fake::new(&[(Backend::Vulkan, Err("vkEnumeratePhysicalDevices: 0 devices")), (Backend::Gl, Ok("gl0"))]);
    let order = resolve_order(&policy, None, None).unwrap();
    let s = select(&fake, &order, None).unwrap();
    assert_eq!((s.backend, s.adapter), (Backend::Gl, "gl0"));
    assert_eq!(s.tried, [Attempt { backend: Backend::Vulkan, reason: "vkEnumeratePhysicalDevices: 0 devices".into() }]);
}

/// AC-3: no adapters at all: `NoAdapter` names every backend tried, in order, with its reason.
#[test]
fn ac3_no_adapter_names_every_backend_tried() {
    let fake = Fake::new(&[(Backend::Dx12, Err("no DXGI adapter")), (Backend::Software, Err("no CPU adapter"))]);
    let order = [Backend::Dx12, Backend::Vulkan, Backend::Software];
    let e = select(&fake, &order, None).unwrap_err();
    let GraphError::NoAdapter { tried } = &e else { panic!("{e:?}") };
    let got: Vec<(Backend, &str)> = tried.iter().map(|a| (a.backend, a.reason.as_str())).collect();
    assert_eq!(
        got,
        [(Backend::Dx12, "no DXGI adapter"), (Backend::Vulkan, "no adapter"), (Backend::Software, "no CPU adapter")]
    );
    let text = e.to_string();
    assert!(text.starts_with("no_adapter"), "{text}");
    for b in ["dx12", "vulkan", "software"] {
        assert!(text.contains(b), "{text}");
    }
    assert_eq!(select(&fake, &[], None).unwrap_err(), GraphError::NoAdapter { tried: vec![] });
}

/// AC-5: `viz.render.backend = gl` makes GL first even when the policy prefers another backend;
/// an injected adapter choice comes before the setting; `auto` keeps the policy order.
#[test]
fn ac5_setting_and_choice_override_the_policy() {
    assert_eq!(BACKEND_SETTING, "viz.render.backend");
    let policy = [Backend::Vulkan, Backend::Software];
    let fake = Fake::new(&[(Backend::Vulkan, Ok("vk0")), (Backend::Gl, Ok("gl0")), (Backend::Dx12, Ok("dx0"))]);
    let order = resolve_order(&policy, Some("gl"), None).unwrap();
    assert_eq!(order, [Backend::Gl, Backend::Vulkan, Backend::Software]);
    assert_eq!(select(&fake, &order, None).unwrap().backend, Backend::Gl);
    assert_eq!(resolve_order(&policy, Some("auto"), None).unwrap(), policy);
    assert_eq!(resolve_order(&policy, None, None).unwrap(), policy);
    assert_eq!(resolve_order(&policy, Some("vulkan"), None).unwrap(), policy);
    assert_eq!(resolve_order(&policy, Some("GL"), None).unwrap_err(), GraphError::BadSetting("GL".into()));
    let choice = AdapterChoice { backend: Backend::Dx12, vendor: Some(0x1414), device: Some(0x8c), name: None };
    let order = resolve_order(&policy, Some("gl"), Some(&choice)).unwrap();
    assert_eq!(order, [Backend::Dx12, Backend::Gl, Backend::Vulkan, Backend::Software]);
    let s = select(&fake, &order, Some(&choice)).unwrap();
    assert_eq!(s.backend, Backend::Dx12);
    // The choice is passed only with its own backend.
    let calls = fake.calls.borrow();
    assert_eq!(calls.last().unwrap(), &(Backend::Dx12, Some(choice.clone())));
    drop(calls);
    let fake = Fake::new(&[(Backend::Vulkan, Ok("vk0"))]);
    let s = select(&fake, &order, Some(&choice)).unwrap();
    assert_eq!(s.backend, Backend::Vulkan);
    assert!(fake.calls.borrow().iter().filter(|(b, _)| *b != Backend::Dx12).all(|(_, c)| c.is_none()));
}

/// DETECT follow-up: a backend whose `PLAT.GPU.DETECT` probe timed out or failed is never
/// requested from the source, whatever the order or the choice says, and is recorded as an
/// attempt with its reason; the next backend is tried.
#[test]
fn excluded_backends_are_never_requested() {
    let fake = Fake::new(&[(Backend::Dx12, Ok("dx0")), (Backend::Vulkan, Ok("vk0")), (Backend::Software, Ok("warp"))]);
    let excluded = ProbeExclusions { timed_out: vec![Backend::Vulkan], failed: vec![Backend::Dx12] };
    let s = select_excluding(&fake, &[Backend::Dx12, Backend::Vulkan, Backend::Software], None, &excluded).unwrap();
    assert_eq!((s.backend, s.adapter), (Backend::Software, "warp"));
    assert_eq!(
        s.tried,
        [
            Attempt { backend: Backend::Dx12, reason: REASON_PROBE_FAILED.into() },
            Attempt { backend: Backend::Vulkan, reason: REASON_PROBE_TIMEOUT.into() },
        ]
    );
    assert_eq!(fake.calls.borrow().iter().map(|(b, _)| *b).collect::<Vec<_>>(), [Backend::Software]);
    // The choice's own backend timed out: not requested, even with the choice first.
    let fake = Fake::new(&[(Backend::Vulkan, Ok("vk0")), (Backend::Dx12, Ok("dx0"))]);
    let choice = AdapterChoice { backend: Backend::Vulkan, vendor: Some(0x10de), device: Some(0x2684), name: None };
    let order = resolve_order(&[Backend::Dx12, Backend::Vulkan, Backend::Software], None, Some(&choice)).unwrap();
    let hung = ProbeExclusions { timed_out: vec![Backend::Vulkan], failed: vec![] };
    let s = select_excluding(&fake, &order, Some(&choice), &hung).unwrap();
    assert_eq!(s.backend, Backend::Dx12);
    assert_eq!(s.tried, [Attempt { backend: Backend::Vulkan, reason: REASON_PROBE_TIMEOUT.into() }]);
    assert!(fake.calls.borrow().iter().all(|(b, _)| *b != Backend::Vulkan), "{:?}", fake.calls.borrow());
    // Everything excluded: `NoAdapter` names each backend with its exclusion; nothing requested.
    let fake = Fake::new(&[(Backend::Vulkan, Ok("vk0"))]);
    let all = ProbeExclusions { timed_out: vec![Backend::Vulkan], failed: vec![Backend::Software] };
    let e = select_excluding(&fake, &[Backend::Vulkan, Backend::Software], None, &all).unwrap_err();
    assert_eq!(
        e,
        GraphError::NoAdapter {
            tried: vec![
                Attempt { backend: Backend::Vulkan, reason: REASON_PROBE_TIMEOUT.into() },
                Attempt { backend: Backend::Software, reason: REASON_PROBE_FAILED.into() },
            ]
        }
    );
    assert!(fake.calls.borrow().is_empty());
    // No exclusions: the same as `select`.
    let fake = Fake::new(&[(Backend::Vulkan, Ok("vk0"))]);
    let order = [Backend::Dx12, Backend::Vulkan];
    let a = select_excluding(&fake, &order, None, &ProbeExclusions::none()).unwrap();
    let b = select(&fake, &order, None).unwrap();
    assert_eq!((a.backend, a.adapter, a.tried), (b.backend, b.adapter, b.tried));
}

/// The exclusions arrive as plain data (DETECT's backend names); an unknown name is refused, a
/// timeout wins over a failure, and `Software` removes no wgpu backend.
#[test]
fn probe_exclusions_from_detect_names() {
    let e = ProbeExclusions::from_names(&["vulkan", "vulkan"], &["dx12", "vulkan"]).unwrap();
    assert_eq!(e, ProbeExclusions { timed_out: vec![Backend::Vulkan], failed: vec![Backend::Dx12, Backend::Vulkan] });
    assert_eq!(e.reason(Backend::Vulkan), Some(REASON_PROBE_TIMEOUT));
    assert_eq!(e.reason(Backend::Dx12), Some(REASON_PROBE_FAILED));
    assert_eq!(e.reason(Backend::Software), None);
    assert_eq!(e.wgpu_mask(), wgpu::Backends::VULKAN | wgpu::Backends::DX12);
    assert_eq!(ProbeExclusions::from_names(&["Vulkan"], &[]).unwrap_err(), "Vulkan");
    assert_eq!(ProbeExclusions::from_names(&[], &["dx13"]).unwrap_err(), "dx13");
    assert!(ProbeExclusions::from_names(&[], &[]).unwrap().is_empty());
    let sw = ProbeExclusions { timed_out: vec![], failed: vec![Backend::Software] };
    assert_eq!(sw.wgpu_mask(), wgpu::Backends::empty());
}

/// The real source's instance: only the choice's backend when a choice is given, never an
/// excluded backend; `software` (or no choice) searches every backend not excluded.
#[test]
fn instance_has_only_the_chosen_backend() {
    let none = ProbeExclusions::none();
    let dx = AdapterChoice { backend: Backend::Dx12, vendor: Some(0x10de), device: Some(0x2684), name: None };
    let vk = AdapterChoice { backend: Backend::Vulkan, vendor: None, device: None, name: None };
    let sw = AdapterChoice { backend: Backend::Software, vendor: None, device: None, name: None };
    assert_eq!(instance_backends(Some(&dx), &none), wgpu::Backends::DX12);
    assert_eq!(instance_backends(Some(&vk), &none), wgpu::Backends::VULKAN);
    assert_eq!(instance_backends(None, &none), wgpu::Backends::all());
    assert_eq!(instance_backends(Some(&sw), &none), wgpu::Backends::all());
    let hung = ProbeExclusions { timed_out: vec![Backend::Vulkan], failed: vec![] };
    assert_eq!(instance_backends(Some(&sw), &hung), wgpu::Backends::all().difference(wgpu::Backends::VULKAN));
    assert_eq!(instance_backends(None, &hung), wgpu::Backends::all().difference(wgpu::Backends::VULKAN));
    assert_eq!(instance_backends(Some(&dx), &hung), wgpu::Backends::DX12);
    assert_eq!(instance_backends(Some(&vk), &hung), wgpu::Backends::empty(), "the chosen backend hung");
    // The real source: only compiled backends of that mask, and an excluded or foreign backend
    // is refused without touching the driver.
    let compiled = wgpu::Instance::enabled_backend_features();
    let src = WgpuSource::for_choice(Some(&vk), &hung);
    assert_eq!(src.backends(), wgpu::Backends::empty(), "no instance at all");
    assert_eq!(src.excluded(), &hung);
    if compiled.contains(wgpu::Backends::VULKAN) {
        assert_eq!(src.request(Backend::Vulkan, Some(&vk)).unwrap_err(), REASON_PROBE_TIMEOUT);
        assert_eq!(src.request(Backend::Software, None).unwrap_err(), REASON_NOT_IN_INSTANCE);
        let e = FrameGraph::create(&src, &[Backend::Vulkan, Backend::Software], Some(&vk)).unwrap_err();
        assert_eq!(
            e,
            GraphError::NoAdapter {
                tried: vec![
                    Attempt { backend: Backend::Vulkan, reason: REASON_PROBE_TIMEOUT.into() },
                    Attempt { backend: Backend::Software, reason: REASON_NOT_IN_INSTANCE.into() },
                ]
            }
        );
    }
    let src = WgpuSource::for_choice(Some(&dx), &none);
    assert_eq!(src.backends(), wgpu::Backends::DX12 & compiled);
    if compiled.contains(wgpu::Backends::VULKAN) {
        assert_eq!(src.request(Backend::Vulkan, None).unwrap_err(), REASON_NOT_IN_INSTANCE, "vulkan is not touched");
    }
    assert_eq!(WgpuSource::new().backends(), compiled);
}

#[test]
fn backend_names_round_trip() {
    for b in Backend::ALL {
        assert_eq!(Backend::parse(b.as_str()), Some(b));
        assert_eq!(b.to_string(), b.as_str());
    }
    assert_eq!(Backend::parse("Vulkan"), None);
    assert_eq!(Backend::Software.wgpu_backends(), wgpu::Backends::all());
}

struct Noop;
impl Pass for Noop {
    fn record(&mut self, _: &mut PassContext<'_>) -> Result<(), String> {
        Ok(())
    }
}

fn decl(id: &'static str, order: u32, inputs: &[&'static str], outputs: &[&'static str]) -> PassDecl {
    PassDecl {
        id: PassId(id),
        order,
        inputs: inputs.iter().map(|s| TargetId(s)).collect(),
        outputs: outputs.iter().map(|s| TargetId(s)).collect(),
        run: Box::new(Noop),
    }
}

/// AC-4 and the registration rules: an input no earlier pass writes is `UnresolvedInput`;
/// producers must have a lower order key; IDs and order keys are unique; passes run in
/// ascending order key whatever the registration order.
#[test]
fn ac4_pass_registration() {
    let mut l = PassList::new();
    let e = l.register(decl("ssao", 20, &["normals"], &["occlusion"])).unwrap_err();
    assert_eq!(e, GraphError::UnresolvedInput { pass: PassId("ssao"), input: TargetId("normals") });
    assert!(e.to_string().starts_with("unresolved_input"), "{e}");
    assert!(l.is_empty(), "a rejected registration changes nothing");
    l.register(decl("points", 10, &[], &[COLOUR.0, DEPTH.0, ID.0, "normals"])).unwrap();
    l.register(decl("ssao", 20, &["normals", "depth"], &["occlusion"])).unwrap();
    // A producer with a higher order key does not count: it runs later.
    l.register(decl("late", 40, &[], &["halo"])).unwrap();
    let e = l.register(decl("glow", 30, &["halo"], &["colour"])).unwrap_err();
    assert_eq!(e, GraphError::UnresolvedInput { pass: PassId("glow"), input: TargetId("halo") });
    // The frame's own targets are always available.
    l.register(decl("overlay", 5, &["colour", "depth", "id"], &["colour"])).unwrap();
    assert_eq!(
        l.register(decl("points", 50, &[], &[])).unwrap_err(),
        GraphError::DuplicatePass { pass: PassId("points") }
    );
    assert_eq!(
        l.register(decl("other", 20, &[], &[])).unwrap_err(),
        GraphError::DuplicateOrder { order: 20, pass: PassId("other"), existing: PassId("ssao") }
    );
    assert_eq!(l.order(), [PassId("overlay"), PassId("points"), PassId("ssao"), PassId("late")]);
    assert_eq!(l.len(), 4);
}

// ------------------------------------------------------------------ AC-1 on a real adapter

struct Tri {
    id: [u32; 2],
    verts: [[f32; 4]; 3],
}

struct Expect {
    px: u32,
    py: u32,
    id: u32,
    prims: [u32; 2],
    depth: f64,
}

struct Cube {
    size: (u32, u32),
    tris: Vec<Tri>,
    expects: Vec<Expect>,
    background: (u32, u32),
}

fn cube() -> Cube {
    let text = String::from_utf8(fixture("fixtures/viz/golden-cube/cube.txt")).unwrap();
    let mut c = Cube { size: (0, 0), tris: vec![], expects: vec![], background: (0, 0) };
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let w: Vec<&str> = line.split(' ').collect();
        let u = |i: usize| w[i].parse::<u32>().unwrap();
        match w[0] {
            "size" => c.size = (u(1), u(2)),
            "tri" => {
                let f: Vec<f32> = w[3..].iter().map(|s| s.parse::<f32>().unwrap()).collect();
                assert_eq!(f.len(), 12);
                let v = |k: usize| [f[4 * k], f[4 * k + 1], f[4 * k + 2], f[4 * k + 3]];
                c.tris.push(Tri { id: [u(1), u(2)], verts: [v(0), v(1), v(2)] });
            }
            "expect" => c.expects.push(Expect {
                px: u(1),
                py: u(2),
                id: u(3),
                prims: [u(4), u(5)],
                depth: w[6].parse().unwrap(),
            }),
            "background" => c.background = (u(1), u(2)),
            other => panic!("unknown line {other}"),
        }
    }
    assert_eq!((c.tris.len(), c.expects.len()), (12, 3));
    c
}

const SHADER: &str = include_str!("../../../fixtures/viz/golden-cube/cube.wgsl");

/// The golden cube's draw pass (test data, not product code).
struct CubePass {
    vertices: Vec<u8>,
    count: u32,
}

impl Pass for CubePass {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        let device = ctx.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("golden cube"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let attrs = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32x2, offset: 16, shader_location: 1 },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("golden cube"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 24,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attrs,
                }],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Greater,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: ctx.targets.colour_format(),
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState { format: ID_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL }),
                ],
            }),
            multiview: None,
            cache: None,
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("golden cube vertices"),
            size: self.vertices.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        ctx.queue.write_buffer(&buffer, 0, &self.vertices);
        let load = |view| wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        };
        let mut rp = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("golden cube"),
            color_attachments: &[Some(load(ctx.targets.colour_view())), Some(load(ctx.targets.id_view()))],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: ctx.targets.depth_view(),
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        rp.set_pipeline(&pipeline);
        rp.set_vertex_buffer(0, buffer.slice(..));
        rp.draw(0..self.count, 0..1);
        Ok(())
    }
}

fn vertex_bytes(c: &Cube) -> Vec<u8> {
    let mut out = Vec::new();
    for t in &c.tris {
        for v in &t.verts {
            for x in v {
                out.extend_from_slice(&x.to_le_bytes());
            }
            out.extend_from_slice(&t.id[0].to_le_bytes());
            out.extend_from_slice(&t.id[1].to_le_bytes());
        }
    }
    out
}

/// AC-1: one frame of the golden cube on the software adapter. Each visible face's centre
/// pixel holds its render ID and one of its two primitive indices, with the reversed-Z depth
/// of the reference; the background pixel holds 0 and depth 0.0. Runs wherever a CPU adapter
/// exists (WARP on Windows); it must exist on Windows. Elsewhere it returns early only on
/// `NoAdapter` whose every reason says no adapter exists or nothing is compiled in; any other
/// error fails the test (review of #368).
#[test]
fn ac1_golden_cube_ids_and_depth() {
    let source = WgpuSource::new();
    // Start-up through the policy path: a policy with no row for the host keeps its error as
    // the warning and falls back to `[software]`.
    let no_row = Err(PolicyError::NoRow { os: "plan9".into(), arch: "mips".into() });
    let mut graph = match FrameGraph::start(&source, no_row.clone(), None, None) {
        Ok(g) => g,
        Err(GraphError::NoAdapter { tried }) if !cfg!(windows) && tried.iter().all(|a| absent(&a.reason)) => {
            fid_render_oracle::gate::unchecked(&format!("VIZ.RENDER.FRAME.GRAPH AC-1 {tried:?}")).unwrap();
            return;
        }
        Err(e) => panic!("AC-1 needs the software adapter (WARP on Windows): {e}"),
    };
    assert_eq!(graph.policy_warning(), no_row.as_ref().err());
    eprintln!("AC-1 adapter: {:?}", graph.adapter_info());
    assert_eq!(graph.backend(), Backend::Software);
    assert_eq!(graph.adapter_info().device_type, wgpu::DeviceType::Cpu);
    let c = cube();
    graph
        .register(PassDecl {
            id: PassId("golden-cube"),
            order: 100,
            inputs: vec![COLOUR, DEPTH, ID],
            outputs: vec![COLOUR, DEPTH, ID],
            run: Box::new(CubePass { vertices: vertex_bytes(&c), count: 3 * c.tris.len() as u32 }),
        })
        .unwrap();
    let targets = FrameTargets::new(&graph, c.size.0, c.size.1).unwrap();
    graph.render(&targets, wgpu::Color::BLACK).unwrap();
    for e in &c.expects {
        let r = Rect { x: e.px, y: e.py, width: 1, height: 1 };
        let id = graph.read_id(&targets, r).unwrap();
        assert_eq!(id.len(), 1);
        assert_eq!(id[0][0], e.id, "render ID at ({}, {})", e.px, e.py);
        assert!(e.prims.contains(&id[0][1]), "primitive {} at ({}, {}), want {:?}", id[0][1], e.px, e.py, e.prims);
        let d = graph.read_depth(&targets, r).unwrap();
        let rel = (f64::from(d[0]) - e.depth).abs() / e.depth;
        assert!(rel < 1e-4, "depth {} at ({}, {}), reference {}", d[0], e.px, e.py, e.depth);
    }
    let (bx, by) = c.background;
    let bg = Rect { x: bx, y: by, width: 1, height: 1 };
    assert_eq!(graph.read_id(&targets, bg).unwrap(), [[0, 0]]);
    assert_eq!(graph.read_depth(&targets, bg).unwrap(), [0.0]);
    // A whole-frame read: every face's ID appears, nothing else but 0.
    let all = graph.read_id(&targets, Rect { x: 0, y: 0, width: c.size.0, height: c.size.1 }).unwrap();
    assert_eq!(all.len(), (c.size.0 * c.size.1) as usize);
    let mut seen: Vec<u32> = all.iter().map(|p| p[0]).collect();
    seen.sort_unstable();
    seen.dedup();
    let mut want: Vec<u32> = c.expects.iter().map(|e| e.id).collect();
    want.push(0);
    want.sort_unstable();
    assert_eq!(seen, want, "only the visible faces and the background");
    // Rectangles outside the target are refused.
    let out = Rect { x: c.size.0 - 1, y: 0, width: 2, height: 1 };
    assert!(matches!(graph.read_id(&targets, out), Err(GraphError::BadRect { .. })));
    assert!(matches!(
        graph.read_depth(&targets, Rect { x: 0, y: 0, width: 0, height: 1 }),
        Err(GraphError::BadRect { .. })
    ));
    // A failing pass stops the frame.
    struct Fails;
    impl Pass for Fails {
        fn record(&mut self, _: &mut PassContext<'_>) -> Result<(), String> {
            Err("boom".into())
        }
    }
    graph
        .register(PassDecl { id: PassId("fails"), order: 200, inputs: vec![], outputs: vec![], run: Box::new(Fails) })
        .unwrap();
    assert_eq!(
        graph.render(&targets, wgpu::Color::BLACK).unwrap_err(),
        GraphError::PassFailed { pass: PassId("fails"), reason: "boom".into() }
    );
    // A caller-owned colour texture without RENDER_ATTACHMENT is refused.
    let plain = graph.device().create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    assert!(matches!(FrameTargets::with_colour(&graph, plain), Err(GraphError::BadTarget(_))));
    // A wgpu validation error inside a pass is a `Gpu` result, never wgpu's panicking default
    // handler (review of #368); the graph keeps working afterwards.
    struct Invalid;
    impl Pass for Invalid {
        fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
            let _ = ctx.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("invalid on purpose"),
                size: 16,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE,
                mapped_at_creation: false,
            });
            Ok(())
        }
    }
    let mut g2 = FrameGraph::create(&source, &[Backend::Software], None).unwrap();
    g2.register(PassDecl { id: PassId("invalid"), order: 1, inputs: vec![], outputs: vec![], run: Box::new(Invalid) })
        .unwrap();
    let t2 = FrameTargets::new(&g2, 8, 8).unwrap();
    assert!(matches!(g2.render(&t2, wgpu::Color::BLACK), Err(GraphError::Gpu(_))));
    assert_eq!(g2.read_id(&t2, Rect { x: 0, y: 0, width: 1, height: 1 }).unwrap(), [[0, 0]]);
    // An injected choice of the software adapter on its own backend is honoured although it is
    // a CPU adapter (review of #368): without the choice that backend skips CPU adapters.
    let info = graph.adapter_info().clone();
    let own = match info.backend {
        wgpu::Backend::Dx12 => Backend::Dx12,
        wgpu::Backend::Vulkan => Backend::Vulkan,
        other => panic!("software adapter on unexpected backend {other:?}"),
    };
    let choice = AdapterChoice { backend: own, vendor: Some(info.vendor), device: Some(info.device), name: None };
    let chosen = FrameGraph::create(&source, &[own], Some(&choice)).unwrap();
    assert_eq!(chosen.backend(), own);
    assert_eq!(chosen.adapter_info().device_type, wgpu::DeviceType::Cpu);
    assert_eq!((chosen.adapter_info().vendor, chosen.adapter_info().device), (info.vendor, info.device));
    let wrong = AdapterChoice {
        backend: own,
        vendor: Some(info.vendor),
        device: Some(info.device),
        name: Some("no such adapter".into()),
    };
    let e = FrameGraph::create(&source, &[own], Some(&wrong)).unwrap_err();
    assert_eq!(e, GraphError::NoAdapter { tried: vec![Attempt { backend: own, reason: REASON_CHOICE_ABSENT.into() }] });
}

/// Reasons that mean no adapter exists on this host or build (the only ones AC-1 may skip on).
fn absent(reason: &str) -> bool {
    [REASON_NO_ADAPTER, REASON_NO_CPU_ADAPTER, REASON_NOT_COMPILED, REASON_NO_BACKEND_FOR_TARGET].contains(&reason)
}

fn info(name: &str, vendor: u32, device: u32, t: wgpu::DeviceType, backend: wgpu::Backend) -> wgpu::AdapterInfo {
    wgpu::AdapterInfo {
        name: name.into(),
        vendor,
        device,
        device_type: t,
        driver: String::new(),
        driver_info: String::new(),
        backend,
    }
}

/// Adapter picking over scripted adapter lists (review of #368): `software` stays CPU-only
/// even with a choice, so a Software choice never selects a GPU; a hardware backend skips CPU
/// adapters unless a choice names one; ties keep enumeration order.
#[test]
fn pick_adapter_rules() {
    use wgpu::{Backend as B, DeviceType as T};
    let dx = [
        info("Integrated", 0x8086, 0x9a49, T::IntegratedGpu, B::Dx12),
        info("Discrete", 0x10de, 0x2684, T::DiscreteGpu, B::Dx12),
        info("Microsoft Basic Render Driver", 0x1414, 0x8c, T::Cpu, B::Dx12),
    ];
    assert_eq!(pick_adapter(Backend::Dx12, None, &dx), Ok(1), "discrete first");
    assert_eq!(pick_adapter(Backend::Software, None, &dx), Ok(2));
    let any_software = AdapterChoice { backend: Backend::Software, vendor: None, device: None, name: None };
    assert_eq!(pick_adapter(Backend::Software, Some(&any_software), &dx), Ok(2), "never the GPU");
    let gpu_as_software = AdapterChoice { backend: Backend::Software, vendor: Some(0x10de), device: None, name: None };
    assert_eq!(pick_adapter(Backend::Software, Some(&gpu_as_software), &dx), Err(REASON_CHOICE_ABSENT.into()));
    let warp = AdapterChoice { backend: Backend::Dx12, vendor: Some(0x1414), device: Some(0x8c), name: None };
    assert_eq!(pick_adapter(Backend::Dx12, Some(&warp), &dx), Ok(2), "a WARP choice on dx12 is honoured");
    let any_dx = AdapterChoice { backend: Backend::Dx12, vendor: None, device: None, name: None };
    assert_eq!(pick_adapter(Backend::Dx12, Some(&any_dx), &dx), Ok(1), "a broad choice still prefers hardware");
    let cpu_only = [info("llvmpipe", 0x10005, 0, T::Cpu, B::Vulkan)];
    assert_eq!(pick_adapter(Backend::Vulkan, None, &cpu_only), Err(REASON_ONLY_CPU.into()));
    assert_eq!(pick_adapter(Backend::Software, None, &cpu_only), Ok(0));
    let gpus = [info("Discrete", 0x10de, 0x2684, T::DiscreteGpu, B::Vulkan)];
    assert_eq!(pick_adapter(Backend::Software, None, &gpus), Err(REASON_NO_CPU_ADAPTER.into()));
    let twins = [info("A", 1, 1, T::DiscreteGpu, B::Vulkan), info("B", 1, 2, T::DiscreteGpu, B::Vulkan)];
    assert_eq!(pick_adapter(Backend::Vulkan, None, &twins), Ok(0), "ties keep enumeration order");
}

/// The CPU crop behind `read_depth` (WebGPU copies depth textures whole only): edges, a 1x1
/// rectangle and the full frame, over a padded 5 x 3 image of 4-byte texels whose bytes name
/// their pixel; padding bytes are 0xEE and never returned.
#[test]
fn depth_crop_maths() {
    let (w, h, t) = (5u32, 3u32, 4u32);
    let bpr = padded_bytes_per_row(w, t).unwrap();
    assert_eq!(bpr, 256);
    assert_eq!(padded_bytes_per_row(64, 4), Some(256));
    assert_eq!(padded_bytes_per_row(65, 4), Some(512));
    assert_eq!(padded_bytes_per_row(u32::MAX, 4), None);
    let mut img = vec![0xEEu8; (bpr * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let at = (y * bpr + x * t) as usize;
            img[at..at + 4].copy_from_slice(&[x as u8, y as u8, 0, 0]);
        }
    }
    let px = |r: Rect| -> Vec<(u8, u8)> { crop_rows(&img, bpr, r, t).unwrap().iter().map(|p| (p[0], p[1])).collect() };
    let r = |x, y, width, height| Rect { x, y, width, height };
    assert_eq!(px(r(0, 0, 1, 1)), [(0, 0)]);
    assert_eq!(px(r(4, 2, 1, 1)), [(4, 2)], "bottom-right corner");
    assert_eq!(px(r(3, 1, 2, 2)), [(3, 1), (4, 1), (3, 2), (4, 2)], "right and bottom edges");
    assert_eq!(px(r(0, 1, 5, 1)), (0..5).map(|x| (x, 1)).collect::<Vec<_>>(), "a full row");
    let full = px(r(0, 0, w, h));
    assert_eq!(full.len(), 15);
    assert_eq!(full, (0..3).flat_map(|y| (0..5).map(move |x| (x, y))).collect::<Vec<_>>(), "row by row");
    assert!(crop_rows(&img, bpr, r(0, 0, 0, 1), t).is_none(), "empty");
    assert!(crop_rows(&img, bpr, r(0, 3, 1, 1), t).is_none(), "past the rows");
    assert!(crop_rows(&img, bpr, r(64, 0, 1, 1), t).is_none(), "past a row");
    assert!(crop_rows(&img, bpr, r(u32::MAX, 0, 1, 1), t).is_none(), "overflow");
}
