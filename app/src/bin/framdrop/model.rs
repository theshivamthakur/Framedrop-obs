// SPDX-License-Identifier: GPL-2.0-or-later
//! Runtime model: the audio / scene / source view-models and the central
//! [`App`] state plus its operations (channel allocation, linked audio,
//! studio-mode transitions and preview bookkeeping).

use std::time::Instant;

use framdrop_engine::{
    EncoderConfig, Engine, FrameTap, MultiStreamer, Preview, PreviewState, Recorder, ReplayBuffer,
    Scene, SceneItem, Source, Transition, Volmeter,
};
use slint::Timer;

use crate::gpu_preview;
use crate::hotkeys::{self, Combo, HotAction};

/// One live hotkey binding: an action plus the chord assigned to it (None until
/// the user sets one). `id` is the index handed to the keyboard hook.
pub(crate) struct Hotkey {
    pub(crate) id: u32,
    pub(crate) action: HotAction,
    pub(crate) combo: Option<Combo>,
}

pub(crate) struct AudioModel {
    pub(crate) name: String,
    pub(crate) source: Source,
    // True when this row's audio belongs to a video scene item (a media/game/window
    // capture's own track): the scene item owns the source and its scene membership
    // makes it audible, so we neither place it on a scene as a standalone member nor
    // release it on removal. False for standalone audio devices (Mic/Desktop/music),
    // which are shared sources placed into scenes as audio-only members.
    pub(crate) embedded: bool,
    pub(crate) meter: Volmeter,
    // Push-to-talk (#10): when true the source is muted until the PTT key is held.
    pub(crate) ptt: bool,
}

/// A standalone audio source placed into a scene as an audio-only member, so it is
/// heard only while that scene is live (scene-specific audio). Kept out of the
/// visual `items` list (audio has no video to show in the Sources panel).
#[derive(Clone, Copy)]
pub(crate) struct AudioMember {
    /// Raw `obs_source_t*` of the audio source (matches an `AudioModel::source`).
    pub(crate) src: usize,
    /// The scene-item handle, so the membership can be removed later.
    pub(crate) item: SceneItem,
}

pub(crate) struct ItemModel {
    pub(crate) name: String,
    pub(crate) item: SceneItem,
    pub(crate) locked: bool,
    // Canvas-space transform box (top-left x,y and size w,h).
    pub(crate) bx: f32, pub(crate) by: f32, pub(crate) bw: f32, pub(crate) bh: f32,
    // Name of an audio source auto-added alongside this one (game/window capture, #3),
    // removed from the mixer when this source is deleted. None for normal sources.
    pub(crate) linked_audio: Option<String>,
    // Source groups (#24): `is_group` marks a group header (its `_source`/`item` are
    // the libobs "group" item; children are the entries below it whose `parent` is
    // this group's name). `collapsed` hides the group's children in the source list.
    // The flat `items` list interleaves a group header immediately followed by its
    // children, so the list index still maps 1:1 to a SourceRow.
    pub(crate) is_group: bool,
    pub(crate) parent: Option<String>,
    pub(crate) collapsed: bool,
    // For a group header (`is_group`), the private nested scene that holds the
    // group's children. The group is added to its parent scene as a nested-scene
    // item (full-canvas box → identity transform, so children keep canvas coords);
    // moving/resizing the group item transforms all children as a unit (#24).
    pub(crate) group_scene: Option<Scene>,
    pub(crate) _source: Source,
}

impl ItemModel {
    pub(crate) fn apply_box(&self) {
        self.item.set_box(self.bx, self.by, self.bw, self.bh);
    }
}
pub(crate) struct SceneModel {
    pub(crate) name: String,
    pub(crate) scene: Scene,
    pub(crate) items: Vec<ItemModel>,
    // Standalone audio sources that are members of this scene (#scene-specific audio):
    // heard only while this scene is live. Embedded audio (a video item's own track)
    // is NOT listed here — its membership is the video item in `items`.
    pub(crate) audio: Vec<AudioMember>,
}

