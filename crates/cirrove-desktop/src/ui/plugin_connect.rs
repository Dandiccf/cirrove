//! Field-based external providers. GTK sees declarations and verified choices,
//! never a running provider or an existing secret.
use super::{Backend, BusySpinner, FIRST_PLUGIN, Form, Window};
use crate::{
    i18n::{fill, gettext, n},
    model::AccountCard,
    ui::literal_text,
};
use adw::prelude::*;
use cirrove_auth::{AccessMode, AppRegistration};
use cirrove_core::CancellationToken;
use cirrove_plugin_host::TrustedPlugin;
use cirrove_plugin_protocol::{PluginAuthSpec, PluginManifest};
use cirrove_service::accounts::{
    self,
    plugin::{self, PendingPluginConnection},
};
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
};

struct Input {
    id: String,
    required: bool,
    row: adw::EntryRow,
}

struct Credentials {
    provider_id: String,
    writable: bool,
    inputs: Vec<Input>,
}

impl Credentials {
    fn new(
        manifest: &PluginManifest,
        saved: Option<&BTreeMap<String, String>>,
        group: &adw::PreferencesGroup,
    ) -> Option<Self> {
        let PluginAuthSpec::Fields { fields } = &manifest.auth else {
            return None;
        };
        // GTK strings cannot contain NUL, even in otherwise valid JSON.
        if fields.iter().any(|field| {
            field.label.contains('\0')
                || field
                    .placeholder
                    .as_deref()
                    .is_some_and(|s| s.contains('\0'))
                || field
                    .default_value
                    .as_deref()
                    .is_some_and(|s| s.contains('\0'))
        }) {
            return None;
        }
        let mut inputs = Vec::new();
        for field in fields {
            let title = if field.required {
                field.label.clone()
            } else {
                fill(&gettext("{} (optional)"), &[&field.label])
            };
            let row = if field.secret {
                adw::PasswordEntryRow::new().upcast::<adw::EntryRow>()
            } else {
                let row = adw::EntryRow::new();
                if let Some(config) = saved {
                    if let Some(value) = config.get(&field.id) {
                        row.set_text(value);
                    }
                    row.set_editable(false);
                    row.set_sensitive(false);
                } else if let Some(value) = &field.default_value {
                    row.set_text(value);
                }
                row
            };
            row.set_use_markup(false);
            row.set_title(&title);
            if let Some(hint) = &field.placeholder {
                row.set_tooltip_text(Some(hint));
                let example = gtk::Label::builder()
                    .label(hint)
                    .max_width_chars(22)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .visible(row.text().is_empty())
                    .build();
                example.add_css_class("dim-label");
                row.add_suffix(&example);
                row.connect_changed(move |row| example.set_visible(row.text().is_empty()));
            }
            group.add(&row);
            inputs.push(Input {
                id: field.id.clone(),
                required: field.required,
                row,
            });
        }
        Some(Self {
            provider_id: manifest.provider_id.clone(),
            writable: plugin::supports_writes(manifest),
            inputs,
        })
    }

    fn ready(&self) -> bool {
        self.inputs.iter().all(|input| {
            !input.required
                || if input.row.is::<adw::PasswordEntryRow>() {
                    !input.row.text().is_empty()
                } else {
                    !input.row.text().trim().is_empty()
                }
        })
    }

    fn fields(&self) -> plugin::Fields {
        let mut fields = plugin::Fields::default();
        for input in &self.inputs {
            // Rotation submits only secrets. The service reuses the saved
            // configuration verbatim, including whitespace and absent keys.
            if !input.row.is_editable() {
                continue;
            }
            let value = input.row.text();
            store_input(
                &mut fields,
                &input.id,
                input.row.is::<adw::PasswordEntryRow>(),
                &value,
            );
        }
        fields
    }

    fn clear_secrets(&self) {
        for input in &self.inputs {
            if input.row.is::<adw::PasswordEntryRow>() {
                input.row.set_text("");
            }
        }
    }
}

fn store_input(fields: &mut plugin::Fields, id: &str, secret: bool, value: &str) {
    if secret {
        if !value.is_empty() {
            fields.secrets.0.insert(id.into(), value.to_owned().into());
        }
    } else if !value.trim().is_empty() {
        fields.config.insert(id.into(), value.trim().to_owned());
    }
}

pub(super) struct Plugins {
    providers: gtk::StringList,
    installed: RefCell<Vec<TrustedPlugin>>,
    install: adw::ActionRow,
    folder_valid: Cell<bool>,
    folder_hint: gtk::Label,
    group: adw::PreferencesGroup,
    credentials: RefCell<Option<Credentials>>,
    pending: RefCell<Option<PendingPluginConnection>>,
}

