use crate::{Options, Raster, Rendered};
use base64::{engine::general_purpose::STANDARD, Engine};
use png::{BitDepth, ColorType, Decoder, Encoder, Transformations};
use serde_json::{json, Value};
use std::io::Cursor;

const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_TEXT: usize = 16 * 1024 * 1024;

pub(crate) fn decode_bitmap(source: &str) -> Result<Raster, String> {
    let (mime, data) = source
        .split_once(',')
        .ok_or("Expected a base64 image data URL.")?;
    let jpeg = mime.eq_ignore_ascii_case("data:image/jpeg;base64")
        || mime.eq_ignore_ascii_case("data:image/jpg;base64");
    if !(jpeg || mime.eq_ignore_ascii_case("data:image/png;base64"))
        || data.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4
    {
        return Err("Use a PNG or JPEG data URL under 8 MiB.".into());
    }
    let bytes = STANDARD.decode(data).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("Bitmap exceeds 8 MiB.".into());
    }
    let (w, h, rgba) = if jpeg {
        read_jpeg(&bytes)?
    } else {
        decode_png(&bytes, 4096, 4_194_304)?
    };
    let mut raster = Raster::new(w, h, false);
    for (target, p) in raster.pixels.iter_mut().zip(rgba.chunks_exact(4)) {
        *target = std::array::from_fn(|c| p[c] as f32 / 255.);
    }
    Ok(raster)
}
fn read_jpeg(data: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    use jpeg_decoder::{Decoder as Jpeg, PixelFormat};
    let mut decoder = Jpeg::new(Cursor::new(data));
    decoder.set_max_decoding_buffer_size(16 * 1024 * 1024);
    decoder.read_info().map_err(|e| e.to_string())?;
    let info = decoder.info().ok_or("Missing JPEG header.")?;
    let (w, h) = (usize::from(info.width), usize::from(info.height));
    if w > 4096 || h > 4096 || w * h > 4_194_304 {
        return Err("Bitmap exceeds the renderer's pixel budget.".into());
    }
    let bytes = decoder.decode().map_err(|e| e.to_string())?;
    let mut rgba = Vec::with_capacity(w * h * 4);
    for p in bytes.chunks_exact(info.pixel_format.pixel_bytes()) {
        let pixel = match info.pixel_format {
            PixelFormat::L8 => [p[0], p[0], p[0], 255],
            PixelFormat::RGB24 => [p[0], p[1], p[2], 255],
            PixelFormat::L16 => {
                let gray = (u16::from_ne_bytes([p[0], p[1]]) >> 8) as u8;
                [gray, gray, gray, 255]
            }
            PixelFormat::CMYK32 => {
                let rgb =
                    |v: u8| (((255 - u16::from(v)) * (255 - u16::from(p[3])) + 127) / 255) as u8;
                [rgb(p[0]), rgb(p[1]), rgb(p[2]), 255]
            }
        };
        rgba.extend(pixel);
    }
    Ok((w, h, rgba))
}

pub fn encode_png(
    image: &Rendered,
    recipe: &Value,
    options: &Options,
    profile: &str,
) -> Result<Vec<u8>, String> {
    let text = serde_json::to_string(recipe).map_err(|e| e.to_string())?;
    let hash = text.encode_utf16().fold(14695981039346656037u64, |h, c| {
        (h ^ u64::from(c)).wrapping_mul(1099511628211)
    });
    let mut tag = json!({"renderer":"openvfx-rust","v":"1.4.5","preset":recipe["presetName"].as_str().unwrap_or(""),"hash":format!("{hash:016x}"),"res":options.size,"cols":options.cols,"rows":options.rows,"gray":options.gray,"recipe":text});
    if options.square && options.cols != options.rows {
        tag["square"] = true.into()
    }
    if options.dilate != (profile != "builtin-ramps") {
        tag["dilate"] = options.dilate.into()
    }
    if profile == "builtin-ramps" {
        tag["openvfxProfile"] = profile.into()
    }
    if let Some(frame) = options.frame {
        tag["openvfxFrame"] = frame.into()
    }
    if let Some(frames) = options.frames {
        tag["openvfxFrames"] = frames.into()
    }
    let text = tag.to_string();
    if text.len() > MAX_TEXT {
        return Err("Embedded recipe exceeds 16 MiB.".into());
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(
            &mut bytes,
            image.width.try_into().map_err(|_| "Invalid image width")?,
            image
                .height
                .try_into()
                .map_err(|_| "Invalid image height")?,
        );
        encoder.set_compression(png::Compression::Default);
        encoder.set_filter(png::FilterType::NoFilter);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        let mut chunk = png::text_metadata::ITXtChunk::new("VFXGen.recipe", text);
        chunk.compressed = true;
        writer.write_text_chunk(&chunk).map_err(|e| e.to_string())?;
        writer
            .write_image_data(&image.pixels)
            .map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

/// Return dimensions and straight 8-bit RGBA, including color under zero alpha.
pub fn read_png(data: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    decode_png(data, u32::MAX, 33_554_432)
}
/// Read a PNG or a JPEG, whichever it is, as straight 8-bit RGBA.
pub fn read_picture(data: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    if data.starts_with(&[0xff, 0xd8]) {
        read_jpeg(data)
    } else {
        read_png(data)
    }
}
fn decode_png(data: &[u8], side: u32, pixels: u64) -> Result<(usize, usize, Vec<u8>), String> {
    let mut decoder = Decoder::new(data);
    decoder.set_ignore_text_chunk(true);
    decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let (w, h) = reader.info().size();
    if w > side || h > side || u64::from(w) * u64::from(h) > pixels {
        return Err("PNG exceeds the output pixel budget.".into());
    }
    let mut raw = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut raw).map_err(|e| e.to_string())?;
    let rgba = if frame.color_type == ColorType::Rgba {
        raw
    } else {
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for chunk in raw[..frame.buffer_size()].chunks_exact(frame.color_type.samples()) {
            rgba.extend(match frame.color_type {
                ColorType::Rgb => [chunk[0], chunk[1], chunk[2], 255],
                ColorType::Grayscale => [chunk[0], chunk[0], chunk[0], 255],
                ColorType::GrayscaleAlpha => [chunk[0], chunk[0], chunk[0], chunk[1]],
                _ => return Err("Unsupported pixel format.".into()),
            })
        }
        rgba
    };
    Ok((w as usize, h as usize, rgba))
}
pub fn extract_recipe(data: &[u8]) -> Result<Value, String> {
    let mut reader = Decoder::new(data).read_info().map_err(|e| e.to_string())?;
    reader.finish().map_err(|e| e.to_string())?;
    let tag = reader
        .info()
        .utf8_text
        .iter()
        .find(|c| matches!(c.keyword.as_str(), "VFXGen.recipe" | "openvfx.recipe"))
        .ok_or("This PNG has no embedded recipe.")?;
    let mut tag = tag.clone();
    tag.decompress_text_with_limit(MAX_TEXT)
        .map_err(|e| e.to_string())?;
    let encoded = tag.get_text().map_err(|e| e.to_string())?;
    if encoded.len() > MAX_TEXT {
        return Err("Embedded recipe exceeds 16 MiB.".into());
    }
    let value: Value = serde_json::from_str(&encoded).map_err(|e| e.to_string())?;
    let graph = crate::recipe::parse(value["recipe"].as_str().ok_or("Invalid recipe tag.")?)?;
    crate::recipe::check_structure(&graph).map_err(|e| e.to_string())?;
    Ok(graph)
}
