//! "Sign in with cubityfir.st": gets an upload token through the browser instead of a pasted one.
//!
//! A loopback redirect with PKCE (RFC 8252). The app listens on `127.0.0.1` on a random port and
//! opens `{origin}/app/connect`. The site signs the user in and asks them to allow this device.
//! It then sends the browser back to `http://127.0.0.1:<port>/callback?code=…&state=…`. The app
//! trades the one-time code and its PKCE verifier for a `kp_` token at `POST {origin}/app/token`.
//! The token itself never appears in a URL.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// How long the app waits for the browser to come back.
const WAIT: Duration = Duration::from_secs(10 * 60);
const POLL: Duration = Duration::from_millis(100);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long one browser connection may take to send its request, start to finish.
const CONNECTION_DEADLINE: Duration = Duration::from_secs(5);
/// The most request bytes read (request line and headers).
const MAX_REQUEST: usize = 32 * 1024;

/// A started sign-in: the listener is bound and the browser URL is ready.
pub struct Flow {
    listener: TcpListener,
    origin: String,
    redirect_uri: String,
    state: String,
    verifier: String,
    url: String,
}

/// What a finished sign-in returns.
pub struct Connected {
    pub token: String,
    pub name: Option<String>,
    pub email: Option<String>,
}

pub enum Outcome {
    Connected(Connected),
    Failed(String),
    /// The user pressed Cancel in the app; nothing to report.
    Cancelled,
}

#[derive(Deserialize)]
struct TokenResponse {
    token: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

/// `scheme://host[:port]` of the ingest URL.
pub fn origin_of(endpoint: &str) -> Option<&str> {
    let rest_at = endpoint.find("://")? + 3;
    let end = endpoint[rest_at..].find(['/', '?', '#']).map_or(endpoint.len(), |i| rest_at + i);
    (end > rest_at).then(|| &endpoint[..end])
}

impl Flow {
    /// Binds the loopback listener and builds the browser URL. `endpoint` must already be a
    /// usable ingest URL ([`crate::store::Config::endpoint_url`]).
    pub fn begin(endpoint: &str, device_name: &str, device_id: &str) -> Result<Self, String> {
        let origin = origin_of(endpoint).ok_or("The ingest URL has no host.")?.to_owned();
        let listener =
            TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("Couldn't start the sign-in listener: {e}"))?;
        let port = listener.local_addr().map_err(|e| format!("Couldn't start the sign-in listener: {e}"))?.port();
        listener.set_nonblocking(true).map_err(|e| format!("Couldn't start the sign-in listener: {e}"))?;

        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let state = random_hex(2);
        let verifier = random_hex(2);
        let device_name = device_name.trim();
        let device_name = if device_name.is_empty() { "this computer" } else { device_name };
        let url = format!(
            "{origin}/app/connect?redirect_uri={}&state={state}&code_challenge={}&code_challenge_method=S256&device_name={}&device_id={}",
            encode(&redirect_uri),
            challenge(&verifier),
            encode(device_name),
            encode(device_id),
        );
        Ok(Self { listener, origin, redirect_uri, state, verifier, url })
    }

