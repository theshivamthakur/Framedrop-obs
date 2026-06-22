// SPDX-License-Identifier: GPL-2.0-or-later
//! Build script for `framdrop-obs-sys`.
//!
//! Generates raw Rust bindings from the libobs C headers and links against the
//! `obs` import library produced by an OBS source build.
//!
//! Required environment variables (set after building OBS from source):
//!   OBS_INCLUDE_DIR         -> directory containing `obs.h` (e.g. <obs-src>/libobs)
//!   OBS_CONFIG_INCLUDE_DIR  -> directory containing generated `obsconfig.h`
//!                              (e.g. <obs-build>/config)
//!   OBS_LIB_DIR             -> directory containing `obs.lib`
//!                              (e.g. <obs-build>/libobs/<config>)
//!
//! On Windows these come from the OBS CMake build tree. See ARCHITECTURE.md §6/§13.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-env-changed=OBS_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=OBS_CONFIG_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=OBS_LIB_DIR");

    let include_dir = env::var("OBS_INCLUDE_DIR").unwrap_or_else(|_| {
        panic!(
            "OBS_INCLUDE_DIR is not set. Build OBS from source first, then point this \
             at the directory containing obs.h (see ARCHITECTURE.md §13)."
        )
    });
    let config_include_dir = env::var("OBS_CONFIG_INCLUDE_DIR").unwrap_or_else(|_| {
        panic!("OBS_CONFIG_INCLUDE_DIR is not set. Point this at the dir containing obsconfig.h.")
    });
    let lib_dir = env::var("OBS_LIB_DIR").unwrap_or_else(|_| {
        panic!("OBS_LIB_DIR is not set. Point this at the directory containing obs.lib.")
    });

    // Link against the libobs import library.
    println!("cargo:rustc-link-search=native={lib_dir}");
    println!("cargo:rustc-link-lib=dylib=obs");

    let bindings = bindgen::Builder::default()
        .header("wrapper.h")
        .clang_arg(format!("-I{include_dir}"))
        .clang_arg(format!("-I{config_include_dir}"))
        // Keep the surface focused; expand as later milestones need more.
        .allowlist_function("obs_.*")
        .allowlist_function("gs_.*")
        // Stats dock (#35): per-process CPU/memory + free-disk helpers (util/platform.h)
        // and the video pipeline's frame/skip counters (media-io/video-io.h).
        .allowlist_function("os_cpu_usage_info_.*")
        .allowlist_function("os_get_proc_resident_size")
        .allowlist_function("os_get_free_disk_space")
        .allowlist_function("video_output_get_total_frames")
        .allowlist_function("video_output_get_skipped_frames")
        .allowlist_type("os_cpu_usage_info")
        .allowlist_function("bnum_allocs") // libobs memory-leak counter
        // Proc-handler + calldata: needed to invoke an output's "save" procedure
        // (replay buffer) — these live in callback/proc.h, not the obs_ prefix.
        .allowlist_function("proc_handler_.*")
        .allowlist_function("calldata_.*")
        .allowlist_type("calldata.*")
        .allowlist_type("proc_handler.*")
        .allowlist_type("obs_.*")
        .allowlist_type("gs_.*")
        .allowlist_var("OBS_.*")
        .allowlist_var("LIBOBS_.*")
        // Opaque types whose layout we never touch from Rust.
        .opaque_type("obs_source")
        .opaque_type("obs_scene")
        .opaque_type("obs_sceneitem")
        .opaque_type("obs_output")
        .opaque_type("obs_encoder")
        .derive_default(true)
        .layout_tests(false)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .expect("Unable to generate libobs bindings");

    let out_path = PathBuf::from(env::var("OUT_DIR").unwrap());
    bindings
        .write_to_file(out_path.join("bindings.rs"))
        .expect("Couldn't write bindings");
}
