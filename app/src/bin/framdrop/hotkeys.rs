// SPDX-License-Identifier: GPL-2.0-or-later
//! Global hotkeys (#12) + push-to-talk (#10), via a Win32 low-level keyboard
//! hook running on its own thread. The hook posts events into a queue that the
//! UI drains on a timer.
//!
//! Bindings are fully dynamic and **unbound by default** — nothing fires until
//! the user assigns a key. The app owns the binding list (global actions plus an
//! auto-generated per-scene set: switch-to-scene, show/hide each source, and
//! mute/unmute each audio source); it hands the hook a flat [`Bind`] list (combo →
//! opaque id). On a match the hook pushes [`HotEvent::Fire`] with that id and the
//! app dispatches it. The Hotkeys settings tab puts an action into "listening"
//! mode and the next key combo (or single key, for PTT) the hook sees is captured.
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread;

use serde::{Deserialize, Serialize};

/// TEMP DIAGNOSTIC: append a line to `<FRAMDROP_REC_DIR>/framdrop-debug.log` (or the
/// temp dir). Release builds have no console, so this is how we confirm the keyboard
/// hook actually fires. Remove once undo is confirmed working.
pub(crate) fn dbg_log(msg: &str) {
    use std::io::Write;
    let dir = std::env::var("FRAMDROP_REC_DIR").unwrap_or_else(|_| std::env::temp_dir().display().to_string());
    let path = std::path::Path::new(&dir).join("framdrop-debug.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{msg}");
    }
}

/// A key chord: a virtual-key plus required modifier state.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Combo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub vk: u32,
}

/// A single binding the hook matches: a chord plus the app's opaque action id.
#[derive(Clone, Copy)]
pub struct Bind {
    pub id: u32,
    pub combo: Combo,
}

/// What the hook captured while in "listening" mode (rebinding).
#[derive(Clone, Copy)]
pub enum Captured {
    /// A full chord (for normal actions).
    Combo(Combo),
    /// A single raw key (for push-to-talk).
    Key(u32),
}

#[derive(Clone, Copy, PartialEq)]
pub enum HotEvent {
    /// A bound action with this id fired.
    Fire(u32),
    PttDown,
    PttUp,
    /// A rebind was captured; the app reads [`take_captured`] + persists.
    Rebound,
    /// Ctrl+Z pressed while FramDrop is the foreground window (undo). Fixed (not
    /// rebindable); fires independently of the hotkeys master switch so editing
    /// undo always works.
    Undo,
}

// ---------------------------------------------------------------------------
// App-side action model. An action is what a hotkey does; the per-scene ones are
// regenerated from the live scene/source graph (auto add on create, remove on
// delete). `key()`/`from_key()` round-trip an action to a stable persistence
// string keyed by scene/source *name* (so a binding survives a restart even
// though raw pointers don't).
// ---------------------------------------------------------------------------

/// Field separator for serialized action keys (unit separator — won't appear in
/// user-entered scene/source names).
const SEP: char = '\u{1f}';

#[derive(Clone, PartialEq)]
pub enum HotAction {
    Stream,
    Record,
    Replay,
    Ptt,
    /// Make a scene the live program (by scene name).
    SwitchScene(String),
    /// Toggle a source's visibility (scene name, source name).
    SourceVisible(String, String),
    /// Toggle an audio source's mute (audio source name).
    AudioMute(String),
}

impl HotAction {
    /// Stable string id used for persistence + preserving combos across rebuilds.
    pub fn key(&self) -> String {
        match self {
            HotAction::Stream => "stream".into(),
            HotAction::Record => "record".into(),
            HotAction::Replay => "replay".into(),
            HotAction::Ptt => "ptt".into(),
            HotAction::SwitchScene(s) => format!("scene{SEP}{s}"),
            HotAction::SourceVisible(sc, src) => format!("vis{SEP}{sc}{SEP}{src}"),
            HotAction::AudioMute(n) => format!("mute{SEP}{n}"),
        }
    }

    /// Rebuild an action from its persisted [`key`].
    pub fn from_key(key: &str) -> Option<HotAction> {
        let mut parts = key.split(SEP);
        match parts.next()? {
            "stream" => Some(HotAction::Stream),
            "record" => Some(HotAction::Record),
            "replay" => Some(HotAction::Replay),
            "ptt" => Some(HotAction::Ptt),
            "scene" => Some(HotAction::SwitchScene(parts.next()?.to_string())),
            "vis" => Some(HotAction::SourceVisible(
                parts.next()?.to_string(),
                parts.next()?.to_string(),
            )),
            "mute" => Some(HotAction::AudioMute(parts.next()?.to_string())),
            _ => None,
        }
    }