impl Plugins {
    pub(super) fn new(
        page: &adw::PreferencesPage,
        drive: &adw::PreferencesGroup,
        providers: gtk::StringList,
        supported: bool,
    ) -> Self {
        let install = adw::ActionRow::builder()
            .title(gettext("Install plugin folder…"))
            .subtitle(gettext("Review third-party code first. Plugins receive your credentials and may have access to your files."))
            .activatable(true)
            .visible(supported)
            .sensitive(false)
            .build();
        install.add_suffix(&gtk::Image::from_icon_name("folder-open-symbolic"));
        let folder_hint = gtk::Label::builder()
            .label(gettext(
                "Choose an empty local folder outside Cirrove’s settings folder.",
            ))
            .wrap(true)
            .xalign(0.0)
            .visible(false)
            .build();
        folder_hint.add_css_class("error");
        folder_hint.add_css_class("caption");
        drive.add(&folder_hint);
        drive.add(&install);
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Plugin credentials"))
            .visible(false)
            .build();
        page.add(&group);
        Self {
            providers,
            installed: RefCell::default(),
            install,
            folder_hint,
            folder_valid: Cell::new(false),
            group,
            credentials: RefCell::default(),
            pending: RefCell::default(),
        }
    }

    pub(super) fn clear(&self) {
        self.pending.borrow_mut().take();
        let previous = self.credentials.take();
        if let Some(previous) = previous {
            previous.clear_secrets();
            for input in previous.inputs {
                self.group.remove(&input.row);
            }
        }
        self.group.set_visible(false);
    }

    pub(super) fn select(&self, form: &Rc<Form>, selected: u32) {
        self.clear();
        let Some(index) = selected.checked_sub(FIRST_PLUGIN) else {
            return;
        };
        let installed = self.installed.borrow();
        let Some(plugin) = installed.get(index as usize) else {
            return;
        };
        let Some(credentials) = Credentials::new(plugin.manifest(), None, &self.group) else {
            return;
        };
        for input in &credentials.inputs {
            let weak = Rc::downgrade(form);
            input.row.connect_changed(move |_| {
                if let Some(form) = weak.upgrade() {
                    form.check();
                }
            });
        }
        self.group.set_description(Some(&credentials.provider_id));
        self.group.set_visible(true);
        self.credentials.replace(Some(credentials));
    }

    pub(super) fn ready(&self) -> bool {
        self.folder_valid.get()
            && self
                .credentials
                .borrow()
                .as_ref()
                .is_some_and(Credentials::ready)
    }

    pub(super) fn supports_writes(&self) -> bool {
        self.credentials
            .borrow()
            .as_ref()
            .is_some_and(|c| c.writable)
    }

    pub(super) fn set_sensitive(&self, sensitive: bool) {
        self.install.set_sensitive(sensitive);
        self.group.set_sensitive(sensitive);
    }
}

// The service validates again at publication. Do not create the suggested
// directory for each keystroke or accept results for an earlier folder.
pub(super) fn check_folder(form: &Rc<Form>, ui: &Rc<Window>) {
    form.plugins.folder_hint.set_visible(false);
    form.folder.remove_css_class("error");
    if form.provider.selected() < FIRST_PLUGIN {
        return;
    }
    form.plugins.folder_valid.set(false);
    form.check();
    let Some(path) = form.folder_path.borrow().clone() else {
        return;
    };
    let Backend::Live { runtime, state, .. } = &ui.backend else {
        return;
    };
    let state = state.clone();
    let saved = ui.overview.borrow().as_ref().is_some_and(|view| {
        view.accounts
            .iter()
            .any(|card| path.starts_with(&card.mount_path))
    });
    let candidate = path.clone();
    let worker = runtime.spawn_blocking(move || {
        !saved
            && accounts::ensure_mount_outside_state(&state, &candidate).is_ok()
            && match std::fs::symlink_metadata(&candidate) {
                Ok(_) => cirrove_service::manager::validate_mount_directory(&candidate).is_ok(),
                Err(error) => error.kind() == std::io::ErrorKind::NotFound,
            }
    });
    let weak = Rc::downgrade(form);
    glib::spawn_future_local(async move {
        let valid = worker.await.unwrap_or(false);
        if let Some(form) = weak.upgrade()
            && !form.cancel.is_cancelled()
            && form.provider.selected() >= FIRST_PLUGIN
            && form.folder_path.borrow().as_ref() == Some(&path)
        {
            form.plugins.folder_valid.set(valid);
            form.plugins.folder_hint.set_visible(!valid);
            if !valid {
                form.folder.add_css_class("error");
            }
            form.check();
        }
    });
}

