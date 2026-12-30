//! Native GTK4/libadwaita Manage Sharing window (`cirrove-desktop --share <PATH>`).
use crate::i18n::{fill, gettext};
use crate::ui::{BusySpinner, literal_text};
use adw::prelude::*;
use cirrove_core::sharing::{ShareError, validate_expiration};
use cirrove_service::sharing::{
    self, CreateShareLinkRequest, ItemSharingReply, ItemSharingRequest, NativeSharingOptions,
    Refusal, ShareAccess, ShareAudience, ShareClientError, ShareRestrictionCode,
};
use gtk::{gdk, glib};
use std::{
    cell::RefCell,
    path::PathBuf,
    process::{Command, Stdio},
    rc::Rc,
    time::SystemTime,
};

pub type UrlOpener = Rc<dyn Fn(&str) -> bool>;

pub fn default_url_opener() -> UrlOpener {
    Rc::new(|url: &str| {
        for (program, arguments) in [("gio", &["open"][..]), ("xdg-open", &[])] {
            let started = Command::new(program)
                .args(arguments)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if let Ok(mut child) = started {
                return child.try_wait().ok().flatten().is_none_or(|s| s.success());
            }
        }
        false
    })
}

fn provider_display_name(provider: &str) -> String {
    match provider {
        "onedrive" => gettext("OneDrive"),
        "googledrive" => gettext("Google Drive"),
        "nextcloud" => gettext("Nextcloud"),
        "dropbox" => gettext("Dropbox"),
        "icloud" => gettext("iCloud Drive"),
        id if cirrove_plugin_protocol::is_valid_plugin_id(id) => {
            fill(&gettext("External plugin ({})"), &[id])
        }
        _ => provider.to_owned(),
    }
}

fn audience_label(audience: ShareAudience) -> String {
    match audience {
        ShareAudience::Organization => gettext("People in your organization"),
        ShareAudience::Anyone => gettext("Anyone with the link"),
    }
}

fn access_label(access: ShareAccess) -> String {
    match access {
        ShareAccess::View => gettext("Can view"),
        ShareAccess::Edit => gettext("Can edit"),
    }
}

fn grant_summary_text(audience: ShareAudience, access: ShareAccess, expires_raw: &str) -> String {
    let base = match (audience, access) {
        (ShareAudience::Anyone, ShareAccess::View) => {
            gettext("Anyone with this link will be able to view this item.")
        }
        (ShareAudience::Anyone, ShareAccess::Edit) => {
            gettext("Anyone with this link will be able to edit this item.")
        }
        (ShareAudience::Organization, ShareAccess::View) => gettext(
            "People signed in to your organization will be able to view this item with this link.",
        ),
        (ShareAudience::Organization, ShareAccess::Edit) => gettext(
            "People signed in to your organization will be able to edit this item with this link.",
        ),
    };
    let trimmed = expires_raw.trim();
    if trimmed.is_empty() {
        fill(&gettext("{} No expiration date."), &[&base])
    } else {
        fill(&gettext("{} Expires on {}."), &[&base, trimmed])
    }
}

