//! The local self-signed certificate and helpers for peer certificates.
//! KDE Connect trusts by pinning the peer certificate at pairing time; there is no CA.

use std::{fs, path::Path};

use sha2::{Digest, Sha256};

use crate::{Error, Result};

pub struct LocalCert {
    pub cert_der: Vec<u8>,
    /// PKCS#8 private key. Never logged.
    pub key_der: Vec<u8>,
}

impl LocalCert {
    /// Loads `cert.der`/`key.der` from `dir`, creating them on first run.
    pub fn load_or_create(dir: &Path, device_id: &str) -> Result<Self> {
        let cert_path = dir.join("cert.der");
        let key_path = dir.join("key.der");
        if let (Ok(cert_der), Ok(key_der)) = (fs::read(&cert_path), fs::read(&key_path)) {
            if common_name(&cert_der).as_deref() == Some(device_id) {
                return Ok(LocalCert { cert_der, key_der });
            }
        }
        let cert = Self::generate(device_id)?;
        fs::create_dir_all(dir)?;
        // The key first: a certificate without its key would be loaded and fail every handshake.
        write_atomic_private(&key_path, &cert.key_der)?;
        write_atomic_private(&cert_path, &cert.cert_der)?;
        Ok(cert)
    }

    /// kdeconnect-kde:core/kdeconnectconfig.cpp `generateCertificate`: CN = device id,
    /// O = "KDE", OU = "KDE Connect" (kdeconnect-android:SslHelper.kt `initialiseCertificate`).
    /// The desktop side checks CN against the announced device id; keep it stable once paired.
    pub fn generate(device_id: &str) -> Result<Self> {
        use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, SerialNumber};
        let key = KeyPair::generate().map_err(|e| Error::Cert(e.to_string()))?;
        let mut params =
            CertificateParams::new(Vec::<String>::new()).map_err(|e| Error::Cert(e.to_string()))?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, device_id);
        dn.push(DnType::OrganizationName, "KDE");
        dn.push(DnType::OrganizationalUnitName, "KDE Connect");
        params.distinguished_name = dn;
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = rcgen::date_time_ymd(2034, 1, 1);
        params.serial_number = Some(SerialNumber::from_slice(
            &uuid::Uuid::new_v4().as_bytes()[..10],
        ));
        let cert = params
            .self_signed(&key)
            .map_err(|e| Error::Cert(e.to_string()))?;
        Ok(LocalCert {
            cert_der: cert.der().to_vec(),
            key_der: key.serialize_der(),
        })
    }

    /// The private key as PKCS#8 PEM for OpenSSH. The phone's file server accepts the key of our
    /// pinned certificate (kdeconnect-android SftpPlugin `SimplePublicKeyAuthenticator`;
    /// kdeconnect-kde plugins/sftp/mounter.cpp passes it as `IdentityFile`).
    pub fn key_pem(&self) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut b64 = String::new();
        for c in self.key_der.chunks(3) {
            let n = c
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
            for i in 0..4 {
                b64.push(if i <= c.len() {
                    T[(n >> (18 - 6 * i) & 63) as usize] as char
                } else {
                    '='
                });
            }
        }
        let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
        for line in b64.as_bytes().chunks(64) {
            pem.push_str(&String::from_utf8_lossy(line));
            pem.push('\n');
        }
        pem.push_str("-----END PRIVATE KEY-----\n");
        pem
    }
}

#[cfg(unix)]
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    Ok(fs::write(path, data)?)
}

