//! Nyawit API binary crate.
//!
//! Translations (`locales/en.yml`, `locales/id.yml`) are compiled in by
//! `crate::i18n`. Coverage is deliberately partial: only the surfaces
//! that call `t!` are localized. Everything else still shows the
//! hardcoded English strings in `src/ui/**`.
//! Semantic keys cover the main surfaces; literal English messages
//! (see `i18n::tr`) cover menu/tab/field labels whose helpers take
//! plain `&str`s. Protocol names, file formats, header names and
//! other technical identifiers stay untranslated by design.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
// The binary's modules are private by construction, so `pub` items are
// unreachable from outside the crate by design; the workspace-wide
// `unreachable_pub` warn would flag hundreds of internal items.
#![allow(unreachable_pub)]
// Structural exceptions, adopted with the workspace lints (see Cargo.toml):
// the update loop is one match per message family and several view/test
// functions exceed 100 lines by construction; iced handler signatures pass
// messages by value; scroll/bench cast sites are bounded by the values
// they cast. Splitting those properly is tracked work, not lint noise.
#![allow(clippy::too_many_lines)]
#![allow(clippy::needless_pass_by_value)]
#![allow(clippy::cast_possible_wrap)]
#![allow(clippy::cast_sign_loss)]
#![allow(clippy::cast_possible_truncation)]

// mimalloc as the global allocator, measured against the system
// allocator and jemalloc on allocation-heavy work shaped like this
// app's (YAML/JSON parse-serialize of collection files, string/map churn
// across threads): median 31.2 s vs 37.1 s system and 27.9 s jemalloc
// over five interleaved runs on the build VM (peak RSS in that churn
// bench: 78 MB mimalloc vs 33 MB system and 44 MB jemalloc — mimalloc
// keeps arenas for reuse). jemalloc was faster on Linux but
// tikv-jemallocator does not support Windows (a release platform here,
// x64 and arm64) and adds ~3x the binary size, so mimalloc is the one
// allocator on every platform.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod app;
mod consts;
mod domain;
mod i18n;
mod jobs;
mod logger;
mod message;
mod services;
mod state;
mod ui;

#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod test_support;

fn main() -> iced::Result {
    // First, so even a startup panic leaves a local record
    // (version + location + masked message, no request data);
    // `panic = "abort"` in release means this hook is the only
    // crash trace there is.
    nyawit_store::install_panic_hook(&app::data_dir());
    // English until `restore_settings` applies a saved locale at boot.
    crate::i18n::set_locale("en");
    prefer_integrated_gpu_on_linux();
    logger::init(&app::data_dir());
    app::run()
}

/// Default to the integrated GPU on Linux unless the user says otherwise.
///
/// `iced_wgpu` asks wgpu for `PowerPreference::HighPerformance` unless
/// `WGPU_POWER_PREF` is set (see `iced_wgpu`'s `window::compositor`, which calls
/// `PowerPreference::from_env().unwrap_or(HighPerformance)`). On a hybrid laptop
/// that selects the *discrete* GPU, and on the common Linux setup where that
/// card is driven by the open-source `nouveau` driver, presenting to a Wayland
/// surface intermittently kills the Vulkan device:
///
/// ```text
/// Error in Surface::present: Validation Error
///   Parent device is lost
/// ```
///
/// wgpu panics on that, and the panic then re-enters wgpu's own `Drop`
/// (`SurfaceAcquireSemaphores ... still in use`), which aborts the process — so
/// it is not something the app can catch and recover from. Reproduced on an
/// Intel Iris Xe + RTX 3060 (nouveau) machine at roughly one launch in three;
/// forcing the integrated GPU ran indefinitely without a single failure.
///
/// A UI-heavy API client is nowhere near GPU-bound, so the integrated GPU is
/// also simply the better default here: less power, no discrete-GPU wake-up,
/// and on hybrid laptops it owns the display outputs anyway, avoiding a
/// cross-GPU present path entirely.
///
/// This only sets a *default*: an explicit `WGPU_POWER_PREF` (or
/// `WGPU_ADAPTER_NAME`) from the environment is respected untouched, so anyone
/// who wants the discrete GPU can still ask for it with
/// `WGPU_POWER_PREF=high cargo run`.
#[allow(unsafe_code)] // single set_var at process start, see SAFETY note inside
fn prefer_integrated_gpu_on_linux() {
    #[cfg(target_os = "linux")]
    {
        // Never override a deliberate choice.
        let already_chosen = std::env::var_os("WGPU_POWER_PREF").is_some()
            || std::env::var_os("WGPU_ADAPTER_NAME").is_some();

        if !already_chosen {
            // SAFETY: called from the very start of `main`, before any threads
            // exist and before wgpu reads this variable, so there is no
            // concurrent access to the environment.
            unsafe {
                std::env::set_var("WGPU_POWER_PREF", "low");
            }
        }
    }
}