fn localized_restriction_text(
    code: Option<ShareRestrictionCode>,
    fallback: Option<&str>,
) -> String {
    match code {
        Some(ShareRestrictionCode::MountRoot) => gettext(
            "Sharing links apply to a specific file or folder. Open this drive in the browser to view or manage drive-level access.",
        ),
        Some(ShareRestrictionCode::ReadOnlyMount) => gettext(
            "Allow changes is off for this connection. Turn on Allow changes in Cirrove to create sharing links here, or open this item in the browser.",
        ),
        Some(ShareRestrictionCode::NextcloudMutablePath) => gettext(
            "Nextcloud's sharing API addresses items by path rather than immutable file ID, so Cirrove does not create Nextcloud sharing links directly. Open this item in Nextcloud in your browser to manage sharing safely.",
        ),
        Some(ShareRestrictionCode::DropboxOauthScope) => gettext(
            "This Dropbox connection lacks the sharing.read or sharing.write permission needed to create links. Sign in again with Allow changes enabled, or manage sharing in Dropbox in your browser.",
        ),
        Some(ShareRestrictionCode::OnenotePackage) => gettext(
            "OneNote notebooks and cloud packages cannot be shared with a link here. Open this item in the browser to manage notebook sharing.",
        ),
        Some(ShareRestrictionCode::ShortcutTarget) => gettext(
            "Shortcuts cannot be shared directly. Open this item in the browser to manage sharing on its target.",
        ),
        Some(ShareRestrictionCode::PermissionDenied) => gettext(
            "This account does not have permission to change sharing for this item. Open it in the browser to view current access.",
        ),
        Some(ShareRestrictionCode::Unknown) | None => {
            match fallback.filter(|text| !text.is_empty()) {
                Some(raw) => gettext(raw),
                None => gettext(
                    "Sharing links cannot be created here. Open this item in the browser to manage sharing.",
                ),
            }
        }
    }
}

fn localized_refusal_text(code: Option<Refusal>, creating: bool) -> String {
    match code {
        Some(Refusal::InvalidRequest) => gettext("The sharing request is not valid."),
        Some(Refusal::NoAccounts) => gettext("This Cirrove service manages no accounts."),
        Some(Refusal::RecoveryOnly) => gettext("This drive is mounted for recovery only."),
        Some(Refusal::MountChanged) => {
            gettext("The drive or selection changed. Select the item again.")
        }
        Some(Refusal::PendingUpload) => {
            gettext("This item has not been uploaded to the cloud yet. Try again after the upload.")
        }
        Some(Refusal::UnsupportedProvider) => {
            gettext("This provider does not support cloud sharing links in Cirrove.")
        }
        Some(Refusal::NotFound) => gettext("The item was not found in the cloud."),
        Some(Refusal::SignInRequired) => {
            gettext("Sign in to this account again to manage sharing.")
        }
        Some(Refusal::PermissionDenied) => {
            gettext("This account does not have permission to change sharing for this item.")
        }
        Some(Refusal::PolicyRestricted) => {
            gettext("Sharing link creation is restricted by provider or server policy.")
        }
        Some(Refusal::WriteAccessRequired) => {
            gettext("Turn on Allow changes on this connection before creating a sharing link.")
        }
        Some(Refusal::ItemChanged) => gettext(
            "This item changed since sharing options were loaded. Reopen sharing and try again.",
        ),
        Some(Refusal::UntrustedUrl) => {
            gettext("The provider returned an address that could not be verified.")
        }
        Some(Refusal::Uncertain) => gettext(
            "Cirrove could not confirm whether the sharing link was created; check the item's sharing settings in the browser before trying again.",
        ),
        Some(Refusal::Unavailable) => {
            gettext("Sharing could not be checked with the provider. Try again.")
        }
        Some(Refusal::Unknown) | None => {
            if creating {
                gettext("Cirrove could not create the sharing link.")
            } else {
                gettext("Cirrove could not check sharing options.")
            }
        }
    }
}

fn localized_client_error(err: &anyhow::Error, creating: bool) -> String {
    if let Some(client_err) = err.downcast_ref::<ShareClientError>() {
        return match client_err {
            ShareClientError::RequestTooLong => {
                gettext("The selected path is too long for a Cirrove sharing request.")
            }
            ShareClientError::CapabilityUnavailable => {
                gettext("This Cirrove service cannot manage cloud sharing. Update Cirrove first.")
            }
            ShareClientError::ServiceUnreachable => gettext("Cirrove service is not reachable"),
            ShareClientError::Refused { code, .. } => localized_refusal_text(*code, creating),
        };
    }
    let msg = err.to_string();
    if msg.contains("not reachable") {
        gettext("Cirrove service is not reachable")
    } else if creating {
        gettext("Cirrove could not create the sharing link.")
    } else {
        gettext("Cirrove could not check sharing options.")
    }
}

