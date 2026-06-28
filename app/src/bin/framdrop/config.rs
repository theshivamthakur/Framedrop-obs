// SPDX-License-Identifier: GPL-2.0-or-later
//! Persisted application settings (encoder / recording / video / audio /
//! general) and the Settings-modal <-> [`Settings`] conversions. Combo
//! selections are stored as indices into the option tables below.

use framdrop_engine::EncoderConfig;
use serde::{Deserialize, Serialize};
use slint::SharedString;

use crate::hotkeys;
use crate::ui::AppWindow;
use crate::{VIDEO_KBPS, YT_INGEST};

// Option tables — the combo index in the UI maps into these. Keep in lockstep
// with the matching `[string]` model literals in the Slint markup.
pub(crate) const AUDIO_BITRATES: [i64; 6] = [96, 128, 160, 192, 256, 320];
pub(crate) const RATE_CONTROLS: [&str; 3] = ["CBR", "VBR", "CQP"];
pub(crate) const PROFILE_IDS: [&str; 3] = ["high", "main", "baseline"];
pub(crate) const PRESET_IDS: [&str; 4] = ["performance", "balanced", "quality", "max"];
pub(crate) const REC_FORMATS: [&str; 4] = ["mp4", "mkv", "flv", "mov"];
pub(crate) const RESOLUTIONS: [(u32, u32); 5] = [(1920, 1080), (1600, 900), (1280, 720), (854, 480), (640, 360)];
pub(crate) const FPS_OPTIONS: [u32; 3] = [30, 48, 60];
pub(crate) const DOWNSCALE_IDS: [&str; 5] = ["none", "bilinear", "bicubic", "lanczos", "area"];
pub(crate) const SAMPLE_RATES: [u32; 2] = [44_100, 48_000];
pub(crate) const CHANNEL_IDS: [&str; 2] = ["mono", "stereo"];

/// Clamp a UI combo index into a valid slot of a fixed option table.
pub(crate) fn idx(i: i32, len: usize) -> usize {
    (i.max(0) as usize).min(len.saturating_sub(1))
}

/// Persisted application settings (serialized to the user config folder). Field
/// names map to the Settings modal controls; combo selections are stored as
/// indices into the option tables above.
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub(crate) struct Settings {
    pub(crate) service_index: i32,
    pub(crate) rtmp_server: String,
    pub(crate) stream_key: String,
    pub(crate) video_kbps: i64,
    pub(crate) audio_bitrate_index: i32,
    // Video encoder type id ("auto" or an obs encoder id like "obs_nvenc_h264_tex").
    // Stored as the id (not a combo index) so it's stable as the available-encoder
    // list changes between machines (#29). Old configs had `encoder_index` — that
    // unknown field is ignored and this defaults to "auto".
    pub(crate) encoder_id: String,
    pub(crate) rate_control_index: i32,
    pub(crate) cq_level: i64,
    pub(crate) keyint_sec: i64,
    pub(crate) preset_index: i32,
    // H.264 profile (index into PROFILE_IDS) + B-frame count (#29).
    pub(crate) profile_index: i32,
    pub(crate) bframes: i64,
    pub(crate) rec_folder: String,
    pub(crate) rec_format_index: i32,
    pub(crate) base_res_index: i32,
    pub(crate) out_res_index: i32,
    pub(crate) fps_index: i32,
    pub(crate) downscale_index: i32,
    pub(crate) sample_rate_index: i32,
    pub(crate) channels_index: i32,
    pub(crate) auto_record_with_stream: bool,
    pub(crate) confirm_before_stop: bool,
    // Dynamic hotkeys (#12, reworked): master switch + the bound chords (only actions
    // that have a key are stored, keyed by stable action string). Absent in old configs
    // → enabled with no bindings (the whole struct is `#[serde(default)]`); the legacy
    // `hotkeys` object is now an ignored unknown field.
    pub(crate) hotkeys_enabled: bool,
    pub(crate) hotkey_binds: Vec<hotkeys::SavedHotkey>,
    // Active scene collection (#27): the name of the collection loaded on startup.
    // Absent in old configs → "Default" (the migrated legacy scenes.json).
    pub(crate) active_collection: String,
    // Extra multistream destinations (#30) beyond the primary (rtmp_server/key).
    // Stored here in %APPDATA% (never the repo). Empty by default = single-stream.
    pub(crate) stream_targets: Vec<SavedStreamTarget>,
    // UPI tip integration (#40): the streamer's UPI id (shown on the overlay / passed
    // to the tip server), the pairing token the companion app must send (generated
    // once, kept stable so re-pairing isn't needed), and the alert-sound toggle.
    pub(crate) tip_upi: String,
    pub(crate) tip_token: String,
    #[serde(default = "yes")]
    pub(crate) tip_sound: bool,
    // The port the tip server actually bound to. 0 = "not chosen yet / use the
    // default 8081". Persisted so the overlay URL + pairing QR stay stable across
    // restarts; if the saved port is taken on launch, a new free one is chosen.
    #[serde(default)]
    pub(crate) tip_port: u16,
    // FramDrop Pro sign-in (#40 Phase 2): the signed-in Google account email, the
    // Firebase refresh token (keeps the session across restarts), and the last-known
    // Pro entitlement. Empty = signed out. NOTE: advisory only — a client-side flag is
    // bypassable in an open-source build; real enforcement is server-side later.
    pub(crate) account_email: String,
    pub(crate) account_uid: String,
    pub(crate) account_refresh_token: String,
    pub(crate) account_pro: bool,
}

