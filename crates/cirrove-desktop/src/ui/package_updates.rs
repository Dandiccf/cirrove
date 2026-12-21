use super::{Backend, Window, icon_button};
use crate::i18n::{fill, gettext};
use adw::prelude::*;
use cirrove_service::package_update::{self, Update};
use gtk::{gio, glib};
use std::{path::Path, rc::Rc};

impl Window {
    pub(super) fn add_update_action(self: &Rc<Self>, header: &adw::HeaderBar) {
        let Backend::Live { runtime, .. } = &self.backend else {
            return;
        };
        let button = icon_button(
            "software-update-available-symbolic",
            &gettext("Check for updates"),
        );
        header.pack_end(&button);
        let runtime = runtime.clone();
        let window = Rc::downgrade(self);
        button.connect_clicked(move |button| {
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
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let tag = update.tag();
        let release_url = update.release_url();
        let can_install = cfg!(target_arch = "x86_64")
            && std::env::current_exe()
                .is_ok_and(|path| path == Path::new("/usr/bin/cirrove-desktop"))
            && Path::new("/usr/bin/cirrove").is_file();
        let dialog = adw::AlertDialog::new(
            Some(&fill(&gettext("Cirrove {} is available"), &[&tag])),
            None,
        );
        dialog.add_response("close", &gettext("Close"));
        dialog.add_response("release", &gettext("Open release page"));
        if can_install {
            dialog.add_response("install", &gettext("Install update…"));
            dialog.set_response_appearance("install", adw::ResponseAppearance::Suggested);
        }
        dialog.set_close_response("close");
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
