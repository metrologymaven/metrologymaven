//! Stencil parity of plane/mesh intersection fans. The mask is separate from
//! Depth32Float so devices without Depth32FloatStencil8 retain full reversed Z.
use super::*;

pub(super) fn render(
    ctx: &mut PassContext<'_>,
    module: &g::ShaderModule,
    cap: &[super::super::upload::Batch],
) -> Result<(), String> {
    let d = ctx.device;
    let t = ctx.targets;
    let uploads = cap.iter().map(|batch| Upload::new(d, batch)).collect::<Result<Vec<_>, _>>()?;
    let stencil = transparency::texture(ctx, g::TextureFormat::Depth24PlusStencil8);
    let coverage = transparency::texture(ctx, g::TextureFormat::R8Unorm);
    let colour = output(g::TextureFormat::R8Unorm, None);
    let parity = [false, true].map(|pts| pipeline(d, module, pts, "parity", std::slice::from_ref(&colour)));
    let fill = [false, true].map(|pts| pipeline(d, module, pts, "coverage", std::slice::from_ref(&colour)));
    let surface = [false, true]
        .map(|pts| pipeline(d, module, pts, "cap", &[output(t.colour_format(), None), output(ID_FORMAT, None)]));
    let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
        label: Some("cap odd crossing stencil"),
        color_attachments: &[transparency::clear(&coverage, g::Color::TRANSPARENT)],
        depth_stencil_attachment: Some(g::RenderPassDepthStencilAttachment {
            view: &stencil,
            depth_ops: None,
            stencil_ops: Some(g::Operations { load: g::LoadOp::Clear(0), store: g::StoreOp::Discard }),
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    rp.set_stencil_reference(1);
    for upload in &uploads {
        upload.draw(&mut rp, d, &parity);
    }
    for upload in &uploads {
        upload.draw(&mut rp, d, &fill);
    }
    drop(rp);
    let mask = d.create_bind_group(&g::BindGroupDescriptor {
        label: Some("cap coverage"),
        layout: &surface[0].get_bind_group_layout(1),
        entries: &[g::BindGroupEntry { binding: 3, resource: g::BindingResource::TextureView(&coverage) }],
    });
    let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
        label: Some("hatched display cap"),
        color_attachments: &[attachment(t.colour_view()), attachment(t.id_view())],
        depth_stencil_attachment: Some(g::RenderPassDepthStencilAttachment {
            view: t.depth_view(),
            depth_ops: Some(g::Operations { load: g::LoadOp::Load, store: g::StoreOp::Store }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    rp.set_bind_group(1, &mask, &[]);
    for upload in &uploads {
        upload.draw(&mut rp, d, &surface);
    }
    Ok(())
}

pub(super) fn state(parity: bool) -> g::DepthStencilState {
    let face = g::StencilFaceState {
        compare: if parity { g::CompareFunction::Always } else { g::CompareFunction::Equal },
        pass_op: if parity { g::StencilOperation::Invert } else { g::StencilOperation::Keep },
        ..Default::default()
    };
    g::DepthStencilState {
        format: g::TextureFormat::Depth24PlusStencil8,
        depth_write_enabled: false,
        depth_compare: g::CompareFunction::Always,
        stencil: g::StencilState { front: face, back: face, read_mask: 1, write_mask: 1 },
        bias: Default::default(),
    }
}
