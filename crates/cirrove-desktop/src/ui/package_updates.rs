use super::{Backend, Window};
use crate::daily_updates;
use crate::i18n::{fill, gettext};
use crate::model::Overview;
use adw::prelude::*;
use cirrove_service::package_update::{self, Update};
use cirrove_service::post_update::{self, RestartBlockers};
use gtk::{gio, glib};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    rc::Rc,
    sync::Arc,
};

pub type InspectBlockersHook =
    Arc<dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = RestartBlockers> + Send>> + Send + Sync>;
pub type RestartServiceHook = Arc<
    dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = anyhow::Result<bool>> + Send>> + Send + Sync,
>;

fn launch_update_terminal(tag: &str) -> bool {
    if !package_update::is_strict_release_tag(tag) {
        return false;
    }
    // On Omarchy desktops, launch inside Omarchy's floating presentation terminal
    // rather than splitting the workspace with a tiled terminal window.
    if let Some(omarchy_launcher) =
        glib::find_program_in_path("omarchy-launch-floating-terminal-with-presentation")
        && std::process::Command::new(omarchy_launcher)
            .args([
                "/usr/bin/cirrove",
                "update",
                "--tag",
                tag,
                "--no-close-prompt",
            ])
            .spawn()
            .is_ok()
    {
        return true;
    }
    let command = format!("/usr/bin/cirrove update --tag {tag}");
    gio::AppInfo::create_from_commandline(
        command,
        Some("Cirrove"),
        gio::AppInfoCreateFlags::NEEDS_TERMINAL,
    )
    .and_then(|app| app.launch(&[], gio::AppLaunchContext::NONE))
    .is_ok()
}

pub(super) struct PostUpdateConfig {
    pub(super) auto_enabled: bool,
    pub(super) inspect_blockers: InspectBlockersHook,
    pub(super) restart_service: RestartServiceHook,
    pub(super) restart_if_idle: RestartServiceHook,
}

