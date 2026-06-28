// SPDX-License-Identifier: GPL-2.0-or-later
//! Zero-copy GPU preview (#15). libobs renders the live program straight into a
//! native child window via `obs_display` (no CPU readback, no transform drift),
//! embedded over the Slint `pv` rectangle. The child window's WndProc also owns
//! the selection move/resize drag (the Slint TouchArea overlay can't receive input
//! under a native child window), driving the transform live via `apply_box_raw`
//! and flagging the change so the UI can sync the model for persistence.
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use framdrop_engine::PreviewState;

// Win32 constants.
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
const WS_CLIPCHILDREN: isize = 0x0200_0000;
const GWL_STYLE: i32 = -16;
const CS_HREDRAW: u32 = 0x0002;
const CS_VREDRAW: u32 = 0x0001;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104; // Alt-modified keydown (for hotkey chord capture)
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYUP: u32 = 0x0105; // Alt-modified keyup (for push-to-talk release)
const WM_CHAR: u32 = 0x0102;
const WM_CLOSE: u32 = 0x0010;
const IDC_ARROW: *const u16 = 32512 as *const u16;
const VK_MENU: i32 = 0x12; // Alt — held to enter interactive-crop drag (#18)
const VK_SHIFT: i32 = 0x10; // Shift — held for a coarse (10 px) arrow nudge (#26)
const VK_CONTROL: i32 = 0x11; // Ctrl — held for Ctrl+Z undo
const GWLP_WNDPROC: i32 = -4; // SetWindowLongPtr index for the window procedure
// Top-level Interact window (#20) styles.
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const SW_SHOW: i32 = 5;

#[repr(C)]
struct WndClassW {
    style: u32,
    wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
    cls_extra: i32,
    wnd_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu_name: *const u16,
    class_name: *const u16,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(wc: *const WndClassW) -> u16;
    fn CreateWindowExW(
        ex_style: u32, class: *const u16, name: *const u16, style: u32,
        x: i32, y: i32, w: i32, h: i32, parent: isize, menu: isize, inst: isize, param: *mut c_void,
    ) -> isize;
    fn DefWindowProcW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    fn DestroyWindow(hwnd: isize) -> i32;
    fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
    fn SetCapture(hwnd: isize) -> isize;
    fn ReleaseCapture() -> i32;
    fn LoadCursorW(inst: isize, name: *const u16) -> isize;
    fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: isize, index: i32, val: isize) -> isize;
    fn SetFocus(hwnd: isize) -> isize;
    fn GetKeyState(vk: i32) -> i16;
    fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn CallWindowProcW(prev: isize, hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    fn IsIconic(hwnd: isize) -> i32;
}

/// True when the given top-level window is minimized. The geo timer uses this to
/// disable the preview obs_display while minimized — there's nothing on screen to
/// render, so re-compositing the live scene would just waste GPU (important while
/// streaming a game with FramDrop tucked away in the taskbar).
pub fn is_window_minimized(hwnd: *mut c_void) -> bool {
    let h = hwnd as isize;
    h != 0 && unsafe { IsIconic(h) != 0 }
}

/// The main Slint window's original WndProc, saved when we subclass it so Ctrl+Z
/// can be caught by real window messages (the global keyboard hook is unreliable).
static MAIN_OLD_PROC: AtomicIsize = AtomicIsize::new(0);

/// Subclass `main` (the Slint top-level window HWND) so Ctrl+Z fires undo even when
/// keyboard focus is on the Slint UI (scene list, etc.) rather than the preview
/// child window. We chain to the original proc so Slint keeps working normally.
pub fn subclass_main_for_keys(main: *mut c_void) {
    let h = main as isize;
    if h == 0 || MAIN_OLD_PROC.load(Ordering::Acquire) != 0 {
        return; // no handle, or already subclassed
    }
    unsafe {
        let old = SetWindowLongPtrW(h, GWLP_WNDPROC, main_key_proc as *const () as isize);
        MAIN_OLD_PROC.store(old, Ordering::Release);
    }
    // Let the LL hook know which window is "ours" so it can defer to this WndProc for
    // hotkeys while FramDrop is foreground.
    crate::hotkeys::set_main_hwnd(h);
}