struct LoadedSharing {
    request: ItemSharingRequest,
    reply: ItemSharingReply,
    can_create_links: bool,
}

pub struct ShareWindow {
    pub window: glib::WeakRef<adw::ApplicationWindow>,
    runtime: tokio::runtime::Handle,
    socket: PathBuf,
    target_path: PathBuf,
    opener: UrlOpener,
    toast: adw::ToastOverlay,
    loading_box: gtk::Box,
    loading_spinner: BusySpinner,
    error_group: adw::PreferencesGroup,
    error_label: gtk::Label,
    item_group: adw::PreferencesGroup,
    item_row: adw::ActionRow,
    open_browser_btn: gtk::Button,
    restriction_group: adw::PreferencesGroup,
    restriction_label: gtk::Label,
    native_group: adw::PreferencesGroup,
    audience_row: adw::ComboRow,
    access_row: adw::ComboRow,
    expiration_row: adw::EntryRow,
    expiration_hint: gtk::Label,
    summary_label: gtk::Label,
    validation_label: gtk::Label,
    create_btn: gtk::Button,
    create_spinner: BusySpinner,
    created_group: adw::PreferencesGroup,
    created_summary_label: gtk::Label,
    created_url_label: gtk::Label,
    loaded: RefCell<Option<LoadedSharing>>,
    native_options: RefCell<Option<NativeSharingOptions>>,
    created_url: RefCell<Option<String>>,
}

impl ShareWindow {
    pub fn open(
        app: &adw::Application,
        runtime: tokio::runtime::Handle,
        socket: PathBuf,
        target_path: PathBuf,
    ) -> Rc<Self> {
        Self::open_with_launcher(app, runtime, socket, target_path, default_url_opener())
    }

    pub fn open_with_launcher(
        app: &adw::Application,
        runtime: tokio::runtime::Handle,
        socket: PathBuf,
        target_path: PathBuf,
        opener: UrlOpener,
    ) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title(gettext("Manage Sharing"))
            .default_width(540)
            .default_height(500)
            .build();