/// One additional multistream RTMP destination (#30): a friendly name, the RTMP
/// server URL, the stream key, and whether it goes live alongside the primary.
#[derive(Serialize, Deserialize, Clone, Default)]
pub(crate) struct SavedStreamTarget {
    pub(crate) name: String,
    pub(crate) server: String,
    pub(crate) key: String,
    #[serde(default = "yes")]
    pub(crate) enabled: bool,
}

fn yes() -> bool { true }

impl Default for Settings {
    fn default() -> Self {
        Self {
            service_index: 0,
            rtmp_server: YT_INGEST.to_string(),
            stream_key: String::new(),
            video_kbps: VIDEO_KBPS,
            audio_bitrate_index: 2, // 160
            encoder_id: "auto".to_string(),
            rate_control_index: 0,  // CBR
            cq_level: 23,
            keyint_sec: 2,
            preset_index: 2, // quality
            profile_index: 0, // high
            bframes: 2,
            rec_folder: String::new(),
            rec_format_index: 0, // mp4
            base_res_index: 2,   // 1280x720
            out_res_index: 2,
            fps_index: 2,       // 60
            downscale_index: 0, // none
            sample_rate_index: 1, // 48 kHz
            channels_index: 1,    // stereo
            auto_record_with_stream: false,
            confirm_before_stop: false,
            hotkeys_enabled: true,
            hotkey_binds: Vec::new(),
            active_collection: "Default".to_string(),
            stream_targets: Vec::new(),
            tip_upi: String::new(),
            tip_token: String::new(),
            tip_sound: true,
            tip_port: 0,
            account_email: String::new(),
            account_uid: String::new(),
            account_refresh_token: String::new(),
            account_pro: false,
        }
    }
}

impl Settings {
    /// Build the engine EncoderConfig for the current output selections.
    pub(crate) fn encoder_config(&self) -> EncoderConfig {
        EncoderConfig {
            video_kbps: self.video_kbps,
            audio_kbps: AUDIO_BITRATES[idx(self.audio_bitrate_index, AUDIO_BITRATES.len())],
            encoder: self.encoder_id.clone(),
            rate_control: RATE_CONTROLS[idx(self.rate_control_index, RATE_CONTROLS.len())].to_string(),
            cq_level: self.cq_level,
            keyint_sec: self.keyint_sec,
            preset: PRESET_IDS[idx(self.preset_index, PRESET_IDS.len())].to_string(),
            profile: PROFILE_IDS[idx(self.profile_index, PROFILE_IDS.len())].to_string(),
            bframes: self.bframes.clamp(0, 4),
        }
    }
    pub(crate) fn base_res(&self) -> (u32, u32) { RESOLUTIONS[idx(self.base_res_index, RESOLUTIONS.len())] }
    pub(crate) fn out_res(&self) -> (u32, u32) { RESOLUTIONS[idx(self.out_res_index, RESOLUTIONS.len())] }
    pub(crate) fn fps(&self) -> u32 { FPS_OPTIONS[idx(self.fps_index, FPS_OPTIONS.len())] }
    pub(crate) fn downscale(&self) -> &'static str { DOWNSCALE_IDS[idx(self.downscale_index, DOWNSCALE_IDS.len())] }
    pub(crate) fn sample_rate(&self) -> u32 { SAMPLE_RATES[idx(self.sample_rate_index, SAMPLE_RATES.len())] }
    pub(crate) fn channels(&self) -> &'static str { CHANNEL_IDS[idx(self.channels_index, CHANNEL_IDS.len())] }
    pub(crate) fn rec_format(&self) -> &'static str { REC_FORMATS[idx(self.rec_format_index, REC_FORMATS.len())] }
}

/// The H.264 video encoders offered in the Output settings picker (#29): `(id,
/// label)`, with a synthetic `"auto"` entry first. Populated once at startup from
/// `framdrop_engine::available_video_encoders`; read when mapping the combo
/// index ↔ encoder id. Empty until set (falls back to "auto").
pub(crate) static AVAILABLE_ENCODERS: std::sync::OnceLock<Vec<(String, String)>> =
    std::sync::OnceLock::new();

