//! Build script.
//!
//! Embeds the Windows application icon into the executable. `iced`'s
//! `window::Settings::icon` only sets the *runtime* window icon; the icon shown
//! by Explorer, the taskbar's pinned entry, Alt-Tab and the shortcut/installer
//! comes from a Win32 `RT_GROUP_ICON` resource compiled into the binary. With
//! no resource, `nyawit.exe` shipped with the generic default icon.
//!
//! This is a no-op on every other platform.

fn main() {
    println!("cargo:rerun-if-changed=public/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    {
        let icon = std::path::Path::new("public/icon.ico");
        if !icon.exists() {
            println!("cargo:warning=public/icon.ico missing; the executable will have no icon");
            return;
        }
        if let Err(err) = embed_windows_resource(icon) {
            // A missing resource compiler must not fail the build; the binary is
            // still perfectly usable, just without an embedded icon.
            println!("cargo:warning=failed to embed Windows icon: {err}");
        }
    }
}

#[cfg(windows)]
fn configured_resource(icon_path: &str) -> winresource::WindowsResource {
    let mut res = winresource::WindowsResource::new();
    res.set_icon(icon_path);
    res.set("ProductName", "Nyawit API");
    res.set(
        "FileDescription",
        "Nyawit API — native API testing tool (fork of Rustman)",
    );
    res.set("CompanyName", "Nyawit Dev");
    res.set(
        "LegalCopyright",
        "GPL-3.0-or-later (Nyawit Dev contributions) and MIT (Rustman by Animesh Chaudhri)",
    );
    res
}

#[cfg(windows)]
fn embed_windows_resource(icon: &std::path::Path) -> std::io::Result<()> {
    let is_gnu = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    let has_spaces =
        std::env::var("CARGO_MANIFEST_DIR").is_ok_and(|d| d.contains(char::is_whitespace));

    // `winresource` passes `-I{CARGO_MANIFEST_DIR}` unquoted to `windres`, which
    // breaks on GNU toolchains when the workspace path contains spaces.
    if is_gnu && has_spaces {
        return compile_gnu_without_spaced_include(icon);
    }
    configured_resource("public/icon.ico").compile()
}

#[cfg(windows)]
fn compile_gnu_without_spaced_include(icon: &std::path::Path) -> std::io::Result<()> {
    let out_dir = std::path::PathBuf::from(
        std::env::var_os("OUT_DIR")
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "OUT_DIR not set"))?,
    );
    std::fs::copy(icon, out_dir.join("icon.ico"))?;
    let rc_path = out_dir.join("resource.rc");
    configured_resource("icon.ico").write_resource_file(&rc_path)?;

    let target = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => Some("pe-x86-64"),
        Ok("x86") => Some("pe-i386"),
        _ => None,
    };
    let mut windres = std::process::Command::new("windres");
    windres.current_dir(&out_dir);
    if let Some(bfd) = target {
        windres.args(["--target", bfd]);
    }
    let status = windres.args(["resource.rc", "resource.o"]).status()?;
    if !status.success() {
        return Err(std::io::Error::other(
            "windres failed to compile resource.rc",
        ));
    }

    let ar = std::env::var("AR").unwrap_or_else(|_| "ar".to_owned());
    let status = std::process::Command::new(ar)
        .current_dir(&out_dir)
        .args(["rsc", "libresource.a", "resource.o"])
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other("ar failed to archive libresource.a"));
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static:+whole-archive=resource");
    Ok(())
}