/// Replaces `path` with `data` in one step, readable by this user only: a crash or a full disk
/// leaves either the old file or the new one, never half of one. The temporary name is unique,
/// so two writers of the same file can't tear each other's copy.
pub(crate) fn write_atomic_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let res = (|| {
        write_private(&tmp, data)?;
        fs::File::open(&tmp)?.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

struct DerTlv<'a> {
    tag: u8,
    raw: &'a [u8],
    value: &'a [u8],
    rest: &'a [u8],
}

/// Reads one strict ASN.1 DER TLV.
fn read_der_tlv(input: &[u8]) -> Option<DerTlv<'_>> {
    let &tag = input.first()?;
    let &len_byte = input.get(1)?;
    let (header_len, value_len) = if len_byte < 0x80 {
        (2usize, len_byte as usize)
    } else {
        let count = (len_byte & 0x7f) as usize;
        // Reject indefinite length (0) and lengths wider than usize.
        if count == 0 || count > std::mem::size_of::<usize>() {
            return None;
        }
        let len_bytes = input.get(2..2 + count)?;
        // Strict DER: reject non-minimal leading zero bytes.
        if len_bytes[0] == 0 {
            return None;
        }
        let mut len = 0usize;
        for &b in len_bytes {
            len = len.checked_shl(8)?.checked_add(b as usize)?;
        }
        if len < 0x80 {
            return None;
        }
        (2 + count, len)
    };
    let end = header_len.checked_add(value_len)?;
    let raw = input.get(..end)?;
    Some(DerTlv {
        tag,
        raw,
        value: &raw[header_len..],
        rest: &input[end..],
    })
}

/// Extracts `(subject_value, spki_raw_tlv)` from an X.509 DER certificate (RFC 5280 §4.1).
fn parse_tbs_subject_and_spki(der: &[u8]) -> Option<(&[u8], &[u8])> {
    let cert = read_der_tlv(der)?;
    if cert.tag != 0x30 || !cert.rest.is_empty() {
        return None;
    }
    let tbs_tlv = read_der_tlv(cert.value)?;
    if tbs_tlv.tag != 0x30 {
        return None;
    }
    let mut tbs = tbs_tlv.value;
    // Optional explicit [0] version (v2/v3); absent in v1 certificates.
    if tbs.first() == Some(&0xA0) {
        tbs = read_der_tlv(tbs)?.rest;
    }
    // Skip serialNumber, signature, issuer, validity.
    for _ in 0..4 {
        tbs = read_der_tlv(tbs)?.rest;
    }
    let subject = read_der_tlv(tbs)?;
    if subject.tag != 0x30 {
        return None;
    }
    let spki = read_der_tlv(subject.rest)?;
    if spki.tag != 0x30 {
        return None;
    }
    Some((subject.value, spki.raw))
}

