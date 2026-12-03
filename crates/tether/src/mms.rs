//! Files for picture messages: read from disk, photos shrunk to what a carrier takes, checked.
//! The phone sends the bytes as they come (see tether_core::plugins::mms), so this is the only
//! place a 4 MB camera photo can become something that actually arrives.

use std::{io::Read, path::Path};

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use tether_core::plugins::mms::{self, Attachment, AttachmentError};

/// Past this a file isn't read at all: nothing this big shrinks into a picture message.
const READ_LIMIT: u64 = 64 * 1024 * 1024;

/// Long edge and JPEG quality to try, best first, until a photo fits.
const STEPS: &[(u32, u8)] = &[(1600, 82), (1280, 78), (1024, 72), (800, 66), (640, 60)];

/// Reads a file for sending. JPEG and PNG pictures over the safe size are re-encoded smaller;
/// everything else goes as it is, if it fits.
pub fn load(path: &Path) -> Result<(Attachment, bool)> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let file =
        std::fs::File::open(path).with_context(|| format!("Couldn't open {}", path.display()))?;
    let mut data = Vec::new();
    file.take(READ_LIMIT + 1)
        .read_to_end(&mut data)
        .with_context(|| format!("Couldn't read {name}"))?;
    if data.len() as u64 > READ_LIMIT {
        return Err(AttachmentError::TooBig {
            name,
            size: data.len(),
        }
        .into());
    }
    let shrinkable = matches!(mms::sniff_mime(&data), Some("image/jpeg" | "image/png"));
    if shrinkable && data.len() > mms::SHRINK_TARGET_BYTES {
        if let Ok(small) = shrink(path) {
            let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
            return Ok((mms::attachment(&format!("{stem}.jpg"), small)?, true));
        }
    }
    Ok((mms::attachment(&name, data)?, false))
}

/// What the composer shows for a chosen file: its name, type, size after shrinking and a small
/// JPEG preview (base64) for pictures this build can decode. Fails with the reason it can't go.
pub fn preview(path: &Path) -> Result<Value> {
    let (a, shrunk) = load(path)?;
    let thumbnail = image::load_from_memory(&a.data)
        .ok()
        .and_then(|img| jpeg(&img.thumbnail(160, 160), 75).ok())
        .map(|bytes| mms::base64(&bytes));
    Ok(json!({
        "name": a.file_name,
        "mime_type": a.mime_type,
        "size": a.data.len(),
        "size_text": mms::human_size(a.data.len()),
        "shrunk": shrunk,
        "thumbnail": thumbnail,
    }))
}

fn shrink(path: &Path) -> Result<Vec<u8>> {
    let img = flatten(crate::phonefiles::open_upright(path)?);
    let mut last = None;
    for &(edge, quality) in STEPS {
        let fitted = if img.width().max(img.height()) > edge {
            img.resize(edge, edge, image::imageops::FilterType::Triangle)
        } else {
            img.clone()
        };
        let bytes = jpeg(&fitted, quality)?;
        if bytes.len() <= mms::SHRINK_TARGET_BYTES {
            return Ok(bytes);
        }
        last = Some(bytes);
    }
    last.ok_or_else(|| anyhow!("nothing to shrink"))
}

/// JPEG has no transparency: put see-through parts of a PNG on white, not black.
fn flatten(img: image::DynamicImage) -> image::DynamicImage {
    if !img.color().has_alpha() {
        return img;
    }
    let mut rgba = img.to_rgba8();
    for px in rgba.pixels_mut() {
        let a = u16::from(px[3]);
        for c in 0..3 {
            px[c] = ((u16::from(px[c]) * a + 255 * (255 - a)) / 255) as u8;
        }
        px[3] = 255;
    }
    image::DynamicImage::ImageRgba8(rgba)
}

fn jpeg(img: &image::DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(&img.to_rgb8())?;
    Ok(out)
}
