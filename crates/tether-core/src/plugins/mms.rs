//! Picture messages (MMS) sent from the computer: a `kdeconnect.sms.request` that carries files.
//!
//! Wire format, from kdeconnect-kde:plugins/sms/smsplugin.cpp `SmsPlugin::sendSms` and
//! smsplugin.h (`PACKET_TYPE_SMS_REQUEST`): the usual version 2 body (`version`, `addresses`,
//! `messageBody`, optional `subID`) plus `attachments`, a list of
//! `{"fileName", "mimeType", "base64EncodedFile"}`, the whole file inline in the JSON line.
//! kdeconnect-android:plugins/sms/SMSPlugin.kt reads them with `SMSHelper.jsonArrayToAttachmentsList`
//! (all three keys required, or the whole list is dropped) and `SmsMmsUtils.sendMessage` puts the
//! decoded bytes into the MMS as they are: the phone neither shrinks nor converts them, so a file
//! over the carrier's MMS size limit just fails on the phone, silently (upstream: "TODO: Notify
//! other end"). That is why the size checks live on this side.

use serde_json::{json, Value};
use thiserror::Error;

use super::sms;
use crate::Packet;

/// The most a message's files may add up to. Carriers set their own MMS limit through Android's
/// `CarrierConfigManager.KEY_MMS_MAX_MESSAGE_SIZE_INT`: the Android default is 300 KB and the
/// big carriers allow about 1 MB. Bigger never gets through, so refuse it here with a reason
/// instead of letting the phone drop it. Pictures the app can re-encode are shrunk to
/// [`SHRINK_TARGET_BYTES`] first, which fits every carrier.
pub const MAX_TOTAL_BYTES: usize = 1024 * 1024;

/// Size the app shrinks photos to: Android's default carrier MMS limit, with room for the text.
pub const SHRINK_TARGET_BYTES: usize = 280 * 1024;

/// Android's MMS composer (and Google Messages) caps a message at 10 attachments.
pub const MAX_FILES: usize = 10;

/// One file to send, already read from disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub file_name: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Error, PartialEq)]
pub enum AttachmentError {
    #[error("{0} is empty.")]
    Empty(String),
    #[error(
        "{0} can't go in a picture message. Pictures, videos, sound clips and contact cards can."
    )]
    Unsupported(String),
    #[error("{name} is {}. A picture message can carry up to {}.", human_size(*size), human_size(MAX_TOTAL_BYTES))]
    TooBig { name: String, size: usize },
    #[error("These files add up to {}. A picture message can carry up to {}.", human_size(*.0), human_size(MAX_TOTAL_BYTES))]
    TooBigTogether(usize),
    #[error("A picture message can carry up to {MAX_FILES} files.")]
    TooMany,
}

/// "300 KB", "1.2 MB": the units people see in a file manager (base 1024, like Android's limit).
pub fn human_size(bytes: usize) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Checks one file and works out its type. The type comes from the file's first bytes, so a
/// renamed file still goes as what it is; the name only decides for formats without a signature.
pub fn attachment(file_name: &str, data: Vec<u8>) -> Result<Attachment, AttachmentError> {
    if data.is_empty() {
        return Err(AttachmentError::Empty(file_name.into()));
    }
    let mime = sniff_mime(&data)
        .or_else(|| mime_from_name(file_name))
        .ok_or_else(|| AttachmentError::Unsupported(file_name.into()))?;
    if data.len() > MAX_TOTAL_BYTES {
        return Err(AttachmentError::TooBig {
            name: file_name.into(),
            size: data.len(),
        });
    }
    Ok(Attachment {
        file_name: file_name.into(),
        mime_type: mime.into(),
        data,
    })
}

/// A text with files, as `kdeconnect.sms.request` version 2. `messageBody` is always present,
/// even empty: older Android releases read it without a default.
pub fn send(
    addresses: &[String],
    body: &str,
    sub_id: Option<i64>,
    files: &[Attachment],
) -> Result<Packet, AttachmentError> {
    if files.len() > MAX_FILES {
        return Err(AttachmentError::TooMany);
    }
    let total: usize = files.iter().map(|f| f.data.len()).sum();
    if total > MAX_TOTAL_BYTES {
        return Err(AttachmentError::TooBigTogether(total));
    }
    let mut p = sms::send(addresses, body, sub_id);
    if !files.is_empty() {
        let list: Vec<Value> = files
            .iter()
            .map(|f| {
                json!({
                    "fileName": f.file_name,
                    "mimeType": f.mime_type,
                    "base64EncodedFile": base64(&f.data),
                })
            })
            .collect();
        p.body.insert("attachments".into(), Value::Array(list));
    }
    Ok(p)
}

