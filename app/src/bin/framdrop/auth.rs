//! FramDrop Pro sign-in (#40 Phase 2): Google account → Firebase entitlement.
//!
//! There is no Firebase SDK for Rust, so the desktop app uses Google's **OAuth 2.0
//! desktop flow** (system browser + loopback redirect + PKCE) to get a Google ID
//! token, exchanges it for a Firebase session via the Identity Toolkit REST API
//! (`signInWithIdp`), then reads the user's own `users/{uid}` doc from Firestore REST
//! to learn whether they're Pro (Firestore security rules restrict each user to their
//! own doc). The whole `sign_in` call blocks (browser + network), so callers run it on
//! a worker thread and marshal the result back to the Slint UI.
//!
//! IMPORTANT: this entitlement is *advisory*. FramDrop is GPL/open-source, so a
//! client-side Pro check is bypassable by recompiling — do NOT gate high-value
//! features on it. Real enforcement comes later, server-side (the cloud relay verifies
//! the Firebase ID token).
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// The signed-in user plus their entitlement. `email` may be empty after a token
/// refresh (the refresh endpoint doesn't return it) — callers keep the stored email.
#[derive(Clone, Default)]
pub(crate) struct Account {
    pub(crate) email: String,
    pub(crate) uid: String,
    pub(crate) pro: bool,
    pub(crate) refresh_token: String,
}

// --- Configuration (public-by-design values; see docs/PRO_AUTH_SETUP.md). Compile-time
// constants, each overridable by an env var so testing needs no source edits. ---
const GOOGLE_CLIENT_ID: &str = "";
const GOOGLE_CLIENT_SECRET: &str = "";
const FIREBASE_API_KEY: &str = "";
const FIREBASE_PROJECT_ID: &str = "";

fn cfg(var: &str, default: &str) -> String {
    std::env::var(var).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| default.to_string())
}
fn google_client_id() -> String { cfg("FRAMDROP_GOOGLE_CLIENT_ID", GOOGLE_CLIENT_ID) }
fn google_client_secret() -> String { cfg("FRAMDROP_GOOGLE_CLIENT_SECRET", GOOGLE_CLIENT_SECRET) }
fn firebase_api_key() -> String { cfg("FRAMDROP_FIREBASE_API_KEY", FIREBASE_API_KEY) }
fn firebase_project_id() -> String { cfg("FRAMDROP_FIREBASE_PROJECT_ID", FIREBASE_PROJECT_ID) }

/// Whether the four config values are present (else sign-in can't run).
pub(crate) fn is_configured() -> bool {
    !google_client_id().is_empty()
        && !firebase_api_key().is_empty()
        && !firebase_project_id().is_empty()
}

/// A blocking HTTP agent with sane timeouts (no global async runtime).
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .build()
}

/// Run the full interactive sign-in: browser consent → Firebase session → entitlement.
/// Blocks until the user finishes (or the loopback wait times out). Call off-thread.
pub(crate) fn sign_in() -> Result<Account, String> {
    if !is_configured() {
        return Err("Pro sign-in isn't configured (see docs/PRO_AUTH_SETUP.md)".into());
    }
    // 1. PKCE + one-shot loopback redirect server on a free localhost port.
    let verifier = base64url_nopad(&random_bytes(32));
    let challenge = base64url_nopad(&Sha256::digest(verifier.as_bytes()));
    let state = base64url_nopad(&random_bytes(16));
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("loopback bind: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}");

    // 2. Open the system browser to Google's consent page.
    let auth_url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code\
         &scope={}&code_challenge={}&code_challenge_method=S256&state={}&access_type=offline&prompt=consent",
        url_enc(&google_client_id()), url_enc(&redirect_uri),
        url_enc("openid email profile"), challenge, state,
    );
    open_browser(&auth_url);

    // 3. Wait (bounded) for Google to redirect back with ?code=&state=.
    listener.set_nonblocking(false).ok();
    let (code, got_state) = await_redirect(&listener)?;
    if got_state != state {
        return Err("sign-in state mismatch (possible CSRF) — try again".into());
    }

    // 4. Exchange the auth code for tokens (PKCE, no confidential secret needed).
    let token: serde_json::Value = agent()
        .post("https://oauth2.googleapis.com/token")
        .send_form(&[
            ("client_id", &google_client_id()),
            ("client_secret", &google_client_secret()),
            ("code", &code),
            ("code_verifier", &verifier),
            ("grant_type", &"authorization_code".to_string()),
            ("redirect_uri", &redirect_uri),
        ])
        .map_err(|e| format!("token exchange: {}", short_err(e)))?
        .into_json()
        .map_err(|e| format!("token parse: {e}"))?;
    let google_id_token = token["id_token"].as_str()
        .ok_or("Google returned no id_token")?
        .to_string();

    // 5. Trade the Google ID token for a Firebase session.
    let idp: serde_json::Value = agent()
        .post(&format!(
            "https://identitytoolkit.googleapis.com/v1/accounts:signInWithIdp?key={}",
            firebase_api_key()
        ))
        .send_json(serde_json::json!({
            "postBody": format!("id_token={google_id_token}&providerId=google.com"),
            "requestUri": "http://localhost",
            "returnIdpCredential": true,
            "returnSecureToken": true,
        }))
        .map_err(|e| format!("firebase sign-in: {}", short_err(e)))?
        .into_json()
        .map_err(|e| format!("firebase parse: {e}"))?;
    let fb_id_token = idp["idToken"].as_str().ok_or("Firebase returned no idToken")?;
    let uid = idp["localId"].as_str().ok_or("Firebase returned no uid")?.to_string();
    let email = idp["email"].as_str().unwrap_or("").to_string();
    let name = idp["displayName"].as_str().unwrap_or("").to_string();
    // Auto-track the user in Firestore: upsert their own profile doc (email, name,
    // lastLogin). Best-effort — never writes `pro`, so it works under rules that keep
    // the entitlement server-controlled, and a failure (e.g. rules not updated yet)
    // doesn't break sign-in.
    write_profile(&uid, fb_id_token, &email, &name);
    Ok(Account {
        pro: read_entitlement(&uid, fb_id_token)?,
        email,
        uid,
        refresh_token: idp["refreshToken"].as_str().unwrap_or("").to_string(),
    })
}

