//! Grayscale images: decoding the JPEG and PNG files found in books, reading
//! their size cheaply, and resampling them for the panel.

use std::path::Path;

const PNG_SIGNATURE: &[u8] = b"\x89PNG";
const JPEG_SIGNATURE: &[u8] = b"\xFF\xD8";

/// A grayscale image, one byte per pixel, rows top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct GrayImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// Decodes a JPEG or PNG (recognised by its first bytes) to grayscale.
pub fn decode(bytes: &[u8]) -> Option<GrayImage> {
    if bytes.starts_with(PNG_SIGNATURE) {
        decode_png(bytes)
    } else if bytes.starts_with(JPEG_SIGNATURE) {
        decode_jpeg(bytes)
    } else {
        None
    }
}

/// Width and height from the file header, without decoding the pixels.
pub fn size(bytes: &[u8]) -> Option<(usize, usize)> {
    if bytes.starts_with(PNG_SIGNATURE) {
        let reader = png::Decoder::new(bytes).read_info().ok()?;
        let info = reader.info();
        Some((info.width as usize, info.height as usize))
    } else if bytes.starts_with(JPEG_SIGNATURE) {
        let mut decoder = zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(bytes));
        decoder.decode_headers().ok()?;
        let info = decoder.info()?;
        Some((usize::from(info.width), usize::from(info.height)))
    } else {
        None
    }
}

fn decode_jpeg(bytes: &[u8]) -> Option<GrayImage> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (usize::from(info.width), usize::from(info.height));
    (pixels.len() == width * height).then_some(GrayImage { width, height, pixels })
}

fn decode_png(bytes: &[u8]) -> Option<GrayImage> {
    let mut decoder = png::Decoder::new(bytes);
    // Palette and low-bit images expand to plain 8-bit samples.
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buffer).ok()?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let samples = frame.color_type.samples();
    let pixels = buffer[..frame.buffer_size()]
        .chunks_exact(samples)
        .map(|pixel| match pixel {
            [gray] => *gray,
            [gray, alpha] => over_white(*gray, *alpha),
            [red, green, blue] => luma(*red, *green, *blue),
            [red, green, blue, alpha, ..] => over_white(luma(*red, *green, *blue), *alpha),
            _ => u8::MAX,
        })
        .collect::<Vec<_>>();
    (pixels.len() == width * height).then_some(GrayImage { width, height, pixels })
}

/// Rec. 601 luma, the usual weighting for turning colour into gray.
pub fn luma(red: u8, green: u8, blue: u8) -> u8 {
    ((u32::from(red) * 299 + u32::from(green) * 587 + u32::from(blue) * 114) / 1000) as u8
}

/// Transparent parts of charts and diagrams sit on the white page.
fn over_white(gray: u8, alpha: u8) -> u8 {
    let alpha = u32::from(alpha);
    ((u32::from(gray) * alpha + u32::from(u8::MAX) * (u32::from(u8::MAX) - alpha)) / u32::from(u8::MAX)) as u8
}

impl GrayImage {
    /// Scales the whole image to `width`×`height`, ignoring the aspect ratio.
    pub fn scaled(&self, width: usize, height: usize) -> GrayImage {
        let scale_x = self.width as f32 / width as f32;
        let scale_y = self.height as f32 / height as f32;
        self.resample(0.0, 0.0, scale_x, scale_y, width, height)
    }

    /// Scales to cover `width`×`height` exactly, cropping the overflow evenly
    /// from both sides.
    pub fn cropped_to_fill(&self, width: usize, height: usize) -> GrayImage {
        let scale = (self.width as f32 / width as f32).min(self.height as f32 / height as f32);
        let left = (self.width as f32 - width as f32 * scale) / 2.0;
        let top = (self.height as f32 - height as f32 * scale) / 2.0;
        self.resample(left, top, scale, scale, width, height)
    }

    /// Each output pixel averages the source pixels behind it (or repeats the
    /// nearest one when enlarging). `left`/`top` offset into the source; the
    /// scales are source pixels per output pixel.
    fn resample(&self, left: f32, top: f32, scale_x: f32, scale_y: f32, width: usize, height: usize) -> GrayImage {
        let span = |start: f32, scale: f32, index: usize, limit: usize| {
            let from = ((start + index as f32 * scale) as usize).min(limit - 1);
            let to = ((start + (index + 1) as f32 * scale) as usize).clamp(from + 1, limit);
            from..to
        };
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            let rows = span(top, scale_y, y, self.height);
            for x in 0..width {
                let columns = span(left, scale_x, x, self.width);
                let mut sum = 0u32;
                for row in rows.clone() {
                    let start = row * self.width;
                    sum += self.pixels[start + columns.start..start + columns.end].iter().map(|&p| u32::from(p)).sum::<u32>();
                }
                pixels.push((sum / (rows.len() * columns.len()) as u32) as u8);
            }
        }
        GrayImage { width, height, pixels }
    }

    pub fn save_png(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut encoder = png::Encoder::new(file, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.write_header()?.write_image_data(&self.pixels)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_to_fill_keeps_the_middle_and_averages() {
        // 4×2: a dark left half and a light right half; a 1×1 card of a wide image
        // keeps the middle two columns, which average to mid gray.
        let image = GrayImage { width: 4, height: 2, pixels: vec![0, 0, 200, 200, 0, 0, 200, 200] };
        assert_eq!(image.cropped_to_fill(1, 1).pixels, vec![100]);
        assert_eq!(image.cropped_to_fill(2, 1).pixels, vec![0, 200]);
    }

    #[test]
    fn scaling_shrinks_by_averaging_and_enlarges_by_repeating() {
        let image = GrayImage { width: 2, height: 1, pixels: vec![0, 200] };
        assert_eq!(image.scaled(1, 1).pixels, vec![100]);
        assert_eq!(image.scaled(4, 2).pixels, vec![0, 0, 200, 200, 0, 0, 200, 200]);
    }

    #[test]
    fn png_round_trips_and_reports_its_size() {
        let dir = std::env::temp_dir().join(format!("marginalia-image-test-{}", std::process::id()));
        let path = dir.join("image.png");
        let image = GrayImage { width: 3, height: 2, pixels: vec![0, 50, 100, 150, 200, 250] };
        image.save_png(&path).expect("save");
        let bytes = std::fs::read(&path).expect("read");
        assert_eq!(size(&bytes), Some((3, 2)));
        assert_eq!(decode(&bytes), Some(image));
        let _ = std::fs::remove_dir_all(dir);
    }
}