/// The encoder list, or an "auto"-only fallback if it hasn't been populated.
pub(crate) fn encoder_list() -> &'static [(String, String)] {
    AVAILABLE_ENCODERS.get().map(|v| v.as_slice()).unwrap_or(&[])
}

/// Combo index of the encoder id (0 if absent — the "auto" slot).
pub(crate) fn encoder_index_for(id: &str) -> i32 {
    encoder_list().iter().position(|(i, _)| i == id).unwrap_or(0) as i32
}

/// Encoder id at a combo index ("auto" if out of range).
pub(crate) fn encoder_id_at(index: i32) -> String {
    encoder_list()
        .get(index.max(0) as usize)
        .map(|(i, _)| i.clone())
        .unwrap_or_else(|| "auto".into())
}

/// The best available video encoder id for auto-config (#32): a hardware encoder
/// (NVENC → QSV → AMF) if present, else x264 / "auto".
pub(crate) fn best_encoder_id() -> String {
    let list = encoder_list();
    for needle in ["nvenc", "qsv", "amf"] {
        if let Some((id, _)) = list.iter().find(|(id, _)| id.contains(needle)) {
            return id.clone();
        }
    }
    if list.iter().any(|(id, _)| id == "obs_x264") {
        "obs_x264".into()
    } else {
        "auto".into()
    }
}

/// Auto-configure encoder/bitrate/resolution/fps from an upload speed (Mbps) and a
/// quality-vs-performance preference (#32). A heuristic (no live bandwidth test):
/// pick the best hardware encoder, take ~70% of the upload as the CBR bitrate
/// (clamped), and choose a resolution/fps the bitrate can sustain. Canvas (base)
/// resolution is left alone — only the scaled OUTPUT changes (with a downscale
/// filter when it differs). Mutates `s`; the caller pushes it into the UI/applies.
pub(crate) fn auto_configure(s: &mut Settings, upload_mbps: f64, prefer_quality: bool) {
    s.encoder_id = best_encoder_id();
    let hw = ["nvenc", "qsv", "amf"].iter().any(|n| s.encoder_id.contains(n));
    let kbps = ((upload_mbps * 1000.0 * 0.7) as i64).clamp(2500, 12000);
    s.video_kbps = kbps;
    s.rate_control_index = 0; // CBR — the right choice for live streaming
    // Resolution (index into RESOLUTIONS: 0=1080p, 2=720p) + fps (index into
    // FPS_OPTIONS: 0=30, 2=60) the bitrate can carry.
    let (out_idx, fps_idx) = if kbps >= 6000 {
        (0, 2) // 1080p60
    } else if kbps >= 4500 {
        if prefer_quality { (0, 0) } else { (2, 2) } // 1080p30 vs 720p60
    } else if kbps >= 3000 {
        (2, 2) // 720p60
    } else {
        (2, 0) // 720p30
    };
    s.out_res_index = out_idx;
    s.fps_index = fps_idx;
    // Downscale only when the output resolution differs from the canvas.
    s.downscale_index = if out_idx == s.base_res_index { 0 } else { 1 }; // none / bilinear
    s.preset_index = if prefer_quality { 2 } else if hw { 1 } else { 0 }; // quality / balanced / performance
    s.profile_index = 0; // high
}

/// Location of the persisted settings file (`%APPDATA%/FramDrop/config.json`).
pub(crate) fn config_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("FramDrop").join("config.json"))
}

/// Default recording directory: the user's Windows "Videos" folder, falling back
/// to `FRAMDROP_REC_DIR` (dev override) or the current directory.
pub(crate) fn default_rec_dir() -> String {
    dirs::video_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| std::env::var("FRAMDROP_REC_DIR").ok())
        .unwrap_or_else(|| ".".to_string())
}