impl PostUpdateConfig {
    pub(super) fn production() -> Self {
        let auto_enabled = std::env::current_exe().is_ok_and(|exe| {
            exe == Path::new("/usr/bin/cirrove-desktop")
                || exe
                    .to_str()
                    .is_some_and(|s| s.ends_with("/.local/bin/cirrove-desktop"))
        });
        Self {
            auto_enabled,
            inspect_blockers: Arc::new(|socket| {
                Box::pin(async move { post_update::inspect_live_blockers(&socket).await })
            }),
            restart_if_idle: Arc::new(|socket| {
                Box::pin(async move {
                    post_update::restart_if_idle_with(Path::new("/usr/bin/systemctl"), &socket)
                        .await
                })
            }),
            restart_service: Arc::new(|socket| {
                Box::pin(async move {
                    post_update::restart_service_with(Path::new("/usr/bin/systemctl"), &socket)
                        .await
                })
            }),
        }
    }
}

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
                if !package_update::is_strict_release_tag(&tag) {
                    ui.notify(&gettext("Could not check for updates. Try again later."));
                    return;
                }
                if !launch_update_terminal(&tag) {
                    ui.notify(&gettext(
                        "Could not open a terminal. Use the release page to install the update.",
                    ));
                }
            }
        });
    }

    pub fn set_post_update_hooks(
        &self,
        auto_enabled: bool,
        inspect_blockers: InspectBlockersHook,
        restart_service: RestartServiceHook,
    ) {
        *self.post_update.borrow_mut() = PostUpdateConfig {
            auto_enabled,
            inspect_blockers,
            restart_if_idle: restart_service.clone(),
            restart_service,
        };
        self.auto_restart_attempted.set(false);
    }

    pub(super) fn connect_restart_banner(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.restart_notice.connect_button_clicked(move |_| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            ui.request_post_update_restart();
        });
    }

    fn can_auto_restart_now(&self) -> bool {
        !self.closed.get()
            && !self.restart_in_flight.get()
            && self.operation.borrow().is_none()
            && self
                .window
                .upgrade()
                .is_some_and(|w| w.visible_dialog().is_none())
    }

    fn relaunch_replaced_desktop(&self) -> bool {
        let Some(new_exe) = cirrove_service::replaced_executable_path() else {
            return false;
        };
        use std::os::unix::process::CommandExt;
        let _ = std::process::Command::new(&new_exe)
            .args(std::env::args_os().skip(1))
            .exec();
        false
    }

    /// Returns `true` when an automatic idle check/relaunch took over so the banner
    /// does not flash while switching seamlessly to the newly installed version.
    pub(super) fn maybe_auto_restart_after_update(self: &Rc<Self>, overview: &Overview) -> bool {
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return false;
        };
        if !self.can_auto_restart_now() {
            return false;
        }
        // If `cirrove update` already restarted `cirroved.service`, only this GTK window
        // is still running its old binary on disk: relaunch immediately in place.
        if !overview.service_restart_required
            && overview.desktop_restart_required
            && self.relaunch_replaced_desktop()
        {
            return true;
        }
        if !overview.service_restart_required
            || !self.post_update.borrow().auto_enabled
            || self.auto_restart_attempted.get()
        {
            return false;
        }
        self.auto_restart_attempted.set(true);
        self.restart_in_flight.set(true);
        let inspect = self.post_update.borrow().inspect_blockers.clone();
        let sock = socket.clone();
        let check = runtime.spawn(async move { (inspect)(sock).await });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let blockers = check.await.ok();
            let Some(ui) = weak.upgrade().filter(|u| !u.closed.get()) else {
                return;
            };
            ui.restart_in_flight.set(false);
            if blockers.as_ref().is_some_and(RestartBlockers::is_idle) && ui.can_auto_restart_now()
            {
                ui.execute_post_update_restart(true);
            } else if ui
                .overview
                .borrow()
                .as_ref()
                .is_some_and(|v| v.restart_required)
            {
                ui.restart_notice.set_revealed(true);
            }
        });
        true
    }

    fn request_post_update_restart(self: &Rc<Self>) {
        if self.restart_in_flight.get() || self.closed.get() {
            return;
        };
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        self.restart_in_flight.set(true);
        self.restart_notice.set_sensitive(false);
        let inspect = self.post_update.borrow().inspect_blockers.clone();
        let sock = socket.clone();
        let check = runtime.spawn(async move { (inspect)(sock).await });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let blockers = check.await.unwrap_or_else(|_| RestartBlockers {
                inspection_incomplete: true,
                ..Default::default()
            });
            let Some(ui) = weak.upgrade().filter(|u| !u.closed.get()) else {
                return;
            };
            ui.restart_in_flight.set(false);
            ui.restart_notice.set_sensitive(true);
            if blockers.is_idle() {
                ui.execute_post_update_restart(false);
            } else {
                ui.confirm_busy_post_update_restart(&blockers);
            }
        });
    }

    fn confirm_busy_post_update_restart(self: &Rc<Self>, blockers: &RestartBlockers) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let heading = if blockers.inspection_incomplete || blockers.mounted {
            gettext("Restart now")
        } else {
            gettext("Files or transfers are currently active")
        };
        let body = if !blockers.mount_users.is_empty() {
            fill(
                &gettext(
                    "Close open files or folders on your Cirrove drives before restarting ({}). Restarting now can interrupt unsaved work.",
                ),
                &[&blockers.app_list()],
            )
        } else if blockers.inspection_incomplete
            || (blockers.mounted && blockers.active_uploads == 0 && blockers.active_jobs == 0)
        {
            gettext(
                "A newer version of Cirrove is installed. Restart Cirrove when no files on your drives are open.",
            )
        } else {
            gettext(
                "Wait for active transfers on your Cirrove drives to finish before restarting, or restart anyway.",
            )
        };
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        let cancel = gettext("Cancel");
        dialog.add_response("cancel", &cancel);
        dialog.add_response("restart", &gettext("Restart anyway"));
        dialog.set_response_appearance("restart", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        super::guard_alert_dialog(&dialog, &window, Some(cancel));
        let weak = Rc::downgrade(self);
        dialog.choose(Some(&window), gio::Cancellable::NONE, move |answer| {
            if answer == "restart"
                && let Some(ui) = weak.upgrade()
            {
                ui.execute_post_update_restart(false);
            }
        });
    }

    fn execute_post_update_restart(self: &Rc<Self>, from_auto: bool) {
        if self.restart_in_flight.get() || self.closed.get() {
            return;
        }
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        let need_service = self
            .overview
            .borrow()
            .as_ref()
            .is_none_or(|v| v.service_restart_required);
        if !need_service {
            let _ = self.relaunch_replaced_desktop();
            return;
        }
        self.restart_in_flight.set(true);
        self.restart_notice.set_sensitive(false);
        let runner = if from_auto {
            self.post_update.borrow().restart_if_idle.clone()
        } else {
            self.post_update.borrow().restart_service.clone()
        };
        let sock = socket.clone();
        let task = runtime.spawn(async move { (runner)(sock).await });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let outcome = task.await;
            let Some(ui) = weak.upgrade().filter(|u| !u.closed.get()) else {
                return;
            };
            ui.restart_in_flight.set(false);
            ui.restart_notice.set_sensitive(true);
            match outcome {
                Ok(Ok(_)) => {
                    if ui.relaunch_replaced_desktop() {
                        return;
                    }
                    ui.restart_notice.set_revealed(false);
                    ui.notify(&gettext("Cirrove switched to the newly installed version."));
                    ui.refresh();
                }
                _ => {
                    ui.restart_notice.set_revealed(true);
                    if !from_auto {
                        ui.notify(&gettext("Could not restart the Cirrove service. Log out and back in, or run systemctl --user restart cirroved.service."));
                    }
                }
            }
        });
    }
}