pub(crate) struct App {
    pub(crate) tap: Option<FrameTap>,
    pub(crate) recording: Option<Recorder>,
    pub(crate) streaming: Option<MultiStreamer>,
    pub(crate) scenes: Vec<SceneModel>,
    pub(crate) active: usize,
    pub(crate) selected: usize,
    // Multi-select for grouping (#24): extra selected sources, held by raw
    // obs_source_t* so the set survives the index shifts that grouping causes.
    // Ctrl-click toggles membership; a plain click resets it to the clicked row.
    pub(crate) marked: Vec<usize>,
    pub(crate) scene_n: u32,
    pub(crate) color_n: u32,
    pub(crate) audio: Vec<AudioModel>,
    // "Add Source" picker session: active category filter, search text, and the
    // currently highlighted entry (source-kind id or scene name + whether it's a scene).
    pub(crate) add_category: String,
    pub(crate) add_search: String,
    pub(crate) add_selected: Option<AddSel>,
    // Source interaction (OBS's "Interact"): the raw obs_source_t* of the browser
    // source currently receiving forwarded mouse/keyboard input, if any.
    pub(crate) interacting: Option<usize>,
    // Current properties-modal session: the target source + list-property key/values.
    pub(crate) prop_target: Option<Source>,
    pub(crate) prop_key: String,
    pub(crate) prop_values: Vec<String>,
    pub(crate) prop_filter_ptrs: Vec<usize>,
    pub(crate) prop_filter_names: Vec<String>,
    // Per-filter editor session.
    pub(crate) prop_edit_filter: usize,
    pub(crate) prop_descs: Vec<framdrop_engine::PropDesc>,
    // Output settings (Settings modal → engine).
    pub(crate) enc: EncoderConfig,
    pub(crate) rec_dir: String,
    pub(crate) rec_format: String,
    // General app behavior.
    pub(crate) auto_record: bool,
    pub(crate) confirm_stop: bool,
    // Which output a pending in-app confirm dialog will stop, if accepted.
    pub(crate) pending_stop: Option<PendingStop>,
    // Which output a pending "Start …?" confirm will begin, if accepted (so a
    // stream/recording never goes live by an accidental single click).
    pub(crate) pending_start: Option<PendingStart>,
    // When the current stream/recording started (for the elapsed-time readouts).
    pub(crate) stream_start: Option<Instant>,
    pub(crate) record_start: Option<Instant>,
    // Previous output byte count + sample time, for computing live bitrate.
    pub(crate) last_stream_bytes: u64,
    pub(crate) last_rec_bytes: u64,
    pub(crate) last_bitrate_at: Option<Instant>,
    // When the active toast should auto-dismiss.
    pub(crate) toast_until: Option<Instant>,
    // Whether the live stream is currently reconnecting (for transition detection).
    pub(crate) reconnecting: bool,
    // Live base-canvas size (px). Drives full-canvas source boxes and the
    // preview overlay mapping; updated when the video pipeline is reconfigured.
    pub(crate) canvas_w: u32,
    pub(crate) canvas_h: u32,
    // Studio mode + transitions (#11). Program is fed through `transition`.
    pub(crate) transition: Transition,
    pub(crate) transition_kind: u8, // 0 cut / 1 fade / 2 stinger (#36)
    pub(crate) transition_ms: u32,
    // Stinger (#36): video file + program-swap point (ms).
    pub(crate) stinger_path: String,
    pub(crate) stinger_point_ms: u32,
    pub(crate) studio_mode: bool,
    pub(crate) preview_idx: usize,
    // Replay buffer (#13): rolling last-N-seconds, saved to a clip on demand.
    pub(crate) replay: Option<ReplayBuffer>,
    // Zero-copy GPU preview (#15). Present when running the obs_display path; None
    // when the CPU FrameTap fallback is in use (FRAMDROP_CPU_PREVIEW=1). The shared
    // PreviewState feeds the GPU draw + the child-window drag handler.
    pub(crate) preview: Option<Preview>,
    pub(crate) preview_win: Option<gpu_preview::ChildWindow>,
    pub(crate) preview_state: Option<std::sync::Arc<std::sync::Mutex<PreviewState>>>,
    // Studio-mode PREVIEW pane (#5/#11): a second obs_display rendering the queued
    // (preview_idx) scene, shown left of the program pane only while studio mode is on.
    pub(crate) preview_pre: Option<Preview>,
    pub(crate) preview_pre_win: Option<gpu_preview::ChildWindow>,
    pub(crate) preview_pre_state: Option<std::sync::Arc<std::sync::Mutex<PreviewState>>>,
    // The queued (studio) scene that currently holds a "showing" reference so its
    // capture sources produce frames for the PREVIEW pane. None outside studio mode.
    pub(crate) preview_showing: Option<Scene>,
    // Drives the child-window placement/visibility/drag-sync; dropped before the
    // engine (and before `preview`/`preview_win`) at teardown.
    pub(crate) preview_timer: Option<Timer>,
    // Interact pop-out (#20): a top-level window + its own obs_display rendering the
    // browser full-bleed at native size. Present only while interacting. The display
    // (`interact_preview`) must drop before the window (`interact_win`).
    pub(crate) interact_preview: Option<Preview>,
    pub(crate) interact_win: Option<gpu_preview::InteractWindow>,
    // Dynamic hotkeys (#12, reworked): global actions + an auto-generated per-scene
    // set (switch scene, show/hide each source, mute each audio source). All unbound
    // by default. `hotkeys_enabled` is the master switch; `listening_hotkey` is the id
    // currently capturing a new key in the settings UI.
    pub(crate) hotkeys: Vec<Hotkey>,
    pub(crate) hotkeys_enabled: bool,
    pub(crate) listening_hotkey: Option<u32>,
    // Active scene collection (#27): the name of the collection file currently
    // loaded; `save_scene_collection` writes to it and a switch swaps the graph.
    pub(crate) collection: String,
    // Undo stack (Ctrl+Z): LIFO list of reversible edits (transform / lock /
    // visibility / reorder / rename / add / delete of sources & scenes). Indices in
    // the ops stay valid because every structural edit either pushes an op here or
    // clears the stack. See `crate::UndoOp` / `perform_undo`.
    pub(crate) undo: Vec<crate::UndoOp>,
    // A transform snapshot staged at canvas pointer-down (begin-transform). It's only
    // committed to `undo` once the drag actually moves, so a click that selects but
    // doesn't move never records a no-op undo entry.
    pub(crate) pending_transform: Option<crate::UndoOp>,
    // Double-click detection for source rows (last clicked index + time). Selecting a
    // source rebuilds the row list, which recreates the Slint elements and resets
    // their built-in double-click counter, so we detect the double-click here instead.
    pub(crate) last_src_click: Option<(usize, Instant)>,
    // Recently deleted scene collections (#27), newest last, so a collection delete can
    // be undone with Ctrl+Z. Holds (name, snapshot) of the live collection captured at
    // delete time; the per-collection undo stack can't cover this since deleting a
    // collection switches collections (which clears that stack).
    pub(crate) deleted_collections: Vec<(String, crate::scenes::SceneCollection)>,
    pub(crate) engine: Engine,
}

