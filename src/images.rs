//! Decode display pixels with the file's orientation, leaving source bytes intact.
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage, imageops::FilterType};
use std::io::{BufRead, Seek};
use std::path::Path;

pub fn decode<R: BufRead + Seek>(reader: ImageReader<R>) -> image::ImageResult<DynamicImage> {
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

pub fn open_rgba(path: &Path) -> image::ImageResult<RgbaImage> {
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    Ok(decode(reader)?.to_rgba8())
}

/// Aspect-preserving dimensions fitting inside `(max_w, max_h)` without upscaling.
pub fn fit_contain(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return (src_w.max(1), src_h.max(1));
    }
    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h);
    }
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    (
        (src_w as f64 * scale).round().clamp(1.0, max_w as f64) as u32,
        (src_h as f64 * scale).round().clamp(1.0, max_h as f64) as u32,
    )
}

/// Resize RGBA pixels with premultiplied alpha when transparent pixels are present,
/// preventing dark halos around stickers, emojis, and circular avatars.
pub fn resize_rgba(image: &RgbaImage, width: u32, height: u32, filter: FilterType) -> RgbaImage {
    let width = width.max(1);
    let height = height.max(1);
    if image.width() == width && image.height() == height {
        return image.clone();
    }
    let has_alpha = image.as_raw().as_chunks::<4>().0.iter().any(|p| p[3] < 255);
    if !has_alpha {
        return image::imageops::resize(image, width, height, filter);
    }
    let mut premul = image.clone();
    for p in premul.as_mut().as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a < 255 {
            p[0] = ((u32::from(p[0]) * a + 127) / 255) as u8;
            p[1] = ((u32::from(p[1]) * a + 127) / 255) as u8;
            p[2] = ((u32::from(p[2]) * a + 127) / 255) as u8;
        }
    }
    let mut resized = image::imageops::resize(&premul, width, height, filter);
    for p in resized.as_mut().as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a == 0 {
            p[0] = 0;
            p[1] = 0;
            p[2] = 0;
        } else if a < 255 {
            p[0] = ((u32::from(p[0]) * 255 + a / 2) / a).min(255) as u8;
            p[1] = ((u32::from(p[1]) * 255 + a / 2) / a).min(255) as u8;
            p[2] = ((u32::from(p[2]) * 255 + a / 2) / a).min(255) as u8;
        }
    }
    resized
}

/// Center-crop to match `width / height` and downsample without upscaling.
pub fn resize_cover(image: &RgbaImage, width: u32, height: u32, filter: FilterType) -> RgbaImage {
    let width = width.max(1);
    let height = height.max(1);
    let (src_w, src_h) = (image.width(), image.height());
    if src_w == 0 || src_h == 0 {
        return image.clone();
    }
    let src_ratio = src_w as f64 / src_h as f64;
    let dst_ratio = width as f64 / height as f64;
    let (crop_w, crop_h) = if src_ratio > dst_ratio {
        (
            (src_h as f64 * dst_ratio).round().clamp(1.0, src_w as f64) as u32,
            src_h,
        )
    } else if src_ratio < dst_ratio {
        (
            src_w,
            (src_w as f64 / dst_ratio).round().clamp(1.0, src_h as f64) as u32,
        )
    } else {
        (src_w, src_h)
    };
    let cropped = if crop_w == src_w && crop_h == src_h {
        std::borrow::Cow::Borrowed(image)
    } else {
        let x = (src_w - crop_w) / 2;
        let y = (src_h - crop_h) / 2;
        std::borrow::Cow::Owned(image::imageops::crop_imm(image, x, y, crop_w, crop_h).to_image())
    };
    if cropped.width() <= width || cropped.height() <= height {
        cropped.into_owned()
    } else {
        resize_rgba(&cropped, width, height, filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exif_orientation_is_applied_before_display_and_attachment_metadata() {
        let bytes = crate::test_support::oriented_jpeg();
        let decoded = decode(
            ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()
                .unwrap(),
        )
        .unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 3));
        // Orientation 6 rotates the red left column to the top row.
        assert!(decoded.to_rgb8().get_pixel(0, 0)[0] > decoded.to_rgb8().get_pixel(0, 0)[2]);
        let root = std::env::temp_dir().join(format!("line-exif-{}.jpg", std::process::id()));
        std::fs::write(&root, &bytes).unwrap();
        let item = crate::attachments::Attachment::prepare(&root).unwrap();
        let photo = item.photo.as_ref().unwrap();
        assert_eq!((photo.width, photo.height), (2, 3));
        assert_eq!((photo.preview_width, photo.preview_height), (256, 384));
        assert_eq!(
            item.read().unwrap(),
            bytes,
            "uploads retain original EXIF and pixels"
        );
        std::fs::remove_file(root).unwrap();
    }

    #[test]
    fn fit_contain_never_upscales_and_preserves_aspect() {
        assert_eq!(fit_contain(100, 50, 200, 200), (100, 50));
        assert_eq!(fit_contain(800, 400, 200, 200), (200, 100));
        assert_eq!(fit_contain(400, 800, 200, 200), (100, 200));
    }

    #[test]
    fn resize_rgba_premultiplies_transparent_edges_without_dark_halo() {
        let img = RgbaImage::from_fn(64, 64, |x, _| {
            if x < 32 {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        });
        let out = resize_rgba(&img, 16, 16, FilterType::Lanczos3);
        assert_eq!(out.dimensions(), (16, 16));
        for p in out.pixels() {
            if p[3] > 0 {
                assert!(
                    p[0] > 235 && p[1] > 235 && p[2] > 235,
                    "transparent black leaked into visible edge: {p:?}"
                );
            }
        }
    }

    #[test]
    fn resize_cover_center_crops_and_downscales() {
        let img = RgbaImage::from_fn(200, 100, |x, _| {
            if (50..150).contains(&x) {
                image::Rgba([0, 200, 0, 255])
            } else {
                image::Rgba([200, 0, 0, 255])
            }
        });
        let out = resize_cover(&img, 40, 40, FilterType::Lanczos3);
        assert_eq!(out.dimensions(), (40, 40));
        for p in out.pixels() {
            assert!(p[1] > 180 && p[0] < 20, "expected center green: {p:?}");
        }
        // Small sources are cropped to aspect ratio without upscaling.
        let small = RgbaImage::from_pixel(40, 20, image::Rgba([10, 20, 30, 255]));
        assert_eq!(
            resize_cover(&small, 100, 100, FilterType::Lanczos3).dimensions(),
            (20, 20)
        );
    }
}
