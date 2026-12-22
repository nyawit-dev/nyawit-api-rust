//! Nyawit API binary crate.
//!
//! Translations (`locales/en.yml`, `locales/id.yml`) are compiled in by
//! rust-i18n. Coverage is deliberately partial: only the surfaces that
//! call `rust_i18n::t!` are localized (Settings navigation + General page,
//! the main sidebar panel titles, and the Send button). Everything else
//! still shows the hardcoded English strings in `src/ui/**`.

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

rust_i18n::i18n!("locales", fallback = "en");

mod app;
mod consts;
mod domain;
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Satu binary, dua UI selama migrasi bertahap: `--gpui` membuka
    // jendela GPUI saja (dipakai proses anak di bawah, dan untuk
    // menjalankan GPUI sendiri), tanpa argumen membuka iced dan —
    // di build dev, atau dengan NYAWIT_GPUI=1 — jendela GPUI
    // bersamaan. `--iced-only` / NYAWIT_NO_GPUI=1 mematikan GPUI.
    #[cfg(feature = "gpui-shell")]
    if args.iter().any(|a| a == "--gpui") {
        nyawit_gpui::run();
        return Ok(());
    }
    // English until `restore_settings` applies a saved locale at boot.
    rust_i18n::set_locale("en");
    prefer_integrated_gpu_on_linux();
    logger::init(&app::data_dir());
    let mut gpui_child = spawn_gpui_shell(&args);
    let result = app::run();
    if let Some(child) = gpui_child.as_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

/// Jalankan shell GPUI sebagai proses anak binary ini sendiri, supaya
/// `cargo run` membuka kedua UI bersamaan dalam satu build/run.
/// Renderer dan event loop iced/GPUI berbeda, jadi keduanya tidak bisa
/// satu jendela/proses — proses anak adalah penyatuan yang aman.
/// Build rilis tidak membukanya sendiri kecuali `NYAWIT_GPUI=1`, agar
/// pengguna rilis tidak kaget jendela kedua.
fn spawn_gpui_shell(args: &[String]) -> Option<std::process::Child> {
    #[cfg(not(feature = "gpui-shell"))]
    {
        let _ = args;
        None
    }
    #[cfg(feature = "gpui-shell")]
    {
        let opted_out =
            args.iter().any(|a| a == "--iced-only") || std::env::var_os("NYAWIT_NO_GPUI").is_some();
        let opted_in = std::env::var("NYAWIT_GPUI").is_ok_and(|v| v == "1");
        if opted_out || !(cfg!(debug_assertions) || opted_in) {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        match std::process::Command::new(exe).arg("--gpui").spawn() {
            Ok(child) => Some(child),
            Err(e) => {
                eprintln!("Shell GPUI tidak bisa dijalankan: {e}");
                None
            }
        }
    }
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