pub(in crate::ui) fn choose_plugin_folder(
    window: &adw::ApplicationWindow,
    selected: Box<dyn FnOnce(gio::File)>,
) {
    let chooser = gtk::FileDialog::builder()
        .title(gettext("Choose a reviewed plugin folder"))
        .modal(true)
        .build();
    chooser.select_folder(Some(window), gio::Cancellable::NONE, move |result| {
        if let Ok(folder) = result {
            selected(folder);
        }
    });
}

pub(super) fn discover(form: &Rc<Form>, ui: &Rc<Window>) {
    reload(form, ui, None);
    let weak = Rc::downgrade(form);
    let ui = ui.clone();
    form.plugins.install.connect_activated(move |_| {
        let (Some(form), Some(window)) = (weak.upgrade(), ui.window.upgrade()) else {
            return;
        };
        let target = ui.clone();
        (ui.choose_plugin_folder)(
            &window,
            Box::new(move |folder| {
                if form.cancel.is_cancelled() {
                    return;
                }
                if let Some(path) = folder.path() {
                    form.set_busy(true, &gettext("Installing plugin…"));
                    reload(&form, &target, Some(path));
                } else {
                    form.set_busy(false, &gettext("Choose a local plugin folder."));
                }
            }),
        );
    });
}

fn reload(form: &Rc<Form>, ui: &Rc<Window>, folder: Option<PathBuf>) {
    let Backend::Live { runtime, state, .. } = &ui.backend else {
        return;
    };
    let installing = folder.is_some();
    let state = state.clone();
    let worker = runtime.spawn_blocking(move || {
        let selected = folder
            .map(|dir| plugin::install(&state, &dir))
            .transpose()?;
        let mut plugins = plugin::discover_healthy(&state);
        plugins.retain(|p| {
            plugin::supports_fields_auth(p.manifest()) && !p.manifest().display_name.contains('\0')
        });
        Ok::<_, anyhow::Error>((plugins, selected))
    });
    let form = form.clone();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let result = worker.await;
        if form.cancel.is_cancelled() {
            return;
        }
        let plugins = &form.plugins;
        plugins.install.set_sensitive(!*form.busy.borrow());
        let Ok(Ok((installed, selected))) = result else {
            if installing {
                form.set_busy(false, &gettext("Could not install this plugin. Check the folder, permissions and installed plugins."));
            } else {
                ui.notify(&gettext(
                    "Could not load installed plugins. Check the plugin folders and permissions.",
                ));
            }
            return;
        };
        let names: Vec<_> = installed
            .iter()
            .map(|p| {
                let m = p.manifest();
                fill(&gettext("{} ({})"), &[&m.display_name, &m.provider_id])
            })
            .collect();
        let index = selected.as_ref().and_then(|entry| {
            installed
                .iter()
                .position(|p| p.entry().provider_id == entry.provider_id)
        });
        if installing {
            form.provider.set_selected(0);
        }
        plugins.installed.replace(installed);
        plugins.providers.splice(
            FIRST_PLUGIN,
            plugins.providers.n_items() - FIRST_PLUGIN,
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        if let Some(index) = index {
            form.provider.set_selected(FIRST_PLUGIN + index as u32);
            form.set_busy(false, "");
        } else if installing {
            form.set_busy(
                false,
                &gettext("Plugin installed. Its sign-in method is unavailable in this window."),
            );
        }
        if installing {
            ui.refresh();
        }
    });
}

pub(super) fn begin(form: &Rc<Form>, ui: &Rc<Window>) {
    if !form.sign_in.is_sensitive() {
        return;
    }
    let Some(mount_path) = form.folder_path.borrow().clone() else {
        return;
    };
    let credentials = form.plugins.credentials.borrow();
    let Some(c) = credentials.as_ref() else {
        return;
    };
    let input = plugin::Connection {
        provider_id: c.provider_id.clone(),
        label: form.name.text().trim().to_owned(),
        mount_path,
        collection: None,
        access: if c.writable && form.writable.is_active() {
            AccessMode::ReadWrite
        } else {
            AccessMode::ReadOnly
        },
        fields: c.fields(),
    };
    // Finish editing before disabling the entry rows, including on keyboard activation.
    form.sign_in.grab_focus();
    c.clear_secrets();
    submit(form, ui, Request::Connect(input));
}

enum Request {
    Connect(plugin::Connection),
    Choose(Box<PendingPluginConnection>, String),
}

enum Outcome {
    Choose(Box<PendingPluginConnection>),
    Connected(String, PathBuf),
}

