use super::*;

const RFC_SHA1: &[u8] = b"12345678901234567890";
const RFC_SHA256: &[u8] = b"12345678901234567890123456789012";
const RFC_SHA512: &[u8] = b"1234567890123456789012345678901234567890123456789012345678901234";

#[test]
fn hotp_matches_rfc4226() {
    // RFC 4226, Appendix D.
    let want = [
        "755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583", "399871",
        "520489",
    ];
    for (c, w) in want.iter().enumerate() {
        assert_eq!(hotp(RFC_SHA1, c as u64, 6, Algo::Sha1), *w, "counter {c}");
    }
}

#[test]
fn totp_matches_rfc6238() {
    // RFC 6238, Appendix B: 8 digits, 30 s.
    let rows: [(u64, &str, &str, &str); 6] = [
        (59, "94287082", "46119246", "90693936"),
        (1111111109, "07081804", "68084774", "25091201"),
        (1111111111, "14050471", "67062674", "99943326"),
        (1234567890, "89005924", "91819424", "93441116"),
        (2000000000, "69279037", "90698825", "38618901"),
        (20000000000, "65353130", "77737706", "47863826"),
    ];
    for (t, s1, s256, s512) in rows {
        assert_eq!(totp(RFC_SHA1, t, 30, 8, Algo::Sha1), s1, "SHA1 at {t}");
        assert_eq!(
            totp(RFC_SHA256, t, 30, 8, Algo::Sha256),
            s256,
            "SHA256 at {t}"
        );
        assert_eq!(
            totp(RFC_SHA512, t, 30, 8, Algo::Sha512),
            s512,
            "SHA512 at {t}"
        );
    }
    // Six digits are the last six; a 60 s period halves the step.
    assert_eq!(totp(RFC_SHA1, 59, 30, 6, Algo::Sha1), "287082");
    assert_eq!(totp(RFC_SHA1, 119, 60, 6, Algo::Sha1), "287082");
}

#[test]
fn code_at_counts_down() {
    let a = parse_otpauth("otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ").unwrap();
    assert_eq!(a.code_at(59), ("287082".to_string(), 1));
    assert_eq!(a.code_at(60).1, 30);
    let h = parse_otpauth("otpauth://hotp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&counter=3")
        .unwrap();
    assert_eq!(h.code_at(12345), ("969429".to_string(), 0));
}