unsafe extern "system" fn main_key_proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    let keydown = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let keyup = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    if keydown || keyup {
        let ctrl = (GetKeyState(VK_CONTROL) as u16 & 0x8000) != 0;
        let shift = (GetKeyState(VK_SHIFT) as u16 & 0x8000) != 0;
        let alt = (GetKeyState(VK_MENU) as u16 & 0x8000) != 0;
        // Hotkey rebind ("Set"): capture the chord/key from real window messages, since
        // the global low-level hook installs-but-never-fires on some systems. Consume the
        // key so it doesn't leak into the focused Slint UI. No-op when not listening.
        if keydown && crate::hotkeys::listening() {
            if crate::hotkeys::capture_from_msg(w as u32, ctrl, shift, alt) {
                return 0;
            }
        }
        if keydown && w == 0x5A && ctrl {
            crate::hotkeys::fire_undo();
        }
        // Fire bound hotkeys + push-to-talk while FramDrop is foreground (the LL hook
        // is starved under the app's own render load and only reliably fires in the
        // background; it defers to this path when we're foreground, so no double-fire).
        // Skip key-repeat (lParam bit 30) so holding a key doesn't re-toggle.
        let repeat = (l & 0x4000_0000) != 0;
        if !(keydown && repeat) {
            crate::hotkeys::fire_from_msg(w as u32, ctrl, shift, alt, keydown);
        }
    }
    let old = MAIN_OLD_PROC.load(Ordering::Acquire);
    CallWindowProcW(old, hwnd, msg, w, l)
}

#[repr(C)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
}

/// Raw `*const Mutex<PreviewState>` so the static WndProc can read the live
/// selection box + viewport mapping. The Arc is owned by the app for the program
/// lifetime, so the pointer stays valid while the window exists.
static PV_STATE_PTR: AtomicUsize = AtomicUsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
/// HWND of the currently editable preview (program pane normally, the studio
/// PREVIEW pane in studio mode). Mouse drags are ignored on any other child so
/// clicking the non-editable program pane doesn't move the queued scene's box.
static INTERACTIVE_HWND: AtomicIsize = AtomicIsize::new(0);

/// In-flight selection drag. Touched only on the UI thread (WndProc + timers),
/// so a plain Mutex with no cross-thread ordering concerns suffices.
struct DragState {
    active: bool,
    resizing: bool,
    // Interactive crop (#18, Alt+drag). When true the drag trims source pixels
    // instead of moving/resizing the bounds box.
    cropping: bool,
    e_l: bool, e_t: bool, e_r: bool, e_b: bool, // which crop edge(s) are being dragged
    // Drag-start constants (the un-anchored edges + scale stay fixed for the drag).
    src_w: f32, src_h: f32,
    cl0: f32, ct0: f32, cr0: f32, cb0: f32,
    bx0: f32, by0: f32, bw0: f32, bh0: f32,
    sx: f32, sy: f32, // canvas units per source px (held constant ⇒ image doesn't rescale)
    // Live crop during the drag (source px), for the dim full-extent outline.
    cl: f32, ct: f32, cr: f32, cb: f32,
    last_x: f32,
    last_y: f32,
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
    item: usize,
    dirty: bool,
}
impl DragState {
    const fn new() -> DragState {
        DragState { active: false, resizing: false, cropping: false,
            e_l: false, e_t: false, e_r: false, e_b: false,
            src_w: 0.0, src_h: 0.0, cl0: 0.0, ct0: 0.0, cr0: 0.0, cb0: 0.0,
            bx0: 0.0, by0: 0.0, bw0: 0.0, bh0: 0.0, sx: 0.0, sy: 0.0,
            cl: 0.0, ct: 0.0, cr: 0.0, cb: 0.0,
            last_x: 0.0, last_y: 0.0,
            bx: 0.0, by: 0.0, bw: 0.0, bh: 0.0, item: 0, dirty: false }
    }
}
static DRAG: Mutex<DragState> = Mutex::new(DragState::new());
/// Set when a crop drag releases, so the geo timer persists the new crop
/// (read live from the scene item at save time).
static CROP_COMMITTED: AtomicBool = AtomicBool::new(false);

/// The *pre-gesture* box of a just-finished move/resize/nudge (item raw ptr +
/// canvas-space box, as it was BEFORE the gesture), so the app can record a single
/// undo step (OBS-style: one move = one Ctrl+Z). Set on LBUTTONUP / arrow-nudge,
/// consumed once by the geo timer. Only set when the box actually changed.
static DRAG_UNDO: Mutex<Option<(usize, f32, f32, f32, f32)>> = Mutex::new(None);