    /// Row label shown in the Hotkeys settings tab.
    pub fn label(&self) -> String {
        match self {
            HotAction::Stream => "Start / stop streaming".into(),
            HotAction::Record => "Start / stop recording".into(),
            HotAction::Replay => "Save replay clip".into(),
            HotAction::Ptt => "Push-to-talk (hold)".into(),
            HotAction::SwitchScene(_) => "Switch to this scene".into(),
            HotAction::SourceVisible(_, src) => format!("Show / hide \u{201c}{src}\u{201d}"),
            HotAction::AudioMute(n) => format!("Mute / unmute \u{201c}{n}\u{201d}"),
        }
    }

    pub fn is_ptt(&self) -> bool {
        matches!(self, HotAction::Ptt)
    }
}

/// A persisted binding (only actions that actually have a key are saved). For PTT
/// the `combo.vk` holds the single key; modifiers are unused.
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedHotkey {
    pub key: String,
    pub combo: Combo,
}

static EVENTS: Mutex<Vec<HotEvent>> = Mutex::new(Vec::new());
static BINDS: Mutex<Vec<Bind>> = Mutex::new(Vec::new());
static CAPTURED: Mutex<Option<Captured>> = Mutex::new(None);
static PTT_VK: AtomicU32 = AtomicU32::new(0); // 0 = unbound
static PTT_ENABLED: AtomicBool = AtomicBool::new(false);
static PTT_DOWN: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(true);
/// Listening mode: 0 = none, 1 = capture a chord, 2 = capture a single key (PTT).
static LISTEN: AtomicU32 = AtomicU32::new(0);
/// The main window HWND (set when it's subclassed). The LL hook skips firing while
/// this window is the foreground one, because the hook is unreliable under the app's
/// own foreground rendering load — the window's WndProc fires those hotkeys instead
/// (see `fire_from_msg`). When FramDrop is in the background the hook fires normally,
/// so a global hotkey still works. Splitting by foreground keeps them from doubling.
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

/// Enable the global push-to-talk key while any source uses PTT.
pub fn set_ptt_enabled(on: bool) {
    PTT_ENABLED.store(on, Ordering::Relaxed);
}

/// Replace the flat list of chords the hook matches (rebuilt whenever bindings or
/// the scene/source graph change).
pub fn set_binds(binds: Vec<Bind>) {
    *BINDS.lock().unwrap() = binds;
}

/// Set the push-to-talk key (0 to unbind).
pub fn set_ptt_vk(vk: u32) {
    PTT_VK.store(vk, Ordering::Relaxed);
}

/// Master switch — when false the hook ignores all bindings (and PTT) but stays
/// installed so rebind capture still works.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Arm capture of the next chord / single key.
pub fn listen_combo() {
    LISTEN.store(1, Ordering::Relaxed);
}
pub fn listen_key() {
    LISTEN.store(2, Ordering::Relaxed);
}

/// Take the most recently captured chord/key (after a [`HotEvent::Rebound`]).
pub fn take_captured() -> Option<Captured> {
    CAPTURED.lock().unwrap().take()
}

/// Whether a rebind is currently armed (so the window-message key path knows to try
/// capturing). Cheap to poll from the main window's WndProc on every keydown.
pub fn listening() -> bool {
    LISTEN.load(Ordering::Relaxed) != 0
}

/// Capture a rebind key from a real window message (WM_KEYDOWN/WM_SYSKEYDOWN). This
/// mirrors the low-level hook's capture logic but is driven by the main window's
/// WndProc, because the global hook installs-but-never-fires on some systems (the
/// same reason Ctrl+Z is window-message driven). Returns true if the key was consumed
/// as a binding (so the WndProc can swallow it). Whichever path fires first wins —
/// the other sees `LISTEN == 0` and does nothing.
pub fn capture_from_msg(vk: u32, ctrl: bool, shift: bool, alt: bool) -> bool {
    match LISTEN.load(Ordering::Relaxed) {
        2 => {
            // PTT: any single key, including a bare modifier (e.g. Right Ctrl).
            *CAPTURED.lock().unwrap() = Some(Captured::Key(vk));
            LISTEN.store(0, Ordering::Relaxed);
            push(HotEvent::Rebound);
            true
        }
        1 if !is_modifier(vk) => {
            *CAPTURED.lock().unwrap() = Some(Captured::Combo(Combo { ctrl, shift, alt, vk }));
            LISTEN.store(0, Ordering::Relaxed);
            push(HotEvent::Rebound);
            true
        }
        // A bare modifier while listening for a chord — keep waiting for the real key.
        _ => false,
    }
}