        let keys = gtk::EventControllerKey::new();
        {
            let weak_win = window.downgrade();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    if let Some(win) = weak_win.upgrade() {
                        win.close();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        window.add_controller(keys);

        let header = adw::HeaderBar::new();
        let toast = adw::ToastOverlay::new();

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .margin_top(16)
            .margin_bottom(20)
            .margin_start(16)
            .margin_end(16)
            .build();

        let loading_spinner = BusySpinner::new();
        let loading_label = gtk::Label::builder()
            .label(gettext("Checking sharing options…"))
            .xalign(0.0)
            .build();
        let loading_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .build();
        loading_box.append(loading_spinner.widget());
        loading_box.append(&loading_label);
        content.append(&loading_box);

        let error_group = adw::PreferencesGroup::builder()
            .title(gettext("Sharing Unavailable"))
            .visible(false)
            .build();
        let error_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        let error_label = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .selectable(true)
            .build();
        let retry_btn = gtk::Button::builder()
            .label(gettext("Try Again"))
            .halign(gtk::Align::Start)
            .build();
        error_box.append(&error_label);
        error_box.append(&retry_btn);
        error_group.add(&error_box);
        content.append(&error_group);

        let item_group = adw::PreferencesGroup::builder()
            .title(gettext("Selected Item"))
            .visible(false)
            .build();
        let item_row = adw::ActionRow::builder().use_markup(true).build();
        let open_browser_btn = gtk::Button::builder()
            .label(gettext("Open Sharing in Browser"))
            .valign(gtk::Align::Center)
            .build();
        item_row.add_suffix(&open_browser_btn);
        item_group.add(&item_row);
        content.append(&item_group);

        let restriction_group = adw::PreferencesGroup::builder()
            .title(gettext("Sharing Link Options"))
            .visible(false)
            .build();
        let restriction_label = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .selectable(true)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        restriction_group.add(&restriction_label);
        content.append(&restriction_group);

        let native_group = adw::PreferencesGroup::builder()
            .title(gettext("Create a Sharing Link"))
            .visible(false)
            .build();
        let audience_row = adw::ComboRow::builder().title(gettext("Audience")).build();
        let access_row = adw::ComboRow::builder().title(gettext("Access")).build();
        let expiration_row = adw::EntryRow::builder()
            .title(gettext("Expiration date (YYYY-MM-DD)"))
            .visible(false)
            .build();
        native_group.add(&audience_row);
        native_group.add(&access_row);
        native_group.add(&expiration_row);

        let native_footer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(10)
            .build();
        let expiration_hint = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .visible(false)
            .css_classes(["dim-label", "caption"])
            .build();
        let summary_label = gtk::Label::builder().wrap(true).xalign(0.0).build();
        let validation_label = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .visible(false)
            .css_classes(["error"])
            .build();
        let create_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .margin_top(4)
            .build();
        let create_btn = gtk::Button::builder()
            .label(gettext("Create Sharing Link"))
            .css_classes(["suggested-action"])
            .build();
        let create_spinner = BusySpinner::new();
        create_bar.append(&create_btn);
        create_bar.append(create_spinner.widget());

        native_footer.append(&expiration_hint);
        native_footer.append(&summary_label);
        native_footer.append(&validation_label);
        native_footer.append(&create_bar);
        native_group.add(&native_footer);
        content.append(&native_group);

        let created_group = adw::PreferencesGroup::builder()
            .title(gettext("Sharing Link Created"))
            .visible(false)
            .build();
        let created_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(6)
            .build();
        let created_summary_label = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build();
        let created_url_label = gtk::Label::builder()
            .use_markup(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::Char)
            .xalign(0.0)
            .selectable(true)
            .build();
        let created_actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let copy_btn = gtk::Button::builder().label(gettext("Copy Link")).build();
        let open_link_btn = gtk::Button::builder().label(gettext("Open Link")).build();
        created_actions.append(&copy_btn);
        created_actions.append(&open_link_btn);
        created_box.append(&created_summary_label);
        created_box.append(&created_url_label);
        created_box.append(&created_actions);
        created_group.add(&created_box);
        content.append(&created_group);

        let clamp = adw::Clamp::builder()
            .maximum_size(560)
            .child(&content)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();
        toast.set_child(Some(&scroll));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&toast));
        window.set_content(Some(&toolbar));

        let weak = glib::WeakRef::new();
        weak.set(Some(&window));

        let ui = Rc::new(Self {
            window: weak,
            runtime,
            socket,
            target_path,
            opener,
            toast,
            loading_box,
            loading_spinner,
            error_group,
            error_label,
            item_group,
            item_row,
            open_browser_btn: open_browser_btn.clone(),
            restriction_group,
            restriction_label,
            native_group,
            audience_row: audience_row.clone(),
            access_row: access_row.clone(),
            expiration_row: expiration_row.clone(),
            expiration_hint,
            summary_label,
            validation_label,
            create_btn: create_btn.clone(),
            create_spinner,
            created_group,
            created_summary_label,
            created_url_label,
            loaded: RefCell::new(None),
            native_options: RefCell::new(None),
            created_url: RefCell::new(None),
        });

