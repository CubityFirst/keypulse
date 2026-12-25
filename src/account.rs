//! Who the upload token belongs to: `GET {origin}/v1/me`, and the profile picture it names.
//! Runs on a worker thread; the sync engine caches the result and hands it to the window.

use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::store::Account;

/// Largest picture the app downloads.
const MAX_PICTURE_BYTES: u64 = 2 * 1024 * 1024;
/// Decoded avatars are scaled so the longer side is at most this many pixels (2× a 32 pt circle,
/// with room for 3× displays).
const AVATAR_PX: u32 = 96;

pub enum MeError {
    /// 401: the Worker refused the token.
    Auth,
    /// 404: the Worker doesn't have `/v1/me` (yet).
    Missing,
    Other(String),
}

/// A decoded avatar: straight-alpha sRGB RGBA8.
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Deserialize)]
struct Me {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    picture: Option<String>,
}

/// HTTPS with ring's cryptography. Every `ureq` agent needs it: `ureq` is built without a default
/// (see `Cargo.toml`) and panics on an `https` address when it isn't told what to use.
///
/// rustls marks ring deprecated because it has no post-quantum key exchange. What keypulse sends is counts
/// and an upload token that can be revoked, so nothing in it needs to stay secret for decades.
#[allow(deprecated)]
pub fn tls() -> ureq::tls::TlsConfig {
    let ring = Arc::new(rustls::crypto::ring::default_provider());
    ureq::tls::TlsConfig::builder().unversioned_rustls_crypto_provider(ring).build()
}

pub fn fetch_me(agent: &ureq::Agent, origin: &str, token: &str) -> Result<Account, MeError> {
    let mut response = agent
        .get(format!("{origin}/v1/me"))
        .header("authorization", format!("Bearer {token}"))
        .call()
        .map_err(|e| MeError::Other(format!("Couldn't reach keypulse: {e}")))?;
    match response.status().as_u16() {
        200 => {}
        // Only the Worker's own refusal. A 403 here would be Cloudflare's edge, not the token.
        401 => return Err(MeError::Auth),
        404 => return Err(MeError::Missing),
        code => return Err(MeError::Other(format!("keypulse answered HTTP {code}"))),
    }
    let text = response.body_mut().with_config().limit(16 * 1024).read_to_string().map_err(|e| MeError::Other(e.to_string()))?;
    let me: Me = serde_json::from_str(&text).map_err(|e| MeError::Other(format!("Unreadable /v1/me: {e}")))?;
    let clean = |v: Option<String>| v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    Ok(Account {
        name: clean(me.name),
        email: clean(me.email),
        picture: clean(me.picture).filter(|p| is_https(p)),
        avatar_source: None,
        token_fingerprint: None,
    })
}

/// Downloads a profile picture: `https://` only, at most [`MAX_PICTURE_BYTES`].
pub fn fetch_picture(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    if !is_https(url) {
        return Err("The picture URL isn't https.".into());
    }
    // https_only covers redirects too, so a picture can't bounce to plain http.
    let mut response =
        agent.get(url).config().https_only(true).build().call().map_err(|e| format!("Couldn't load the picture: {e}"))?;
    let code = response.status().as_u16();
    if code != 200 {
        return Err(format!("The picture answered HTTP {code}."));
    }
    response
        .body_mut()
        .with_config()
        .limit(MAX_PICTURE_BYTES)
        .read_to_vec()
        .map_err(|e| format!("Couldn't load the picture: {e}"))
}

/// Decodes PNG, JPEG, WebP, … to a small upright RGBA bitmap.
pub fn decode(bytes: &[u8]) -> Option<Rgba> {
    let decoded = block_on(rune::decode_rgba_scaled(bytes.to_vec(), AVATAR_PX, rune::ImageLimits::default()));
    match decoded {
        Ok((width, height, pixels)) => Some(Rgba { width, height, pixels }),
        Err(err) => {
            eprintln!("keypulse: couldn't decode the profile picture: {err}");
            None
        }
    }
}

/// A short fingerprint of a token, kept with the cached account so a different token at the
/// next start doesn't show the old account. Not the token: it can't be turned back into one.
pub fn fingerprint(token: &str) -> String {
    Sha256::digest(token.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// Up to two initials for an avatar without a picture: "Ada Lovelace" → "AL", "ada@x.dev" → "A".
pub fn initials(display_name: &str) -> String {
    let base = display_name.split('@').next().unwrap_or(display_name);
    let words: Vec<&str> = base.split(|c: char| c.is_whitespace() || c == '.' || c == '_' || c == '-').filter(|w| !w.is_empty()).collect();
    let first = |w: &str| w.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    match words.as_slice() {
        [] => "?".into(),
        [one] => first(one),
        [a, .., b] => first(a) + &first(b),
    }
}

fn is_https(url: &str) -> bool {
    // Bytes, not a `str` slice: byte 8 may fall inside a multi-byte character.
    url.len() > 8 && url.as_bytes()[..8].eq_ignore_ascii_case(b"https://")
}

/// Runs a future to completion on this thread (the decoder hands its work to Rune's own pool).
fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => std::thread::park(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_from_names_and_emails() {
        assert_eq!(initials("Ada Lovelace"), "AL");
        assert_eq!(initials("ada"), "A");
        assert_eq!(initials("ada.byron.lovelace@example.com"), "AL");
        assert_eq!(initials("  "), "?");
        assert_eq!(initials("élodie"), "É");
    }

    #[test]
    fn only_https_pictures() {
        assert!(is_https("https://cdn.example/a.png"));
        assert!(is_https("HTTPS://cdn.example/a.png"));
        assert!(!is_https("http://cdn.example/a.png"));
        assert!(!is_https("data:image/png;base64,xx"));
        assert!(!is_https("https://"));
        assert!(!is_https("日本語テスト"), "multi-byte text doesn't panic");
        assert!(!is_https("a😀😀"));
    }

    #[test]
    fn https_has_cryptography() {
        // Nothing here speaks TLS, so the handshake fails; without a provider it would panic.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || drop(listener.accept()));
        let agent: ureq::Agent = ureq::Agent::config_builder().tls_config(tls()).build().into();
        assert!(agent.get(url).call().is_err());
        server.join().unwrap();
    }

    #[test]
    fn decodes_the_tray_png() {
        let rgba = decode(include_bytes!("../assets/tray/icon-48.png")).expect("decodes");
        assert_eq!((rgba.width, rgba.height), (48, 48));
        assert_eq!(rgba.pixels.len(), 48 * 48 * 4);
    }
}