/// Take and clear all pending hotkey events (called from the UI timer).
pub fn drain() -> Vec<HotEvent> {
    EVENTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

fn push(e: HotEvent) {
    if let Ok(mut q) = EVENTS.lock() {
        q.push(e);
    }
}

/// Queue an Undo event from the window-message path (preview child WndProc / main
/// window subclass). The global low-level keyboard hook proved unreliable on some
/// systems (it installs but never fires), so Ctrl+Z is driven by real window
/// messages instead — this funnels into the same queue the UI timer drains.
pub fn fire_undo() {
    dbg_log("window-msg: Ctrl+Z -> pushing HotEvent::Undo");
    push(HotEvent::Undo);
}

#[repr(C)]
struct KbdLlHookStruct {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    extra: usize,
}
#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}
#[repr(C)]
struct Msg {
    hwnd: isize,
    message: u32,
    w: usize,
    l: isize,
    time: u32,
    pt: Point,
}

const WH_KEYBOARD_LL: i32 = 13;
const HC_ACTION: i32 = 0;
const WM_KEYDOWN: usize = 0x0100;
const WM_KEYUP: usize = 0x0101;
const WM_SYSKEYDOWN: usize = 0x0104;
const WM_SYSKEYUP: usize = 0x0105;
const VK_CONTROL: i32 = 0x11;
const VK_SHIFT: i32 = 0x10;
const VK_MENU: i32 = 0x12; // Alt

/// True for modifier-only keys (can't be the trigger key of an action chord).
fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

#[link(name = "user32")]
extern "system" {
    fn SetWindowsHookExW(id: i32, func: HookProc, hmod: isize, thread_id: u32) -> isize;
    fn CallNextHookEx(hhk: isize, code: i32, w: usize, l: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn GetForegroundWindow() -> isize;
}

/// Record the main window HWND so the LL hook can tell when FramDrop is foreground.
pub fn set_main_hwnd(h: isize) {
    MAIN_HWND.store(h, Ordering::Relaxed);
}

/// Whether FramDrop's main window is the current foreground window.
fn framdrop_is_foreground() -> bool {
    let main = MAIN_HWND.load(Ordering::Relaxed);
    main != 0 && unsafe { GetForegroundWindow() } == main
}

/// Fire PTT / bound-chord events from a real window message (the focused-window path,
/// twin of [`fire_undo`]). The LL hook is starved/timed-out under the app's own
/// foreground render load, so when FramDrop is focused its WndProc drives hotkeys
/// instead. Only reached while FramDrop is foreground, so it never doubles with the
/// hook (which skips firing then). `down` is true for keydown, false for keyup (PTT).
pub fn fire_from_msg(vk: u32, ctrl: bool, shift: bool, alt: bool, down: bool) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let ptt = PTT_VK.load(Ordering::Relaxed);
    if ptt != 0 && vk == ptt && PTT_ENABLED.load(Ordering::Relaxed) {
        if down && !PTT_DOWN.swap(true, Ordering::Relaxed) {
            push(HotEvent::PttDown);
        } else if !down && PTT_DOWN.swap(false, Ordering::Relaxed) {
            push(HotEvent::PttUp);
        }
    }
    if down && !is_modifier(vk) {
        let cur = Combo { ctrl, shift, alt, vk };
        if let Ok(binds) = BINDS.lock() {
            for b in binds.iter() {
                if b.combo == cur {
                    push(HotEvent::Fire(b.id));
                }
            }
        }
    }
}

unsafe extern "system" fn ll_proc(code: i32, wparam: usize, lparam: isize) -> isize {
    if code == HC_ACTION {
        let kb = &*(lparam as *const KbdLlHookStruct);
        let vk = kb.vk_code;
        let down = wparam == WM_KEYDOWN || wparam == WM_SYSKEYDOWN;
        let up = wparam == WM_KEYUP || wparam == WM_SYSKEYUP;
        let ctrl = (GetAsyncKeyState(VK_CONTROL) as u16 & 0x8000) != 0;
        let shift = (GetAsyncKeyState(VK_SHIFT) as u16 & 0x8000) != 0;
        let alt = (GetAsyncKeyState(VK_MENU) as u16 & 0x8000) != 0;

        // Capture mode: the next key becomes the binding for the listening action.
        let listen = LISTEN.load(Ordering::Relaxed);
        if listen != 0 {
            if down {
                if listen == 2 {
                    // PTT accepts any single key, including a modifier (e.g. Right Ctrl).
                    *CAPTURED.lock().unwrap() = Some(Captured::Key(vk));
                    LISTEN.store(0, Ordering::Relaxed);
                    push(HotEvent::Rebound);
                } else if !is_modifier(vk) {
                    *CAPTURED.lock().unwrap() = Some(Captured::Combo(Combo { ctrl, shift, alt, vk }));
                    LISTEN.store(0, Ordering::Relaxed);
                    push(HotEvent::Rebound);
                }
                // else: a bare modifier — keep listening for the real key.
            }
            return CallNextHookEx(0, code, wparam, lparam);
        }

        // When FramDrop is the foreground window its WndProc drives hotkeys/Ctrl+Z via
        // real window messages (the LL hook is unreliable under the app's own render
        // load). Skip firing here then so the two paths can't double-fire; the hook
        // still fires for global use while FramDrop is in the background.
        if framdrop_is_foreground() {
            return CallNextHookEx(0, code, wparam, lparam);
        }

        // Undo (Ctrl+Z): a fixed editing shortcut. Global like every other hotkey
        // here (the hook is system-wide), independent of the master switch and of any
        // user binding, so it always fires. 0x5A == 'Z'.
        if down && vk == 0x5A && ctrl && !shift && !alt {
            dbg_log("hook: Ctrl+Z detected -> pushing HotEvent::Undo");
            push(HotEvent::Undo);
        }

        // Master switch: when hotkeys are disabled, fire nothing.
        if !ENABLED.load(Ordering::Relaxed) {
            return CallNextHookEx(0, code, wparam, lparam);
        }
        // Push-to-talk: hold/release the bound key (edge-triggered, ignores autorepeat).
        let ptt = PTT_VK.load(Ordering::Relaxed);
        if ptt != 0 && vk == ptt && PTT_ENABLED.load(Ordering::Relaxed) {
            if down && !PTT_DOWN.swap(true, Ordering::Relaxed) {
                push(HotEvent::PttDown);
            } else if up && PTT_DOWN.swap(false, Ordering::Relaxed) {
                push(HotEvent::PttUp);
            }
        }
        if down && !is_modifier(vk) {
            let cur = Combo { ctrl, shift, alt, vk };
            if let Ok(binds) = BINDS.lock() {
                for b in binds.iter() {
                    if b.combo == cur {
                        push(HotEvent::Fire(b.id));
                    }
                }
            }
        }
    }
    CallNextHookEx(0, code, wparam, lparam)
}

/// Install the keyboard hook on a dedicated thread with its own message pump
/// (a low-level hook only fires while the installing thread pumps messages).
pub fn start() {
    thread::spawn(|| unsafe {
        let h = SetWindowsHookExW(WH_KEYBOARD_LL, ll_proc, 0, 0);
        if h == 0 {
            dbg_log("hook: SetWindowsHookExW FAILED (hook not installed)");
            return; // hook unavailable; hotkeys simply won't fire
        }
        dbg_log("hook: installed OK [build B4]");
        let mut msg = Msg { hwnd: 0, message: 0, w: 0, l: 0, time: 0, pt: Point { x: 0, y: 0 } };
        loop {
            let r = GetMessageW(&mut msg, 0, 0, 0);
            if r <= 0 {
                dbg_log(&format!("hook thread: GetMessageW returned {r}, message loop EXITING (hook stops firing)"));
                break;
            }
        }
    });
}

/// Human-readable label for a virtual-key code (for the settings UI).
pub fn vk_name(vk: u32) -> String {
    match vk {
        0x41..=0x5A => ((vk as u8) as char).to_string(), // A-Z
        0x30..=0x39 => ((vk as u8) as char).to_string(), // 0-9
        0x70..=0x7B => format!("F{}", vk - 0x6F),         // F1-F12
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x08 => "Backspace".into(),
        0x1B => "Esc".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0xA0 => "LShift".into(),
        0xA1 => "RShift".into(),
        0xA2 => "LCtrl".into(),
        0xA3 => "RCtrl".into(),
        0xA4 => "LAlt".into(),
        0xA5 => "RAlt".into(),
        0x11 => "Ctrl".into(),
        0x10 => "Shift".into(),
        0x12 => "Alt".into(),
        _ => format!("Key {vk}"),
    }
}

/// "Ctrl + Shift + S" style label for a chord.
pub fn combo_str(c: Combo) -> String {
    let mut parts: Vec<String> = Vec::new();
    if c.ctrl { parts.push("Ctrl".into()); }
    if c.shift { parts.push("Shift".into()); }
    if c.alt { parts.push("Alt".into()); }
    parts.push(vk_name(c.vk));
    parts.join(" + ")
}