/// Load persisted settings, falling back to defaults if missing or unreadable.
pub(crate) fn load_settings() -> Settings {
    config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        // Tolerate a UTF-8 BOM from hand-edited files (serde_json rejects it).
        .and_then(|s| serde_json::from_str::<Settings>(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Write settings to the user config folder (best-effort).
pub(crate) fn save_settings(s: &Settings) {
    if let Some(p) = config_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(j) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(p, j);
        }
    }
}

/// Push persisted settings into the Settings-modal UI controls (does not touch
/// `rec-folder`, which is initialized from the resolved recording directory).
pub(crate) fn settings_to_ui(ui: &AppWindow, s: &Settings) {
    ui.set_stream_service_index(s.service_index);
    ui.set_rtmp_server(SharedString::from(s.rtmp_server.as_str()));
    ui.set_stream_key(SharedString::from(s.stream_key.as_str()));
    ui.set_video_bitrate(SharedString::from(s.video_kbps.to_string().as_str()));
    ui.set_audio_bitrate_index(s.audio_bitrate_index);
    ui.set_encoder_index(encoder_index_for(&s.encoder_id));
    ui.set_rate_control_index(s.rate_control_index);
    ui.set_cq_level(SharedString::from(s.cq_level.to_string().as_str()));
    ui.set_keyint_sec(SharedString::from(s.keyint_sec.to_string().as_str()));
    ui.set_preset_index(s.preset_index);
    ui.set_profile_index(s.profile_index);
    ui.set_bframes(SharedString::from(s.bframes.to_string().as_str()));
    ui.set_rec_format_index(s.rec_format_index);
    ui.set_base_res_index(s.base_res_index);
    ui.set_out_res_index(s.out_res_index);
    ui.set_fps_index(s.fps_index);
    ui.set_downscale_index(s.downscale_index);
    ui.set_sample_rate_index(s.sample_rate_index);
    ui.set_channels_index(s.channels_index);
    ui.set_auto_record_with_stream(s.auto_record_with_stream);
    ui.set_confirm_before_stop(s.confirm_before_stop);
    // Pro account (#40 Phase 2): seed the Account tab from the persisted session; a
    // background refresh on startup revalidates `account_pro` against Firestore.
    ui.set_account_email(SharedString::from(s.account_email.as_str()));
    ui.set_account_uid(SharedString::from(s.account_uid.as_str()));
    ui.set_account_pro(s.account_pro);
    let (bw, bh) = s.base_res();
    ui.set_canvas_w(bw as f32);
    ui.set_canvas_h(bh as f32);
}

/// Read the current Settings-modal control values back into a Settings struct,
/// clamping the free-text numeric fields to sane ranges.
pub(crate) fn settings_from_ui(ui: &AppWindow) -> Settings {
    Settings {
        service_index: ui.get_stream_service_index(),
        rtmp_server: ui.get_rtmp_server().to_string(),
        stream_key: ui.get_stream_key().to_string(),
        video_kbps: ui.get_video_bitrate().trim().parse::<i64>().unwrap_or(8000).clamp(500, 80_000),
        audio_bitrate_index: ui.get_audio_bitrate_index(),
        encoder_id: encoder_id_at(ui.get_encoder_index()),
        rate_control_index: ui.get_rate_control_index(),
        cq_level: ui.get_cq_level().trim().parse::<i64>().unwrap_or(23).clamp(0, 51),
        keyint_sec: ui.get_keyint_sec().trim().parse::<i64>().unwrap_or(2).clamp(0, 20),
        preset_index: ui.get_preset_index(),
        profile_index: ui.get_profile_index(),
        bframes: ui.get_bframes().trim().parse::<i64>().unwrap_or(2).clamp(0, 4),
        rec_folder: ui.get_rec_folder().to_string(),
        rec_format_index: ui.get_rec_format_index(),
        base_res_index: ui.get_base_res_index(),
        out_res_index: ui.get_out_res_index(),
        fps_index: ui.get_fps_index(),
        downscale_index: ui.get_downscale_index(),
        sample_rate_index: ui.get_sample_rate_index(),
        channels_index: ui.get_channels_index(),
        auto_record_with_stream: ui.get_auto_record_with_stream(),
        confirm_before_stop: ui.get_confirm_before_stop(),
        // Per-key bindings are edited separately (rebind/clear) and persisted on their
        // own, so preserve whatever is on disk; the master enable comes from the modal.
        hotkeys_enabled: ui.get_hotkeys_enabled(),
        hotkey_binds: load_settings().hotkey_binds,
        // The active collection is changed via the collections dropdown (its own
        // persistence path), so preserve whatever is on disk through a settings save.
        active_collection: load_settings().active_collection,
        // Multistream destinations are edited via their own add/remove/edit callbacks
        // (persisted immediately), so preserve the on-disk list through a settings save.
        stream_targets: load_settings().stream_targets,
        // Tip Jar (#40) is edited via its own config modal (persisted on apply), so
        // preserve the on-disk values through an unrelated settings save.
        tip_upi: load_settings().tip_upi,
        tip_token: load_settings().tip_token,
        tip_sound: load_settings().tip_sound,
        tip_port: load_settings().tip_port,
        // Pro account (#40 Phase 2) is managed by its own sign-in/out flow; preserve
        // the on-disk session through an unrelated settings save.
        account_email: load_settings().account_email,
        account_uid: load_settings().account_uid,
        account_refresh_token: load_settings().account_refresh_token,
        account_pro: load_settings().account_pro,
    }
}
