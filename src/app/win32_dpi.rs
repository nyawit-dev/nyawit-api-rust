//! Native Win32 `WM_DPICHANGED` handling, matching Microsoft's Per-Monitor V2
//! guidance and Zed's `gpui_windows` approach.
//!
//! `iced` 0.14 already multiplies `window.scale_factor() * program.scale_factor`,
//! so the app follows each monitor's native DPI automatically. However,
//! `winit` 0.30.13 ignores the suggested `RECT` that Windows supplies in
//! `WM_DPICHANGED`'s `lParam` and substitutes its own `conservative_rect` +
//! cursor-bias + pixel-by-pixel `MonitorFromRect` nudge loop. On mixed-DPI
//! setups (e.g. 125% ↔ 100%) with an undecorated window (`WM_NCCALCSIZE`
//! adjusting top/bottom by 1 px), that calculation fights Windows' anchor rect
//! and can cause resize jitter, gradual shrinking, or DPI ping-pong stalls.
//!
//! This module installs a lightweight `SetWindowSubclass` hook on the main
//! window's `HWND` that:
//! 1. Records Windows' exact suggested `RECT` when `WM_DPICHANGED` arrives
//!    (skipping maximized, minimized, or nested re-entrant calls),
//! 2. Lets `winit` run its normal `WM_DPICHANGED` path so `winit`'s internal
//!    `scale_factor` and `iced`'s `ScaleFactorChanged` stay fully in sync,
//! 3. Intercepts the synchronous `WM_WINDOWPOSCHANGING` triggered by `winit`'s
//!    `SetWindowPos` and applies Windows' exact suggested `RECT`,
//! 4. Removes the subclass cleanly on `WM_NCDESTROY`.

/// Pure geometry helper: computed window origin and dimensions from a Win32
/// rect tuple `(left, top, right, bottom)`. Returns `None` for empty/inverted
/// rects so `SetWindowPos` never receives invalid dimensions.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn suggested_bounds(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> Option<(i32, i32, i32, i32)> {
    let width = right.checked_sub(left)?;
    let height = bottom.checked_sub(top)?;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some((left, top, width, height))
}