#[test]
fn base32_round_trips_and_forgives_typing() {
    assert_eq!(base32_encode(b"Hello!\xde\xad\xbe\xef"), "JBSWY3DPEHPK3PXP");
    assert_eq!(
        base32_decode("jbsw y3dp-ehpk 3pxp====").unwrap(),
        b"Hello!\xde\xad\xbe\xef"
    );
    for n in 0..40u8 {
        let data: Vec<u8> = (0..n).map(|i| i.wrapping_mul(37)).collect();
        assert_eq!(base32_decode(&base32_encode(&data)).unwrap(), data);
    }
    assert!(base32_decode("JBSW0").is_none(), "0 and 1 aren't base32");
    assert_eq!(base64_decode("aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
    assert_eq!(base64_decode("-_8").unwrap(), base64_decode("+/8").unwrap());
}

#[test]
fn otpauth_links_parse() {
    let a = parse_otpauth(
        "otpauth://totp/ACME%20Co:john.doe@email.com?secret=HXDMVJECJJWSRB3HWIZR4IFUGFTMXBOZ&issuer=ACME%20Co&algorithm=SHA256&digits=8&period=60",
    )
    .unwrap();
    assert_eq!(
        (
            a.issuer.as_str(),
            a.name.as_str(),
            a.algo,
            a.digits,
            a.period,
            a.kind
        ),
        (
            "ACME Co",
            "john.doe@email.com",
            Algo::Sha256,
            8,
            60,
            Kind::Totp
        )
    );
    assert_eq!(a.secret, "HXDMVJECJJWSRB3HWIZR4IFUGFTMXBOZ");
    // The issuer parameter wins over the label's prefix; a label without one is the account.
    let b = parse_otpauth("OTPAUTH://TOTP/Old:me?secret=jbswy3dpehpk3pxp&issuer=New").unwrap();
    assert_eq!((b.issuer.as_str(), b.name.as_str()), ("New", "me"));
    let c = parse_otpauth("otpauth://totp/me%40example.com?secret=JBSWY3DPEHPK3PXP").unwrap();
    assert_eq!((c.issuer.as_str(), c.name.as_str()), ("", "me@example.com"));
    let h =
        parse_otpauth("otpauth://hotp/Bank:me?secret=JBSWY3DPEHPK3PXP&counter=42&algorithm=SHA512")
            .unwrap();
    assert_eq!((h.kind, h.counter, h.algo), (Kind::Hotp, 42, Algo::Sha512));
    // A round trip through to_otpauth keeps everything.
    for x in [&a, &b, &c, &h] {
        assert_eq!(&parse_otpauth(&x.to_otpauth()).unwrap(), x);
    }
}

#[test]
fn otpauth_links_refuse_what_cant_work() {
    for (uri, why) in [
        ("https://example.com", "otpauth"),
        ("otpauth://totp/x?issuer=a", "no key"),
        ("otpauth://totp/x?secret=0000", "isn't valid"),
        (
            "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&algorithm=MD5",
            "MD5",
        ),
        (
            "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=4",
            "4 digits",
        ),
        (
            "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=1",
            "every 1 seconds",
        ),
        ("otpauth://hotp/x?secret=JBSWY3DPEHPK3PXP", "no counter"),
        ("otpauth://steam/x?secret=JBSWY3DPEHPK3PXP", "Steam"),
        ("otpauth://totp/?secret=JBSWY3DPEHPK3PXP", "no name"),
    ] {
        let e = parse_otpauth(uri).unwrap_err().0;
        assert!(e.contains(why), "{uri}: {e}");
        assert!(e.ends_with('.') && e.starts_with(char::is_uppercase), "{e}");
    }
}

#[test]
fn secrets_stay_out_of_debug_output() {
    let a = parse_otpauth("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP").unwrap();
    assert!(!format!("{a:?}").contains("JBSWY3DPEHPK3PXP"));
}

/// Builds an OtpParameters message the way Google Authenticator does.
fn otp_param(
    secret: &[u8],
    name: &str,
    issuer: &str,
    algo: u8,
    digits: u8,
    kind: u8,
    counter: u8,
) -> Vec<u8> {
    let mut m = vec![0x0a, secret.len() as u8];
    m.extend_from_slice(secret);
    m.extend([0x12, name.len() as u8]);
    m.extend_from_slice(name.as_bytes());
    m.extend([0x1a, issuer.len() as u8]);
    m.extend_from_slice(issuer.as_bytes());
    m.extend([0x20, algo, 0x28, digits, 0x30, kind, 0x38, counter]);
    m
}

fn b64(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..=c.len() {
            s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    s
}

#[test]
fn google_migration_links_parse() {
    // The example from Google Authenticator's export that circulates in every decoder's docs.
    let r = parse_migration(
        "otpauth-migration://offline?data=CjEKCkhlbGxvId6tvu8SGEV4YW1wbGU6YWxpY2VAZ29vZ2xlLmNvbRoHRXhhbXBsZTAC",
    )
    .unwrap();
    assert_eq!(r.skipped, Vec::<String>::new());
    let a = &r.accounts[0];
    assert_eq!(
        (a.issuer.as_str(), a.name.as_str(), a.secret.as_str()),
        ("Example", "alice@google.com", "JBSWY3DPEHPK3PXP")
    );
    assert_eq!(
        (a.kind, a.algo, a.digits, a.period),
        (Kind::Totp, Algo::Sha1, 6, 30)
    );

    // Two accounts, a batch header, URL-encoded base64; an MD5 one is skipped by name.
    let mut payload = Vec::new();
    for p in [
        otp_param(b"12345678901234567890", "me@x.org", "Bank", 3, 2, 1, 7),
        otp_param(b"abcdefghij", "Mail:you", "Mail", 2, 1, 2, 0),
        otp_param(b"zzzzzzzzzz", "old", "Legacy", 4, 1, 2, 0),
    ] {
        payload.extend([0x0a, p.len() as u8]);
        payload.extend(p);
    }
    payload.extend([0x10, 1, 0x18, 1, 0x20, 0, 0x28, 0x95, 0x9a, 0xef, 0x3a]);
    let data = b64(&payload)
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D");
    let r = parse_migration(&format!("otpauth-migration://offline?data={data}")).unwrap();
    assert_eq!(r.accounts.len(), 2);
    let (bank, mail) = (&r.accounts[0], &r.accounts[1]);
    assert_eq!(
        (bank.kind, bank.algo, bank.digits, bank.counter),
        (Kind::Hotp, Algo::Sha512, 8, 7)
    );
    assert_eq!(bank.key(), b"12345678901234567890");
    assert_eq!(
        (mail.issuer.as_str(), mail.name.as_str(), mail.algo),
        ("Mail", "you", Algo::Sha256)
    );
    assert_eq!(r.skipped, vec!["Legacy (old)".to_string()]);

    assert!(parse_migration("otpauth-migration://offline?data=%%%").is_err());
    assert!(
        parse_migration("otpauth-migration://offline?data=CjEK").is_err(),
        "cut short"
    );
    assert!(parse_migration("otpauth-migration://offline").is_err());
}

#[test]
fn pasted_text_takes_several_links() {
    let text = "\n otpauth://totp/A:a?secret=JBSWY3DPEHPK3PXP \n\notpauth://totp/B:b?secret=GEZDGNBVGY3TQOJQ\nnot a link\n";
    let r = parse_links(text).unwrap();
    assert_eq!(
        r.accounts
            .iter()
            .map(|a| a.issuer.as_str())
            .collect::<Vec<_>>(),
        ["A", "B"]
    );
    assert!(parse_links("hello").unwrap_err().0.contains("otpauth"));
    assert!(parse_links("otpauth://totp/x?secret=0000")
        .unwrap_err()
        .0
        .contains("isn't valid"));
}
