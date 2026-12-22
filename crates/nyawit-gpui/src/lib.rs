//! Nyawit API — frontend GPUI (migrasi bertahap dari iced).
//!
//! Binary paralel selama migrasi: aplikasi iced tetap rilis utama sampai
//! cutover (F7 di `docs/GPUI-MIGRATION.md`). Mesin yang sama persis dipakai
//! lewat `crates/nyawit-*`; yang diganti hanya lapisan UI-nya.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
#![allow(unreachable_pub)]
// Fungsi render per panel memang panjang by construction (sama seperti
// view iced); dipecah per panel mengikuti struktur module, bukan per fungsi.
#![allow(clippy::too_many_lines)]

mod app;
// Token penuh 9 tema di-port di muka; sebagian baru dipakai fase F2+.
#[allow(dead_code)]
mod theme;

use std::borrow::Cow;

use gpui::{
    App, AppContext, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions, point, px,
    size,
};

pub fn print_help() {
    println!(
        "Nyawit API {} — klien API native (GPUI, migrasi bertahap)",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    println!("Penggunaan: nyawit-gpui [--help|--version]");
    println!("Tanpa argumen membuka jendela aplikasi.");
    println!("NYAWIT_THEME_IDX=<0..8>  memilih tema awal (0=Violet, 8=Hutan Malam).");
}

/// Buka jendela GPUI dan jalankan event loop-nya sampai ditutup.
pub fn run() {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        match arg.as_str() {
            // Dipakai binary gabungan `nyawit --gpui` untuk memilih UI ini.
            "--gpui" => {}
            "-h" | "--help" => {
                print_help();
                return;
            }
            "-V" | "--version" => {
                println!("nyawit-gpui {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            other => {
                eprintln!("Argumen tidak dikenal: {other} (coba --help)");
                std::process::exit(2);
            }
        }
    }

    gpui_platform::application().run(|cx: &mut App| {
        // Font yang sama dengan aplikasi iced, dibundel dari assets/fonts.
        if let Err(e) = cx.text_system().add_fonts(vec![
            Cow::Borrowed(include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf") as &[u8]),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/NotoSans-Medium.ttf") as &[u8]),
            Cow::Borrowed(
                include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf") as &[u8],
            ),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/lucide.ttf") as &[u8]),
        ]) {
            eprintln!("Gagal mendaftarkan font bundel: {e:?}");
        }

        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(800.0)));
        let bounds = Bounds::centered(None, bounds.size, cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(900.0), px(560.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("Nyawit API")),
                    ..Default::default()
                }),
                app_id: Some("io.github.nyawit-dev.nyawit".to_string()),
                ..Default::default()
            },
            |_window, cx| cx.new(app::ShellView::new),
        )
        .detach();
        cx.activate(true);
    });
}