#[cfg(target_os = "windows")]
mod imp {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicIsize, Ordering};

    use iced::Task;
    use iced::window::{self, raw_window_handle::RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsZoomed, SWP_NOMOVE, SWP_NOSIZE, WINDOWPOS, WM_DPICHANGED, WM_NCDESTROY,
        WM_WINDOWPOSCHANGING,
    };

    use super::suggested_bounds;
    use crate::message::Message;

    const SUBCLASS_ID: usize = 0x4E59_4450; // "NYDP"

    /// Currently subclassed `HWND`, or `0` if none is active.
    static INSTALLED_HWND: AtomicIsize = AtomicIsize::new(0);

    thread_local! {
        /// Windows' suggested `RECT` for the active `WM_DPICHANGED` call.
        static PENDING_DPI_RECT: Cell<Option<(i32, i32, i32, i32)>> = const { Cell::new(None) };
        /// Re-entrancy depth guard against nested `WM_DPICHANGED` messages.
        static DPI_DEPTH: Cell<u32> = const { Cell::new(0) };
    }

    /// Ensures thread-local DPI state is always restored, even on unwind.
    struct DpiGuard {
        prev_rect: Option<(i32, i32, i32, i32)>,
        prev_depth: u32,
    }

    impl DpiGuard {
        fn enter(next_rect: Option<(i32, i32, i32, i32)>) -> Self {
            let prev_rect = PENDING_DPI_RECT.with(|cell| cell.replace(next_rect));
            let prev_depth = DPI_DEPTH.with(|cell| {
                let d = cell.get();
                cell.set(d.saturating_add(1));
                d
            });
            Self {
                prev_rect,
                prev_depth,
            }
        }
    }

    impl Drop for DpiGuard {
        fn drop(&mut self) {
            PENDING_DPI_RECT.with(|cell| cell.set(self.prev_rect));
            DPI_DEPTH.with(|cell| cell.set(self.prev_depth));
        }
    }

    pub(crate) fn is_installed() -> bool {
        INSTALLED_HWND.load(Ordering::Relaxed) != 0
    }

    pub(crate) fn install_task() -> Task<Message> {
        if is_installed() {
            return Task::none();
        }
        window::latest().and_then(install_for)
    }

    #[allow(unsafe_code)]
    fn install_for(id: window::Id) -> Task<Message> {
        window::run(id, |win| {
            let Ok(handle) = win.window_handle() else {
                return;
            };
            let RawWindowHandle::Win32(win32) = handle.as_raw() else {
                return;
            };
            let hwnd = win32.hwnd.get() as HWND;
            let raw = hwnd as isize;
            if INSTALLED_HWND.load(Ordering::Acquire) == raw {
                return;
            }
            // SAFETY: `window::run` executes synchronously on the GUI thread
            // that owns `hwnd`, and `subclass_proc` has `'static` lifetime.
            let ok = unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) };
            if ok != 0 {
                INSTALLED_HWND.store(raw, Ordering::Release);
                log::debug!("win32_dpi: installed WM_DPICHANGED subclass on hwnd={raw:#x}");
            } else {
                log::warn!("win32_dpi: SetWindowSubclass failed on hwnd={raw:#x}");
            }
        })
        .discard()
    }

    #[allow(unsafe_code)]
    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uid: usize,
        _ref_data: usize,
    ) -> LRESULT {
        match msg {
            WM_DPICHANGED => {
                let depth = DPI_DEPTH.with(Cell::get);
                // SAFETY: `hwnd` is a valid top-level window owned by this thread.
                let skip = lparam == 0
                    || depth > 0
                    || unsafe { IsZoomed(hwnd) } != 0
                    || unsafe { IsIconic(hwnd) } != 0;
                if skip {
                    // SAFETY: Forwarding unchanged message to the next subclass / winit.
                    return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                }

                // SAFETY: For `WM_DPICHANGED`, Windows guarantees `lparam` points
                // to a valid `RECT` for the duration of this call.
                let rect = unsafe { *(lparam as *const RECT) };
                let bounds = suggested_bounds(rect.left, rect.top, rect.right, rect.bottom);
                let _guard = DpiGuard::enter(bounds);
                if let Some((x, y, w, h)) = bounds {
                    let dpi = (wparam as u32) & 0xFFFF;
                    log::debug!("win32_dpi: WM_DPICHANGED dpi={dpi} suggested=({x}, {y}, {w}x{h})");
                }
                // Let winit update its internal scale factor and queue
                // `ScaleFactorChanged`; its synchronous `SetWindowPos` triggers
                // `WM_WINDOWPOSCHANGING` below where we apply `suggested`.
                // SAFETY: Forwarding message to winit's window procedure.
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_WINDOWPOSCHANGING => {
                if lparam != 0
                    && let Some((x, y, w, h)) = PENDING_DPI_RECT.with(Cell::get)
                {
                    // SAFETY: For `WM_WINDOWPOSCHANGING`, Windows guarantees
                    // `lparam` points to a mutable `WINDOWPOS` struct.
                    let pos = unsafe { &mut *(lparam as *mut WINDOWPOS) };
                    if (pos.flags & (SWP_NOMOVE | SWP_NOSIZE)) == 0 {
                        pos.x = x;
                        pos.y = y;
                        pos.cx = w;
                        pos.cy = h;
                    }
                }
                // SAFETY: Forwarding (with updated bounds) to the next subclass / winit.
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_NCDESTROY => {
                INSTALLED_HWND.store(0, Ordering::Release);
                // SAFETY: Removing our own subclass while `hwnd` is being destroyed.
                unsafe {
                    RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
                    DefSubclassProc(hwnd, msg, wparam, lparam)
                }
            }
            // SAFETY: All other messages are forwarded untouched.
            _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use iced::Task;

    use crate::message::Message;

    pub(crate) fn is_installed() -> bool {
        true
    }

    pub(crate) fn install_task() -> Task<Message> {
        Task::none()
    }
}

pub(crate) use imp::{install_task, is_installed};

#[cfg(test)]
mod tests {
    use super::suggested_bounds;

    #[test]
    fn valid_rect_converts_to_origin_and_size() {
        assert_eq!(
            suggested_bounds(-1280, 40, 0, 840),
            Some((-1280, 40, 1280, 800))
        );
        assert_eq!(
            suggested_bounds(100, 50, 1700, 1050),
            Some((100, 50, 1600, 1000))
        );
    }

    #[test]
    fn empty_or_inverted_rect_is_rejected() {
        assert_eq!(suggested_bounds(10, 10, 10, 500), None);
        assert_eq!(suggested_bounds(10, 10, 500, 10), None);
        assert_eq!(suggested_bounds(200, 100, 100, 300), None);
        assert_eq!(suggested_bounds(100, 400, 300, 200), None);
    }

    #[test]
    fn overflowing_rect_is_rejected() {
        assert_eq!(suggested_bounds(i32::MIN, 0, 10, 100), None);
    }
}