fn submit(form: &Rc<Form>, ui: &Rc<Window>, request: Request) {
    let Backend::Live {
        runtime,
        state,
        socket,
    } = &ui.backend
    else {
        return;
    };
    form.stack.set_visible_child_name("form");
    form.set_busy(true, &gettext("Connecting to the plugin…"));
    let (state, socket) = (state.clone(), socket.clone());
    let vault = ui.plugin_vault.clone();
    let cancel = form.cancel.clone();
    let worker = runtime.spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(async {
            let account = match request {
                Request::Connect(input) => {
                    let pending =
                        plugin::begin_connect_with_socket(&state, input, Some(&socket), &cancel)
                            .await?;
                    if pending.collections().len() > 1 {
                        return Ok(Outcome::Choose(Box::new(pending)));
                    }
                    pending.finish(None, vault.as_ref(), &cancel).await?
                }
                Request::Choose(pending, id) => {
                    pending.finish(Some(&id), vault.as_ref(), &cancel).await?
                }
            };
            Ok::<_, anyhow::Error>(Outcome::Connected(account.label, account.mount_path))
        })
    });
    let form = form.clone();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let result = worker.await;
        if form.cancel.is_cancelled() {
            return;
        }
        match result {
            Ok(Ok(Outcome::Choose(pending))) => show_collections(&form, &ui, *pending),
            Ok(Ok(Outcome::Connected(label, path))) => {
                form.dialog.close();
                ui.notify(&fill(
                    &gettext("Connected {}. Its files appear in {}."),
                    &[&label, &path.to_string_lossy()],
                ));
                ui.refresh();
            }
            _ => form.set_busy(false, &gettext("Could not connect. Check the plugin credentials, drive name and empty folder, then try again.")),
        }
    });
}

fn show_collections(form: &Rc<Form>, ui: &Rc<Window>, pending: PendingPluginConnection) {
    while let Some(child) = form.drives.first_child() {
        form.drives.remove(&child);
    }
    for choice in pending.collections() {
        let id = choice.collection.id.clone();
        let row = adw::ActionRow::builder()
            .title(literal_text(&choice.collection.name))
            .subtitle(literal_text(&id))
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let weak = Rc::downgrade(form);
        let ui = ui.clone();
        row.connect_activated(move |_| {
            if let Some(form) = weak.upgrade()
                && let Some(pending) = form.plugins.pending.take()
            {
                submit(&form, &ui, Request::Choose(Box::new(pending), id.clone()));
            }
        });
        form.drives.append(&row);
    }
    form.plugins.pending.replace(Some(pending));
    form.set_busy(false, "");
    form.stack.set_visible_child_name("choose");
}

pub(in crate::ui) fn change_plugin_access(ui: &Rc<Window>, id: &str, wanted: AccessMode) {
    let Backend::Live {
        runtime,
        state,
        socket,
    } = &ui.backend
    else {
        return;
    };
    if !ui.begin_operation(id, n("Updating drive access…")) {
        return;
    }
    let (state, socket, id) = (state.clone(), socket.clone(), id.to_owned());
    let vault = ui.plugin_vault.clone();
    let worker = runtime.spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(plugin::set_access_with_socket(
            &state,
            &id,
            wanted,
            vault.as_ref(),
            Some(&socket),
        ))
    });
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let result = worker.await;
        ui.end_operation();
        ui.notify(&match result {
            Ok(Ok(_)) if wanted == AccessMode::ReadWrite => {
                gettext("Changes are now allowed on this drive.")
            }
            Ok(Ok(_)) => gettext("This drive is now read-only."),
            _ => gettext(
                "Could not update drive access. Check the plugin and credentials, then try again.",
            ),
        });
        ui.refresh();
    });
}

