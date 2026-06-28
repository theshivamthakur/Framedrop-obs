//! UPI tip integration (#40): manages the bundled `framedrop-server.exe` sidecar
//! that the companion Android app POSTs tips to, and renders the pairing QR.
//!
//! The server is launched lazily the first time a "Tip Overlay" source is added and
//! killed on shutdown. FramDrop owns the pairing token (passed via `TIP_TOKEN`) and
//! the streamer's UPI id (`TIP_UPI`); the companion app receives both by scanning the
//! pairing QR, then sends the token on every POST so only it can inject tips.
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// The preferred local port for the tip server + overlay (the long-standing default
/// the companion app and server both fall back to). If it's already in use we pick a
/// free one instead — see [`pick_port`].
pub(crate) const TIP_PORT_DEFAULT: u16 = 8081;

/// The port the sidecar actually bound to this session (0 until [`ensure_running`]
/// resolves one). The overlay URL + pairing QR read this so they always match the
/// running server, even when the default port was taken.
static PORT: AtomicU16 = AtomicU16::new(TIP_PORT_DEFAULT);

/// The single sidecar process, if running. A module-level handle so the lifecycle
/// isn't threaded through `App`; killed via [`stop`] on shutdown.
static SERVER: Mutex<Option<Child>> = Mutex::new(None);

/// The port the tip server is currently bound to (and that the overlay URL + QR use).
pub(crate) fn port() -> u16 {
    PORT.load(Ordering::Relaxed)
}

/// Choose a usable port: prefer `preferred` (the persisted/last port, or the 8081
/// default when that's 0), but if it's taken ask the OS for any free port. Best-effort
/// — there's a tiny race between probing and the server binding, but on a single
/// machine that isn't a problem in practice.
fn pick_port(preferred: u16) -> u16 {
    use std::net::TcpListener;
    let want = if preferred != 0 { preferred } else { TIP_PORT_DEFAULT };
    // Probe on 0.0.0.0 since that's what the server binds to (TIP_BIND).
    if TcpListener::bind(("0.0.0.0", want)).is_ok() {
        return want;
    }
    if let Ok(l) = TcpListener::bind(("0.0.0.0", 0)) {
        if let Ok(a) = l.local_addr() {
            return a.port();
        }
    }
    want
}

/// The browser-source URL for the overlay (loopback — rendered locally by CEF).
pub(crate) fn overlay_url() -> String {
    format!("http://localhost:{}/", port())
}

/// Resolve the bundled `framedrop-server.exe`: the dev override env var first (point
/// it at the server crate's `target\release` build), then a sibling of our own exe
/// (the packaged/installed layout). None → the server isn't available here.
fn server_exe() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("FRAMDROP_TIP_SERVER") {
        let pb = std::path::PathBuf::from(p);
        if pb.exists() {
            return Some(pb);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let cand = exe.parent()?.join("framedrop-server.exe");
    cand.exists().then_some(cand)
}

/// Ensure the tip server is running with the given token + UPI id, on a free port
/// (preferring `preferred_port`, or the 8081 default when that's 0). Spawns it if not
/// already alive (restarting it if it died). Idempotent and cheap to call. Returns the
/// port the server is bound to, or an error string when the binary can't be found or
/// fails to launch.
pub(crate) fn ensure_running(token: &str, upi: &str, preferred_port: u16) -> Result<u16, String> {
    let mut guard = SERVER.lock().map_err(|_| "tip server lock poisoned")?;
    if let Some(child) = guard.as_mut() {
        match child.try_wait() {
            Ok(None) => return Ok(port()), // still running on the already-chosen port
            _ => *guard = None,            // exited → fall through and relaunch
        }
    }
    let exe = server_exe()
        .ok_or("framedrop-server.exe not found (set FRAMDROP_TIP_SERVER for dev runs)")?;
    let chosen = pick_port(preferred_port);
    PORT.store(chosen, Ordering::Relaxed);
    let mut cmd = Command::new(&exe);
    cmd.env("TIP_TOKEN", token)
        .env("TIP_UPI", upi)
        .env("TIP_PORT", chosen.to_string())
        .env("TIP_BIND", "0.0.0.0") // LAN-reachable so the phone can POST; token-gated
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The sidecar is a console exe — without this it pops a visible cmd window on
    // spawn. CREATE_NO_WINDOW runs it headless so it stays a background process.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch tip server: {e}"))?;
    *guard = Some(child);
    Ok(chosen)
}

/// Restart the server so a changed UPI id (or token) takes effect — config is read
/// from the environment at launch, so a settings change needs a relaunch. Returns the
/// (re-resolved) bound port.
pub(crate) fn restart(token: &str, upi: &str, preferred_port: u16) -> Result<u16, String> {
    stop();
    ensure_running(token, upi, preferred_port)
}

/// Kill the sidecar if running (called from the shutdown teardown). No-op otherwise.
pub(crate) fn stop() {
    if let Ok(mut guard) = SERVER.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// This PC's primary LAN IP (so the companion phone can reach the server). Uses the
/// connect-a-UDP-socket trick — no packet is sent, it just picks the outbound
/// interface. None if offline / no route.
pub(crate) fn lan_ip() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    sock.local_addr().ok().map(|a| a.ip().to_string())
}

/// JSON the pairing QR encodes: where the companion app should POST tips, plus the
/// token it must send. `ip` is this PC's LAN IP. The companion app parses this on scan.
pub(crate) fn pairing_payload(ip: &str, token: &str) -> String {
    let p = port();
    format!("{{\"url\":\"http://{ip}:{p}/\",\"token\":\"{token}\"}}")
}

/// A non-cryptographic but unguessable LAN pairing token (splitmix64-mixed from the
/// clock + pid). Generated once and persisted in config so pairing stays stable.
pub(crate) fn gen_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut x = nanos ^ (std::process::id() as u128).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut out = String::with_capacity(64);
    for _ in 0..4 {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x as u64;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        out.push_str(&format!("{z:016x}"));
    }
    out
}

/// Rasterize `data` to a Slint QR image (black modules on white, 4-module quiet zone,
/// 6px per module). None if the data is too large to encode.
pub(crate) fn qr_image(data: &str) -> Option<slint::Image> {
    use qrcode::{Color, QrCode};
    let code = QrCode::new(data.as_bytes()).ok()?;
    let w = code.width();
    let colors = code.to_colors();
    const QUIET: usize = 4;
    const SCALE: usize = 6;
    let dim = (w + QUIET * 2) * SCALE;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(dim as u32, dim as u32);
    let px = buf.make_mut_slice();
    let white = slint::Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 };
    let black = slint::Rgba8Pixel { r: 0, g: 0, b: 0, a: 255 };
    for p in px.iter_mut() {
        *p = white;
    }
    for my in 0..w {
        for mx in 0..w {
            if colors[my * w + mx] == Color::Dark {
                let (x0, y0) = ((mx + QUIET) * SCALE, (my + QUIET) * SCALE);
                for yy in y0..y0 + SCALE {
                    for xx in x0..x0 + SCALE {
                        px[yy * dim + xx] = black;
                    }
                }
            }
        }
    }
    Some(slint::Image::from_rgba8(buf))
}