#[derive(Clone, Copy)]
pub(crate) enum PendingStop { Record, Stream }

#[derive(Clone, Copy)]
pub(crate) enum PendingStart { Record, Stream }

/// A highlighted entry in the "Add Source" picker.
#[derive(Clone)]
pub(crate) struct AddSel {
    /// Source-kind id (e.g. "browser") or, for a scene, the scene name.
    pub(crate) id: String,
    /// True when `id` names an existing scene to nest rather than a source kind.
    pub(crate) is_scene: bool,
}

impl App {
    /// Index of the scene the user is currently *editing*. In studio mode that's the
    /// queued PREVIEW scene (`preview_idx`); otherwise it's the live program scene.
    /// All source add/select/transform handlers operate on this scene so studio-mode
    /// edits land on the preview, not the program (#5).
    pub(crate) fn edit_idx(&self) -> usize {
        let i = if self.studio_mode { self.preview_idx } else { self.active };
        i.min(self.scenes.len().saturating_sub(1))
    }

    /// Leave source-interaction mode (OBS's "Interact") if active: drop the browser's
    /// keyboard focus and tell the preview WndProc to stop forwarding input. Called
    /// whenever the selection/scene changes so input doesn't keep routing to a source
    /// that's no longer selected.
    pub(crate) fn clear_interact(&mut self) {
        if let Some(src) = self.interacting.take() {
            // Tear down the pop-out interact window (#20). Zero the WndProc's target
            // first, then drop the obs_display (removes its draw callback), then the
            // window. (All on the UI thread, so no WndProc fires mid-teardown.)
            gpu_preview::clear_interact_target();
            self.interact_preview = None;
            self.interact_win = None;
            framdrop_engine::send_focus_raw(src, false);
        }
    }

