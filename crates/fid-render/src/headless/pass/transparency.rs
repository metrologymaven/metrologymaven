//! Half-float WBOIT, fixed per-pixel storage and exact report peeling.
use super::*;

pub(super) fn texture(ctx: &PassContext<'_>, format: g::TextureFormat) -> g::TextureView {
    ctx.device
        .create_texture(&g::TextureDescriptor {
            label: Some("transparency scratch"),
            size: ctx.targets.colour().size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: g::TextureDimension::D2,
            format,
            usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn composite(ctx: &mut PassContext<'_>, cache: &mut PassCache, entry: &str, bindings: &[g::BindGroupEntry<'_>]) {
    let target = ctx.targets.colour_view().clone();
    fullscreen(ctx, cache, entry, bindings, &target, false);
}
fn fullscreen(
    ctx: &mut PassContext<'_>,
    cache: &mut PassCache,
    entry: &str,
    bindings: &[g::BindGroupEntry<'_>],
    dest: &g::TextureView,
    first: bool,
) {
    let d = ctx.device;
    let state = if entry == "merge" {
        output(g::TextureFormat::Rgba16Float, Some(blend(g::BlendFactor::OneMinusDstAlpha, g::BlendFactor::One)))
    } else {
        output(ctx.targets.colour_format(), Some(g::BlendState::PREMULTIPLIED_ALPHA_BLENDING))
    };
    let pipe = cache.fullscreen_pipeline(d, entry, state);
    let group = d.create_bind_group(&g::BindGroupDescriptor {
        label: Some("resolve"),
        layout: &pipe.get_bind_group_layout(0),
        entries: bindings,
    });
    let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
        label: Some("linear to sRGB"),
        color_attachments: &[if first { clear(dest, g::Color::TRANSPARENT) } else { attachment(dest) }],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    rp.set_pipeline(&pipe);
    rp.set_bind_group(0, &group, &[]);
    rp.draw(0..3, 0..1);
}
fn sampled(binding: u32, t: &g::TextureView) -> g::BindGroupEntry<'_> {
    g::BindGroupEntry { binding, resource: g::BindingResource::TextureView(t) }
}
fn storage(binding: u32, b: &g::Buffer) -> g::BindGroupEntry<'_> {
    g::BindGroupEntry { binding, resource: b.as_entire_binding() }
}
fn blend(src_factor: g::BlendFactor, dst_factor: g::BlendFactor) -> g::BlendState {
    let component = g::BlendComponent { src_factor, dst_factor, operation: g::BlendOperation::Add };
    g::BlendState { color: component, alpha: component }
}
pub(super) fn clear(view: &g::TextureView, c: g::Color) -> Option<g::RenderPassColorAttachment<'_>> {
    let mut a = attachment(view)?;
    a.ops.load = g::LoadOp::Clear(c);
    Some(a)
}

pub(super) fn opaque_depth(view: &g::TextureView) -> Option<g::RenderPassDepthStencilAttachment<'_>> {
    Some(g::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(g::Operations { load: g::LoadOp::Load, store: g::StoreOp::Store }),
        stencil_ops: None,
    })
}