/// Decodes an ASN.1 DirectoryString (RFC 5280) into a UTF-8 `String`.
fn decode_directory_string(tag: u8, bytes: &[u8]) -> Option<String> {
    match tag {
        // UTF8String, PrintableString, IA5String, TeletexString (subset)
        0x0C | 0x13 | 0x16 | 0x14 => std::str::from_utf8(bytes).ok().map(str::to_string),
        // BMPString (UCS-2 / UTF-16BE)
        0x1E if bytes.len().is_multiple_of(2) => {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_be_bytes(c))
                .collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

pub fn common_name(der: &[u8]) -> Option<String> {
    // OID 2.5.4.3 (id-at-commonName) in DER content bytes.
    const CN_OID: &[u8] = &[0x55, 0x04, 0x03];
    let (mut subject, _) = parse_tbs_subject_and_spki(der)?;
    while !subject.is_empty() {
        let rdn_tlv = read_der_tlv(subject)?;
        subject = rdn_tlv.rest;
        if rdn_tlv.tag != 0x31 {
            return None;
        }
        let mut rdn = rdn_tlv.value;
        while !rdn.is_empty() {
            let atv = read_der_tlv(rdn)?;
            rdn = atv.rest;
            if atv.tag != 0x30 {
                return None;
            }
            let oid = read_der_tlv(atv.value)?;
            if oid.tag != 0x06 {
                return None;
            }
            let val = read_der_tlv(oid.rest)?;
            if oid.value == CN_OID {
                return decode_directory_string(val.tag, val.value);
            }
        }
    }
    None
}

fn public_key_der(der: &[u8]) -> Option<Vec<u8>> {
    let (_, spki_raw) = parse_tbs_subject_and_spki(der)?;
    Some(spki_raw.to_vec())
}

/// Short code both screens show during pairing so the user can confirm no one is in the middle.
/// kdeconnect-kde:core/device.cpp `verificationKey`: SHA-256 over the larger public key DER, then
/// the smaller, then the pairing timestamp as decimal text; first 8 hex chars, upper case.
pub fn verification_key(local_der: &[u8], remote_der: &[u8], timestamp: i64) -> Option<String> {
    let mut a = public_key_der(local_der)?;
    let mut b = public_key_der(remote_der)?;
    if a < b {
        std::mem::swap(&mut a, &mut b);
    }
    let mut h = Sha256::new();
    h.update(&a);
    h.update(&b);
    h.update(timestamp.to_string().as_bytes());
    Some(hex::encode_upper(h.finalize())[..8].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_cert_has_device_id_as_cn() {
        let id = crate::identity::new_device_id();
        let c = LocalCert::generate(&id).ok();
        assert_eq!(c.and_then(|c| common_name(&c.cert_der)), Some(id));
    }

    #[test]
    fn verification_key_is_symmetric() {
        let a = LocalCert::generate(&crate::identity::new_device_id()).ok();
        let b = LocalCert::generate(&crate::identity::new_device_id()).ok();
        let (Some(a), Some(b)) = (a, b) else {
            panic!("cert generation failed")
        };
        let k1 = verification_key(&a.cert_der, &b.cert_der, 1700000000);
        let k2 = verification_key(&b.cert_der, &a.cert_der, 1700000000);
        assert_eq!(k1, k2);
        assert_eq!(k1.map(|k| k.len()), Some(8));
    }

    #[test]
    fn der_parser_rejects_malformed_and_handles_v1_and_bmp() {
        // Empty, truncated, indefinite-length, non-minimal length, and trailing garbage.
        for bad in [
            &[][..],
            &[0x30, 0x80, 0x00, 0x00],          // indefinite length
            &[0x30, 0x81, 0x05, 0, 0, 0, 0, 0], // non-minimal length (< 0x80)
            &[0x30, 0x82, 0x00, 0x80],          // leading zero in length
            &[0x30, 0x02, 0x05, 0x00, 0x00],    // trailing byte
        ] {
            assert_eq!(common_name(bad), None);
            assert_eq!(public_key_der(bad), None);
        }

        // Minimal v1 certificate (no [0] version tag) with BMPString CN "abc" and a dummy SPKI.
        let tlv = |tag: u8, v: &[u8]| -> Vec<u8> {
            let mut out = vec![tag];
            assert!(v.len() < 0x80);
            out.push(v.len() as u8);
            out.extend_from_slice(v);
            out
        };
        let oid_cn = tlv(0x06, &[0x55, 0x04, 0x03]);
        let bmp_abc = tlv(0x1E, &[0x00, b'a', 0x00, b'b', 0x00, b'c']);
        let atv = tlv(0x30, &[oid_cn, bmp_abc].concat());
        let rdn = tlv(0x31, &atv);
        let subject = tlv(0x30, &rdn);
        let spki = tlv(0x30, &[0x05, 0x00]);
        let null_field = tlv(0x05, &[]);
        // v1 TBSCertificate: serial, sig, issuer, validity, subject, spki
        let tbs = tlv(
            0x30,
            &[
                null_field.clone(),
                null_field.clone(),
                null_field.clone(),
                null_field,
                subject,
                spki.clone(),
            ]
            .concat(),
        );
        let cert = tlv(0x30, &tbs);
        assert_eq!(common_name(&cert).as_deref(), Some("abc"));
        assert_eq!(public_key_der(&cert), Some(spki));
    }
}