/// Take the pre-gesture box of the last finished move/resize/nudge, if any, so the
/// app can push an undo op restoring it. Returns `None` once consumed.
pub fn take_drag_undo() -> Option<(usize, f32, f32, f32, f32)> {
    DRAG_UNDO.lock().unwrap().take()
}

/// Snap guide lines for the move/resize drag (#26), in canvas coordinates:
/// vertical lines (x positions: canvas left/center/right + every other source's
/// left/center/right) and horizontal lines (y positions). Refreshed by the UI
/// thread on selection change; read by the WndProc during a drag. A dragged or
/// resized edge/center that lands within the snap threshold is pulled onto a line.
static SNAP_XS: Mutex<Vec<f32>> = Mutex::new(Vec::new());
static SNAP_YS: Mutex<Vec<f32>> = Mutex::new(Vec::new());

/// Publish the snap guide lines (canvas coords). Called from `refresh`.
pub fn set_snap_targets(xs: Vec<f32>, ys: Vec<f32>) {
    *SNAP_XS.lock().unwrap() = xs;
    *SNAP_YS.lock().unwrap() = ys;
}

/// The signed offset that pulls one of `points` onto the nearest of `targets`
/// within `thresh`, or `None` if nothing is close enough. The smallest-magnitude
/// adjustment across all point/target pairs wins (so the closest guide snaps).
/// Currently unused — #26 snapping is disabled in the drag (it axis-locked
/// diagonal moves); kept for a future opt-in/less-aggressive re-enable.
#[allow(dead_code)]
fn snap_offset(points: &[f32], targets: &[f32], thresh: f32) -> Option<f32> {
    let mut best: Option<f32> = None;
    for &p in points {
        for &t in targets {
            let d = t - p;
            if d.abs() <= thresh && best.map_or(true, |b: f32| d.abs() < b.abs()) {
                best = Some(d);
            }
        }
    }
    best
}