    /// Whether the audio source `src_ptr` is a member of any scene (so we know if a
    /// shared source still belongs somewhere after being removed from one scene).
    pub(crate) fn audio_src_in_any_scene(&self, src_ptr: usize) -> bool {
        self.scenes.iter().any(|s| s.audio.iter().any(|m| m.src == src_ptr))
    }

    /// Whether `src_ptr` is a member of scene `scene_idx`.
    pub(crate) fn audio_src_in_scene(&self, scene_idx: usize, src_ptr: usize) -> bool {
        self.scenes.get(scene_idx)
            .map(|s| s.audio.iter().any(|m| m.src == src_ptr))
            .unwrap_or(false)
    }

    /// Add the standalone audio source `app.audio[audio_idx]` as a member of scene
    /// `scene_idx` (no-op if already a member, or the source is embedded). Placing it
    /// in the scene is what makes it audible while that scene is live.
    pub(crate) fn add_audio_member(&mut self, scene_idx: usize, audio_idx: usize) {
        let (src, raw) = match self.audio.get(audio_idx) {
            Some(a) if !a.embedded => (a.source, a.source.as_raw()),
            _ => return,
        };
        if scene_idx >= self.scenes.len() || self.audio_src_in_scene(scene_idx, raw) {
            return;
        }
        let item = self.engine.scene_add(&self.scenes[scene_idx].scene, &src);
        self.scenes[scene_idx].audio.push(AudioMember { src: raw, item });
    }

    /// Remove the standalone audio source `src_ptr` from scene `scene_idx`'s
    /// membership (detaches the scene item). No-op if not a member.
    pub(crate) fn remove_audio_member(&mut self, scene_idx: usize, src_ptr: usize) {
        if let Some(scene) = self.scenes.get_mut(scene_idx) {
            if let Some(pos) = scene.audio.iter().position(|m| m.src == src_ptr) {
                let m = scene.audio.remove(pos);
                m.item.remove();
            }
        }
    }

    /// Add the audio of a scene source (a game capture with `capture_audio` on) to
    /// the mixer. Its audio is mixed through that source's own scene membership, so OBS
    /// keeps it in sync with the source's video automatically (no manual sync offset —
    /// the previous separate process-loopback source drifted). `embedded == true` marks
    /// it: it is not placed into scenes as a standalone member nor released on removal
    /// (the scene item owns the source) and is not recreated standalone on load. Returns
    /// the mixer entry name (stored as the scene item's `linked_audio` for co-delete, #3).
    pub(crate) fn add_embedded_audio(&mut self, source: Source, base_name: &str) -> String {
        let name = format!("{base_name} Audio");
        source.set_audio_mixers(1); // track 1 only by default (#31)
        let meter = Volmeter::new(&source);
        self.audio.push(AudioModel { name: name.clone(), source, embedded: true, meter, ptt: false });
        name
    }

    /// Remove an audio mixer source by name (used to co-delete a capture's linked
    /// audio, #3). No-op if not found. Embedded entries (see [`add_embedded_audio`])
    /// only drop the mixer row + meter; the scene item owns the source and releases it.
    /// Standalone sources are detached from every scene and released here.
    pub(crate) fn remove_audio_named(&mut self, name: &str) {
        if let Some(i) = self.audio.iter().position(|a| a.name == name) {
            let a = self.audio.remove(i);
            // Embedded entries share their source with a scene item (which owns the
            // release); standalone sources we created are released here.
            if !a.embedded {
                let raw = a.source.as_raw();
                for s in 0..self.scenes.len() {
                    self.remove_audio_member(s, raw);
                }
                self.engine.release_source(&a.source);
            }
        }
    }

