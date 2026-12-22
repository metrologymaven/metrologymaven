//! The contour of bodies that are drawn in colours of a legend, over the opaque picture.
use super::*;
use bytemuck::{Pod, Zeroable};

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Uniform {
    size: [f32; 4],
    step: [f32; 4],
}

/// The side of a tile in pixels, as in the shader.
const TILE: u32 = 16;
/// Holds the bits of a mark and the breadth of a band.
const MARK: g::TextureFormat = g::TextureFormat::R16Uint;

pub(super) fn render(ctx: &mut PassContext<'_>, bodies: &[u32], step: [f32; 2]) {
    if bodies.is_empty() {
        return;
    }
    let d = ctx.device;
    let module = d.create_shader_module(g::ShaderModuleDescriptor {
        label: Some("contour"),
        source: g::ShaderSource::Wgsl(include_str!("../../../shaders/contour.wgsl").into()),
    });
    let [w, h] = [ctx.targets.width(), ctx.targets.height()];
    let uniform = Uniform {
        size: [w as f32, h as f32, fid_view_state::draw::contour_width(h), 0.],
        step: [step[0], step[1], 0., 0.],
    };
    let uniform = d.create_buffer_init(&g::util::BufferInitDescriptor {
        label: Some("contour"),
        contents: bytemuck::bytes_of(&uniform),
        usage: g::BufferUsages::UNIFORM,
    });
    let bodies = d.create_buffer_init(&g::util::BufferInitDescriptor {
        label: Some("contour bodies"),
        contents: bytemuck::cast_slice(bodies),
        usage: g::BufferUsages::STORAGE,
    });
    let scratch = |width, height, format| {
        let texture = d.create_texture(&g::TextureDescriptor {
            label: Some("contour marks"),
            size: g::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: g::TextureDimension::D2,
            format,
            usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        texture.create_view(&Default::default())
    };
    let (marks, tiles) = (scratch(w, h, MARK), scratch(w.div_ceil(TILE), h.div_ceil(TILE), g::TextureFormat::R8Uint));
    let texture = |binding, t| g::BindGroupEntry { binding, resource: g::BindingResource::TextureView(t) };
    let uniform = g::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() };
    let marking = [
        uniform.clone(),
        texture(1, ctx.targets.depth_view()),
        texture(2, ctx.targets.id_view()),
        g::BindGroupEntry { binding: 3, resource: bodies.as_entire_binding() },
        texture(6, ctx.targets.colour_view()),
    ];
    let line = output(ctx.targets.colour_format(), Some(g::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
    let colour = ctx.targets.colour_view();
    let tiling = [uniform.clone(), texture(4, &marks)];
    let passes = [
        ("mark", output(MARK, None), &marking[..], transparency::clear(&marks, g::Color::TRANSPARENT)),
        (
            "tile",
            output(g::TextureFormat::R8Uint, None),
            &tiling[..],
            transparency::clear(&tiles, g::Color::TRANSPARENT),
        ),
        ("line", line, &[uniform, texture(4, &marks), texture(5, &tiles)][..], attachment(colour)),
    ];
    for (entry, target, entries, into) in passes {
        let pipe = d.create_render_pipeline(&g::RenderPipelineDescriptor {
            label: Some(entry),
            layout: None,
            vertex: g::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
            fragment: Some(g::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[target],
            }),
        });
        let layout = pipe.get_bind_group_layout(0);
        let group = d.create_bind_group(&g::BindGroupDescriptor { label: Some(entry), layout: &layout, entries });
        let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some(entry),
            color_attachments: &[into],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        rp.set_pipeline(&pipe);
        rp.set_bind_group(0, &group, &[]);
        rp.draw(0..3, 0..1);
    }
}
