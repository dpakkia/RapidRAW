//! Request checks for the local agent API: token, `Origin` and `Host`.
//!
//! Kept free of hyper and Tauri types so the rules can be unit tested directly.

use std::fs;
use std::io::Write;
use std::path::Path;

/// Why a request was refused before reaching a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    /// A browser sent the request (it carries an `Origin` header).
    OriginNotAllowed,
    /// `Host` is missing or is not `127.0.0.1:<port>` / `localhost:<port>` (DNS rebinding guard).
    BadHost,
    /// `Authorization: Bearer <token>` is missing or wrong.
    Unauthorized,
}

impl AuthError {
    pub fn status(self) -> u16 {
        match self {
            AuthError::OriginNotAllowed | AuthError::BadHost => 403,
            AuthError::Unauthorized => 401,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            AuthError::OriginNotAllowed => "origin_not_allowed",
            AuthError::BadHost => "bad_host",
            AuthError::Unauthorized => "unauthorized",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            AuthError::OriginNotAllowed => {
                "Requests from web pages (with an Origin header) are not accepted."
            }
            AuthError::BadHost => "The Host header must be 127.0.0.1:<port> or localhost:<port>.",
            AuthError::Unauthorized => "Missing or wrong bearer token.",
        }
    }
}

/// Header values relevant to the checks, as received (`None` when absent or not valid UTF-8).
#[derive(Debug, Default, Clone, Copy)]
pub struct RequestHeaders<'a> {
    pub origin: Option<&'a str>,
    pub host: Option<&'a str>,
    pub authorization: Option<&'a str>,
    /// True when the request carried more than one `Host` or `Authorization` header.
    pub duplicated: bool,
}

/// Runs every check in order: Origin, Host, token.
pub fn check_request(
    headers: &RequestHeaders,
    expected_token: &str,
    port: u16,
) -> Result<(), AuthError> {
    if headers.origin.is_some() {
        return Err(AuthError::OriginNotAllowed);
    }
    if headers.duplicated {
        return Err(AuthError::BadHost);
    }
    if !host_allowed(headers.host, port) {
        return Err(AuthError::BadHost);
    }
    if !token_matches(headers.authorization, expected_token) {
        return Err(AuthError::Unauthorized);
    }
    Ok(())
}

/// Only `127.0.0.1:<port>` and `localhost:<port>` (host part case-insensitive), with the exact port.
pub fn host_allowed(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else { return false };
    let Some((name, host_port)) = host.trim().rsplit_once(':') else {
        return false;
    };
    let name_ok = name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost");
    name_ok && host_port == port.to_string()
}

/// `Authorization: Bearer <token>`, scheme case-insensitive, token compared in constant time.
pub fn token_matches(authorization: Option<&str>, expected_token: &str) -> bool {
    let Some(value) = authorization else {
        return false;
    };
    let Some((scheme, token)) = value.trim().split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("bearer") || expected_token.is_empty() {
        return false;
    }
    constant_time_eq(token.trim().as_bytes(), expected_token.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// 256 random bits from the OS generator, hex encoded (64 characters).
pub fn generate_token() -> Result<String, String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "could not read random bytes".to_string())?;
    Ok(hex::encode(bytes))
}

