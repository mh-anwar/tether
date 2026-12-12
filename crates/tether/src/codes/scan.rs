//! "Scan a QR code on this screen": the natural way to add an account when a website shows its
//! two-factor QR code on the computer. A screenshot through the desktop's Screenshot portal (Wayland
//! and sandboxes; the desktop may ask once), or straight from the X server on X11, decoded with
//! rqrr. The picture is only held in memory; a file the portal saved for us is deleted.

use std::collections::HashMap;

use anyhow::{anyhow, bail, Context, Result};
use image::GrayImage;
use zbus::Variant;

pub async fn links_on_screen() -> Result<Vec<String>> {
    let img = grab().await?;
    let found = tokio::task::spawn_blocking(move || decode(&img)).await?;
    if found.is_empty() {
        bail!(
            "No QR code found on the screen. Make sure the whole code is showing, then try again."
        );
    }
    let links: Vec<String> = found
        .into_iter()
        .filter(|t| t.trim_start().to_ascii_lowercase().starts_with("otpauth"))
        .collect();
    if links.is_empty() {
        bail!("The QR code on the screen isn't a two-factor code.");
    }
    Ok(links)
}

async fn grab() -> Result<GrayImage> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    // On Wayland the X root window shows only X apps, so the portal comes first there.
    if !wayland && std::env::var_os("DISPLAY").is_some() {
        match tokio::task::spawn_blocking(x11).await? {
            Ok(img) => return Ok(img),
            Err(e) => tracing::debug!("x11 screenshot: {e:#}"),
        }
    }
    portal().await
}

fn x11() -> Result<GrayImage> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConnectionExt, ImageFormat, ImageOrder},
    };
    let (conn, n) = x11rb::connect(None).context("no X display")?;
    let setup = conn.setup();
    let screen = setup.roots.get(n).ok_or_else(|| anyhow!("no X screen"))?;
    let (w, h) = (screen.width_in_pixels, screen.height_in_pixels);
    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, screen.root, 0, 0, w, h, !0)?
        .reply()?;
    let (w, h) = (u32::from(w), u32::from(h));
    if reply.data.len() < (w * h * 4) as usize {
        bail!("unsupported X pixel format (depth {})", reply.depth);
    }
    let lsb = setup.image_byte_order == ImageOrder::LSB_FIRST;
    let data = reply.data;
    Ok(GrayImage::from_fn(w, h, |x, y| {
        let i = ((y * w + x) * 4) as usize;
        // 32 bits a pixel: B, G, R, X in memory on little-endian servers, X, R, G, B otherwise.
        let (r, g, b) = if lsb {
            (data[i + 2], data[i + 1], data[i])
        } else {
            (data[i + 1], data[i + 2], data[i + 3])
        };
        image::Luma([luma(r, g, b)])
    }))
}

fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000) as u8
}

async fn portal() -> Result<GrayImage> {
    let conn = zbus::Connection::session()
        .await
        .context("Couldn't take a screenshot on this desktop.")?;
    let token = format!("tethercodes{}", std::process::id());
    let mut options: HashMap<&str, Variant> = HashMap::new();
    options.insert("handle_token", Variant::from(token.as_str()));
    options.insert("interactive", Variant::from(false));
    let (code, results) = crate::flatpak::portal_request(
        &conn,
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        &token,
        &("", options),
    )
    .await
    .context("Couldn't take a screenshot on this desktop.")?;
    if code != 0 {
        bail!("The desktop didn't allow the screenshot.");
    }
    let uri = results
        .get("uri")
        .and_then(|v| String::try_from(v.clone()).ok())
        .ok_or_else(|| anyhow!("The desktop didn't share the screenshot."))?;
    let path = url::Url::parse(&uri)
        .ok()
        .and_then(|u| u.to_file_path().ok())
        .ok_or_else(|| anyhow!("The desktop didn't share the screenshot."))?;
    let bytes = std::fs::read(&path).context("Couldn't read the screenshot.");
    // Some desktops save portal screenshots in the Pictures folder; this one may show a secret.
    let _ = std::fs::remove_file(&path);
    Ok(image::load_from_memory(&bytes?)
        .context("Couldn't read the screenshot.")?
        .to_luma8())
}

/// The text of every QR code in the picture.
pub(crate) fn decode(img: &GrayImage) -> Vec<String> {
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(
        img.width() as usize,
        img.height() as usize,
        |x, y| img.get_pixel(x as u32, y as u32)[0],
    );
    prepared
        .detect_grids()
        .into_iter()
        .filter_map(|g| g.decode().ok().map(|(_, text)| text))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_two_factor_qr_code_in_a_screenshot() {
        let link = "otpauth://totp/Example:me?secret=JBSWY3DPEHPK3PXP&issuer=Example";
        let code = qrcode::QrCode::new(link.as_bytes()).unwrap();
        let modules = code.width() as u32;
        let scale = 6;
        // A grey desktop with the code somewhere in the middle, quiet zone included.
        let mut img = GrayImage::from_pixel(1200, 800, image::Luma([180]));
        let (ox, oy) = (500, 300);
        for y in 0..(modules + 8) * scale {
            for x in 0..(modules + 8) * scale {
                let (mx, my) = (x / scale, y / scale);
                let dark = mx >= 4
                    && my >= 4
                    && mx < modules + 4
                    && my < modules + 4
                    && code[((mx - 4) as usize, (my - 4) as usize)] == qrcode::Color::Dark;
                img.put_pixel(ox + x, oy + y, image::Luma([if dark { 0 } else { 255 }]));
            }
        }
        assert_eq!(decode(&img), vec![link.to_string()]);
        assert!(decode(&GrayImage::from_pixel(300, 200, image::Luma([255]))).is_empty());
    }
}
