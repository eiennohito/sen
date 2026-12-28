//! Mipmap-pyramid texture renderer for the dynamic photo viewer.
//! Renders exact 1:1 physical-pixel viewport frames so zoom, pan, window
//! resize, and DPI changes stay smooth on Slint's software renderer.
use image::RgbaImage;

const MIN_MIP_DIM: u32 = 256;
const MAX_FRAME_DIM: u32 = 4096;

pub(crate) struct ViewportFrame {
    pub(crate) image: slint::Image,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

pub(crate) struct ViewerTexture {
    orig_w: u32,
    orig_h: u32,
    levels: Vec<RgbaImage>,
}

impl ViewerTexture {
    pub(crate) fn from_rgba(mut rgba: RgbaImage) -> Option<Self> {
        let (orig_w, orig_h) = rgba.dimensions();
        if orig_w == 0 || orig_h == 0 {
            return None;
        }
        let has_alpha = rgba.as_raw().as_chunks::<4>().0.iter().any(|p| p[3] < 255);
        if has_alpha {
            for p in rgba.as_mut().as_chunks_mut::<4>().0 {
                let a = u32::from(p[3]);
                if a < 255 {
                    p[0] = ((u32::from(p[0]) * a + 127) / 255) as u8;
                    p[1] = ((u32::from(p[1]) * a + 127) / 255) as u8;
                    p[2] = ((u32::from(p[2]) * a + 127) / 255) as u8;
                }
            }
        }
        let mut levels = vec![rgba];
        while let Some(last) = levels.last() {
            if last.width() <= MIN_MIP_DIM && last.height() <= MIN_MIP_DIM {
                break;
            }
            levels.push(downsample_half(last));
        }
        Some(Self {
            orig_w,
            orig_h,
            levels,
        })
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        (self.orig_w, self.orig_h)
    }

