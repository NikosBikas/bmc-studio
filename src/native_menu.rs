//! The macOS menu bar at the top of the screen, built from the same table
//! as the in-window menus (`MENUS` in main.rs). A Mac app keeps its menus
//! there, not inside the window. Choosing an item sends its id to the app,
//! which runs it with `App::run_action`.

use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;

use crate::i18n::t;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};

pub struct NativeMenu {
    /// Kept alive for as long as the app runs.
    _menu: Menu,
    join: Submenu,
    join_names: Vec<String>,
    rx: Receiver<String>,
}

fn code_for(c: char) -> Option<Code> {
    Some(match c.to_ascii_uppercase() {
        'G' => Code::KeyG,
        'N' => Code::KeyN,
        'R' => Code::KeyR,
        'S' => Code::KeyS,
        _ => return None,
    })
}

/// Where menu choices go: the newest menu's channel and the window to wake.
static SINK: Mutex<Option<(std::sync::mpsc::Sender<String>, eframe::egui::Context)>> = Mutex::new(None);

impl NativeMenu {
    pub fn install(
        ctx: &eframe::egui::Context,
        menus: &[(&'static str, &[(&'static str, &'static str, Option<char>)])],
        version: &str,
        author: &str,
        maker: &str,
    ) -> Option<Self> {
        let menu = Menu::new();
        let app = Submenu::new("BMC Studio", true);
        let about = PredefinedMenuItem::about(
            Some(t("About BMC Studio")),
            Some(AboutMetadata {
                name: Some("BMC Studio".into()),
                // Shown as "Version 0.1.0 (abc1234)": the bracket is the git
                // commit it was built from, left out (empty) when unknown.
                version: Some(version.into()),
                short_version: Some(option_env!("BMC_STUDIO_COMMIT").unwrap_or("").into()),
                // One centred block in the panel's own small grey type (the
                // credits field would be drawn unstyled, left-aligned).
                copyright: Some(format!(
                    "{}\n{maker}\n\n© 2026 {author} · {}\n{}",
                    crate::tr!("Made by {author}", author = author),
                    t("MIT License"),
                    t("Not affiliated with Super Micro Computer, Inc."),
                )),
                ..Default::default()
            }),
        );
        app.append_items(&[
            &about,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("settings", t("Settings…"), true, Some(Accelerator::new(Modifiers::SUPER, Code::Comma))),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::services(Some(t("Services"))),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(Some(t("Hide BMC Studio"))),
            &PredefinedMenuItem::hide_others(Some(t("Hide Others"))),
            &PredefinedMenuItem::show_all(Some(t("Show All"))),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::quit(Some(t("Quit BMC Studio"))),
        ])
        .ok()?;
        menu.append(&app).ok()?;

        let join = Submenu::new(t("Join Group"), true);
        for (title, items) in menus {
            if *title == "Help" {
                continue; // after Window, as on every Mac app
            }
            let sub = Submenu::new(t(title), true);
            for &(id, label, key) in items.iter() {
                match id {
                    "-" => sub.append(&PredefinedMenuItem::separator()).ok()?,
                    "join" => sub.append(&join).ok()?,
                    "settings" => {} // lives in the app menu on a Mac
                    _ => {
                        let acc = key.and_then(code_for).map(|c| Accelerator::new(Modifiers::SUPER, c));
                        sub.append(&MenuItem::with_id(id, crate::menu_label(id, label), true, acc)).ok()?;
                    }
                }
            }
            menu.append(&sub).ok()?;
        }
        let window = Submenu::new(t("Window"), true);
        window
            .append_items(&[
                &PredefinedMenuItem::minimize(Some(t("Minimize"))),
                &PredefinedMenuItem::maximize(Some(t("Zoom"))),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::fullscreen(Some(t("Enter Full Screen"))),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::close_window(Some(t("Close Window"))),
            ])
            .ok()?;
        menu.append(&window).ok()?;
        if let Some((_, items)) = menus.iter().find(|(t, _)| *t == "Help") {
            let help = Submenu::new(t("Help"), true);
            for &(id, label, _) in items.iter() {
                // About lives in the app menu on a Mac, and so does its separator.
                if id != "about" && id != "-" {
                    help.append(&MenuItem::with_id(id, t(label), true, None)).ok()?;
                }
            }
            menu.append(&help).ok()?;
            window.set_as_windows_menu_for_nsapp();
            help.set_as_help_menu_for_nsapp();
        }
        menu.init_for_nsapp();

        // Menu choices arrive on the AppKit thread; pass them on and wake
        // the window so they run at once.
        // muda keeps only the first handler it is given, so the handler is
        // set once and reads the current menu's channel from SINK; a menu
        // rebuilt later (a language change) just replaces the channel.
        let (tx, rx) = channel::<String>();
        *SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some((tx, ctx.clone()));
        static HANDLER: std::sync::Once = std::sync::Once::new();
        HANDLER.call_once(|| {
            MenuEvent::set_event_handler(Some(|e: MenuEvent| {
                if let Ok(slot) = SINK.lock() {
                    if let Some((tx, ctx)) = slot.as_ref() {
                        let _ = tx.send(e.id().0.clone());
                        ctx.request_repaint();
                    }
                }
            }));
        });
        Some(Self { _menu: menu, join, join_names: Vec::new(), rx })
    }

    /// Menu ids chosen since the last frame.
    pub fn take(&self) -> Vec<String> {
        self.rx.try_iter().collect()
    }

    /// Keeps Edit ▸ Join Group in step with the groups that exist.
    pub fn sync_groups(&mut self, names: &[(usize, String)]) {
        let now: Vec<String> = names.iter().map(|(i, n)| format!("{i}:{n}")).collect();
        if now == self.join_names {
            return;
        }
        for item in self.join.items() {
            if let muda::MenuItemKind::MenuItem(i) = item {
                let _ = self.join.remove(&i);
            }
        }
        if names.is_empty() {
            let _ = self.join.append(&MenuItem::new("No groups yet", false, None));
        }
        for (i, name) in names {
            let _ = self.join.append(&MenuItem::with_id(format!("join-{i}"), name, true, None));
        }
        self.join_names = now;
    }
}
