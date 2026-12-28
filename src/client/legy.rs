//! LEGY endpoint constant and V3 JWT access token helpers for direct TLS requests.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

pub const LEGY_HOST: &str = "https://legy.line-apps.com";

pub fn is_jwt(token: &str) -> bool {
    let mut parts = token.trim().split('.');
    let (Some(h), Some(p), Some(_sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let decode = |s: &str| {
        URL_SAFE_NO_PAD
            .decode(s.trim_end_matches('='))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    };
    let (Some(header), Some(payload)) = (decode(h), decode(p)) else {
        return false;
    };
    header["alg"].is_string()
        && ["ver", "scp", "exp", "iat", "sub", "iss", "aud"]
            .iter()
            .any(|k| !payload[k].is_null())
}

pub fn resolve_access_token(token: &str) -> &str {
    let trimmed = token.trim();
    if let Some((_, rest)) = trimmed.split_once(':')
        && is_jwt(rest)
    {
        return rest;
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jwt_detection_and_token_resolution() {
        let jwt = format!(
            "{}.{}.sig",
            URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256"}"#),
            URL_SAFE_NO_PAD.encode(br#"{"sub":"u123","exp":9999999999}"#)
        );
        assert!(is_jwt(&jwt));
        assert!(!is_jwt("synthetic"));
        assert_eq!(resolve_access_token(&jwt), jwt);
        assert_eq!(resolve_access_token(&format!("  u123:{jwt}  ")), jwt);
        assert_eq!(resolve_access_token("synthetic"), "synthetic");
    }
}
