use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ntex::http::HeaderMap;

use crate::cookies;

pub const FLASH_COOKIE: &str = "fondasi_flash";

/// Single-read flash (mirrors fondasi flash.Load): read from the cookie,
/// placed into request extensions by the flash filter, and cleared on
/// the response by the cookies middleware.
#[derive(Clone, Debug, PartialEq)]
pub struct Flash {
    pub kind: String,
    pub msg: String,
}

/// Parse the flash cookie out of request headers (None when absent/invalid).
pub fn parse(headers: &HeaderMap) -> Option<Flash> {
    let v = cookies::get(headers, FLASH_COOKIE)?;
    let raw = URL_SAFE_NO_PAD.decode(v).ok()?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (kind, msg) = text.split_once('|')?;
    Some(Flash {
        kind: kind.to_string(),
        msg: msg.to_string(),
    })
}

/// Set-Cookie value that clears the flash cookie.
pub fn clear_header_value() -> String {
    cookies::set_cookie(
        FLASH_COOKIE,
        "",
        "Path=/; Max-Age=0; HttpOnly; SameSite=Lax",
    )
}

/// Set a flash for the next response (base64url-encoded "kind|msg").
pub fn set_flash(headers: &mut HeaderMap, kind: &str, msg: &str) {
    let v = URL_SAFE_NO_PAD.encode(format!("{kind}|{msg}"));
    if let Ok(hv) = ntex::http::header::HeaderValue::from_str(&cookies::set_cookie(
        FLASH_COOKIE,
        &v,
        "Path=/; Max-Age=60; HttpOnly; SameSite=Lax",
    )) {
        headers.append(ntex::http::header::SET_COOKIE, hv);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header_with_cookie(cookie: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(ntex::http::header::COOKIE, cookie.parse().unwrap());
        h
    }

    #[test]
    fn roundtrip_and_invalid() {
        // absent -> None
        assert_eq!(parse(&HeaderMap::new()), None);
        // not base64 -> None
        assert_eq!(
            parse(&header_with_cookie(&format!("{FLASH_COOKIE}=!!!not-base64!!!"))),
            None
        );
        // valid base64 but no kind|msg separator -> None
        let encoded = URL_SAFE_NO_PAD.encode("noseparator");
        assert_eq!(
            parse(&header_with_cookie(&format!("{FLASH_COOKIE}={encoded}"))),
            None
        );
        // proper roundtrip through set_flash's own cookie value
        let mut headers = HeaderMap::new();
        set_flash(&mut headers, "success", "hello world");
        let cookie = headers
            .get(ntex::http::header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let val = cookie.split(';').next().unwrap();
        assert_eq!(
            parse(&header_with_cookie(val)),
            Some(Flash {
                kind: "success".into(),
                msg: "hello world".into()
            })
        );
        assert!(clear_header_value().contains("Max-Age=0"));
    }
}