    /// `scheme://host[:port]` this sign-in talks to; its token is only good there.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Waits for the browser to come back, then trades the code for a token. Blocks; run it on
    /// its own thread. Returns [`Outcome::Cancelled`] soon after `cancel` is set.
    pub fn wait(self, cancel: &AtomicBool) -> Outcome {
        let deadline = Instant::now() + WAIT;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Outcome::Cancelled;
            }
            if Instant::now() >= deadline {
                return Outcome::Failed("Sign-in timed out. Try again.".into());
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(outcome) = self.handle(stream, cancel) {
                        return outcome;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(POLL),
                Err(e) => return Outcome::Failed(format!("The sign-in listener stopped: {e}")),
            }
        }
    }

    /// Answers one browser request. `None` means it wasn't the callback for this sign-in, so
    /// keep waiting: a stray request (a favicon, another page probing the port) can't end it.
    fn handle(&self, mut stream: TcpStream, cancel: &AtomicBool) -> Option<Outcome> {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_write_timeout(Some(CONNECTION_DEADLINE));
        let Some(target) = read_request_target(&mut stream, Instant::now() + CONNECTION_DEADLINE, cancel) else {
            if cancel.load(Ordering::Relaxed) {
                return Some(Outcome::Cancelled);
            }
            respond(&mut stream, 400, "Bad request", "This isn't a sign-in link.");
            return None;
        };
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        if path != "/callback" {
            respond(&mut stream, 404, "Not found", "Nothing here.");
            return None;
        }
        let param = |name: &str| query_param(query, name);
        if param("state").as_deref() != Some(self.state.as_str()) {
            respond(&mut stream, 400, "Link expired", "This sign-in link doesn't match the one keypulse started. Start again from the app.");
            return None;
        }
        if let Some(error) = param("error") {
            let (title, message) = if error == "access_denied" {
                ("Not connected", "You didn't allow keypulse. You can close this tab.".to_owned())
            } else {
                ("Sign-in failed", format!("keypulse.cubityfir.st reported: {}. You can close this tab.", escape(&error)))
            };
            respond(&mut stream, 200, title, &message);
            let reason = if error == "access_denied" { "Sign-in cancelled in the browser.".into() } else { format!("Sign-in failed: {error}.") };
            return Some(Outcome::Failed(reason));
        }
        let Some(code) = param("code").filter(|c| !c.is_empty()) else {
            respond(&mut stream, 400, "Sign-in failed", "The link had no sign-in code. Start again from the app.");
            return Some(Outcome::Failed("Sign-in failed: no code came back.".into()));
        };
        if cancel.load(Ordering::Relaxed) {
            respond(&mut stream, 200, "Cancelled", "Sign-in was cancelled in keypulse. You can close this tab.");
            return Some(Outcome::Cancelled);
        }
        let outcome = self.exchange(&code);
        match &outcome {
            // Cancelled while the exchange ran: the app revokes the token it got.
            Outcome::Connected(_) if cancel.load(Ordering::Relaxed) => {
                respond(&mut stream, 200, "Cancelled", "Sign-in was cancelled in keypulse. You can close this tab.");
            }
            Outcome::Connected(c) => {
                let who = c.email.as_deref().or(c.name.as_deref()).map(|a| format!(" as {}", escape(a))).unwrap_or_default();
                respond(&mut stream, 200, "Connected", &format!("keypulse is connected{who}. You can close this tab."));
            }
            Outcome::Failed(message) => respond(&mut stream, 200, "Sign-in failed", &format!("{} Start again from the app.", escape(message))),
            Outcome::Cancelled => {}
        }
        Some(outcome)
    }

    fn exchange(&self, code: &str) -> Outcome {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            // A redirect would carry the code and verifier somewhere else.
            .max_redirects(0)
            .tls_config(crate::account::tls())
            .user_agent(concat!("keypulse/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        let body = serde_json::json!({
            "code": code,
            "code_verifier": self.verifier,
            "redirect_uri": self.redirect_uri,
        });
        let mut response = match agent.post(format!("{}/app/token", self.origin)).send_json(&body) {
            Ok(r) => r,
            Err(e) => return Outcome::Failed(format!("Couldn't reach keypulse: {e}")),
        };
        let code = response.status().as_u16();
        let text = response.body_mut().with_config().limit(16 * 1024).read_to_string().unwrap_or_default();
        match code {
            200 => match serde_json::from_str::<TokenResponse>(&text) {
                Ok(r) if r.token.starts_with("kp_") && r.token.len() > 8 => {
                    let clean = |v: Option<String>| v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
                    Outcome::Connected(Connected { token: r.token, name: clean(r.name), email: clean(r.email) })
                }
                _ => Outcome::Failed("keypulse sent back something that isn't an upload token.".into()),
            },
            400 => {
                let error = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| v["error"].as_str().map(str::to_owned))
                    .unwrap_or_else(|| "invalid request".into());
                Outcome::Failed(format!("keypulse refused the sign-in ({error})."))
            }
            _ => Outcome::Failed(format!("Couldn't reach keypulse (HTTP {code}).")),
        }
    }
}

/// Starts waiting on its own thread; `done` gets the result unless the sign-in was cancelled.
pub fn spawn(flow: Flow, cancel: Arc<AtomicBool>, done: impl FnOnce(Outcome) + Send + 'static) {
    std::thread::Builder::new()
        .name("keypulse-sign-in".into())
        .spawn(move || match flow.wait(&cancel) {
            Outcome::Cancelled => {}
            outcome => done(outcome),
        })
        .expect("spawn sign-in thread");
}