// NOTE: source "Interact" used to forward input from the main preview into the
// source within its scene box; it now opens a dedicated top-level window instead
// (#20, see the Interact pop-out section below), so that machinery was removed.

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Publish the preview state for the WndProc to read (the editable pane's state).
pub fn set_state_ptr(state: &Arc<Mutex<PreviewState>>) {
    PV_STATE_PTR.store(Arc::as_ptr(state) as usize, Ordering::Release);
}

/// Mark which child window is the editable one (drags on others are ignored).
pub fn set_interactive(hwnd: *mut c_void) {
    INTERACTIVE_HWND.store(hwnd as isize, Ordering::Release);
}

/// True while a drag is in progress (so callers don't clobber the live box).
pub fn is_dragging() -> bool {
    DRAG.lock().unwrap().active
}

/// True once after a crop drag releases (consumed). The UI uses this to trigger a
/// scene-collection save so the trim persists.
pub fn take_crop_committed() -> bool {
    CROP_COMMITTED.swap(false, Ordering::AcqRel)
}

/// Take the box of the last-changed drag (item raw ptr + canvas-space box), if any,
/// so the UI can write it back to its model for persistence. Clears the dirty flag.
pub fn take_drag_commit() -> Option<(usize, f32, f32, f32, f32)> {
    let mut d = DRAG.lock().unwrap();
    if d.dirty {
        d.dirty = false;
        Some((d.item, d.bx, d.by, d.bw, d.bh))
    } else {
        None
    }
}

unsafe extern "system" fn wnd_proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    // The preview pane grabs keyboard focus on click, so bound hotkeys / push-to-talk
    // must also fire from here (FramDrop is foreground, so the LL hook is deferring to
    // the window path). Skip while a rebind is listening — that's captured on the main
    // window. Ctrl+Z and arrow nudges are still handled by the WM_KEYDOWN arm below.
    if (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN || msg == WM_KEYUP || msg == WM_SYSKEYUP)
        && !crate::hotkeys::listening()
    {
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let repeat = (l & 0x4000_0000) != 0; // lParam bit 30: key was already down
        if !(down && repeat) {
            let ctrl = (GetKeyState(VK_CONTROL) as u16 & 0x8000) != 0;
            let shift = (GetKeyState(VK_SHIFT) as u16 & 0x8000) != 0;
            let alt = (GetKeyState(VK_MENU) as u16 & 0x8000) != 0;
            crate::hotkeys::fire_from_msg(w as u32, ctrl, shift, alt, down);
        }
    }
    match msg {
        // obs_display owns the surface — suppress GDI erase to avoid flicker.
        WM_ERASEBKGND => return 1,
        WM_LBUTTONDOWN => {
            // Only the editable pane responds to drags.
            if hwnd != INTERACTIVE_HWND.load(Ordering::Acquire) {
                return DefWindowProcW(hwnd, msg, w, l);
            }
            // Take keyboard focus so arrow-key nudges (#26, WM_KEYDOWN) reach this child.
            SetFocus(hwnd);
            let ptr = PV_STATE_PTR.load(Ordering::Acquire);
            if ptr == 0 {
                return 0;
            }
            let st = &*(ptr as *const Mutex<PreviewState>);
            let (mx, my) = mouse_xy(l);
            let (view, cw, sel, item, locked) = {
                let s = st.lock().unwrap();
                (s.view, s.canvas_w, s.sel_box, s.sel_item, s.locked)
            };
            if locked {
                return 0;
            }
            let (bx, by, bw, bh) = match sel {
                Some(b) => b,
                None => return 0,
            };
            if cw <= 0.0 || view.2 <= 0.0 {
                return 0;
            }
            let scale = view.2 / cw;
            let cx = (mx - view.0) / scale;
            let cy = (my - view.1) / scale;
            let hs = cw * 0.02; // handle size, matches the GPU-drawn grips
            // Alt held → interactive crop (#18): trim from whichever edge/corner is hit.
            if (GetKeyState(VK_MENU) as u16 & 0x8000) != 0 {
                let near_l = (cx - bx).abs() <= hs && cy >= by - hs && cy <= by + bh + hs;
                let near_r = (cx - (bx + bw)).abs() <= hs && cy >= by - hs && cy <= by + bh + hs;
                let near_t = (cy - by).abs() <= hs && cx >= bx - hs && cx <= bx + bw + hs;
                let near_b = (cy - (by + bh)).abs() <= hs && cx >= bx - hs && cx <= bx + bw + hs;
                if !(near_l || near_r || near_t || near_b) {
                    return 0; // Alt but not on an edge: do nothing (no move under Alt)
                }
                let (sw, sh) = framdrop_engine::sceneitem_source_size_raw(item);
                if sw == 0 || sh == 0 {
                    return 0;
                }
                let (cl, ct, cr, cb) = framdrop_engine::sceneitem_crop_raw(item);
                let (sw, sh) = (sw as f32, sh as f32);
                let (cl, ct, cr, cb) = (cl as f32, ct as f32, cr as f32, cb as f32);
                let mut d = DRAG.lock().unwrap();
                d.active = true; d.cropping = true; d.resizing = false;
                // On a side hit, prefer the single edge; a corner sets both axes.
                d.e_l = near_l; d.e_r = near_r && !near_l;
                d.e_t = near_t; d.e_b = near_b && !near_t;
                d.src_w = sw; d.src_h = sh;
                d.cl0 = cl; d.ct0 = ct; d.cr0 = cr; d.cb0 = cb;
                d.bx0 = bx; d.by0 = by; d.bw0 = bw; d.bh0 = bh;
                d.sx = bw / (sw - cl - cr).max(1.0);
                d.sy = bh / (sh - ct - cb).max(1.0);
                d.cl = cl; d.ct = ct; d.cr = cr; d.cb = cb;
                d.bx = bx; d.by = by; d.bw = bw; d.bh = bh;
                d.item = item;
                SetCapture(hwnd);
                return 0;
            }
            let on_handle = cx >= bx + bw - hs && cx <= bx + bw && cy >= by + bh - hs && cy <= by + bh;
            let in_box = cx >= bx && cx <= bx + bw && cy >= by && cy <= by + bh;
            if !on_handle && !in_box {
                return 0;
            }
            {
                let mut d = DRAG.lock().unwrap();
                d.active = true;
                d.cropping = false;
                d.resizing = on_handle;
                d.last_x = mx;
                d.last_y = my;
                d.bx = bx;
                d.by = by;
                d.bw = bw;
                d.bh = bh;
                // Remember the box as it was at gesture start, so LBUTTONUP can stage
                // one undo step restoring it (see DRAG_UNDO).
                d.bx0 = bx;
                d.by0 = by;
                d.bw0 = bw;
                d.bh0 = bh;
                d.item = item;
            }
            SetCapture(hwnd);
            return 0;
        }
        WM_MOUSEMOVE => {
            let ptr = PV_STATE_PTR.load(Ordering::Acquire);
            if ptr == 0 {
                return 0;
            }
            let st = &*(ptr as *const Mutex<PreviewState>);
            let (mx, my) = mouse_xy(l);
            let mut d = DRAG.lock().unwrap();
            if !d.active {
                return 0;
            }
            let (view, cw) = {
                let s = st.lock().unwrap();
                (s.view, s.canvas_w)
            };
            if cw <= 0.0 || view.2 <= 0.0 {
                return 0;
            }
            let scale = view.2 / cw;
            if d.cropping {
                // Absolute mapping (no incremental drift): each dragged edge moves to
                // the cursor while the opposite edge + scale stay fixed, so the visible
                // image holds still and only the trimmed border changes.
                let ccx = (mx - view.0) / scale;
                let ccy = (my - view.1) / scale;
                let x_right = d.bx0 + d.bw0;
                let y_bottom = d.by0 + d.bh0;
                let (mut cl, mut cr, mut bx, mut bw) = (d.cl0, d.cr0, d.bx0, d.bw0);
                if d.e_l {
                    cl = (d.cl0 + (ccx - d.bx0) / d.sx).clamp(0.0, d.src_w - 1.0 - d.cr0);
                    bw = d.sx * (d.src_w - cl - d.cr0);
                    bx = x_right - bw;
                } else if d.e_r {
                    cr = (d.cr0 + (x_right - ccx) / d.sx).clamp(0.0, d.src_w - 1.0 - d.cl0);
                    bw = d.sx * (d.src_w - d.cl0 - cr);
                    bx = d.bx0;
                }
                let (mut ct, mut cb, mut by, mut bh) = (d.ct0, d.cb0, d.by0, d.bh0);
                if d.e_t {
                    ct = (d.ct0 + (ccy - d.by0) / d.sy).clamp(0.0, d.src_h - 1.0 - d.cb0);
                    bh = d.sy * (d.src_h - ct - d.cb0);
                    by = y_bottom - bh;
                } else if d.e_b {
                    cb = (d.cb0 + (y_bottom - ccy) / d.sy).clamp(0.0, d.src_h - 1.0 - d.ct0);
                    bh = d.sy * (d.src_h - d.ct0 - cb);
                    by = d.by0;
                }
                d.cl = cl; d.ct = ct; d.cr = cr; d.cb = cb;
                d.bx = bx; d.by = by; d.bw = bw; d.bh = bh;
                d.dirty = true;
                let item = d.item;
                framdrop_engine::apply_crop_box_raw(
                    item, cl.round() as i32, ct.round() as i32, cr.round() as i32, cb.round() as i32,
                    bx, by, bw, bh,
                );
                // Full uncropped source extent in canvas coords (the dim outline).
                let outline = (bx - cl * d.sx, by - ct * d.sy, d.src_w * d.sx, d.src_h * d.sy);
                let mut s = st.lock().unwrap();
                s.sel_box = Some((bx, by, bw, bh));
                s.crop_outline = Some(outline);
                return 0;
            }
            let dcx = (mx - d.last_x) / scale;
            let dcy = (my - d.last_y) / scale;
            d.last_x = mx;
            d.last_y = my;
            // #26 snap-to-guides DISABLED: snapping each axis to canvas/source guide
            // lines locked diagonal drags onto a single axis (the box slid along the
            // guides instead of following the cursor). Apply raw cursor movement so
            // move/resize is free in both axes again.
            if d.resizing {
                d.bw = (d.bw + dcx).max(40.0);
                d.bh = (d.bh + dcy).max(40.0);
            } else {
                d.bx += dcx;
                d.by += dcy;
            }
            let (bx, by, bw, bh, item) = (d.bx, d.by, d.bw, d.bh, d.item);
            d.dirty = true;
            // Reflect immediately: the GPU-drawn selection box reads sel_box, and
            // apply_box_raw moves the actual scene item so the picture tracks live.
            st.lock().unwrap().sel_box = Some((bx, by, bw, bh));
            framdrop_engine::apply_box_raw(item, bx, by, bw, bh);
            return 0;
        }
        WM_KEYDOWN => {
            // Ctrl+Z → undo. The preview child grabs keyboard focus on click, so when
            // the user is editing the canvas the keystroke lands here, not on the main
            // window. Handle it on either pane (no interactive-pane gate).
            if w == 0x5A && (GetKeyState(VK_CONTROL) as u16 & 0x8000) != 0 {
                crate::hotkeys::fire_undo();
                return 0;
            }
            // Arrow-key nudge of the selected source (#26): 1 px, or 10 px with Shift.
            // Only the editable pane, and never while a mouse drag is in flight.
            if hwnd != INTERACTIVE_HWND.load(Ordering::Acquire) {
                return DefWindowProcW(hwnd, msg, w, l);
            }
            let (dx, dy) = match w as u32 {
                0x25 => (-1.0, 0.0), // VK_LEFT
                0x27 => (1.0, 0.0),  // VK_RIGHT
                0x26 => (0.0, -1.0), // VK_UP
                0x28 => (0.0, 1.0),  // VK_DOWN
                _ => return DefWindowProcW(hwnd, msg, w, l),
            };
            let ptr = PV_STATE_PTR.load(Ordering::Acquire);
            if ptr == 0 {
                return 0;
            }
            if DRAG.lock().unwrap().active {
                return 0;
            }
            let st = &*(ptr as *const Mutex<PreviewState>);
            let (sel, item, locked) = {
                let s = st.lock().unwrap();
                (s.sel_box, s.sel_item, s.locked)
            };
            let (bx, by, bw, bh) = match sel {
                Some(b) if item != 0 && !locked => b,
                _ => return 0,
            };
            let step = if (GetKeyState(VK_SHIFT) as u16 & 0x8000) != 0 { 10.0 } else { 1.0 };
            let (nbx, nby) = (bx + dx * step, by + dy * step);
            framdrop_engine::apply_box_raw(item, nbx, nby, bw, bh);
            st.lock().unwrap().sel_box = Some((nbx, nby, bw, bh));
            // Stage the new box so the geo timer commits it to the model + disk
            // (reuses the drag-commit path; `active` stays false so no mouse capture).
            let mut d = DRAG.lock().unwrap();
            d.item = item; d.bx = nbx; d.by = nby; d.bw = bw; d.bh = bh; d.dirty = true;
            // Stage one undo step restoring the pre-nudge box. Don't clobber an earlier
            // unconsumed original, so a rapid burst of nudges collapses to one step.
            {
                let mut u = DRAG_UNDO.lock().unwrap();
                if u.is_none() { *u = Some((item, bx, by, bw, bh)); }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let mut d = DRAG.lock().unwrap();
            if d.active {
                d.active = false;
                d.dirty = true;
                if d.cropping {
                    d.cropping = false;
                    CROP_COMMITTED.store(true, Ordering::Release);
                    // Drop the dim full-extent outline now the trim is done.
                    let ptr = PV_STATE_PTR.load(Ordering::Acquire);
                    if ptr != 0 {
                        (*(ptr as *const Mutex<PreviewState>)).lock().unwrap().crop_outline = None;
                    }
                } else {
                    // A move/resize finished: if the box actually moved, stage one undo
                    // step that restores the pre-gesture box (consumed by the geo timer).
                    let moved = (d.bx - d.bx0).abs() > 0.01 || (d.by - d.by0).abs() > 0.01
                        || (d.bw - d.bw0).abs() > 0.01 || (d.bh - d.bh0).abs() > 0.01;
                    if moved {
                        *DRAG_UNDO.lock().unwrap() = Some((d.item, d.bx0, d.by0, d.bw0, d.bh0));
                    }
                }
                ReleaseCapture();
            }
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, w, l)
}

fn mouse_xy(l: isize) -> (f32, f32) {
    let x = (l & 0xFFFF) as i16 as f32;
    let y = ((l >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

/// A native child window obs renders the preview into. Destroys itself on drop.
pub struct ChildWindow {
    hwnd: isize,
}
impl ChildWindow {
    pub fn hwnd(&self) -> *mut c_void {
        self.hwnd as *mut c_void
    }
    pub fn set_geometry(&self, x: i32, y: i32, w: i32, h: i32) {
        unsafe {
            SetWindowPos(self.hwnd, 0, x, y, w.max(1), h.max(1), SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    pub fn set_visible(&self, vis: bool) {
        unsafe {
            ShowWindow(self.hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }
}
impl Drop for ChildWindow {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

/// Create the preview child window parented to `parent` (the Slint window HWND).
pub fn create_child(parent: *mut c_void, x: i32, y: i32, w: i32, h: i32) -> Option<ChildWindow> {
    unsafe {
        let parent = parent as isize;
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls = wide("FramDropPreviewClass");
        if !CLASS_REGISTERED.swap(true, Ordering::SeqCst) {
            let wc = WndClassW {
                style: CS_HREDRAW | CS_VREDRAW,
                wnd_proc: Some(wnd_proc),
                cls_extra: 0,
                wnd_extra: 0,
                instance: hinst,
                icon: 0,
                cursor: LoadCursorW(0, IDC_ARROW),
                background: 0,
                menu_name: std::ptr::null(),
                class_name: cls.as_ptr(),
            };
            RegisterClassW(&wc);
        }
        let hwnd = CreateWindowExW(
            0, cls.as_ptr(), std::ptr::null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
            x, y, w.max(1), h.max(1), parent, 0, hinst, std::ptr::null_mut(),
        );
        if hwnd == 0 {
            return None;
        }
        // Exclude the child region from the parent's own painting (no flicker).
        let style = GetWindowLongPtrW(parent, GWL_STYLE);
        SetWindowLongPtrW(parent, GWL_STYLE, style | WS_CLIPCHILDREN);
        Some(ChildWindow { hwnd })
    }
}

// ---------------------------------------------------------------------------
// Interact pop-out window (#20): a top-level window that renders one source
// full-bleed (via an obs_display whose PreviewState.single_source is set) and
// forwards all of its mouse/keyboard straight into that source — so a browser
// can be clicked/scrolled/typed freely at native size, with no scene
// crop/transform in the way. The whole client area maps 1:1 to the source
// (letterboxed), unlike the in-scene Interact which maps through the box.
// ---------------------------------------------------------------------------
static IW_SOURCE: AtomicUsize = AtomicUsize::new(0); // obs_source_t* being interacted with
static IW_STATE_PTR: AtomicUsize = AtomicUsize::new(0); // *const Mutex<PreviewState> (for `view`)
static IW_CLOSE: AtomicBool = AtomicBool::new(false); // window asked to close (polled by the app)
static IW_LX: AtomicU32 = AtomicU32::new(0); // last source-local cursor (for the wheel msg)
static IW_LY: AtomicU32 = AtomicU32::new(0);
static IW_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

/// Wire the Interact window's WndProc to a source + its render state. Call before
/// showing the window so the first events map correctly.
pub fn set_interact_target(state: &Arc<Mutex<PreviewState>>, source: usize) {
    IW_STATE_PTR.store(Arc::as_ptr(state) as usize, Ordering::Release);
    IW_SOURCE.store(source, Ordering::Release);
    IW_CLOSE.store(false, Ordering::Release);
}

/// Stop forwarding (the window is going away).
pub fn clear_interact_target() {
    IW_SOURCE.store(0, Ordering::Release);
    IW_STATE_PTR.store(0, Ordering::Release);
}

/// True once the user closed the Interact window (consumed); the app then tears
/// down the window + display and clears the interacting state.
pub fn interact_close_requested() -> bool {
    IW_CLOSE.swap(false, Ordering::AcqRel)
}

/// Map an Interact-window client position to source-local pixels via the
/// letterboxed viewport the draw callback published. Clamped to the source rect.
fn iw_local(st: &Mutex<PreviewState>, mx: f32, my: f32) -> Option<(i32, i32)> {
    let (view, sw, sh) = {
        let s = st.lock().unwrap();
        (s.view, s.canvas_w, s.canvas_h)
    };
    if sw <= 0.0 || sh <= 0.0 || view.2 <= 0.0 {
        return None;
    }
    let scale = view.2 / sw;
    let sx = ((mx - view.0) / scale).round().clamp(0.0, sw - 1.0) as i32;
    let sy = ((my - view.1) / scale).round().clamp(0.0, sh - 1.0) as i32;
    Some((sx, sy))
}

unsafe fn iw_handle(hwnd: isize, msg: u32, w: usize, l: isize) -> bool {
    let src = IW_SOURCE.load(Ordering::Acquire);
    let ptr = IW_STATE_PTR.load(Ordering::Acquire);
    if src == 0 || ptr == 0 {
        return false;
    }
    let st = &*(ptr as *const Mutex<PreviewState>);
    match msg {
        WM_MOUSEMOVE => {
            let (mx, my) = mouse_xy(l);
            if let Some((sx, sy)) = iw_local(st, mx, my) {
                IW_LX.store(sx as u32, Ordering::Release);
                IW_LY.store(sy as u32, Ordering::Release);
                framdrop_engine::send_mouse_move_raw(src, sx, sy, 0, false);
            }
            true
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
            let (mx, my) = mouse_xy(l);
            if let Some((sx, sy)) = iw_local(st, mx, my) {
                let up = msg == WM_LBUTTONUP || msg == WM_RBUTTONUP;
                let button = if msg == WM_RBUTTONDOWN || msg == WM_RBUTTONUP { 2 } else { 0 };
                if !up {
                    SetCapture(hwnd);
                    SetFocus(hwnd);
                } else {
                    ReleaseCapture();
                }
                framdrop_engine::send_mouse_click_raw(src, sx, sy, 0, button, up, 1);
            }
            true
        }
        WM_MOUSEWHEEL => {
            let delta = ((w >> 16) & 0xFFFF) as i16 as i32;
            let sx = IW_LX.load(Ordering::Acquire) as i32;
            let sy = IW_LY.load(Ordering::Acquire) as i32;
            framdrop_engine::send_mouse_wheel_raw(src, sx, sy, 0, 0, delta);
            true
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(w as u32) {
                if !c.is_control() {
                    let s = c.to_string();
                    framdrop_engine::send_key_raw(src, 0, 0, 0, &s, false);
                    framdrop_engine::send_key_raw(src, 0, 0, 0, &s, true);
                    return true;
                }
            }
            false
        }
        WM_KEYDOWN | WM_KEYUP => {
            let vk = w as u32;
            let is_control = matches!(vk,
                0x08 | 0x09 | 0x0D | 0x1B | 0x2E | 0x21..=0x28 | 0x10..=0x12);
            if is_control {
                let scancode = ((l >> 16) & 0xFF) as u32;
                framdrop_engine::send_key_raw(src, 0, vk, scancode, "", msg == WM_KEYUP);
                return true;
            }
            false
        }
        _ => false,
    }
}

unsafe extern "system" fn interact_wnd_proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_CLOSE => {
            // Hide immediately; the app polls `interact_close_requested` to tear down.
            IW_CLOSE.store(true, Ordering::Release);
            ShowWindow(hwnd, SW_HIDE);
            return 0;
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_MOUSEWHEEL | WM_CHAR | WM_KEYDOWN | WM_KEYUP => {
            if iw_handle(hwnd, msg, w, l) {
                return 0;
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, w, l)
}

/// A top-level Interact window. Destroys itself on drop.
pub struct InteractWindow {
    hwnd: isize,
}
impl InteractWindow {
    pub fn hwnd(&self) -> *mut c_void {
        self.hwnd as *mut c_void
    }
    /// Actual client-area size (the obs_display should match this).
    pub fn client_size(&self) -> (u32, u32) {
        unsafe {
            let mut r = Rect { left: 0, top: 0, right: 0, bottom: 0 };
            GetClientRect(self.hwnd, &mut r);
            ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
        }
    }
    pub fn show(&self) {
        unsafe { ShowWindow(self.hwnd, SW_SHOW); }
    }
}
impl Drop for InteractWindow {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.hwnd); }
    }
}

/// Create the (hidden) top-level Interact window sized `w`x`h`, titled `title`.
/// Caller wires it with `set_interact_target`, attaches an obs_display, then `show`s it.
pub fn create_interact_window(title: &str, w: i32, h: i32) -> Option<InteractWindow> {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls = wide("FramDropInteractClass");
        if !IW_CLASS_REGISTERED.swap(true, Ordering::SeqCst) {
            let wc = WndClassW {
                style: CS_HREDRAW | CS_VREDRAW,
                wnd_proc: Some(interact_wnd_proc),
                cls_extra: 0,
                wnd_extra: 0,
                instance: hinst,
                icon: 0,
                cursor: LoadCursorW(0, IDC_ARROW),
                background: 0,
                menu_name: std::ptr::null(),
                class_name: cls.as_ptr(),
            };
            RegisterClassW(&wc);
        }
        let name = wide(title);
        // Title bar + close button, but not resizable (fixed client → fixed display).
        let hwnd = CreateWindowExW(
            0, cls.as_ptr(), name.as_ptr(),
            WS_CAPTION | WS_SYSMENU,
            260, 180, w.max(200), h.max(150), 0, 0, hinst, std::ptr::null_mut(),
        );
        if hwnd == 0 {
            return None;
        }
        Some(InteractWindow { hwnd })
    }
}
