//! `signatureCipher` parsing, deciphered-URL assembly and `n` parameter
//! handling (port of Android `CipherDeobfuscator.parseQueryParams`,
//! `deobfuscateInternal` and `transformNInternal`). Pure string work: the
//! JS that actually solves the challenges runs in the helper.

/// One `signatureCipher` (or legacy `cipher`) value of an adaptive format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureCipher {
    /// Stream URL without the signature.
    pub url: String,
    /// Obfuscated signature (`s`).
    pub s: String,
    /// Query parameter the deciphered signature goes in (`sp`, default `signature`).
    pub sp: String,
}

/// Parse `s=…&sp=sig&url=https%3A…` (values percent-encoded).
pub fn parse_signature_cipher(cipher: &str) -> Option<SignatureCipher> {
    let mut s = None;
    let mut sp = None;
    let mut url = None;
    for pair in cipher.split('&') {
        let Some((k, v)) = pair.split_once('=') else { continue };
        let v = percent_decode(v);
        match percent_decode(k).as_str() {
            "s" => s = Some(v),
            "sp" => sp = Some(v),
            "url" => url = Some(v),
            _ => {}
        }
    }
    let s = s.filter(|v| !v.is_empty())?;
    let url = url.filter(|v| !v.is_empty())?;
    Some(SignatureCipher { url, s, sp: sp.filter(|v| !v.is_empty()).unwrap_or_else(|| "signature".into()) })
}

/// The playable URL once `s` is deciphered: `url` + `&{sp}={sig}`.
pub fn assemble_url(cipher: &SignatureCipher, deciphered: &str) -> String {
    append_query(&cipher.url, &cipher.sp, deciphered)
}

/// Append `key=value` (value percent-encoded) to a URL.
pub fn append_query(url: &str, key: &str, value: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{key}={}", percent_encode(value))
}

/// Decoded value of the URL's `n` query parameter, if any.
pub fn n_param(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or(query);
    query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| *k == "n")
        .map(|(_, v)| percent_decode(v))
        .filter(|v| !v.is_empty())
}

/// Replace the first `n=` query parameter's value (encoded) with `new_n`;
/// the URL is returned unchanged when it has no `n`.
pub fn replace_n_param(url: &str, new_n: &str) -> String {
    let Some((base, query)) = url.split_once('?') else { return url.to_string() };
    let mut replaced = false;
    let parts: Vec<String> = query
        .split('&')
        .map(|p| {
            if !replaced && p.starts_with("n=") {
                replaced = true;
                format!("n={}", percent_encode(new_n))
            } else {
                p.to_string()
            }
        })
        .collect();
    if !replaced {
        return url.to_string();
    }
    format!("{base}?{}", parts.join("&"))
}

/// `application/x-www-form-urlencoded`-style decoding (`+` is a space).
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push(h << 4 | l);
                        i += 3;
                        continue;
                    }
                    _ => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-encode everything but RFC 3986 unreserved characters (what
/// Android's `Uri.encode` does).
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_signature_cipher() {
        let c = parse_signature_cipher(
            "s=AOq0QJ8wRgIhAK%3D%3DxyZ&sp=sig&url=https%3A%2F%2Frr1---sn-abc.googlevideo.com%2Fvideoplayback%3Fexpire%3D1%26itag%3D140%26n%3DabcDEF",
        )
        .unwrap();
        assert_eq!(c.s, "AOq0QJ8wRgIhAK==xyZ");
        assert_eq!(c.sp, "sig");
        assert_eq!(c.url, "https://rr1---sn-abc.googlevideo.com/videoplayback?expire=1&itag=140&n=abcDEF");
        assert_eq!(
            assemble_url(&c, "deci+phered/="),
            "https://rr1---sn-abc.googlevideo.com/videoplayback?expire=1&itag=140&n=abcDEF&sig=deci%2Bphered%2F%3D"
        );
    }

    #[test]
    fn signature_cipher_defaults_and_rejects() {
        let c = parse_signature_cipher("url=https%3A%2F%2Fx%2Fv&s=abc").unwrap();
        assert_eq!(c.sp, "signature");
        assert_eq!(assemble_url(&c, "q"), "https://x/v?signature=q");
        assert!(parse_signature_cipher("sp=sig&url=https%3A%2F%2Fx").is_none());
        assert!(parse_signature_cipher("s=abc&sp=sig").is_none());
        assert!(parse_signature_cipher("").is_none());
    }

    #[test]
    fn n_param_read_and_replace() {
        let url = "https://h/videoplayback?expire=1&n=ab%2Dc_D&itag=251&sn=keep";
        assert_eq!(n_param(url).as_deref(), Some("ab-c_D"));
        assert_eq!(replace_n_param(url, "x/y"), "https://h/videoplayback?expire=1&n=x%2Fy&itag=251&sn=keep");
        // `sn=` and the like are not `n`.
        assert_eq!(n_param("https://h/v?sn=1&in=2"), None);
        assert_eq!(replace_n_param("https://h/v?sn=1", "z"), "https://h/v?sn=1");
        assert_eq!(n_param("https://h/v"), None);
        assert_eq!(replace_n_param("https://h/v?n=a&n=b", "c"), "https://h/v?n=c&n=b");
        assert_eq!(n_param("https://h/v?n=first#frag"), Some("first".into()));
    }

    #[test]
    fn percent_round_trip() {
        assert_eq!(percent_decode("a%20b+c%2Fd%zz%"), "a b c/d%zz%");
        assert_eq!(percent_encode("a b/c~d_e.f-g"), "a%20b%2Fc~d_e.f-g");
        assert_eq!(percent_decode(&percent_encode("ü=&?")), "ü=&?");
        assert_eq!(append_query("https://h/v", "pot", "a+b"), "https://h/v?pot=a%2Bb");
    }
}