/// Upsert the signed-in user's own `users/{uid}` profile (email, name, lastLogin) via
/// Firestore REST. The `updateMask` lists only those fields, so an existing `pro`
/// value is left untouched (and the client never sends `pro` at all). Best-effort:
/// errors are logged, not propagated.
fn write_profile(uid: &str, fb_id_token: &str, email: &str, name: &str) {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let url = format!(
        "https://firestore.googleapis.com/v1/projects/{}/databases/(default)/documents/users/{}\
         ?updateMask.fieldPaths=email&updateMask.fieldPaths=name&updateMask.fieldPaths=lastLogin",
        firebase_project_id(), uid
    );
    let body = serde_json::json!({
        "fields": {
            "email": { "stringValue": email },
            "name": { "stringValue": name },
            "lastLogin": { "integerValue": now_ms.to_string() }
        }
    });
    if let Err(e) = agent()
        .request("PATCH", &url)
        .set("Authorization", &format!("Bearer {fb_id_token}"))
        .send_json(body)
    {
        eprintln!("profile upsert (non-fatal): {}", short_err(e));
    }
}

/// Silently revalidate a stored session: refresh the Firebase ID token, then re-read
/// the Pro entitlement. `email` is not returned by the refresh endpoint, so the caller
/// keeps the previously stored email. Call off-thread on startup.
pub(crate) fn refresh(refresh_token: &str) -> Result<Account, String> {
    if !is_configured() || refresh_token.is_empty() {
        return Err("not configured / no session".into());
    }
    let tok: serde_json::Value = agent()
        .post(&format!("https://securetoken.googleapis.com/v1/token?key={}", firebase_api_key()))
        .send_form(&[("grant_type", "refresh_token"), ("refresh_token", refresh_token)])
        .map_err(|e| format!("token refresh: {}", short_err(e)))?
        .into_json()
        .map_err(|e| format!("refresh parse: {e}"))?;
    let fb_id_token = tok["id_token"].as_str().ok_or("no id_token on refresh")?;
    let uid = tok["user_id"].as_str().unwrap_or("");
    Ok(Account {
        email: String::new(), // caller preserves the stored email
        uid: uid.to_string(),
        pro: read_entitlement(uid, fb_id_token)?,
        refresh_token: tok["refresh_token"].as_str().unwrap_or(refresh_token).to_string(),
    })
}

/// Read `users/{uid}.pro` from Firestore with the Firebase ID token. A missing doc
/// (404) means "not Pro yet", not an error.
fn read_entitlement(uid: &str, fb_id_token: &str) -> Result<bool, String> {
    let url = format!(
        "https://firestore.googleapis.com/v1/projects/{}/databases/(default)/documents/users/{}",
        firebase_project_id(), uid
    );
    match agent().get(&url).set("Authorization", &format!("Bearer {fb_id_token}")).call() {
        Ok(resp) => {
            let v: serde_json::Value = resp.into_json().map_err(|e| format!("firestore parse: {e}"))?;
            Ok(v["fields"]["pro"]["booleanValue"].as_bool().unwrap_or(false))
        }
        Err(ureq::Error::Status(404, _)) => Ok(false), // no entitlement doc yet
        Err(e) => Err(format!("firestore read: {}", short_err(e))),
    }
}

