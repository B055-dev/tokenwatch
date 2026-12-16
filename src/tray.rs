//! Optional system-tray icon (Windows and macOS).
//!
//! Left-click opens the window; the menu has Open, Overlay and Quit. Events
//! arrive on tray-icon's own callbacks, which may fire while the main window
//! is hidden, so they're queued and the UI is woken with a repaint request.

use std::sync::{Arc, Mutex};

#[cfg_attr(target_os = "linux", allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Show,
    ToggleOverlay,
    Quit,
}

pub type Queue = Arc<Mutex<Vec<Action>>>;

pub fn supported() -> bool {
    cfg!(not(target_os = "linux"))
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::{Action, Queue};
    use eframe::egui;
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Tray {
        _icon: TrayIcon,
        overlay: CheckMenuItem,
    }

    impl Tray {
        pub fn new(ctx: &egui::Context, queue: Queue, overlay_on: bool) -> Result<Self, String> {
            let open = MenuItem::new("Open tokenwatch", true, None);
            let overlay = CheckMenuItem::new("Overlay", true, overlay_on, None);
            let quit = MenuItem::new("Quit", true, None);
            let menu = Menu::new();
            menu.append_items(&[&open, &overlay, &PredefinedMenuItem::separator(), &quit])
                .map_err(|e| e.to_string())?;

            let icon_data = crate::theme::icon();
            let icon =
                tray_icon::Icon::from_rgba(icon_data.rgba, icon_data.width, icon_data.height)
                    .map_err(|e| e.to_string())?;
            let tray = TrayIconBuilder::new()
                .with_tooltip("tokenwatch")
                .with_icon(icon)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()
                .map_err(|e| e.to_string())?;

            let (open_id, overlay_id, quit_id) =
                (open.id().clone(), overlay.id().clone(), quit.id().clone());
            {
                let queue = queue.clone();
                let ctx = ctx.clone();
                MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
                    let action = if e.id == open_id {
                        Action::Show
                    } else if e.id == overlay_id {
                        Action::ToggleOverlay
                    } else if e.id == quit_id {
                        Action::Quit
                    } else {
                        return;
                    };
                    queue.lock().unwrap().push(action);
                    ctx.request_repaint();
                })));
            }
            {
                let ctx = ctx.clone();
                TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = e
                    {
                        queue.lock().unwrap().push(Action::Show);
                        ctx.request_repaint();
                    }
                }));
            }
            Ok(Tray {
                _icon: tray,
                overlay,
            })
        }

        pub fn set_usage(&self, label: &str) {
            let text = format!("tokenwatch  {label}");
            let _ = self._icon.set_tooltip(Some(text));
            #[cfg(target_os = "macos")]
            self._icon.set_title(Some(label));
        }
        pub fn set_overlay_checked(&self, on: bool) {
            self.overlay.set_checked(on);
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            MenuEvent::set_event_handler(None);
            TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Queue;
    use eframe::egui;

    pub struct Tray;

    impl Tray {
        pub fn new(_: &egui::Context, _: Queue, _: bool) -> Result<Self, String> {
            Err("the tray isn't supported on Linux yet".into())
        }
        pub fn set_usage(&self, _: &str) {}
        pub fn set_overlay_checked(&self, _: bool) {}
    }
}

pub use imp::Tray;

/// Convenience for creating the shared queue.
pub fn queue() -> Queue {
    Arc::new(Mutex::new(Vec::new()))
}