    pub(crate) fn render_viewport(
        &self,
        vp_w: f32,
        vp_h: f32,
        scale: f32,
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
    ) -> Option<ViewportFrame> {
        if !vp_w.is_finite()
            || !vp_h.is_finite()
            || !scale.is_finite()
            || !zoom.is_finite()
            || vp_w < 1.0
            || vp_h < 1.0
            || scale <= 0.0
        {
            return None;
        }
        let zoom = zoom.max(0.01);
        let fit = (vp_w / self.orig_w as f32).min(vp_h / self.orig_h as f32);
        let photo_w = self.orig_w as f32 * fit * zoom;
        let photo_h = self.orig_h as f32 * fit * zoom;
        if photo_w < 1.0 || photo_h < 1.0 {
            return None;
        }
        let max_pan_x = ((photo_w - vp_w) / 2.0).max(0.0);
        let max_pan_y = ((photo_h - vp_h) / 2.0).max(0.0);
        let pan_x = pan_x.clamp(-max_pan_x, max_pan_x);
        let pan_y = pan_y.clamp(-max_pan_y, max_pan_y);
        let photo_x = (vp_w - photo_w) / 2.0 + pan_x;
        let photo_y = (vp_h - photo_h) / 2.0 + pan_y;

        let vx0 = photo_x.max(0.0);
        let vy0 = photo_y.max(0.0);
        let vx1 = (photo_x + photo_w).min(vp_w);
        let vy1 = (photo_y + photo_h).min(vp_h);
        if vx1 <= vx0 || vy1 <= vy0 {
            return None;
        }
        let pw = ((vx1 - vx0) * scale)
            .round()
            .clamp(1.0, MAX_FRAME_DIM as f32) as u32;
        let ph = ((vy1 - vy0) * scale)
            .round()
            .clamp(1.0, MAX_FRAME_DIM as f32) as u32;

        let src_per_dst = self.orig_w as f32 / (photo_w * scale);
        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(pw, ph);
        let out = buf.make_mut_slice();

        let (use_nearest, k0, k1, lod_frac) = if src_per_dst <= 1.0 {
            (src_per_dst < 1.0 / 6.0, 0, 0, 0.0)
        } else {
            let lod = src_per_dst.log2();
            let k0 = (lod.floor() as usize).min(self.levels.len() - 1);
            let k1 = (k0 + 1).min(self.levels.len() - 1);
            let frac = (lod - k0 as f32).clamp(0.0, 1.0);
            (false, k0, k1, frac)
        };
        let level0 = &self.levels[k0];
        let level1 = &self.levels[k1];
        let trilinear = k0 != k1 && lod_frac >= 1e-3;
        let w0 = level0.width() as f32;
        let h0 = level0.height() as f32;
        let w1 = level1.width() as f32;
        let h1 = level1.height() as f32;
        let step_x = (vx1 - vx0) / pw as f32;
        let step_y = (vy1 - vy0) / ph as f32;

        for dy in 0..ph {
            let ly = vy0 + (dy as f32 + 0.5) * step_y;
            let nv = ((ly - photo_y) / photo_h).clamp(0.0, 1.0);
            let v0 = nv * h0;
            let v1 = nv * h1;
            let row = &mut out[(dy as usize * pw as usize)..((dy as usize + 1) * pw as usize)];
            for (dx, pixel) in row.iter_mut().enumerate() {
                let lx = vx0 + (dx as f32 + 0.5) * step_x;
                let nu = ((lx - photo_x) / photo_w).clamp(0.0, 1.0);
                let u0 = nu * w0;
                let rgba = if use_nearest {
                    sample_nearest(level0, u0, v0)
                } else if trilinear {
                    let c0 = sample_bilinear(level0, u0, v0);
                    let c1 = sample_bilinear(level1, nu * w1, v1);
                    let inv = 1.0 - lod_frac;
                    [
                        c0[0] * inv + c1[0] * lod_frac,
                        c0[1] * inv + c1[1] * lod_frac,
                        c0[2] * inv + c1[2] * lod_frac,
                        c0[3] * inv + c1[3] * lod_frac,
                    ]
                } else {
                    sample_bilinear(level0, u0, v0)
                };
                let a = rgba[3].round().clamp(0.0, 255.0) as u8;
                if a == 0 {
                    *pixel = slint::Rgba8Pixel::new(0, 0, 0, 0);
                } else if a == 255 {
                    *pixel = slint::Rgba8Pixel::new(
                        rgba[0].round().clamp(0.0, 255.0) as u8,
                        rgba[1].round().clamp(0.0, 255.0) as u8,
                        rgba[2].round().clamp(0.0, 255.0) as u8,
                        255,
                    );
                } else {
                    let inv_a = 255.0 / rgba[3].max(1e-3);
                    *pixel = slint::Rgba8Pixel::new(
                        (rgba[0] * inv_a).round().clamp(0.0, 255.0) as u8,
                        (rgba[1] * inv_a).round().clamp(0.0, 255.0) as u8,
                        (rgba[2] * inv_a).round().clamp(0.0, 255.0) as u8,
                        a,
                    );
                }
            }
        }

        Some(ViewportFrame {
            image: slint::Image::from_rgba8(buf),
            x: vx0,
            y: vy0,
            width: vx1 - vx0,
            height: vy1 - vy0,
        })
    }
}

fn downsample_half(src: &RgbaImage) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    let dw = sw.div_ceil(2).max(1);
    let dh = sh.div_ceil(2).max(1);
    let sraw = src.as_raw();
    let stride = sw as usize * 4;
    let max_x = sw - 1;
    let max_y = sh - 1;
    let mut dst = vec![0u8; dw as usize * dh as usize * 4];
    for dy in 0..dh {
        let sy0 = (dy * 2).min(max_y) as usize * stride;
        let sy1 = (dy * 2 + 1).min(max_y) as usize * stride;
        let drow = dy as usize * dw as usize * 4;
        for dx in 0..dw {
            let sx0 = (dx * 2).min(max_x) as usize * 4;
            let sx1 = (dx * 2 + 1).min(max_x) as usize * 4;
            let di = drow + dx as usize * 4;
            for c in 0..4 {
                let sum = u32::from(sraw[sy0 + sx0 + c])
                    + u32::from(sraw[sy0 + sx1 + c])
                    + u32::from(sraw[sy1 + sx0 + c])
                    + u32::from(sraw[sy1 + sx1 + c]);
                dst[di + c] = ((sum + 2) >> 2) as u8;
            }
        }
    }
    RgbaImage::from_raw(dw, dh, dst).expect("valid mipmap buffer")
}

#[inline]
fn sample_nearest(src: &RgbaImage, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = src.dimensions();
    let x = (u.floor() as i32).clamp(0, w as i32 - 1) as usize;
    let y = (v.floor() as i32).clamp(0, h as i32 - 1) as usize;
    let i = (y * w as usize + x) * 4;
    let raw = src.as_raw();
    [
        raw[i] as f32,
        raw[i + 1] as f32,
        raw[i + 2] as f32,
        raw[i + 3] as f32,
    ]
}