    /// Make scene `i` the live program, animating through the transition (an
    /// instant cut when the transition kind is "cut" or duration is 0).
    pub(crate) fn go_to_program(&mut self, i: usize) {
        if i >= self.scenes.len() {
            return;
        }
        self.active = i;
        self.selected = 0;
        let sc = self.scenes[i].scene;
        // Cut = instant (0). Fade uses the duration. Stinger ignores the duration
        // (the clip drives it) but must be non-zero to animate rather than cut.
        let ms = match self.transition_kind {
            0 => 0,
            _ => self.transition_ms.max(1),
        };
        self.engine.transition_start(&self.transition, &sc, ms);
    }

    /// Move the studio-preview "showing" reference to `scene` (or release it when
    /// None), so the queued scene's capture sources actually capture for the
    /// PREVIEW pane. No-op when the target is unchanged so it's cheap to call often.
    pub(crate) fn set_preview_showing(&mut self, scene: Option<Scene>) {
        let want = scene.map(|s| s.source_ptr());
        let cur = self.preview_showing.map(|s| s.source_ptr());
        if want == cur {
            return;
        }
        if let Some(old) = self.preview_showing.take() {
            old.dec_showing();
        }
        if let Some(new) = scene {
            new.inc_showing();
            self.preview_showing = Some(new);
        }
    }

    /// Re-point the preview showing reference at the currently queued scene while in
    /// studio mode, or drop it otherwise. Call after any studio_mode/preview_idx/scene
    /// list change.
    pub(crate) fn sync_preview_showing(&mut self) {
        let want = if self.studio_mode {
            self.scenes.get(self.preview_idx).map(|s| s.scene)
        } else {
            None
        };
        self.set_preview_showing(want);
    }

    /// Regenerate the hotkey list from the current scene/source graph, preserving
    /// the chord already bound to each action (matched by its stable key). Per-scene
    /// rows (switch / show-hide / mute) thus appear automatically when a source is
    /// added and disappear when it's deleted. Pushes the resulting binds to the hook.
    pub(crate) fn rebuild_hotkeys(&mut self) {
        use std::collections::HashMap;
        let prev: HashMap<String, Option<Combo>> =
            self.hotkeys.iter().map(|h| (h.action.key(), h.combo)).collect();

        let mut actions: Vec<HotAction> = vec![
            HotAction::Stream,
            HotAction::Record,
            HotAction::Replay,
            HotAction::Ptt,
        ];
        for sc in &self.scenes {
            actions.push(HotAction::SwitchScene(sc.name.clone()));
            for it in &sc.items {
                actions.push(HotAction::SourceVisible(sc.name.clone(), it.name.clone()));
            }
            // Audio audible in this scene: standalone members + embedded item tracks.
            let mut audio_names: Vec<String> = sc.audio.iter()
                .filter_map(|m| self.audio.iter().find(|a| a.source.as_raw() == m.src).map(|a| a.name.clone()))
                .collect();
            for it in &sc.items {
                if let Some(n) = &it.linked_audio {
                    if self.audio.iter().any(|a| &a.name == n) {
                        audio_names.push(n.clone());
                    }
                }
            }
            for n in audio_names {
                actions.push(HotAction::AudioMute(n));
            }
        }

        self.hotkeys = actions.into_iter().enumerate().map(|(i, action)| {
            let combo = prev.get(&action.key()).copied().flatten();
            Hotkey { id: i as u32, action, combo }
        }).collect();
        self.push_hotkey_binds();
    }

    /// Send the currently-bound chords to the keyboard hook (and the PTT key +
    /// master enable). Called by [`rebuild_hotkeys`] and after a rebind/clear.
    pub(crate) fn push_hotkey_binds(&self) {
        use std::collections::HashSet;
        let mut binds = Vec::new();
        let mut ptt_vk = 0u32;
        // Dedupe by chord: an audio source shared across scenes yields several
        // identical AudioMute bindings; only one should reach the hook (else the key
        // fires both and the toggle cancels itself). First entry for a chord wins.
        let mut seen: HashSet<(bool, bool, bool, u32)> = HashSet::new();
        for h in &self.hotkeys {
            if let Some(c) = h.combo {
                if h.action.is_ptt() {
                    ptt_vk = c.vk;
                } else if seen.insert((c.ctrl, c.shift, c.alt, c.vk)) {
                    binds.push(hotkeys::Bind { id: h.id, combo: c });
                }
            }
        }
        hotkeys::set_binds(binds);
        hotkeys::set_ptt_vk(ptt_vk);
        hotkeys::set_enabled(self.hotkeys_enabled);
    }

