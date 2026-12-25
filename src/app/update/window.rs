//! The custom title row: moving, resizing, maximizing and closing the
//! window, and switching to the system title bar.

use iced::{Task, window};

use crate::app::AppState;
use crate::message::{AppMsg, Message, WindowMsg};

pub(super) fn handle(state: &mut AppState, msg: WindowMsg) -> Task<Message> {
    match msg {
        WindowMsg::Drag => window::latest().and_then(window::drag),
        WindowMsg::DragResize(direction) => {
            window::latest().and_then(move |id| window::drag_resize(id, direction))
        }
        WindowMsg::ToggleMaximize => window::latest().and_then(window::toggle_maximize),
        WindowMsg::Minimize => window::latest().and_then(|id| window::minimize(id, true)),
        WindowMsg::Close => window::latest()
            .and_then(|id| Task::done(Message::App(AppMsg::WindowCloseRequested(id)))),
        WindowMsg::Resized(size) => {
            // Dragging the window between monitors with different DPI
            // makes Windows rescale it mid-drag: the physical size
            // flip-flops while the logical size stays the same, and
            // every flip arrives here as a resize. Reacting to each
            // one — storing the size, re-querying maximized, scrolling
            // the tab strip — relayouts and redraws the whole window
            // on every flip, which feeds the shaking the user sees.
            // A resize that does not change the logical size changes
            // nothing on screen, so it is dropped entirely.
            if !logical_size_changed(state.chrome.window, size) {
                return Task::none();
            }
            state.chrome.window = Some(size);
            let maximized = window::latest()
                .and_then(window::is_maximized)
                .map(|maximized| Message::Window(WindowMsg::MaximizedChanged(maximized)));
            let dpi_hook = if crate::app::win32_dpi::is_installed() {
                Task::none()
            } else {
                crate::app::win32_dpi::install_task()
            };
            Task::batch([
                dpi_hook,
                maximized,
                crate::ui::layout::reveal_active_tab(state),
            ])
        }
        WindowMsg::MaximizedChanged(maximized) => {
            state.chrome.maximized = maximized;
            Task::none()
        }
        WindowMsg::SystemTitleBarToggled => {
            // No immediate persist: like every other setting, the toggle
            // only marks the session dirty for the next save/autosave.
            state.window_prefs.system_title_bar = !state.window_prefs.system_title_bar;
            decorations_toggle()
        }
    }
}

/// Whether a resize actually changed the window's logical size, beyond
/// sub-pixel rounding. The first resize always counts.
fn logical_size_changed(previous: Option<iced::Size>, size: iced::Size) -> bool {
    previous.is_none_or(|previous| {
        (previous.width - size.width).abs() > 0.5 || (previous.height - size.height).abs() > 0.5
    })
}

/// Flip the window's native decorations (iced only exposes a toggle).
pub(crate) fn decorations_toggle() -> Task<Message> {
    window::latest().and_then(window::toggle_decorations)
}

#[cfg(test)]
mod tests {
    use super::logical_size_changed;
    use iced::Size;

    #[test]
    fn first_resize_counts() {
        assert!(logical_size_changed(None, Size::new(1280.0, 800.0)));
    }

    #[test]
    fn dpi_flip_flop_with_same_logical_size_is_dropped() {
        // Crossing to a monitor with a different DPI rescales the
        // physical window while the logical size stays put; those
        // resizes must not relayout or redraw anything.
        let size = Size::new(1280.0, 800.0);
        assert!(!logical_size_changed(Some(size), size));
        assert!(!logical_size_changed(Some(size), Size::new(1280.4, 799.6)));
    }

    #[test]
    fn real_resize_counts() {
        let size = Size::new(1280.0, 800.0);
        assert!(logical_size_changed(Some(size), Size::new(1024.0, 800.0)));
        assert!(logical_size_changed(Some(size), Size::new(1280.0, 600.0)));
    }
}