#[inline]
fn sample_bilinear(src: &RgbaImage, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = src.dimensions();
    let max_x = w as i32 - 1;
    let max_y = h as i32 - 1;
    let sx = u - 0.5;
    let sy = v - 0.5;
    let (x0, x1, fx) = if sx <= 0.0 {
        (0usize, 0usize, 0.0f32)
    } else if sx >= max_x as f32 {
        (max_x as usize, max_x as usize, 0.0f32)
    } else {
        let base = sx.floor();
        (base as usize, base as usize + 1, sx - base)
    };
    let (y0, y1, fy) = if sy <= 0.0 {
        (0usize, 0usize, 0.0f32)
    } else if sy >= max_y as f32 {
        (max_y as usize, max_y as usize, 0.0f32)
    } else {
        let base = sy.floor();
        (base as usize, base as usize + 1, sy - base)
    };
    let raw = src.as_raw();
    let stride = w as usize * 4;
    let i00 = y0 * stride + x0 * 4;
    let i10 = y0 * stride + x1 * 4;
    let i01 = y1 * stride + x0 * 4;
    let i11 = y1 * stride + x1 * 4;
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    [
        raw[i00] as f32 * w00
            + raw[i10] as f32 * w10
            + raw[i01] as f32 * w01
            + raw[i11] as f32 * w11,
        raw[i00 + 1] as f32 * w00
            + raw[i10 + 1] as f32 * w10
            + raw[i01 + 1] as f32 * w01
            + raw[i11 + 1] as f32 * w11,
        raw[i00 + 2] as f32 * w00
            + raw[i10 + 2] as f32 * w10
            + raw[i01 + 2] as f32 * w01
            + raw[i11 + 2] as f32 * w11,
        raw[i00 + 3] as f32 * w00
            + raw[i10 + 3] as f32 * w10
            + raw[i01 + 3] as f32 * w01
            + raw[i11 + 3] as f32 * w11,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_mipmap_pyramid_and_renders_smooth_downscaled_checkerboard() {
        let img = RgbaImage::from_fn(1024, 1024, |x, y| {
            let v = if ((x + y) % 2) == 0 { 0 } else { 255 };
            image::Rgba([v, v, v, 255])
        });
        let tex = ViewerTexture::from_rgba(img).unwrap();
        assert_eq!(tex.size(), (1024, 1024));
        assert_eq!(tex.levels.len(), 3); // 1024 -> 512 -> 256
        assert_eq!(tex.levels[1].dimensions(), (512, 512));
        assert_eq!(tex.levels[2].dimensions(), (256, 256));

        // Fit into 256x256 at 1x: mipmap averages checkerboard to ~128 gray instead of aliasing.
        let frame = tex
            .render_viewport(256.0, 256.0, 1.0, 1.0, 0.0, 0.0)
            .unwrap();
        assert_eq!(
            (frame.image.size().width, frame.image.size().height),
            (256, 256)
        );
        let buf = frame.image.to_rgba8().unwrap();
        for p in buf.as_slice() {
            assert!(
                (120..=136).contains(&p.r) && p.r == p.g && p.g == p.b && p.a == 255,
                "expected averaged gray pixel, got {p:?}"
            );
        }

        // 2x HiDPI renders 512x512 physical pixels for the same logical viewport.
        let hidpi = tex
            .render_viewport(256.0, 256.0, 2.0, 1.0, 0.0, 0.0)
            .unwrap();
        assert_eq!(
            (hidpi.image.size().width, hidpi.image.size().height),
            (512, 512)
        );

        // Zoomed-in + panned viewport never panics or exceeds viewport bounds.
        let zoomed = tex
            .render_viewport(200.0, 150.0, 1.5, 4.0, 999.0, -999.0)
            .unwrap();
        assert_eq!(
            (zoomed.image.size().width, zoomed.image.size().height),
            (300, 225)
        );
        assert!((zoomed.x - 0.0).abs() < 0.01);
        assert!((zoomed.y - 0.0).abs() < 0.01);
        assert!((zoomed.width - 200.0).abs() < 0.01);
        assert!((zoomed.height - 150.0).abs() < 0.01);

        // Deep >6x zoom uses nearest-neighbor cleanly.
        let deep = tex
            .render_viewport(256.0, 256.0, 1.0, 32.0, 0.0, 0.0)
            .unwrap();
        assert_eq!(
            (deep.image.size().width, deep.image.size().height),
            (256, 256)
        );
    }
}
