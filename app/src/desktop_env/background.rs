//! Opt-in desktop lifecycle, independent of conversation state.
use crate::*;
#[derive(Default)]
pub struct Background {
    pub(crate) available: bool,
    hidden_size: Option<slint::LogicalSize>,
    tray: Option<desktop_env::tray::Tray>,
    events: Option<std::sync::mpsc::Receiver<desktop_env::tray::Event>>,
    autostart_value: bool,
}
impl Background {
    pub fn hide_to_tray(&mut self, ui: &AppWindow) {
        let window = ui.window();
        let size = window.size().to_logical(window.scale_factor());
        if ui.hide().is_ok() {
            self.hidden_size = Some(size);
            // Hiding a focused window may skip the native focus-loss event.
            ui.global::<ShellState>().set_window_active(false);
        }
    }

    pub fn show(&self, ui: &AppWindow) {
        self.activate(ui, None);
    }

    fn activate(&self, ui: &AppWindow, token: Option<String>) {
        use slint::winit_030::{WinitWindowAccessor, winit::window::UserAttentionType};
        // Slint recreates the Wayland window on show, before it knows the display scale.
        if !ui.window().is_visible()
            && let Some(size) = self.hidden_size
        {
            ui.window().set_size(size);
        }
        ui.window().set_minimized(false);
        if ui.show().is_err() {
            return;
        }
        ui.window().with_winit_window(|window| {
            use slint::winit_030::winit::platform::wayland::WindowExtWayland;
            if window.xdg_toplevel().is_none() {
                window.focus_window();
            } else if !window.has_focus()
                && token
                    .and_then(|token| super::activation::activate(window, token))
                    .is_none()
            {
                // Winit requests xdg activation itself when the host supplied no token.
                window.request_user_attention(Some(UserAttentionType::Informational));
            }
        });
    }

    pub fn set_unread(&self, unread: bool) {
        if let Some(tray) = &self.tray {
            tray.set_unread(unread);
        }
    }

    pub fn preferences(&mut self, ui: &AppWindow, prefs: &DesktopPrefs) {
        if prefs.background && self.tray.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            self.tray = Some(desktop_env::tray::Tray::start(move |e| {
                let _ = tx.send(e);
                crate::event_loop::wake();
            }));
            self.events = Some(rx);
        }
        if !prefs.background {
            self.tray = None;
            self.events = None;
            self.available = false;
        }
        self.status(ui);
        if prefs.autostart != self.autostart_value {
            let result = desktop_env::autostart::directory().and_then(|directory| {
                let executable = std::env::current_exe()
                    .map_err(|_| "Could not find the executable for autostart.".to_owned())?;
                desktop_env::autostart::set_enabled(&directory, &executable, prefs.autostart)
            });
            ui.global::<SettingsState>()
                .set_autostart_status(result.err().unwrap_or_default().into());
            self.autostart_value = prefs.autostart;
        }
    }
    fn status(&self, ui: &AppWindow) {
        ui.global::<SettingsState>().set_background_status(
            if self.events.is_some() && !self.available {
                "No tray available: closing the window will quit"
            } else {
                ""
            }
            .into(),
        );
    }
    pub fn drain(&mut self, ui: &AppWindow) {
        if let Some(events) = &self.events {
            for event in events.try_iter() {
                match event {
                    desktop_env::tray::Event::Available(v) => {
                        self.available = v;
                        self.status(ui);
                    }
                    desktop_env::tray::Event::Open(token) => self.activate(ui, token),
                    desktop_env::tray::Event::Mute => {
                        ui.global::<SettingsState>().set_notifications_paused(
                            !ui.global::<SettingsState>().get_notifications_paused(),
                        );
                        if let Some(tray) = &self.tray {
                            tray.set_muted(ui.global::<SettingsState>().get_notifications_paused());
                        }
                    }
                    desktop_env::tray::Event::Quit => {
                        let _ = slint::quit_event_loop();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tray_open_restores_the_last_hidden_size_only_when_hidden() {
        std::thread::spawn(|| {
            i_slint_backend_testing::init_no_event_loop();
            let ui = window::create_app_window().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let mut background = Background {
                available: true,
                events: Some(rx),
                ..Default::default()
            };
            ui.show().unwrap();
            for size in [
                slint::PhysicalSize::new(1250, 810),
                slint::PhysicalSize::new(900, 660),
            ] {
                ui.window().set_size(size);
                background.hide_to_tray(&ui);
                // Simulate losing the native window's dimensions during recreation.
                ui.window().set_size(slint::PhysicalSize::new(980, 720));
                tx.send(desktop_env::tray::Event::Open(None)).unwrap();
                background.drain(&ui);
                assert!(ui.window().is_visible());
                assert_eq!(ui.window().size(), size);
            }
            let resized = slint::PhysicalSize::new(1100, 740);
            ui.window().set_size(resized);
            ui.window().set_minimized(true);
            tx.send(desktop_env::tray::Event::Open(None)).unwrap();
            background.drain(&ui);
            assert!(!ui.window().is_minimized());
            assert_eq!(ui.window().size(), resized);
            ui.hide().unwrap();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn closing_to_tray_clears_active_state_without_focus_event() {
        std::thread::spawn(|| {
            i_slint_backend_testing::init_no_event_loop();
            let (ui, runtime, _worker) =
                crate::tests::test_window(sen::backend::FakeBackend::canned(), |d, _, ui| {
                    d.background.available = true;
                    ui.global::<SettingsState>().set_background_mode(true);
                });
            window::install_events(&ui, runtime, false);
            ui.show().unwrap();
            ui.global::<ShellState>().set_window_active(true);
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::CloseRequested);
            assert!(!ui.window().is_visible());
            assert!(!ui.global::<ShellState>().get_window_active());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn background_notice_tracks_tray_host_events() {
        std::thread::spawn(|| {
            i_slint_backend_testing::init_no_event_loop();
            let (ui, _, _worker) =
                crate::tests::test_window(sen::backend::FakeBackend::canned(), |_, _, _| {});
            let (tx, rx) = std::sync::mpsc::channel();
            let mut background = Background {
                events: Some(rx),
                ..Default::default()
            };
            for available in [false, true, false] {
                tx.send(desktop_env::tray::Event::Available(available))
                    .unwrap();
                background.drain(&ui);
                assert_eq!(background.available, available);
                assert_eq!(
                    ui.global::<SettingsState>()
                        .get_background_status()
                        .as_str(),
                    if available {
                        ""
                    } else {
                        "No tray available: closing the window will quit"
                    }
                );
            }
            background.preferences(&ui, &DesktopPrefs::default());
            assert!(
                ui.global::<SettingsState>()
                    .get_background_status()
                    .is_empty()
            );
        })
        .join()
        .unwrap();
    }
}