/// The request target of an HTTP/1 request line (`GET /callback?… HTTP/1.1`), GET only.
///
/// Reads the whole head (to the blank line): closing a Windows socket with unread data sends a
/// reset, and the browser would show an error instead of the page. Gives up at `deadline` or
/// on `cancel`, so one slow client can't hold the sign-in.
fn read_request_target(stream: &mut TcpStream, deadline: Instant, cancel: &AtomicBool) -> Option<String> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        if buf.len() > MAX_REQUEST || cancel.load(Ordering::Relaxed) {
            return None;
        }
        // Short slices so a cancel is noticed quickly.
        stream.set_read_timeout(Some(left.min(Duration::from_millis(250)))).ok()?;
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(_) => return None,
        }
    }
    let line_end = buf.windows(2).position(|w| w == b"\r\n")?;
    let line = std::str::from_utf8(&buf[..line_end]).ok()?;
    let mut parts = line.split(' ');
    let (method, target) = (parts.next()?, parts.next()?);
    (method == "GET" && target.starts_with('/')).then(|| target.to_owned())
}

fn respond(stream: &mut TcpStream, status: u16, title: &str, message: &str) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><title>keypulse — {title}</title>\
         <style>body{{font:16px/1.5 system-ui,sans-serif;background:#111;color:#eee;display:grid;place-items:center;min-height:90vh;margin:0}}\
         main{{max-width:28rem;padding:2rem}}h1{{font-size:1.25rem;margin:0 0 .5rem}}p{{color:#aaa;margin:0}}</style>\
         <main><h1>{title}</h1><p>{message}</p></main>"
    );
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
    // Close our side cleanly, then drain what the browser still sends so the close isn't a reset.
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let (mut sink, mut drained, until) = ([0u8; 1024], 0, Instant::now() + Duration::from_millis(500));
    while drained < MAX_REQUEST && Instant::now() < until {
        match stream.read(&mut sink) {
            Ok(n) if n > 0 => drained += n,
            _ => break,
        }
    }
}

/// `n` × 128 bits of randomness as lowercase hex (UUID v4 uses the OS random source).
fn random_hex(n: usize) -> String {
    (0..n).map(|_| uuid::Uuid::new_v4().simple().to_string()).collect()
}

/// PKCE S256: `base64url_nopad(sha256(verifier))`.
fn challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..chunk.len() + 1 {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// Percent-encodes everything outside the URL-safe unreserved set.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (decode(k) == name).then(|| decode(v))
    })
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => match bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(b) => {
                    out.push(b);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_base64url_sha256() {
        // Cross-checked with `openssl dgst -sha256 -binary | base64` (url-safe, unpadded).
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gXk-kgUmA"), "hHSHO8J18NFXuV3C9Mbhsl2hWLY8dVZ8DC9S1VVaczA");
    }

    #[test]
    fn base64url_pads_nothing() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn origin_drops_the_path() {
        assert_eq!(origin_of("https://keypulse.cubityfir.st/v1/ingest"), Some("https://keypulse.cubityfir.st"));
        assert_eq!(origin_of("http://127.0.0.1:8787/v1/ingest"), Some("http://127.0.0.1:8787"));
        assert_eq!(origin_of("https://example.com"), Some("https://example.com"));
        assert_eq!(origin_of("https:///x"), None);
    }

    #[test]
    fn query_params_decode() {
        let q = "code=abc-_DEF&state=1234&device_name=My%20PC+2&bad=%zz&tail=%4";
        assert_eq!(query_param(q, "code").as_deref(), Some("abc-_DEF"));
        assert_eq!(query_param(q, "device_name").as_deref(), Some("My PC 2"));
        assert_eq!(query_param(q, "bad").as_deref(), Some("%zz"));
        assert_eq!(query_param(q, "tail").as_deref(), Some("%4"));
        assert_eq!(query_param(q, "missing"), None);
    }

    #[test]
    fn begin_builds_a_loopback_redirect() {
        let flow = Flow::begin("https://keypulse.cubityfir.st/v1/ingest", "Desk PC", "id-1").unwrap();
        let port = flow.listener.local_addr().unwrap().port();
        assert_eq!(flow.redirect_uri, format!("http://127.0.0.1:{port}/callback"));
        assert!(flow.url().starts_with("https://keypulse.cubityfir.st/app/connect?redirect_uri=http%3A%2F%2F127.0.0.1%3A"));
        assert!(flow.url().contains("&code_challenge_method=S256&device_name=Desk%20PC&device_id=id-1"));
        assert!(flow.url().contains(&format!("&state={}&", flow.state)));
        assert_eq!(flow.verifier.len(), 64);
        assert_eq!(challenge(&flow.verifier).len(), 43);
    }

    /// The whole round trip against a fake `/app/token`: callback, exchange, token.
    #[test]
    fn callback_code_is_exchanged_for_a_token() {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let server_port = server.local_addr().unwrap().port();
        let fake = std::thread::spawn(move || {
            let (mut s, _) = server.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            // Read the headers, then the JSON body by Content-Length.
            loop {
                let n = s.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).to_ascii_lowercase();
                if let Some(end) = text.find("\r\n\r\n") {
                    let chunked = text[..end].contains("transfer-encoding: chunked");
                    let len: usize =
                        text[..end].lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if if chunked { text.ends_with("\r\n0\r\n\r\n") } else { req.len() >= end + 4 + len } {
                        break;
                    }
                }
            }
            let body = r#"{"token":"kp_test_token_123","label":"pc","email":"me@example.com","name":null}"#;
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8(req).unwrap()
        });

        let flow = Flow::begin(&format!("http://127.0.0.1:{server_port}/v1/ingest"), "pc", "id").unwrap();
        let port = flow.listener.local_addr().unwrap().port();
        let (state, verifier) = (flow.state.clone(), flow.verifier.clone());
        let cancel = AtomicBool::new(false);
        let browser = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET /callback?code=one-time&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            let mut reply = String::new();
            let _ = s.read_to_string(&mut reply);
            reply
        });
        let Outcome::Connected(connected) = flow.wait(&cancel) else { panic!("expected a token") };
        assert_eq!(connected.token, "kp_test_token_123");
        assert_eq!(connected.email.as_deref(), Some("me@example.com"));
        assert_eq!(connected.name, None);
        assert!(browser.join().unwrap().contains("connected as me@example.com"));
        let request = fake.join().unwrap();
        assert!(request.starts_with("POST /app/token HTTP/1.1"));
        let body: serde_json::Value = serde_json::from_str(&request[request.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(body["code"], "one-time");
        assert_eq!(body["code_verifier"], verifier.as_str());
        assert_eq!(body["redirect_uri"], format!("http://127.0.0.1:{port}/callback"));
    }

    /// A client that connects and never finishes its request can't hold the sign-in past Cancel.
    #[test]
    fn a_stalled_client_does_not_block_cancel() {
        let flow = Flow::begin("http://127.0.0.1:9/v1/ingest", "pc", "id").unwrap();
        let port = flow.listener.local_addr().unwrap().port();
        let cancel = Arc::new(AtomicBool::new(false));
        let waiter = {
            let cancel = cancel.clone();
            std::thread::spawn(move || flow.wait(&cancel))
        };
        let mut slow = TcpStream::connect(("127.0.0.1", port)).unwrap();
        slow.write_all(b"GET /callback?st").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(waiter.join().unwrap(), Outcome::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(2), "took {:?}", started.elapsed());
    }

    /// A wrong `state` or a stray path keeps the flow waiting; the right one ends it.
    #[test]
    fn only_the_matching_callback_ends_the_wait() {
        let flow = Flow::begin("http://127.0.0.1:9/v1/ingest", "pc", "id").unwrap();
        let port = flow.listener.local_addr().unwrap().port();
        let state = flow.state.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let waiter = {
            let cancel = cancel.clone();
            std::thread::spawn(move || flow.wait(&cancel))
        };
        let get = |target: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            let mut reply = String::new();
            let _ = s.read_to_string(&mut reply);
            reply
        };
        assert!(get("/favicon.ico").starts_with("HTTP/1.1 404"));
        // A browser-sized head (several KB of headers) is read whole and answered.
        // `get` appends " HTTP/1.1" and a Host header, so this smuggles extra header lines in.
        let big = format!("/favicon.ico HTTP/1.1\r\nUser-Agent: {}\r\nCookie: {}\r\nX-Pad: z", "x".repeat(1500), "y".repeat(3000));
        assert!(get(&big).starts_with("HTTP/1.1 404"));
        assert!(get("/callback?code=x&state=wrong").starts_with("HTTP/1.1 400"));
        assert!(!waiter.is_finished());
        let reply = get(&format!("/callback?error=access_denied&state={state}"));
        assert!(reply.contains("Not connected"));
        match waiter.join().unwrap() {
            Outcome::Failed(message) => assert!(message.contains("cancelled")),
            _ => panic!("expected a failure"),
        }
    }
}