    /// Apply a captured chord/key to the hotkey currently in "listening" mode.
    pub(crate) fn apply_capture(&mut self, cap: hotkeys::Captured) {
        let id = match self.listening_hotkey.take() {
            Some(id) => id,
            None => return,
        };
        if let Some(h) = self.hotkeys.iter_mut().find(|h| h.id == id) {
            h.combo = Some(match cap {
                hotkeys::Captured::Combo(c) => c,
                hotkeys::Captured::Key(vk) => Combo { ctrl: false, shift: false, alt: false, vk },
            });
        }
        self.push_hotkey_binds();
    }

    /// Clear the chord bound to hotkey `id`.
    pub(crate) fn clear_hotkey(&mut self, id: u32) {
        if let Some(h) = self.hotkeys.iter_mut().find(|h| h.id == id) {
            h.combo = None;
        }
        self.push_hotkey_binds();
    }

    /// The action bound to hotkey `id`, if any (cloned for dispatch without a borrow).
    pub(crate) fn hotkey_action(&self, id: u32) -> Option<HotAction> {
        self.hotkeys.iter().find(|h| h.id == id).map(|h| h.action.clone())
    }

    /// Toggle the visibility of the named source in the named scene (hotkey target).
    pub(crate) fn toggle_source_visible_named(&mut self, scene: &str, src: &str) {
        if let Some(sc) = self.scenes.iter_mut().find(|s| s.name == scene) {
            if let Some(it) = sc.items.iter_mut().find(|it| it.name == src) {
                it.item.set_visible(!it.item.is_visible());
            }
        }
    }

    /// Union of every audio source's recording-track bitmask, for multi-track
    /// recording (#31). Always includes track 1 (the main/stream mix).
    pub(crate) fn recording_track_mask(&self) -> u8 {
        self.audio.iter().fold(1u8, |m, a| m | (a.source.audio_mixers() as u8))
    }

    /// Toggle mute on the named audio source (hotkey target).
    pub(crate) fn toggle_audio_muted_named(&mut self, name: &str) {
        if let Some(a) = self.audio.iter().find(|a| a.name == name) {
            a.source.set_muted(!a.source.muted());
        }
    }

    /// Release every scene + audio source (a collection switch, #27). Mirrors the
    /// safe delete-scene/shutdown ordering: stop the preview displays touching what
    /// we destroy, drop the program transition's scene ref, then remove scene items
    /// (children) before the scenes, and finally the standalone audio sources.
    /// Leaves `scenes`/`audio` empty; the caller rebuilds + re-points the transition.
    pub(crate) fn teardown_graph(&mut self) {
        self.clear_interact();
        // The graphics thread must stop rendering any source we're about to free.
        if let Some(ps) = &self.preview_state { ps.lock().unwrap().render_source = 0; }
        if let Some(ps) = &self.preview_pre_state { ps.lock().unwrap().render_source = 0; }
        self.set_preview_showing(None);
        // Drop the program transition's strong ref to the active scene (channel 0
        // renders black) so destroying every scene can't race a live reference.
        self.engine.clear_transition(&self.transition);
        // Let any in-flight composited frame on the video thread drop its references.
        std::thread::sleep(std::time::Duration::from_millis(80));
        // Pass 1: detach + release every scene item. Nested-scene/group items only
        // detach (their scene is released below). Audio members detach too.
        for s in &self.scenes {
            for it in &s.items {
                it.item.remove();
                if it._source.type_id() != "scene" {
                    self.engine.release_source(&it._source);
                }
            }
            for m in &s.audio {
                m.item.remove();
            }
        }
        // Pass 1b: release private group scenes (#24) now their children are gone.
        for s in &self.scenes {
            for it in &s.items {
                if let Some(ps) = it.group_scene {
                    self.engine.release_scene(&ps);
                }
            }
        }
        // Pass 2: release every scene.
        for s in &self.scenes {
            self.engine.release_scene(&s.scene);
        }
        // Release standalone audio sources (embedded audio shares an item's source,
        // already released above).
        for a in &self.audio {
            if !a.embedded {
                self.engine.release_source(&a.source);
            }
        }
        self.scenes.clear();
        self.audio.clear();
    }
}