pub(in crate::ui) fn present_plugin_reauth(ui: &Rc<Window>, card: AccountCard) {
    let Backend::Live { runtime, state, .. } = &ui.backend else {
        return;
    };
    let state = state.clone();
    let id = card.id.clone();
    let worker = runtime.spawn_blocking(move || {
        let account = accounts::Settings::load(&state)
            .ok()?
            .accounts
            .into_iter()
            .find(|a| a.id == id)?;
        let AppRegistration::Plugin {
            provider_id,
            config,
            ..
        } = account.registration
        else {
            return None;
        };
        if provider_id != card.provider_id {
            return None;
        }
        let trusted = plugin::resolve_with_system_dir(&state, &provider_id, None).ok()?;
        Some((trusted, config))
    });
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let result = worker.await;
        let Some(window) = ui.window.upgrade().filter(|_| !ui.closed.get()) else {
            return;
        };
        let Ok(Some((trusted, config))) = result else {
            ui.notify(&gettext(
                "Could not load this plugin or its saved settings.",
            ));
            return;
        };
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Plugin credentials"))
            .description(fill(
                &gettext("{} · {}"),
                &[&card.label, &trusted.manifest().provider_id],
            ))
            .build();
        let Some(credentials) = Credentials::new(trusted.manifest(), Some(&config), &group) else {
            ui.notify(&gettext(
                "Could not load this plugin or its saved settings.",
            ));
            return;
        };
        let dialog = adw::Dialog::builder()
            .title(gettext("Update credentials"))
            .content_width(520)
            .content_height(520)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        let page = adw::PreferencesPage::new();
        page.add(&group);
        toolbar.set_content(Some(&page));
        let footer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_bottom(18)
            .margin_start(24)
            .margin_end(24)
            .build();
        let problem = gtk::Label::builder().wrap(true).visible(false).build();
        problem.add_css_class("error");
        footer.append(&problem);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        actions.set_halign(gtk::Align::Center);
        let spinner = BusySpinner::new();
        actions.append(spinner.widget());
        let button = gtk::Button::with_label(&gettext("Update credentials"));
        button.add_css_class("pill");
        button.add_css_class("suggested-action");
        actions.append(&button);
        footer.append(&actions);
        toolbar.add_bottom_bar(&footer);
        dialog.set_child(Some(&toolbar));
        let cancel = CancellationToken::new();
        let credentials = Rc::new(credentials);
        button.set_sensitive(credentials.ready());
        for input in &credentials.inputs {
            let weak = Rc::downgrade(&credentials);
            let button = button.downgrade();
            input.row.connect_changed(move |_| {
                if let (Some(button), Some(credentials)) = (button.upgrade(), weak.upgrade()) {
                    button.set_sensitive(credentials.ready());
                }
            });
        }
        {
            let cancel = cancel.clone();
            let credentials = credentials.clone();
            dialog.connect_closed(move |_| {
                cancel.cancel();
                credentials.clear_secrets();
            });
        }
        let weak = dialog.downgrade();
        button.connect_clicked(move |button| {
            let Backend::Live { runtime, state, socket } = &ui.backend else {
                return;
            };
            if !credentials.ready() || !ui.begin_operation(&card.id, n("Updating credentials…")) {
                return;
            }
            button.grab_focus();
            let fields = credentials.fields();
            credentials.clear_secrets();
            group.set_sensitive(false);
            button.set_sensitive(false);
            problem.set_visible(false);
            spinner.set_spinning(true);
            let (state, socket, id) = (state.clone(), socket.clone(), card.id.clone());
            let vault = ui.plugin_vault.clone();
            let token = cancel.clone();
            let worker = runtime.spawn_blocking(move || {
                tokio::runtime::Handle::current().block_on(plugin::reauthenticate_with_socket(
                    &state, &id, fields, vault.as_ref(), Some(&socket), &token,
                ))
            });
            let (ui, weak, cancel) = (ui.clone(), weak.clone(), cancel.clone());
            let (group, spinner, problem) = (group.clone(), spinner.clone(), problem.clone());
            let (button, credentials) = (button.clone(), credentials.clone());
            glib::spawn_future_local(async move {
                let result = worker.await;
                ui.end_operation();
                ui.refresh();
                if cancel.is_cancelled() {
                    return;
                }
                if matches!(result, Ok(Ok(_))) {
                    if let Some(dialog) = weak.upgrade() {
                        dialog.close();
                    }
                    ui.notify(&gettext("Credentials updated."));
                } else {
                    spinner.set_spinning(false);
                    group.set_sensitive(true);
                    button.set_sensitive(credentials.ready());
                    problem.set_text(&gettext("Could not update credentials. Check the account and enter the credentials again."));
                    problem.set_visible(true);
                }
            });
        });
        dialog.present(Some(&window));
    });
}

#[test]
fn plugin_inputs_keep_secret_whitespace_out_of_public_config() {
    use secrecy::ExposeSecret;
    let mut fields = plugin::Fields::default();
    store_input(&mut fields, "key", true, "  ");
    store_input(&mut fields, "region", false, " eu ");
    store_input(&mut fields, "prefix", false, "   ");
    store_input(&mut fields, "token", true, "");
    assert_eq!(
        fields.config,
        BTreeMap::from([("region".into(), "eu".into())])
    );
    assert_eq!(fields.secrets.0.len(), 1);
    assert!(fields.secrets.0["key"].expose_secret() == "  ");
}
