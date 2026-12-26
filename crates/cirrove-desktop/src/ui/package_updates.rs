use super::{Backend, Window};
use crate::daily_updates;
use crate::i18n::{fill, gettext};
use adw::prelude::*;
use cirrove_service::package_update::{self, Update};
use gtk::{gio, glib};
use std::{path::Path, rc::Rc};

impl Window {
    pub(super) fn add_update_action(self: &Rc<Self>, header: &adw::HeaderBar) {
        let button = gtk::Button::builder()
            .label(gettext("Check for updates"))
            .valign(gtk::Align::Center)
            .build();
        button.add_css_class("raised");
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        controls.add_css_class("linked");
        controls.set_valign(gtk::Align::Center);
        controls.append(&button);
        header.pack_end(&controls);

        let menu = gio::Menu::new();
        menu.append(
            Some(&gettext("Check for updates daily")),
            Some("win.daily-updates"),
        );
        menu.append(
            Some(&gettext("Show recent activity in window and tray")),
            Some("win.show-activity"),
        );
        let menu_label = gettext("Desktop settings");
        let settings = gtk::MenuButton::builder()
            .icon_name("pan-down-symbolic")
            .tooltip_text(&menu_label)
            .menu_model(&menu)
            .build();
        settings.update_property(&[gtk::accessible::Property::Label(&menu_label)]);
        controls.append(&settings);

        let Backend::Live { runtime, state, .. } = &self.backend else {
            button.set_sensitive(false);
            settings.set_sensitive(false);
            return;
        };

        if let Some(window) = self.window.upgrade() {
            let visible = crate::preferences::show_activity(state);
            let activity =
                gio::SimpleAction::new_stateful("show-activity", None, &visible.to_variant());
            let directory = state.clone();
            let weak = Rc::downgrade(self);
            activity.connect_change_state(move |action, value| {
                let Some(visible) = value.and_then(|v| v.get::<bool>()) else {
                    return;
                };
                let Some(ui) = weak.upgrade() else { return };
                if crate::preferences::set_activity(&directory, visible).is_err() {
                    ui.notify(&gettext("Could not save the activity setting."));
                    return;
                }
                action.set_state(&visible.to_variant());
                if let Some(view) = ui.overview.borrow().as_ref() {
                    ui.render_activity(&view.activity);
                }
            });
            window.add_action(&activity);

            let enabled = daily_updates::enabled(state);
            let action =
                gio::SimpleAction::new_stateful("daily-updates", None, &enabled.to_variant());
            let state = state.clone();
            let ui = Rc::downgrade(self);
            action.connect_change_state(move |action, value| {
                let Some(enabled) = value.and_then(|value| value.get::<bool>()) else {
                    return;
                };
                if daily_updates::set_enabled(&state, enabled).is_ok() {
                    action.set_state(&enabled.to_variant());
                } else if let Some(ui) = ui.upgrade() {
                    ui.notify(&gettext("Could not save the update setting."));
                }
            });
            window.add_action(&action);
        }
        let runtime = runtime.clone();
        let window = Rc::downgrade(self);
        button.connect_clicked(move |button| {
            let restore_focus = button.root().is_some_and(|root| {
                gtk::prelude::RootExt::focus(&root).as_ref()
                    == Some(button.upcast_ref::<gtk::Widget>())
            });
            button.set_sensitive(false);
            let check = runtime.spawn(package_update::available(env!("CARGO_PKG_VERSION")));
            let button = button.downgrade();
            let window = window.clone();
            glib::spawn_future_local(async move {
                let result = check.await;
                let Some(ui) = window.upgrade() else {
                    return;
                };
                if let Some(button) = button.upgrade() {
                    button.set_sensitive(true);
                    if restore_focus
                        && button.is_mapped()
                        && ui
                            .window
                            .upgrade()
                            .is_some_and(|w| gtk::prelude::RootExt::focus(&w).is_none())
                    {
                        let _ = button.grab_focus();
                    }
                }
                match result {
                    Ok(Ok(Some(update))) => ui.offer_update(&update),
                    Ok(Ok(None)) => ui.notify(&gettext("Cirrove is up to date.")),
                    _ => ui.notify(&gettext("Could not check for updates. Try again later.")),
                }
            });
        });
    }

    fn offer_update(self: &Rc<Self>, update: &Update) {
        self.offer_update_tag(&update.tag(), &update.release_url());
    }

    pub fn offer_update_tag(self: &Rc<Self>, tag: &str, release_url: &str) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let tag = tag.to_owned();
        let release_url = release_url.to_owned();
        let can_install = cfg!(target_arch = "x86_64")
            && std::env::current_exe()
                .is_ok_and(|path| path == Path::new("/usr/bin/cirrove-desktop"))
            && Path::new("/usr/bin/cirrove").is_file();
        let dialog = adw::AlertDialog::new(
            Some(&fill(&gettext("Cirrove {} is available"), &[&tag])),
            None,
        );
        let close = gettext("Close");
        dialog.add_response("close", &close);
        dialog.add_response("release", &gettext("Open release page"));
        if can_install {
            dialog.add_response("install", &gettext("Install update…"));
            dialog.set_response_appearance("install", adw::ResponseAppearance::Suggested);
        }
        dialog.set_default_response(Some("close"));
        dialog.set_close_response("close");
        super::guard_alert_dialog(&dialog, &window, Some(close));
        let ui = Rc::downgrade(self);
        dialog.choose(Some(&window), gio::Cancellable::NONE, move |answer| {
            let Some(ui) = ui.upgrade() else {
                return;
            };
            if answer == "release" {
                if gio::AppInfo::launch_default_for_uri(&release_url, gio::AppLaunchContext::NONE)
                    .is_err()
                {
                    ui.notify(&gettext("Could not open the release page."));
                }
            } else if answer == "install" {
                // The tag is constructed from a stable semantic version. The
                // CLI rechecks it, verifies the packages and confirms in the
                // terminal before invoking the package manager.
                let command = format!("/usr/bin/cirrove update --tag {tag}");
                let launched = gio::AppInfo::create_from_commandline(
                    command,
                    Some("Cirrove"),
                    gio::AppInfoCreateFlags::NEEDS_TERMINAL,
                )
                .and_then(|app| app.launch(&[], gio::AppLaunchContext::NONE));
                if launched.is_err() {
                    ui.notify(&gettext(
                        "Could not open a terminal. Use the release page to install the update.",
                    ));
                }
            }
        });
    }
}