        {
            let ui = Rc::downgrade(&ui);
            retry_btn.connect_clicked(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.load();
                }
            });
        }
        {
            let ui = Rc::downgrade(&ui);
            open_browser_btn.connect_clicked(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.open_page_in_browser();
                }
            });
        }
        {
            let ui = Rc::downgrade(&ui);
            audience_row.connect_selected_notify(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.clear_created_link();
                    ui.validation_label.set_visible(false);
                    ui.update_summary();
                }
            });
        }
        {
            let ui = Rc::downgrade(&ui);
            access_row.connect_selected_notify(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.clear_created_link();
                    ui.validation_label.set_visible(false);
                    ui.update_summary();
                }
            });
        }
        {
            let ui = Rc::downgrade(&ui);
            expiration_row.connect_changed(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.clear_created_link();
                    ui.validation_label.set_visible(false);
                    ui.update_summary();
                }
            });
        }
        {
            let ui = Rc::downgrade(&ui);
            create_btn.connect_clicked(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.create_link();
                }
            });
        }
        {
            let ui = Rc::downgrade(&ui);
            copy_btn.connect_clicked(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.copy_created_link();
                }
            });
        }
        {
            let ui = Rc::downgrade(&ui);
            open_link_btn.connect_clicked(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.open_created_link();
                }
            });
        }

        window.present();
        ui.load();
        ui
    }

    fn load(self: &Rc<Self>) {
        self.loading_spinner.set_spinning(true);
        self.loading_box.set_visible(true);
        self.error_group.set_visible(false);
        self.item_group.set_visible(false);
        self.restriction_group.set_visible(false);
        self.native_group.set_visible(false);
        self.created_group.set_visible(false);
        *self.loaded.borrow_mut() = None;
        *self.native_options.borrow_mut() = None;
        *self.created_url.borrow_mut() = None;

        let socket = self.socket.clone();
        let target_path = self.target_path.clone();
        let runtime = self.runtime.clone();
        let weak = Rc::downgrade(self);

        glib::MainContext::default().spawn_local(async move {
            let outcome = runtime
                .spawn(async move {
                    let status = cirrove_service::status(&socket).await?;
                    let (_, request) = sharing::select_mounted_path(&status, &target_path)?;
                    let reply = sharing::item_sharing(&socket, &request).await?;
                    let can_create_links = if reply.native.is_some() {
                        cirrove_service::capabilities(&socket)
                            .await
                            .is_ok_and(|caps| {
                                caps.capabilities
                                    .get(sharing::CREATE_SHARE_LINK_CAPABILITY)
                                    .is_some_and(|v| *v >= 1)
                            })
                    } else {
                        false
                    };
                    anyhow::Ok(LoadedSharing {
                        request,
                        reply,
                        can_create_links,
                    })
                })
                .await;
            let Some(ui) = weak.upgrade() else {
                return;
            };
            ui.loading_spinner.set_spinning(false);
            ui.loading_box.set_visible(false);
            match outcome {
                Ok(Ok(loaded)) => ui.render_loaded(loaded),
                Ok(Err(err)) => {
                    ui.error_label
                        .set_text(&localized_client_error(&err, false));
                    ui.error_group.set_visible(true);
                }
                Err(_) => {
                    ui.error_label
                        .set_text(&gettext("Cirrove could not check sharing options."));
                    ui.error_group.set_visible(true);
                }
            }
        });
    }

    fn render_loaded(&self, loaded: LoadedSharing) {
        let item_name = loaded
            .reply
            .item_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(loaded.request.path.as_str());
        self.item_row.set_title(&literal_text(item_name));
        let subtitle = format!(
            "{} · {}",
            loaded.request.selection.label,
            provider_display_name(&loaded.request.selection.provider)
        );
        self.item_row.set_subtitle(&literal_text(&subtitle));
        self.open_browser_btn
            .set_sensitive(loaded.reply.url.is_some());
        self.item_group.set_visible(true);

        if let Some(native) = loaded
            .reply
            .native
            .clone()
            .filter(|_| loaded.can_create_links)
        {
            let audience_strings: Vec<String> = native
                .audiences
                .iter()
                .copied()
                .map(audience_label)
                .collect();
            let audience_refs: Vec<&str> = audience_strings.iter().map(String::as_str).collect();
            self.audience_row
                .set_model(Some(&gtk::StringList::new(&audience_refs)));
            self.audience_row.set_selected(0);

            let access_strings: Vec<String> = native
                .access_levels
                .iter()
                .copied()
                .map(access_label)
                .collect();
            let access_refs: Vec<&str> = access_strings.iter().map(String::as_str).collect();
            self.access_row
                .set_model(Some(&gtk::StringList::new(&access_refs)));
            self.access_row.set_selected(0);

            self.expiration_row.set_text("");
            self.expiration_row.set_visible(native.supports_expiration);
            if native.supports_expiration {
                let hint = match (native.expiration_required, native.max_expiration_days) {
                    (true, Some(days)) => fill(
                        &gettext("Required by server policy (at most {} days ahead)."),
                        &[&days.to_string()],
                    ),
                    (true, None) => gettext("An expiration date is required by server policy."),
                    (false, Some(days)) => fill(
                        &gettext("Optional future UTC date (at most {} days ahead)."),
                        &[&days.to_string()],
                    ),
                    (false, None) => gettext("Optional future UTC date in YYYY-MM-DD format."),
                };
                self.expiration_hint.set_text(&hint);
                self.expiration_hint.set_visible(true);
            } else {
                self.expiration_hint.set_visible(false);
            }

            self.validation_label.set_visible(false);
            self.clear_created_link();
            self.set_options_sensitive(true);
            *self.native_options.borrow_mut() = Some(native);
            self.restriction_group.set_visible(false);
            self.native_group.set_visible(true);
            *self.loaded.borrow_mut() = Some(loaded);
            self.update_summary();
        } else {
            let text = if loaded.reply.native.is_some() && !loaded.can_create_links {
                localized_client_error(
                    &anyhow::Error::new(ShareClientError::CapabilityUnavailable),
                    false,
                )
            } else {
                localized_restriction_text(
                    loaded.reply.restriction_code,
                    loaded.reply.restriction.as_deref(),
                )
            };
            self.restriction_label.set_text(&text);
            self.restriction_group.set_visible(true);
            self.native_group.set_visible(false);
            *self.loaded.borrow_mut() = Some(loaded);
        }
    }

    fn selected_audience_and_access(&self) -> Option<(ShareAudience, ShareAccess)> {
        let native = self.native_options.borrow();
        let native = native.as_ref()?;
        let aud_idx = usize::try_from(self.audience_row.selected()).ok()?;
        let acc_idx = usize::try_from(self.access_row.selected()).ok()?;
        Some((
            *native.audiences.get(aud_idx)?,
            *native.access_levels.get(acc_idx)?,
        ))
    }

    fn update_summary(&self) {
        if let Some((audience, access)) = self.selected_audience_and_access() {
            let expires = self.expiration_row.text();
            self.summary_label
                .set_text(&grant_summary_text(audience, access, expires.as_str()));
        }
    }

    fn open_page_in_browser(&self) {
        let verified = {
            let loaded = self.loaded.borrow();
            let Some(loaded) = loaded.as_ref() else {
                return;
            };
            let Some(raw) = loaded.reply.url.as_deref() else {
                return;
            };
            sharing::validate_sharing_url(
                &loaded.request.selection.provider,
                loaded.reply.server.as_deref(),
                raw,
            )
            .map(String::from)
        };
        match verified {
            Some(url) if (self.opener)(&url) => {}
            _ => self
                .toast
                .add_toast(adw::Toast::new(&gettext("Could not open the browser."))),
        }
    }

    fn clear_created_link(&self) {
        *self.created_url.borrow_mut() = None;
        self.created_summary_label.set_text("");
        self.created_url_label.set_label("");
        self.created_group.set_visible(false);
    }

    fn set_options_sensitive(&self, sensitive: bool) {
        self.audience_row.set_sensitive(sensitive);
        self.access_row.set_sensitive(sensitive);
        self.expiration_row.set_sensitive(sensitive);
        self.create_btn.set_sensitive(sensitive);
    }

    fn create_link(self: &Rc<Self>) {
        self.clear_created_link();
        let Some((audience, access)) = self.selected_audience_and_access() else {
            return;
        };
        let raw_exp = self.expiration_row.text();
        let trimmed_exp = raw_exp.trim();
        let submitted_summary = grant_summary_text(audience, access, trimmed_exp);
        let expires_on = (!trimmed_exp.is_empty()).then(|| trimmed_exp.to_owned());

        let (request, pinned_server) = {
            let native_ref = self.native_options.borrow();
            let loaded_ref = self.loaded.borrow();
            let (Some(native), Some(loaded)) = (native_ref.as_ref(), loaded_ref.as_ref()) else {
                return;
            };
            if let Err(err) = validate_expiration(
                expires_on.as_deref(),
                native.supports_expiration,
                native.expiration_required,
                native.max_expiration_days,
                SystemTime::now(),
            ) {
                let message = match err {
                    ShareError::PolicyRestricted if expires_on.is_none() => {
                        gettext("An expiration date is required by server policy.")
                    }
                    ShareError::PolicyRestricted => match native.max_expiration_days {
                        Some(max_days) => fill(
                            &gettext("Choose an expiration date within {} days."),
                            &[&max_days.to_string()],
                        ),
                        None => gettext(
                            "Sharing link creation is restricted by provider or server policy.",
                        ),
                    },
                    _ => gettext("Enter a valid future UTC expiration date as YYYY-MM-DD."),
                };
                self.validation_label.set_text(&message);
                self.validation_label.set_visible(true);
                return;
            }
            (
                CreateShareLinkRequest {
                    selection: loaded.request.selection.clone(),
                    path: loaded.request.path.clone(),
                    confirmation: native.confirmation.clone(),
                    audience,
                    access,
                    expires_on,
                },
                loaded.reply.server.clone(),
            )
        };

        self.validation_label.set_visible(false);
        self.set_options_sensitive(false);
        self.create_spinner.set_spinning(true);

        let socket = self.socket.clone();
        let runtime = self.runtime.clone();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = runtime
                .spawn(async move {
                    sharing::create_share_link(&socket, &request, pinned_server.as_deref()).await
                })
                .await;
            let Some(ui) = weak.upgrade() else {
                return;
            };
            ui.create_spinner.set_spinning(false);
            ui.set_options_sensitive(true);
            match result {
                Ok(Ok(url)) => {
                    let text = String::from(url);
                    ui.created_summary_label.set_text(&submitted_summary);
                    ui.created_url_label.set_label(&literal_text(&text));
                    *ui.created_url.borrow_mut() = Some(text);
                    ui.created_group.set_visible(true);
                }
                Ok(Err(err)) => {
                    ui.clear_created_link();
                    ui.validation_label
                        .set_text(&localized_client_error(&err, true));
                    ui.validation_label.set_visible(true);
                }
                Err(_) => {
                    ui.clear_created_link();
                    ui.validation_label
                        .set_text(&gettext("Cirrove could not create the sharing link."));
                    ui.validation_label.set_visible(true);
                }
            }
        });
    }

    fn copy_created_link(&self) {
        let Some(url) = self.created_url.borrow().clone() else {
            return;
        };
        if let Some(win) = self.window.upgrade() {
            win.clipboard().set_text(&url);
            self.toast.add_toast(adw::Toast::new(&gettext(
                "Copied sharing link to clipboard",
            )));
        }
    }

    fn open_created_link(&self) {
        let Some(url) = self.created_url.borrow().clone() else {
            return;
        };
        if !(self.opener)(&url) {
            self.toast
                .add_toast(adw::Toast::new(&gettext("Could not open the browser.")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropbox_scope_notice_offers_reauthorization_and_browser() {
        let notice =
            localized_restriction_text(Some(ShareRestrictionCode::DropboxOauthScope), None);
        for text in [
            "sharing.read",
            "sharing.write",
            "Sign in again",
            "Allow changes",
            "browser",
        ] {
            assert!(notice.contains(text), "{text} missing from {notice}");
        }
    }

    #[test]
    fn external_providers_are_identified_by_their_full_plugin_id() {
        assert_eq!(
            provider_display_name("ext.example.cloud-drive"),
            "External plugin (ext.example.cloud-drive)"
        );
        assert_eq!(provider_display_name("dropbox"), "Dropbox");
    }
}