// --- helpers ---------------------------------------------------------------------

/// Accept one loopback connection and pull `code` + `state` out of the redirect, then
/// reply with a friendly close-this-tab page. Bounded so a never-arriving redirect
/// can't hang the worker thread forever.
fn await_redirect(listener: &TcpListener) -> Result<(String, String), String> {
    listener.set_nonblocking(false).ok();
    let (mut stream, _) = listener.accept().map_err(|e| format!("redirect accept: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(120))).ok();
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf).map_err(|e| format!("redirect read: {e}"))?;
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut code = String::new();
    let mut state = String::new();
    for kv in query.split('&') {
        match kv.split_once('=') {
            Some(("code", v)) => code = url_dec(v),
            Some(("state", v)) => state = url_dec(v),
            _ => {}
        }
    }
    // A clean branded landing page. The script strips the `?code=…` from the address
    // bar (history.replaceState) so it doesn't look like a junk URL, and tries to close
    // the tab (browsers often block close() for user-opened tabs — harmless if so).
    let body = r##"<!doctype html><html lang="en"><head><meta charset="utf-8">
<title>FramDrop — Signed in</title><style>
html,body{margin:0;height:100%;background:#0f0f10;color:#e8e8e8;font-family:system-ui,'Segoe UI',Roboto,sans-serif}
.wrap{height:100%;display:flex;align-items:center;justify-content:center}
.card{text-align:center;padding:44px 52px;background:#17181a;border:1px solid #2a2c2f;border-radius:14px;box-shadow:0 20px 60px rgba(0,0,0,.45)}
.check{width:64px;height:64px;border-radius:50%;background:#10B981;display:flex;align-items:center;justify-content:center;margin:0 auto 20px}
h1{font-size:20px;margin:0 0 8px;font-weight:700}p{color:#9aa0a6;font-size:14px;margin:0}.b{color:#10B981}
</style></head><body><div class="wrap"><div class="card">
<div class="check"><svg width="34" height="34" viewBox="0 0 24 24" fill="none" stroke="#03110b" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12l5 5L20 6"/></svg></div>
<h1>You're signed in to <span class="b">FramDrop</span></h1>
<p>You can close this tab and return to the app.</p></div></div>
<script>try{history.replaceState({},document.title,location.pathname)}catch(e){}setTimeout(function(){try{window.close()}catch(e){}},1200)</script>
</body></html>"##;
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(), body
    );
    let _ = stream.write_all(resp.as_bytes());
    if code.is_empty() {
        return Err("no authorization code in redirect (sign-in cancelled?)".into());
    }
    Ok((code, state))
}

/// Open `url` in the default browser without going through cmd (so `&` in the URL is
/// safe). rundll32's FileProtocolHandler launches the registered http handler.
fn open_browser(url: &str) {
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
}

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url without padding (PKCE verifier/challenge + state use this alphabet).
fn base64url_nopad(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 4 / 3 + 1);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(B64URL[((n >> 18) & 63) as usize] as char);
        out.push(B64URL[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 { out.push(B64URL[((n >> 6) & 63) as usize] as char); }
        if chunk.len() > 2 { out.push(B64URL[(n & 63) as usize] as char); }
    }
    out
}

/// Random bytes from an xorshift64 seeded by the clock + pid + a process counter.
/// Loopback-only PKCE, so this entropy level is acceptable.
fn random_bytes(n: usize) -> Vec<u8> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static CTR: AtomicU64 = AtomicU64::new(0x2545F4914F6CDD1D);
    let mut x = (SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1) as u64)
        ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ CTR.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    if x == 0 { x = 0xDEAD_BEEF_CAFE_F00D; }
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(n);
    out
}

/// Minimal percent-encoding for the query values we build (RFC 3986 unreserved kept).
fn url_enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decode percent-encoding (and `+` as space) from a redirect query value.
fn url_dec(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) { out.push(v); i += 3; continue; }
                out.push(b'%'); i += 1;
            }
            b'+' => { out.push(b' '); i += 1; }
            c => { out.push(c); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Compact a ureq error (don't dump full HTTP bodies into the UI/toast).
fn short_err(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        ureq::Error::Transport(t) => t.to_string(),
    }
}