/// Types an MMS can carry (OMA MMS conformance: images, video, audio, vCard), by signature.
pub fn sniff_mime(d: &[u8]) -> Option<&'static str> {
    let at = |i: usize, sig: &[u8]| d.get(i..i + sig.len()) == Some(sig);
    if at(0, b"\xFF\xD8\xFF") {
        return Some("image/jpeg");
    }
    if at(0, b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if at(0, b"GIF87a") || at(0, b"GIF89a") {
        return Some("image/gif");
    }
    if at(0, b"RIFF") && at(8, b"WEBP") {
        return Some("image/webp");
    }
    if at(0, b"BM") && d.len() > 14 {
        return Some("image/bmp");
    }
    if at(0, b"#!AMR\n") {
        return Some("audio/amr");
    }
    if at(0, b"ID3") {
        return Some("audio/mpeg");
    }
    if at(0, b"OggS") {
        return Some("audio/ogg");
    }
    if d.len() > 11 && d[..11].eq_ignore_ascii_case(b"BEGIN:VCARD") {
        return Some("text/x-vcard");
    }
    // ISO base media (HEIC, MP4, 3GP): `ftyp` then a four-letter brand.
    if at(4, b"ftyp") {
        let brand = d.get(8..12)?;
        return match brand {
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" => Some("image/heic"),
            b"mif1" | b"msf1" => Some("image/heif"),
            b"avif" => Some("image/avif"),
            b"M4A " => Some("audio/mp4"),
            b"qt  " => Some("video/quicktime"),
            _ if brand.starts_with(b"3gp") => Some("video/3gpp"),
            _ if brand.starts_with(b"3g2") => Some("video/3gpp2"),
            _ => Some("video/mp4"),
        };
    }
    None
}

/// For files without a reliable signature (a vCard with a byte-order mark, a bare MP3 frame).
pub fn mime_from_name(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "mp3" => "audio/mpeg",
        "amr" => "audio/amr",
        "vcf" => "text/x-vcard",
        _ => return None,
    })
}

/// Standard base64 with padding: Android decodes with `Base64.DEFAULT`.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = |i: usize| u32::from(*chunk.get(i).unwrap_or(&0));
        let n = (b(0) << 16) | (b(1) << 8) | b(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mms_packet_matches_upstream() {
        let png = b"\x89PNG\r\n\x1a\nrest".to_vec();
        let Ok(a) = attachment("cat.jpg", png.clone()) else {
            panic!("png refused")
        };
        // The bytes win over a misleading name.
        assert_eq!(a.mime_type, "image/png");
        let Ok(p) = send(&["+15555550101".into()], "Look", Some(3), &[a]) else {
            panic!("build")
        };
        assert_eq!(p.kind, "kdeconnect.sms.request");
        assert_eq!(p.body["version"], 2);
        assert_eq!(p.body["addresses"], json!([{"address": "+15555550101"}]));
        assert_eq!(p.body["messageBody"], "Look");
        assert_eq!(p.body["subID"], 3);
        assert_eq!(
            p.body["attachments"],
            json!([{"fileName": "cat.jpg", "mimeType": "image/png",
                    "base64EncodedFile": "iVBORw0KGgpyZXN0"}])
        );

        // Text only stays exactly the old packet: no empty `attachments` list.
        let Ok(plain) = send(&["1".into()], "hi", None, &[]) else {
            panic!("build")
        };
        assert_eq!(plain.body, sms::send(&["1".into()], "hi", None).body);

        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(
            attachment("notes.txt", b"plain words".to_vec()),
            Err(AttachmentError::Unsupported("notes.txt".into()))
        );
        assert_eq!(
            attachment("x.jpg", vec![]),
            Err(AttachmentError::Empty("x.jpg".into()))
        );
        let mut big = b"\xFF\xD8\xFF".to_vec();
        big.resize(MAX_TOTAL_BYTES + 1, 0);
        assert!(matches!(
            attachment("big.jpg", big),
            Err(AttachmentError::TooBig { .. })
        ));
        let mut half = b"\xFF\xD8\xFF".to_vec();
        half.resize(MAX_TOTAL_BYTES / 2 + 1, 0);
        let Ok(h) = attachment("half.jpg", half) else {
            panic!("half")
        };
        assert_eq!(
            send(&["1".into()], "", None, &[h.clone(), h]),
            Err(AttachmentError::TooBigTogether(MAX_TOTAL_BYTES + 2))
        );
        assert_eq!(sniff_mime(b"\0\0\0\x18ftypheic\0\0"), Some("image/heic"));
        assert_eq!(sniff_mime(b"\0\0\0\x18ftyp3gp5\0\0"), Some("video/3gpp"));
    }
}