/// Writes `contents` to `path` readable and writable by the owner only (0600 on Unix).
///
/// The old file is removed first and the new one is created exclusively, so an existing file or
/// symlink with looser permissions is never reused.
pub fn write_private_file(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const PORT: u16 = 17356;

    fn headers<'a>(
        origin: Option<&'a str>,
        host: Option<&'a str>,
        auth: Option<&'a str>,
    ) -> RequestHeaders<'a> {
        RequestHeaders {
            origin,
            host,
            authorization: auth,
            duplicated: false,
        }
    }

    fn bearer(token: &str) -> String {
        format!("Bearer {token}")
    }

    #[test]
    fn accepts_valid_request() {
        let auth = bearer(TOKEN);
        let h = headers(None, Some("127.0.0.1:17356"), Some(&auth));
        assert_eq!(check_request(&h, TOKEN, PORT), Ok(()));
        let h = headers(None, Some("localhost:17356"), Some(&auth));
        assert_eq!(check_request(&h, TOKEN, PORT), Ok(()));
    }

    #[test]
    fn token_missing_wrong_or_malformed_is_unauthorized() {
        let host = Some("127.0.0.1:17356");
        assert_eq!(
            check_request(&headers(None, host, None), TOKEN, PORT),
            Err(AuthError::Unauthorized)
        );
        let wrong = bearer(&TOKEN.replace('0', "1"));
        assert_eq!(
            check_request(&headers(None, host, Some(&wrong)), TOKEN, PORT),
            Err(AuthError::Unauthorized)
        );
        let short = bearer(&TOKEN[..10]);
        assert_eq!(
            check_request(&headers(None, host, Some(&short)), TOKEN, PORT),
            Err(AuthError::Unauthorized)
        );
        let basic = format!("Basic {TOKEN}");
        assert_eq!(
            check_request(&headers(None, host, Some(&basic)), TOKEN, PORT),
            Err(AuthError::Unauthorized)
        );
        assert_eq!(
            check_request(&headers(None, host, Some(TOKEN)), TOKEN, PORT),
            Err(AuthError::Unauthorized)
        );
        assert_eq!(
            check_request(&headers(None, host, Some("Bearer ")), TOKEN, PORT),
            Err(AuthError::Unauthorized)
        );
    }

    #[test]
    fn bearer_scheme_is_case_insensitive() {
        let auth = format!("bearer {TOKEN}");
        assert!(token_matches(Some(&auth), TOKEN));
    }

    #[test]
    fn empty_expected_token_never_matches() {
        assert!(!token_matches(Some("Bearer "), ""));
        assert!(!token_matches(Some("Bearer x"), ""));
    }

    #[test]
    fn any_origin_is_rejected_even_with_valid_token() {
        let auth = bearer(TOKEN);
        for origin in ["http://evil.example", "null", "http://127.0.0.1:17356", ""] {
            let h = headers(Some(origin), Some("127.0.0.1:17356"), Some(&auth));
            assert_eq!(
                check_request(&h, TOKEN, PORT),
                Err(AuthError::OriginNotAllowed),
                "origin {origin:?}"
            );
        }
    }

    #[test]
    fn origin_is_checked_before_token() {
        let h = headers(Some("http://evil.example"), Some("127.0.0.1:17356"), None);
        assert_eq!(
            check_request(&h, TOKEN, PORT),
            Err(AuthError::OriginNotAllowed)
        );
    }

    #[test]
    fn host_must_be_loopback_name_with_exact_port() {
        assert!(host_allowed(Some("127.0.0.1:17356"), PORT));
        assert!(host_allowed(Some("localhost:17356"), PORT));
        assert!(host_allowed(Some("LocalHost:17356"), PORT));
        for bad in [
            "127.0.0.1",
            "localhost",
            "127.0.0.1:80",
            "127.0.0.1:173560",
            "evil.example:17356",
            "localhost.evil.example:17356",
            "127.0.0.2:17356",
            "[::1]:17356",
            "0.0.0.0:17356",
            ":17356",
            "",
        ] {
            assert!(
                !host_allowed(Some(bad), PORT),
                "host {bad:?} should be refused"
            );
        }
        assert!(!host_allowed(None, PORT));
    }

    #[test]
    fn bad_host_is_rejected_even_with_valid_token() {
        let auth = bearer(TOKEN);
        let h = headers(None, Some("rebind.example:17356"), Some(&auth));
        assert_eq!(check_request(&h, TOKEN, PORT), Err(AuthError::BadHost));
        let h = headers(None, None, Some(&auth));
        assert_eq!(check_request(&h, TOKEN, PORT), Err(AuthError::BadHost));
    }

    #[test]
    fn duplicated_headers_are_rejected() {
        let auth = bearer(TOKEN);
        let mut h = headers(None, Some("127.0.0.1:17356"), Some(&auth));
        h.duplicated = true;
        assert_eq!(check_request(&h, TOKEN, PORT), Err(AuthError::BadHost));
    }

    #[test]
    fn generated_tokens_are_256_bit_hex_and_unique() {
        let a = generate_token().unwrap();
        let b = generate_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[cfg(unix)]
    #[test]
    fn token_file_is_owner_only_and_replaces_loose_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("agent-api.token");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        write_private_file(&path, "secret").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), "secret");
    }
}
