//! One frame of the application as an image: the window without a window
//! (REQ-VIZ.SHELL.DOCK.WINDOW-007).
use crate::paint::{Fonts, Frame};
use crate::session::{pixels, Session};
use crate::view3d::View3d;
use crate::DesktopError;
use std::path::Path;

/// A finished frame: opaque RGBA8 pixels, and the painted panels they came from.
#[derive(Debug, Clone)]
pub struct Still {
    pub size: [u32; 2],
    pub rgba: Vec<u8>,
    pub frame: Frame,
}

/// Paints the panels and puts the 3D view into its slots.
pub fn compose(
    session: &mut Session,
    view: &mut View3d,
    fonts: &mut Fonts,
    size: [u32; 2],
    scale: f32,
) -> Result<Still, DesktopError> {
    let frame = session.paint(fonts, size, scale)?;
    let clear = session.backdrop()?;
    let mut rgba = frame.canvas.rgba().to_vec();
    for slot in &frame.viewports {
        let [w, h] = pixels(slot.rect);
        let state = session.view_state([w, h]);
        let drawn = view.pixels(session.scene(), &state, [w, h], clear).map(<[u8]>::to_vec);
        let (under, fault) = match drawn {
            Ok(under) => (under, None),
            // The panels stay usable, and one of them says why there is no picture.
            Err(DesktopError::Scene(why)) => {
                let [r, g, b] = clear.to_array();
                ([r, g, b, 255].repeat(w as usize * h as usize), Some(why))
            }
            Err(e) => return Err(e),
        };
        if session.view_failed(fault) {
            return compose(session, view, fonts, size, scale);
        }
        let mut under = under;
        if let Some((at, image)) = session.triad(slot.rect, scale) {
            let (left, top) = ((at.x - slot.rect.x) as usize, (at.y - slot.rect.y) as usize);
            for (row, line) in image.chunks_exact(at.w as usize * 4).enumerate() {
                let start = ((top + row) * w as usize + left) * 4;
                let Some(target) = under.get_mut(start..start + line.len()) else { continue };
                for (px, over) in target.chunks_exact_mut(4).zip(line.chunks_exact(4)) {
                    let share = u32::from(over[3]);
                    for (c, new) in px.iter_mut().zip(over).take(3) {
                        *c = ((u32::from(*new) * share + u32::from(*c) * (255 - share) + 127) / 255) as u8;
                    }
                }
            }
        }
        let [x0, y0] = [slot.rect.x, slot.rect.y].map(|v| v.round() as usize);
        let stride = size[0] as usize * 4;
        for (row, line) in under.chunks_exact(w as usize * 4).enumerate() {
            let start = (y0 + row) * stride + x0 * 4;
            let end = (start + line.len()).min((y0 + row + 1) * stride);
            let Some(target) = rgba.get_mut(start..end) else { break };
            for (over, under) in target.chunks_exact_mut(4).zip(line.chunks_exact(4)) {
                if let [_, _, _, 0] = over {
                    over.copy_from_slice(under);
                }
            }
        }
    }
    Ok(Still { size, rgba, frame })
}

/// Writes a frame as a PNG file.
pub fn write_png(path: &Path, still: &Still) -> Result<(), DesktopError> {
    let io = |e: &dyn std::fmt::Display| DesktopError::Io(format!("{}: {e}", path.display()));
    let file = std::fs::File::create(path).map_err(|e| io(&e))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), still.size[0], still.size[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| io(&e))?;
    writer.write_image_data(&still.rgba).map_err(|e| io(&e))?;
    writer.finish().map_err(|e| io(&e))
}