pub(super) fn render(ctx: &mut PassContext<'_>, cache: &mut PassCache, batches: &[Upload], quality: Quality) {
    use g::{
        BlendFactor::*,
        TextureFormat::{R16Float, Rgba16Float},
    };
    let d = ctx.device;
    let (entry, mode, n) = match quality {
        Quality::Report(n) => ("peel", None, n),
        Quality::KBuffer(_) => ("gather", Some(blend(One, One)), 1),
        Quality::Stochastic => ("stochastic", None, 1),
        _ => ("weighted", Some(blend(One, One)), 1),
    };
    let mut targets = vec![output(Rgba16Float, mode)];
    if matches!(entry, "weighted" | "gather") {
        targets.push(output(R16Float, Some(blend(Zero, OneMinusSrcAlpha))));
    }
    if entry == "peel" {
        targets.push(output(ID_FORMAT, None));
    }
    let pipelines = cache.trans_pipelines(d, entry, &targets);
    let accum = cache.accum(ctx);
    let trans = matches!(entry, "weighted" | "gather").then(|| cache.trans(ctx));
    let peeled = (entry == "peel").then(|| cache.peeled(ctx));
    let layers = if let Quality::KBuffer(k) = quality {
        let w = ctx.targets.width();
        let h = ctx.targets.height();
        let (data, params) = cache.k_buffer(d, w, h, k);
        ctx.encoder.clear_buffer(&data, 0, None);
        Some((data, params))
    } else {
        None
    };
    let depths = (entry != "weighted").then(|| cache.depths(ctx));
    let keys = (entry == "peel").then(|| cache.keys(ctx));
    if let (Some(keys), Some(depths)) = (&keys, &depths) {
        let mut init = depth(&depths[0]);
        if let Some(ops) = init.as_mut().and_then(|v| v.depth_ops.as_mut()) {
            ops.load = g::LoadOp::Clear(1.);
        }
        drop(ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some("peeling ceiling"),
            color_attachments: &[clear(&keys[0], g::Color::TRANSPARENT)],
            depth_stencil_attachment: init,
            timestamp_writes: None,
            occlusion_query_set: None,
        }));
    }
    for i in 0..usize::from(n) {
        let mut colours = vec![if let Some(peeled) = &peeled {
            clear(peeled, g::Color::TRANSPARENT)
        } else if i == 0 {
            clear(&accum, g::Color::TRANSPARENT)
        } else {
            attachment(&accum)
        }];
        if let Some(trans) = &trans {
            colours.push(clear(trans, g::Color::WHITE));
        }
        if let Some(keys) = &keys {
            colours.push(clear(&keys[(i + 1) % 2], g::Color::TRANSPARENT));
        }
        let mut bindings = match (&layers, &depths) {
            (Some((data, params)), _) => vec![storage(1, data), storage(2, params)],
            (None, Some(depths)) if entry == "peel" => vec![sampled(0, &depths[i % 2])],
            _ => Vec::new(),
        };
        if let Some(keys) = &keys {
            bindings.push(sampled(5, &keys[i % 2]));
        }
        // Peeling and stochastic rendering require independent depth writes.
        // K-buffer atomics may execute before late depth rejection. Reject
        // occluded fragments in those shaders against the frozen opaque depth.
        if entry != "weighted" {
            bindings.push(sampled(4, ctx.targets.depth_view()));
        }
        let mut group1: [Option<g::BindGroup>; 2] = [None, None];
        let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some(entry),
            color_attachments: &colours,
            depth_stencil_attachment: match &depths {
                None => opaque_depth(ctx.targets.depth_view()),
                Some(depths) => depth(&depths[(i + 1) % 2]),
            },
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        for b in batches.iter().filter(|b| b.translucent) {
            if !bindings.is_empty() {
                let kind = usize::from(b.points);
                let group = group1[kind].get_or_insert_with(|| {
                    d.create_bind_group(&g::BindGroupDescriptor {
                        label: Some(entry),
                        layout: &pipelines[kind].get_bind_group_layout(1),
                        entries: &bindings,
                    })
                });
                rp.set_bind_group(1, &*group, &[]);
            }
            b.draw(&mut rp, d, &pipelines);
        }
        drop(rp);
        // Blend only the final nearest survivor, after all depth tests in this layer.
        if let Some(peeled) = &peeled {
            fullscreen(ctx, cache, "merge", &[sampled(0, peeled)], &accum, i == 0);
        }
    }
    if let (Some((data, params)), Some(trans)) = (&layers, &trans) {
        composite(
            ctx,
            cache,
            "k_resolve",
            &[sampled(0, &accum), sampled(1, trans), storage(2, data), storage(3, params)],
        );
    } else if let Some(trans) = &trans {
        composite(ctx, cache, "weighted_resolve", &[sampled(0, &accum), sampled(1, trans)]);
    } else {
        composite(ctx, cache, "resolve", &[sampled(0, &accum)]);
    }
}
