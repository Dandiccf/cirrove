//! Connecting a drive from the window: a name, a folder, the app registration,
//! a sign-in in the browser, and a drive choice where applicable.
//!
//! The same steps the CLI's `connect` walks, in the same order, against the
//! same service code -- `accounts::begin_connect` and
//! `PendingConnection::finish`. What the CLI asks on stdin, this asks with
//! a list. Dropbox home connects directly unless a mounted share was requested.
use super::{Backend, BusySpinner, Window};
use crate::i18n::{fill, gettext};
use adw::prelude::*;
use cirrove_auth::{AccessMode, AppRegistration};
use cirrove_core::CancellationToken;
use cirrove_icloud::{ICloudReadSession, SignInResponseError, SignInStep};
use cirrove_service::accounts::{
    self, ICloudFinishStage, PendingConnection, PendingICloudReauthentication,
};
use gtk::{gio, glib};
use secrecy::SecretString;
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

#[path = "plugin_connect.rs"]
mod plugin_connect;
pub(super) use plugin_connect::{
    change_plugin_access, choose_plugin_folder, present_plugin_reauth,
};

const GOOGLE_PROVIDER: u32 = 1;
const ICLOUD_PROVIDER: u32 = 2;
const DROPBOX_PROVIDER: u32 = 3;
const NEXTCLOUD_PROVIDER: u32 = 4;
const FIRST_PLUGIN: u32 = NEXTCLOUD_PROVIDER + 1;

fn microsoft_sign_in_description() -> String {
    if cirrove_auth::microsoft::uses_public_client_id() {
        gettext(
            "Uses Cirrove's built-in Microsoft app (cirrove.org) for personal OneDrive accounts and work or school tenants where an administrator approves access. Organizations that restrict third-party apps can enter their own app registration ID and tenant below.",
        )
    } else {
        fill(
            &gettext(
                "Uses this build's configured Microsoft app ({}) by default. To use a different registration, enter its application (client) ID and tenant below.",
            ),
            &[cirrove_auth::microsoft::default_client_id()],
        )
    }
}

fn microsoft_registration(client_input: &str, tenant_input: &str) -> AppRegistration {
    let client = client_input.trim();
    let tenant = tenant_input.trim();
    AppRegistration::Microsoft {
        client_id: if client.is_empty() {
            cirrove_auth::microsoft::default_client_id().to_owned()
        } else {
            client.to_owned()
        },
        authority: if tenant.is_empty() {
            cirrove_auth::microsoft::DEFAULT_AUTHORITY.to_owned()
        } else {
            tenant.to_owned()
        },
    }
}

/// Keep the options and both sets of setup links in selector order.
pub(super) fn provider_guides() -> [(String, &'static str); 5] {
    [
        (
            "OneDrive".into(),
            "https://github.com/Dandiccf/cirrove/blob/main/docs/onedrive-setup.md",
        ),
        (
            gettext("Google Drive"),
            "https://github.com/Dandiccf/cirrove/blob/main/docs/google-drive.md#connect",
        ),
        (
            gettext("iCloud Drive"),
            "https://github.com/Dandiccf/cirrove/blob/main/docs/user-guide.md#icloud-development-preview",
        ),
        (
            "Dropbox".into(),
            "https://github.com/Dandiccf/cirrove/blob/main/docs/dropbox.md",
        ),
        (
            "Nextcloud".into(),
            "https://github.com/Dandiccf/cirrove/blob/main/docs/nextcloud.md",
        ),
    ]
}

struct Form {
    socket: PathBuf,
    dialog: adw::Dialog,
    stack: gtk::Stack,
    name: adw::EntryRow,
    name_hint: gtk::Label,
    folder: adw::ActionRow,
    folder_path: RefCell<Option<PathBuf>>,
    folder_is_custom: Cell<bool>,
    client: adw::EntryRow,
    tenant: adw::EntryRow,
    microsoft_drive: adw::EntryRow,
    drive_hint: gtk::Label,
    microsoft_site: adw::EntryRow,
    site_hint: gtk::Label,
    provider: adw::ComboRow,
    plugins: plugin_connect::Plugins,
    google_client: adw::ActionRow,
    google_client_path: RefCell<Option<PathBuf>>,
    existing_google_account: Option<String>,
    dropbox_registration: Option<AppRegistration>,
    dropbox_shared: adw::SwitchRow,
    dropbox_writable_mounted_shares: bool,
    nextcloud_server: adw::EntryRow,
    apple_id: adw::EntryRow,
    apple_password: adw::PasswordEntryRow,
    apple_code: adw::PasswordEntryRow,
    icloud_session: RefCell<Option<ICloudConnectionAttempt>>,
    cancel: CancellationToken,
    writable: adw::SwitchRow,
    google_disclosure: gtk::Label,
    icloud_disclosure: gtk::Label,
    sign_in: gtk::Button,
    spinner: BusySpinner,
    problem: gtk::Label,
    drives: gtk::ListBox,
    pending: RefCell<Option<PendingConnection>>,
    busy: RefCell<bool>,
}
impl Form {
    fn update_default_folder(&self) {
        if self.folder_is_custom.get() {
            self.check();
            return;
        }
        let label = self.name.text();
        let label = label.trim();
        let path = accounts::valid_label(label).then(|| {
            glib::home_dir()
                .join("Cloud")
                .join(format!("Cirrove-{label}"))
        });
        match &path {
            Some(path) => self.folder.set_subtitle(&path.to_string_lossy()),
            None => self.folder.set_subtitle(&gettext("Choose an empty folder")),
        }
        *self.folder_path.borrow_mut() = path;
        self.check();
    }
    fn sharepoint_site(&self) -> Result<Option<cirrove_onedrive::SharePointSite>, String> {
        let text = self.microsoft_site.text();
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        if !self.microsoft_drive.text().trim().is_empty() {
            return Err(gettext(
                "Enter either a drive ID or a SharePoint site URL, not both.",
            ));
        }
        text.parse::<cirrove_onedrive::SharePointSite>()
            .map(Some)
            .map_err(|_| gettext("Enter a SharePoint site URL such as https://contoso.sharepoint.com/sites/Engineering."))
    }

    /// Sign-in waits for a usable name, folder and provider configuration.
    fn check(&self) {
        let provider_ready = match self.provider.selected() {
            FIRST_PLUGIN.. => self.plugins.ready(),
            GOOGLE_PROVIDER => true,
            ICLOUD_PROVIDER => {
                !self.apple_id.text().trim().is_empty()
                    && if self.icloud_session.borrow().is_some() {
                        !self.apple_code.text().trim().is_empty()
                    } else {
                        !self.apple_password.text().is_empty()
                    }
            }
            DROPBOX_PROVIDER => self.dropbox_registration.is_some(),
            NEXTCLOUD_PROVIDER => {
                glib::Uri::parse(self.nextcloud_server.text().trim(), glib::UriFlags::NONE)
                    .is_ok_and(|uri| {
                        uri.scheme().eq_ignore_ascii_case("https")
                            && uri.host().is_some_and(|host| !host.is_empty())
                            && uri.userinfo().is_none()
                            && uri.query().is_none()
                            && uri.fragment().is_none()
                    })
            }
            _ => {
                let text = self.microsoft_drive.text();
                let drive_valid =
                    text.trim().is_empty() || accounts::valid_microsoft_drive_id(text.trim());
                self.drive_hint.set_visible(!drive_valid);
                if drive_valid {
                    self.microsoft_drive.remove_css_class("error");
                } else {
                    self.microsoft_drive.add_css_class("error");
                }
                let site = self.sharepoint_site();
                if let Err(message) = &site {
                    self.microsoft_site.add_css_class("error");
                    self.site_hint.set_text(message);
                } else {
                    self.microsoft_site.remove_css_class("error");
                }
                self.site_hint.set_visible(site.is_err());
                let client_text = self.client.text();
                let client_trimmed = client_text.trim();
                let tenant_text = self.tenant.text();
                let tenant_trimmed = tenant_text.trim();
                let registration = microsoft_registration(client_trimmed, tenant_trimmed);
                let client_valid = client_trimmed.is_empty()
                    || microsoft_registration(
                        client_trimmed,
                        cirrove_auth::microsoft::DEFAULT_AUTHORITY,
                    )
                    .validate()
                    .is_ok();
                if client_valid {
                    self.client.remove_css_class("error");
                } else {
                    self.client.add_css_class("error");
                }
                let tenant_valid = tenant_trimmed.is_empty()
                    || AppRegistration::Microsoft {
                        client_id: "00000000-0000-0000-0000-000000000000".to_owned(),
                        authority: tenant_trimmed.to_owned(),
                    }
                    .validate()
                    .is_ok();
                if tenant_valid {
                    self.tenant.remove_css_class("error");
                } else {
                    self.tenant.add_css_class("error");
                }
                drive_valid && site.is_ok() && registration.validate().is_ok()
            }
        };
        let name = self.name.text();
        let valid = accounts::valid_label(name.trim());
        let invalid = !name.trim().is_empty() && !valid;
        self.name_hint.set_visible(invalid);
        if invalid {
            self.name.add_css_class("error");
        } else {
            self.name.remove_css_class("error");
        }
        let ready = valid && self.folder_path.borrow().is_some() && provider_ready;
        self.sign_in.set_sensitive(ready && !*self.busy.borrow());
    }

    fn supports_writes(&self) -> bool {
        if self.provider.selected() >= FIRST_PLUGIN {
            self.plugins.supports_writes()
        } else {
            !self.dropbox_shared.is_active() || self.dropbox_writable_mounted_shares
        }
    }

    fn set_busy(&self, busy: bool, message: &str) {
        *self.busy.borrow_mut() = busy;
        self.spinner.set_spinning(busy);
        self.problem.set_label(message);
        self.problem.set_visible(!message.is_empty());
        if busy {
            self.problem.remove_css_class("error");
        } else {
            self.problem.add_css_class("error");
        }
        let choosing = !busy && self.icloud_session.borrow().is_none();
        self.name.set_sensitive(choosing);
        for row in [
            &self.client,
            &self.tenant,
            &self.microsoft_drive,
            &self.microsoft_site,
            &self.nextcloud_server,
        ] {
            row.set_sensitive(!busy);
        }
        self.provider.set_sensitive(!busy);
        self.plugins.set_sensitive(!busy);
        self.dropbox_shared.set_sensitive(choosing);
        self.google_client.set_sensitive(!busy);
        self.apple_id
            .set_sensitive(!busy && self.icloud_session.borrow().is_none());
        self.apple_password.set_sensitive(!busy);
        self.apple_code.set_sensitive(!busy);
        self.folder.set_sensitive(choosing);
        self.writable
            .set_sensitive(choosing && self.supports_writes());
        self.check();
    }

    fn update_busy_message(&self, message: &str) {
        if *self.busy.borrow() {
            self.problem.remove_css_class("error");
            self.problem.set_label(message);
            self.problem.set_visible(!message.is_empty());
        }
    }
}

pub(super) fn present(ui: &Rc<Window>) {
    let Some(window) = ui.window.upgrade() else {
        return;
    };
    let Backend::Live {
        runtime,
        state,
        socket,
    } = &ui.backend
    else {
        ui.notify(&gettext(
            "Connecting a drive needs the running service. This is the interface preview.",
        ));
        return;
    };
    let overview = ui.current();
    let external_plugins_supported = overview
        .as_ref()
        .is_some_and(|view| view.external_plugins_supported);
    let nextcloud_writes = overview.as_ref().is_none_or(|view| view.nextcloud_writes);
    let dropbox_mounted_shares = overview
        .as_ref()
        .is_none_or(|view| view.dropbox_mounted_shares);
    let dropbox_writable_mounted_shares = overview
        .as_ref()
        .is_none_or(|view| view.dropbox_writable_mounted_shares);
    // Keep the optional client ID blank when previous connections used Cirrove's
    // built-in registration, while prefilling a custom registration if one was saved.
    let default_microsoft_client = cirrove_auth::microsoft::default_client_id();
    let default_microsoft_authority = cirrove_auth::microsoft::DEFAULT_AUTHORITY;
    let (client_id, authority) = overview
        .and_then(|view| {
            let microsoft_accounts = || {
                view.accounts
                    .iter()
                    .filter(|account| !account.authority.is_empty())
            };
            microsoft_accounts()
                .find(|account| {
                    account.client_id != default_microsoft_client
                        || account.authority != default_microsoft_authority
                })
                .or_else(|| microsoft_accounts().next())
                .map(|account| {
                    let client = if account.client_id == default_microsoft_client {
                        String::new()
                    } else {
                        account.client_id.clone()
                    };
                    (client, account.authority.clone())
                })
        })
        .unwrap_or_else(|| (String::new(), default_microsoft_authority.to_owned()));
    let existing_google_account = accounts::Settings::load(state)
        .ok()
        .and_then(|settings| {
            settings
                .accounts
                .into_iter()
                .find(|account| matches!(account.registration, AppRegistration::Google { .. }))
        })
        .map(|account| account.id);

    let dialog = adw::Dialog::builder()
        .title(gettext("Connect a drive"))
        .content_width(520)
        .content_height(600)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideLeft)
        .vhomogeneous(false)
        .build();
    toolbar.set_content(Some(&stack));
    dialog.set_child(Some(&toolbar));

    // Page one: the form.
    let page = adw::PreferencesPage::new();
    let drive = adw::PreferencesGroup::new();
    let guides = provider_guides();
    let providers = gtk::StringList::new(&guides.each_ref().map(|(name, _)| name.as_str()));
    let provider = adw::ComboRow::builder()
        .title(gettext("Provider"))
        .use_markup(false)
        .model(&providers)
        .build();
    drive.add(&provider);
    let name = adw::EntryRow::builder().title(gettext("Name")).build();
    let name_hint = gtk::Label::builder()
        .label(gettext("Use up to 48 characters for the name. A–Z, a–z, 0–9, hyphens and underscores are allowed."))
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    name_hint.add_css_class("error");
    name_hint.add_css_class("caption");
    name.upcast_ref::<gtk::Widget>()
        .update_relation(&[gtk::accessible::Relation::DescribedBy(&[
            name_hint.upcast_ref()
        ])]);
    let folder = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("Folder in Files"))
        .subtitle(gettext("Choose an empty folder"))
        .activatable(true)
        .build();
    folder.add_suffix(&gtk::Image::from_icon_name("folder-open-symbolic"));
    drive.add(&name);
    drive.add(&folder);
    drive.add(&name_hint);
    page.add(&drive);
    let plugins =
        plugin_connect::Plugins::new(&page, &drive, providers, external_plugins_supported);
    let sign = adw::PreferencesGroup::builder()
        .title(gettext("Microsoft sign-in"))
        .description(microsoft_sign_in_description())
        .build();
    let guide = gtk::LinkButton::with_label(guides[0].1, &gettext("Setup guide"));
    guide.set_valign(gtk::Align::Start);
    sign.set_header_suffix(Some(&guide));
    let client = adw::EntryRow::builder()
        .title(gettext("Application (client) ID (optional)"))
        .text(&client_id)
        .build();
    let tenant = adw::EntryRow::builder()
        .title(gettext("Tenant (optional)"))
        .text(&authority)
        .build();
    let microsoft_drive = adw::EntryRow::builder()
        .title(gettext("Drive ID (optional)"))
        .tooltip_text(gettext("Enter a Microsoft Graph drive ID for a SharePoint library or leave blank to list drives."))
        .build();
    let drive_hint = gtk::Label::builder()
        .label(gettext("Enter a drive ID instead of a link or path."))
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    drive_hint.add_css_class("error");
    drive_hint.add_css_class("caption");
    microsoft_drive
        .upcast_ref::<gtk::Widget>()
        .update_relation(&[gtk::accessible::Relation::DescribedBy(&[
            drive_hint.upcast_ref()
        ])]);
    let microsoft_site = adw::EntryRow::builder()
        .title(gettext("SharePoint site URL (optional)"))
        .build();
    let site_hint = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .visible(false)
        .css_classes(["error", "caption"])
        .build();
    microsoft_site
        .upcast_ref::<gtk::Widget>()
        .update_relation(&[gtk::accessible::Relation::DescribedBy(&[
            site_hint.upcast_ref()
        ])]);
    let apple_id = adw::EntryRow::builder()
        .title(gettext("Apple Account email"))
        .visible(false)
        .build();
    let apple_password = adw::PasswordEntryRow::builder()
        .title(gettext("Apple Account password"))
        .visible(false)
        .build();
    let apple_code = adw::PasswordEntryRow::builder()
        .title(gettext("Trusted-device code"))
        .visible(false)
        .build();
    let writable = adw::SwitchRow::builder()
        .title(gettext("Allow changes"))
        .subtitle(gettext(
            "Files saved in this drive are uploaded. Off, the drive is read-only.",
        ))
        .build();
    let google_client = adw::ActionRow::builder()
        .title(gettext("Use another Google OAuth app"))
        .subtitle(if existing_google_account.is_some() {
            gettext("Using the Google app from an existing connection")
        } else {
            gettext("Using the Cirrove Google app (approved testers only for now)")
        })
        .activatable(true)
        .visible(false)
        .build();
    google_client.add_suffix(&gtk::Image::from_icon_name("document-open-symbolic"));
    let dropbox_registration = AppRegistration::Dropbox {
        client_id: cirrove_auth::dropbox::default_client_id().into(),
    };
    let dropbox_registration = dropbox_registration
        .validate()
        .is_ok()
        .then_some(dropbox_registration);
    let dropbox_shared = adw::SwitchRow::builder()
        .title(gettext("Connect a Dropbox shared folder"))
        .subtitle(gettext(
            "Choose a shared folder already mounted in your Dropbox.",
        ))
        .visible(false)
        .build();
    let nextcloud_server = adw::EntryRow::builder()
        .title(gettext("Nextcloud server URL"))
        .visible(false)
        .build();
    sign.add(&google_client);
    sign.add(&dropbox_shared);
    sign.add(&nextcloud_server);
    sign.add(&client);
    sign.add(&tenant);
    sign.add(&microsoft_drive);
    sign.add(&microsoft_site);
    sign.add(&drive_hint);
    sign.add(&site_hint);
    sign.add(&apple_id);
    sign.add(&apple_password);
    sign.add(&apple_code);
    sign.add(&writable);
    page.add(&sign);
    // Keep disclosures on the scrollable page. They precede the consent
    // action for providers that need them, even on a short display.
    let disclosures = adw::PreferencesGroup::new();
    let google_disclosure = gtk::Label::builder()
        .label(gettext(
            "Google grants account-wide Drive access: read-only, or read/write with Allow changes. Cirrove mounts only your chosen drive. Your name, email, file metadata and opened content stay local; credentials stay in your keyring. File edits go directly to Google. Removed connections keep local data until discarded.",
        ))
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    let icloud_disclosure = gtk::Label::builder()
        .label(gettext(
            "Experimental iCloud Drive. Read-only is the default. Allow changes enables ordinary-file edits; native document packages remain protected. Access is enforced locally by Cirrove, not by a narrower Apple permission. Cirrove keeps a short key in your desktop keyring and the Apple web session encrypted in private local account data. Apple's Drive web protocol is undocumented; this connection is still under validation.",
        ))
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    let problem = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    problem.add_css_class("error");
    let sign_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    sign_row.set_halign(gtk::Align::Center);
    let spinner = BusySpinner::new();
    let sign_in = gtk::Button::with_label(&gettext("Sign in with Microsoft"));
    sign_in.add_css_class("suggested-action");
    sign_in.add_css_class("pill");
    sign_in.set_sensitive(false);
    sign_row.append(spinner.widget());
    sign_row.append(&sign_in);
    disclosures.add(&google_disclosure);
    disclosures.add(&icloud_disclosure);
    let inline_actions = gtk::Box::new(gtk::Orientation::Vertical, 12);
    disclosures.add(&inline_actions);
    disclosures.set_visible(false);
    page.add(&disclosures);
    // Keep the action and errors within reach, without letting them carry
    // over to the drive picker. On Google and Apple the action instead
    // follows the disclosure so it cannot hide it below the fold.
    let footer = gtk::Box::new(gtk::Orientation::Vertical, 12);
    footer.set_margin_start(24);
    footer.set_margin_end(24);
    footer.set_margin_top(12);
    footer.set_margin_bottom(18);
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 12);
    actions.append(&problem);
    actions.append(&sign_row);
    footer.append(&actions);
    let form_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.set_vexpand(true);
    form_page.append(&page);
    form_page.append(&footer);
    stack.add_named(&form_page, Some("form"));

    // Page two: the drives, once the account is known.
    let (drives_page, drives) = drive_page();
    stack.add_named(&drives_page, Some("choose"));

    let form = Rc::new(Form {
        socket: socket.clone(),
        dialog: dialog.clone(),
        stack,
        name,
        name_hint,
        folder,
        folder_path: RefCell::new(None),
        folder_is_custom: Cell::new(false),
        client,
        tenant,
        microsoft_drive,
        drive_hint,
        microsoft_site,
        site_hint,
        provider,
        plugins,
        google_client,
        google_client_path: RefCell::new(None),
        existing_google_account,
        dropbox_registration,
        dropbox_shared,
        dropbox_writable_mounted_shares,
        nextcloud_server,
        apple_id,
        apple_password,
        apple_code,
        icloud_session: RefCell::new(None),
        cancel: CancellationToken::new(),
        writable,
        google_disclosure,
        icloud_disclosure,
        sign_in,
        spinner,
        problem,
        drives,
        pending: RefCell::new(None),
        busy: RefCell::new(false),
    });
    {
        let cancel = form.cancel.clone();
        let weak = Rc::downgrade(&form);
        form.dialog.connect_closed(move |_| {
            cancel.cancel();
            if let Some(form) = weak.upgrade() {
                form.plugins.clear();
                form.apple_password.set_text("");
                form.apple_code.set_text("");
                form.icloud_session.borrow_mut().take();
            }
        });
    }
    {
        let weak = Rc::downgrade(&form);
        form.dropbox_shared.connect_active_notify(move |_| {
            if let Some(form) = weak.upgrade() {
                // Changing the destination never carries over consent from the other drive.
                form.writable.set_active(false);
                form.writable
                    .set_sensitive(!*form.busy.borrow() && form.supports_writes());
            }
        });
    }
    {
        let form = form.clone();
        let ui = ui.clone();
        let dropbox_suggested_name = Cell::new(false);
        form.provider.clone().connect_selected_notify(move |_| {
            let selected = form.provider.selected();
            let plugin = selected >= FIRST_PLUGIN;
            form.plugins.select(&form, selected);
            plugin_connect::check_folder(&form, &ui);
            guide.set_visible(!plugin);
            let google = selected == GOOGLE_PROVIDER;
            let icloud = selected == ICLOUD_PROVIDER;
            let dropbox = selected == DROPBOX_PROVIDER;
            let nextcloud = selected == NEXTCLOUD_PROVIDER;
            *form.icloud_session.borrow_mut() = None;
            form.apple_password.set_text("");
            form.apple_code.set_text("");
            form.apple_id.set_sensitive(true);
            let disclose = google || icloud;
            if let Some((_, url)) = guides.get(selected as usize) {
                guide.set_uri(url);
            }
            if disclose != actions.is_ancestor(&inline_actions) {
                if disclose {
                    footer.remove(&actions);
                    inline_actions.append(&actions);
                } else {
                    inline_actions.remove(&actions);
                    footer.append(&actions);
                }
                disclosures.set_visible(disclose);
                footer.set_visible(!disclose);
            }
            form.dialog.set_content_height(if disclose { 760 } else { 600 });
            let microsoft = selected == 0;
            form.client.set_visible(microsoft);
            form.tenant.set_visible(microsoft);
            form.microsoft_drive.set_visible(microsoft);
            form.microsoft_site.set_visible(microsoft);
            form.drive_hint.set_visible(false);
            form.site_hint.set_visible(false);
            form.nextcloud_server.set_visible(nextcloud);
            form.apple_id.set_visible(icloud);
            form.apple_password.set_visible(icloud);
            form.apple_code.set_visible(false);
            form.dropbox_shared.set_active(false);
            form.dropbox_shared.set_visible(
                dropbox && dropbox_mounted_shares && form.dropbox_registration.is_some(),
            );
            form.writable.set_visible(
                (!nextcloud || nextcloud_writes)
                    && (!dropbox || form.dropbox_registration.is_some()),
            );
            // Write access is an explicit choice for the currently selected provider.
            form.writable.set_active(false);
            form.name.set_sensitive(true);
            form.folder.set_sensitive(true);
            form.writable.set_sensitive(form.supports_writes());
            form.google_client.set_visible(google);
            form.google_disclosure.set_visible(google);
            form.icloud_disclosure.set_visible(icloud);
            form.sign_in.set_label(&if plugin {
                gettext("Connect")
            } else if icloud {
                gettext("Sign in to iCloud")
            } else if google {
                gettext("Sign in with Google")
            } else if dropbox {
                gettext("Sign in with Dropbox")
            } else if nextcloud {
                gettext("Sign in to Nextcloud")
            } else {
                gettext("Sign in with Microsoft")
            });
            sign.set_title(&if plugin {
                gettext("Access")
            } else if icloud {
                gettext("Apple sign-in")
            } else if google {
                gettext("Google sign-in")
            } else if dropbox {
                gettext("Dropbox sign-in")
            } else if nextcloud {
                gettext("Nextcloud sign-in")
            } else {
                gettext("Microsoft sign-in")
            });
            sign.set_description(Some(&if plugin {
                gettext("Allow changes only if you trust this plugin to modify files on this drive.")
            } else if icloud {
                gettext("Use your regular Apple Account password. A trusted-device code may be required. Allow changes applies only to ordinary files.")
            } else if google {
                gettext("My Drive and Shared Drives can be connected. Allow changes enables edits to ordinary files. Google Docs and Sheets appear as read-only export packages.")
            } else if dropbox {
                if form.dropbox_registration.is_some() {
                    gettext("Approve access in your browser. Allow changes lets Cirrove save and manage ordinary files in your Dropbox drive.")
                } else {
                    gettext("Dropbox sign-in is unavailable in this build.")
                }
            } else if nextcloud {
                gettext("Enter your Nextcloud server's HTTPS address and approve access in your browser. Allow changes controls whether Cirrove saves files to this drive.")
            } else {
                microsoft_sign_in_description()
            }));
            if dropbox && form.name.text().trim().is_empty() {
                form.name.set_text("Dropbox");
                dropbox_suggested_name.set(true);
            } else if !dropbox && dropbox_suggested_name.replace(false) && form.name.text() == "Dropbox" {
                form.name.set_text("");
            }
            form.check();
        });
    }
    {
        let form = form.clone();
        let window = window.clone();
        form.google_client.clone().connect_activated(move |_| {
            let chooser = gtk::FileDialog::builder()
                .title(gettext("Google Desktop OAuth client JSON"))
                .modal(true)
                .build();
            let form = form.clone();
            chooser.open(Some(&window), None::<&gio::Cancellable>, move |result| {
                if let Ok(file) = result
                    && let Some(path) = file.path()
                {
                    form.google_client.set_subtitle(&path.to_string_lossy());
                    *form.google_client_path.borrow_mut() = Some(path);
                    form.check();
                }
            });
        });
    }
    {
        let form = form.clone();
        let ui = ui.clone();
        form.name.clone().connect_changed(move |_| {
            form.update_default_folder();
            plugin_connect::check_folder(&form, &ui);
        });
    }
    for row in [
        &form.client,
        &form.tenant,
        &form.microsoft_drive,
        &form.microsoft_site,
        &form.nextcloud_server,
        &form.apple_id,
    ] {
        let form = form.clone();
        row.connect_changed(move |_| form.check());
    }
    {
        let form = form.clone();
        form.apple_password
            .clone()
            .connect_changed(move |_| form.check());
    }
    {
        let form = form.clone();
        form.apple_code
            .clone()
            .connect_changed(move |_| form.check());
    }
    {
        let form = form.clone();
        let window = window.clone();
        let ui = ui.clone();
        form.folder.clone().connect_activated(move |_| {
            let chooser = gtk::FileDialog::builder()
                .title(gettext("Folder for this drive"))
                .modal(true)
                .build();
            let form = form.clone();
            let ui = ui.clone();
            chooser.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
                if let Ok(file) = result
                    && let Some(path) = file.path()
                {
                    form.folder.set_subtitle(&path.to_string_lossy());
                    *form.folder_path.borrow_mut() = Some(path);
                    form.folder_is_custom.set(true);
                    plugin_connect::check_folder(&form, &ui);
                    form.check();
                }
            });
        });
    }
    {
        let form = form.clone();
        let ui = ui.clone();
        let runtime = runtime.clone();
        let state = state.clone();
        form.sign_in
            .clone()
            .connect_clicked(move |_| begin(&form, &ui, &runtime, &state));
    }
    for row in [&form.apple_password, &form.apple_code] {
        let form = form.clone();
        row.connect_entry_activated(move |_| {
            if form.provider.selected() == ICLOUD_PROVIDER && form.sign_in.is_sensitive() {
                form.sign_in.emit_clicked();
            }
        });
    }
    if external_plugins_supported {
        plugin_connect::discover(&form, ui);
    }
    form.check();
    dialog.present(Some(&window));
}

fn begin(form: &Rc<Form>, ui: &Rc<Window>, runtime: &tokio::runtime::Handle, state: &Path) {
    let selected = form.provider.selected();
    if selected >= FIRST_PLUGIN {
        plugin_connect::begin(form, ui);
        return;
    }
    if selected == NEXTCLOUD_PROVIDER {
        begin_nextcloud(form, ui, runtime, state);
        return;
    }
    if selected == ICLOUD_PROVIDER {
        begin_icloud(form, ui, runtime, state);
        return;
    }
    let label = form.name.text().trim().to_owned();
    let Some(folder) = form.folder_path.borrow().clone() else {
        return;
    };
    let google = selected == GOOGLE_PROVIDER;
    let dropbox = selected == DROPBOX_PROVIDER;
    let dropbox_shared = dropbox && form.dropbox_shared.is_active();
    let microsoft_drive = form.microsoft_drive.text().trim().to_owned();
    let site = if google || dropbox {
        None
    } else {
        let Ok(site) = form.sharepoint_site() else {
            return;
        };
        site
    };
    let google_client = form.google_client_path.borrow().clone();
    let existing_google_account = form.existing_google_account.clone();
    let app = if dropbox {
        let Some(registration) = form.dropbox_registration.clone() else {
            return;
        };
        registration
    } else {
        microsoft_registration(&form.client.text(), &form.tenant.text())
    };
    let access = if form.supports_writes() && form.writable.is_active() {
        AccessMode::ReadWrite
    } else {
        AccessMode::ReadOnly
    };
    form.set_busy(
        true,
        &if google { gettext("Your browser opens the Google sign-in. Choose the account there; this window continues when it is done.") }
        else if dropbox { gettext("Your browser opens the Dropbox sign-in.") }
        else { gettext("Your browser opens the Microsoft sign-in. Choose the account there; this window continues when it is done.") },
    );
    let socket = form.socket.clone();
    let state_for_finish = state.to_path_buf();
    let state = state_for_finish.clone();
    let (send, receive) = tokio::sync::oneshot::channel();
    let cancel = form.cancel.clone();
    // block_on off the runtime's worker threads: the sign-in holds a browser
    // callback across awaits, and nothing about that needs to be Send.
    runtime.spawn_blocking(move || {
        let result = tokio::runtime::Handle::current()
            .block_on(async move {
                if google {
                    if let Some(client_file) = google_client {
                        accounts::begin_connect_google_with_access(
                            state,
                            label,
                            client_file,
                            folder,
                            access,
                        )
                        .await
                    } else if let Some(account_id) = existing_google_account {
                        accounts::begin_connect_google_with_existing_app(
                            state, label, account_id, folder, access,
                        )
                        .await
                    } else {
                        accounts::begin_connect(
                            state,
                            label,
                            AppRegistration::Google {
                                client_id: cirrove_auth::google::CIRROVE_DESKTOP_CLIENT_ID.into(),
                            },
                            folder,
                            access,
                        )
                        .await
                    }
                } else if dropbox {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(anyhow::anyhow!("Dropbox sign-in cancelled")),
                        result = async {
                            if dropbox_shared {
                                return accounts::begin_connect_dropbox_shared_with_socket(
                                    state, label, app.client_id().to_owned(), folder, access, Some(&socket),
                                ).await;
                            }
                            accounts::begin_connect(state, label, app, folder, access).await
                        } => result,
                    }
                } else {
                    let drive_id =
                        (!microsoft_drive.is_empty()).then_some(microsoft_drive.as_str());
                    accounts::begin_connect_microsoft_with_site(
                        state,
                        label,
                        app,
                        folder,
                        access,
                        drive_id,
                        site.as_ref(),
                    )
                    .await
                }
            })
            .map_err(|error| format!("{error:#}"));
        let _ = send.send(result);
    });
    let form = form.clone();
    let ui = ui.clone();
    let runtime = runtime.clone();
    let state = state_for_finish;
    glib::spawn_future_local(async move {
        let result = receive.await;
        if form.cancel.is_cancelled() {
            return;
        }
        match result {
            Ok(Ok(pending)) if dropbox && !dropbox_shared => {
                if let [drive] = pending.drives() {
                    let drive_id = drive.id.clone();
                    *form.pending.borrow_mut() = Some(pending);
                    finish(&form, &ui, &runtime, &state, drive_id);
                } else {
                    form.set_busy(false, &gettext("Your Dropbox drive could not be found."));
                }
            }
            Ok(Ok(pending)) => {
                let weak = Rc::downgrade(&form);
                show_drives(
                    &form.drives,
                    pending.drives(),
                    dropbox_shared.then_some(access),
                    move |id| {
                        if let Some(form) = weak.upgrade() {
                            finish(&form, &ui, &runtime, &state, id);
                        }
                    },
                );
                *form.pending.borrow_mut() = Some(pending);
                form.set_busy(false, "");
                form.stack.set_visible_child_name("choose");
            }
            Ok(Err(error)) => form.set_busy(false, &error),
            Err(_) => form.set_busy(false, &gettext("The sign-in did not finish.")),
        }
    });
}

fn begin_nextcloud(
    form: &Rc<Form>,
    ui: &Rc<Window>,
    runtime: &tokio::runtime::Handle,
    state: &Path,
) {
    let Some(folder) = form.folder_path.borrow().clone() else {
        return;
    };
    let state = state.to_path_buf();
    let label = form.name.text().trim().to_owned();
    let server = form.nextcloud_server.text().trim().to_owned();
    let socket = form.socket.clone();
    let access = if form.writable.is_active() {
        AccessMode::ReadWrite
    } else {
        AccessMode::ReadOnly
    };
    let cancel = form.cancel.clone();
    form.set_busy(true, &gettext("Your browser opens the Nextcloud sign-in."));
    let (send, receive) = tokio::sync::oneshot::channel();
    runtime.spawn_blocking(move || {
        let result = tokio::runtime::Handle::current()
            .block_on(accounts::connect_nextcloud_with_socket(
                state,
                label,
                server,
                folder,
                access,
                cancel,
                Some(&socket),
            ))
            .map_err(|error| format!("{error:#}"));
        let _ = send.send(result);
    });
    let form = form.clone();
    let weak = Rc::downgrade(ui);
    glib::spawn_future_local(async move {
        let result = receive.await;
        if form.cancel.is_cancelled() {
            return;
        }
        match result {
            Ok(Ok(account)) => {
                form.dialog.close();
                if let Some(ui) = weak.upgrade() {
                    ui.notify(&fill(
                        &if account.access == AccessMode::ReadWrite {
                            gettext("Connected {0} with changes allowed for ordinary files. Its files appear in {1}.")
                        } else {
                            gettext("Connected {0} read-only. Its files appear in {1}.")
                        },
                        &[&account.label, &account.mount_path.to_string_lossy()],
                    ));
                    ui.refresh();
                }
            }
            Ok(Err(error)) => form.set_busy(false, &error),
            Err(_) => form.set_busy(false, &gettext("The sign-in did not finish.")),
        }
    });
}

struct ICloudConnectionAttempt {
    session: ICloudReadSession,
    label: String,
    folder: PathBuf,
    apple_id: String,
    access: AccessMode,
}

enum ICloudOutcome {
    NeedsCode(Box<ICloudConnectionAttempt>),
    Connected(String, PathBuf, AccessMode),
}

fn icloud_sign_in_error(error: anyhow::Error) -> String {
    let Some(response) = error.downcast_ref::<SignInResponseError>() else {
        return format!("{error:#}");
    };
    eprintln!("cirrove-desktop: {response}");
    let status = response.status_code();
    let text = match status {
        429 => gettext("Apple received too many sign-in requests (HTTP {}). Try again later."),
        500..=599 => gettext("Apple returned a sign-in server error (HTTP {}). Try again later."),
        _ if response.during_start() => gettext(
            "Apple did not start sign-in (HTTP {}). Try again later or check your account on iCloud.com.",
        ),
        _ => gettext(
            "Apple did not complete sign-in (HTTP {}). Check your Apple Account password and try again.",
        ),
    };
    fill(&text, &[&status.to_string()])
}

fn begin_icloud(form: &Rc<Form>, ui: &Rc<Window>, runtime: &tokio::runtime::Handle, state: &Path) {
    let label = form.name.text().trim().to_owned();
    let Some(folder) = form.folder_path.borrow().clone() else {
        return;
    };
    let apple_id = form.apple_id.text().trim().to_owned();
    let access = if form.writable.is_active() {
        AccessMode::ReadWrite
    } else {
        AccessMode::ReadOnly
    };
    let waiting = form.icloud_session.borrow_mut().take();
    let verifying_code = waiting.is_some();
    let secret = if verifying_code {
        let code = SecretString::new(form.apple_code.text().to_string().into());
        form.apple_code.set_text("");
        code
    } else {
        let password = SecretString::new(form.apple_password.text().to_string().into());
        form.apple_password.set_text("");
        password
    };
    let initial_status = if verifying_code {
        gettext("Verifying trusted-device code…")
    } else {
        gettext("Signing in to iCloud…")
    };
    form.set_busy(true, &initial_status);
    let state = state.to_path_buf();
    let cancel = form.cancel.clone();
    let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (send, receive) = tokio::sync::oneshot::channel();
    runtime.spawn_blocking(move || {
        let result = tokio::runtime::Handle::current().block_on(async move {
            tokio::select! { biased;
                _ = cancel.cancelled() => Err(anyhow::anyhow!("iCloud sign-in cancelled")),
                result = async move {
                    let attempt = if let Some(mut attempt) = waiting {
                        attempt.session.verify_trusted_device_code(&secret).await?;
                        attempt
                    } else {
                        cirrove_auth::DesktopVault::reachable().await?;
                        let mut attempt = ICloudConnectionAttempt { session: ICloudReadSession::new()?, label, folder, apple_id, access };
                        if matches!(attempt.session.sign_in(&attempt.apple_id, &secret).await?, SignInStep::NeedsTrustedDeviceCode) {
                            let _ = progress_tx.send(gettext("Requesting trusted-device code…"));
                            attempt.session.request_trusted_device_code().await?;
                            return Ok(ICloudOutcome::NeedsCode(Box::new(attempt)));
                        }
                        attempt
                    };
                    let account = accounts::connect_icloud_with_session_and_access_progress(
                        state,
                        attempt.label,
                        attempt.folder,
                        attempt.apple_id,
                        attempt.session,
                        attempt.access,
                        |stage| {
                            let text = match stage {
                                ICloudFinishStage::CheckingDrive => {
                                    gettext("Checking iCloud Drive access…")
                                }
                                ICloudFinishStage::SavingAndMounting => {
                                    gettext("Saving session and mounting drive…")
                                }
                            };
                            let _ = progress_tx.send(text);
                        },
                    )
                    .await?;
                    Ok::<_, anyhow::Error>(ICloudOutcome::Connected(account.label, account.mount_path, account.access))
                } => result,
            }
        }).map_err(icloud_sign_in_error);
        let _ = send.send(result);
    });
    let form = form.clone();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        if form.cancel.is_cancelled() {
            return;
        }
        while let Some(stage) = progress_rx.recv().await {
            if form.cancel.is_cancelled() {
                return;
            }
            form.update_busy_message(&stage);
        }
        let result = receive.await;
        if form.cancel.is_cancelled() {
            return;
        }
        match result {
            Ok(Ok(ICloudOutcome::NeedsCode(attempt))) => {
                *form.icloud_session.borrow_mut() = Some(*attempt);
                form.apple_password.set_visible(false);
                form.apple_code.set_visible(true);
                form.sign_in.set_label(&gettext("Verify code and connect"));
                form.set_busy(false, "");
                form.apple_code.grab_focus();
            }
            Ok(Ok(ICloudOutcome::Connected(label, path, access))) => {
                form.dialog.close();
                let text = if access == AccessMode::ReadWrite {
                    gettext(
                        "Connected {0} with changes allowed for ordinary files. Its files appear in {1}.",
                    )
                } else {
                    gettext("Connected {0} read-only. Its files appear in {1}.")
                };
                ui.notify(&fill(&text, &[&label, &path.to_string_lossy()]));
                ui.refresh();
            }
            other => {
                *form.icloud_session.borrow_mut() = None;
                form.apple_code.set_text("");
                form.apple_code.set_visible(false);
                form.apple_password.set_visible(true);
                form.sign_in.set_label(&gettext("Sign in to iCloud"));
                match other {
                    Ok(Err(error)) => form.set_busy(false, &error),
                    Err(_) => form.set_busy(false, &gettext("The iCloud sign-in did not finish.")),
                    Ok(Ok(_)) => unreachable!(),
                }
            }
        }
    });
}

fn drive_page() -> (adw::PreferencesPage, gtk::ListBox) {
    let drives_page = adw::PreferencesPage::new();
    let drives_group = adw::PreferencesGroup::builder()
        .title(gettext("Choose a drive"))
        .description(gettext(
            "Files from the drive you select will appear in the chosen folder.",
        ))
        .build();
    let drives = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    drives.add_css_class("boxed-list");
    drives_group.add(&drives);
    drives_page.add(&drives_group);
    (drives_page, drives)
}

fn show_drives(
    list: &gtk::ListBox,
    drives: &[cirrove_core::CollectionInfo],
    dropbox_access: Option<AccessMode>,
    select: impl Fn(String) + 'static,
) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let select = Rc::new(select);
    for (drive, detail) in drives.iter().zip(accounts::drive_choice_subtitles(drives)) {
        let subtitle = match dropbox_access {
            Some(AccessMode::ReadOnly) => gettext("Dropbox shared folder · Read-only"),
            Some(AccessMode::ReadWrite) => gettext("Dropbox shared folder · Changes allowed"),
            None => detail,
        };
        let row = adw::ActionRow::builder()
            .title(&drive.name)
            .subtitle(subtitle)
            .use_markup(false)
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let id = drive.id.clone();
        let select = select.clone();
        row.connect_activated(move |_| select(id.clone()));
        list.append(&row);
    }
}

fn finish(
    form: &Rc<Form>,
    ui: &Rc<Window>,
    runtime: &tokio::runtime::Handle,
    state: &Path,
    drive_id: String,
) {
    let Some(pending) = form.pending.borrow_mut().take() else {
        return;
    };
    form.stack.set_visible_child_name("form");
    form.set_busy(true, &gettext("Saving the connection…"));
    let socket = form.socket.clone();
    let dropbox = form.provider.selected() == DROPBOX_PROVIDER;
    let state = state.to_path_buf();
    let (send, receive) = tokio::sync::oneshot::channel();
    runtime.spawn_blocking(move || {
        let result = tokio::runtime::Handle::current()
            .block_on(async {
                let account = pending.finish_with_socket(&drive_id, Some(&socket)).await?;
                if !account.enabled {
                    accounts::set_enabled_by_id(&state, &account.id, true)?;
                }
                Ok::<_, anyhow::Error>((account.label, account.mount_path, account.access))
            })
            .map_err(|error| format!("{error:#}"));
        let _ = send.send(result);
    });
    let form = form.clone();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        match receive.await {
            Ok(Ok((label, path, access))) => {
                form.dialog.close();
                if dropbox {
                    let message = if access == AccessMode::ReadWrite {
                        gettext(
                            "Connected {0} with changes allowed for ordinary files. Its files appear in {1}.",
                        )
                    } else {
                        gettext("Connected {0} read-only. Its files appear in {1}.")
                    };
                    ui.notify(&fill(&message, &[&label, &path.to_string_lossy()]));
                } else {
                    ui.notify(&fill(
                        &gettext("Connected {}. Its files appear in {}."),
                        &[&label, &path.to_string_lossy()],
                    ));
                }
                ui.refresh();
            }
            // The grant went with the attempt; the next try signs in again.
            Ok(Err(error)) => form.set_busy(false, &error),
            Err(_) => form.set_busy(false, &gettext("The connection could not be saved.")),
        }
    });
}

struct ICloudReauthForm {
    dialog: adw::Dialog,
    account: adw::PreferencesGroup,
    note: gtk::Label,
    password: adw::PasswordEntryRow,
    code: adw::PasswordEntryRow,
    button: gtk::Button,
    spinner: BusySpinner,
    problem: gtk::Label,
    session: RefCell<Option<ICloudReauthAttempt>>,
    pending: RefCell<Option<PendingICloudReauthentication>>,
    cancel: CancellationToken,
    busy: Cell<bool>,
}

impl ICloudReauthForm {
    fn check(&self) {
        let ready = if self.session.borrow().is_some() {
            !self.code.text().trim().is_empty()
        } else {
            !self.password.text().is_empty()
        };
        self.button.set_sensitive(
            ready
                && !self.busy.get()
                && (self.pending.borrow().is_some() || self.session.borrow().is_some()),
        );
    }

    fn set_busy(&self, busy: bool, issue: &str) {
        self.busy.set(busy);
        self.password.set_sensitive(!busy);
        self.code.set_sensitive(!busy);
        self.spinner.set_spinning(busy);
        self.problem.set_label(issue);
        self.problem.set_visible(!issue.is_empty());
        if busy {
            self.problem.remove_css_class("error");
        } else {
            self.problem.add_css_class("error");
        }
        self.check();
    }

    fn update_busy_message(&self, message: &str) {
        if self.busy.get() {
            self.problem.remove_css_class("error");
            self.problem.set_label(message);
            self.problem.set_visible(!message.is_empty());
        }
    }
}

pub(super) fn present_icloud_reauth(ui: &Rc<Window>, id: &str, requested: Option<AccessMode>) {
    let Some(window) = ui.window.upgrade() else {
        return;
    };
    let Backend::Live { runtime, state, .. } = &ui.backend else {
        return;
    };
    let Some(card) = ui.card(id) else {
        return;
    };
    let pending =
        match accounts::begin_reauthenticate_icloud(state.clone(), card.label.clone(), requested) {
            Ok(pending) => pending,
            Err(error) => {
                ui.notify(&format!("{error:#}"));
                return;
            }
        };
    if pending.account_id() != id {
        ui.notify(&gettext(
            "This connection changed. Close this dialog and try again.",
        ));
        return;
    }
    let apple_id = pending.apple_id().to_owned();
    let selected_access = pending.access();
    let dialog = adw::Dialog::builder()
        .title(gettext("Sign in to iCloud again"))
        .content_width(480)
        .content_height(430)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Apple Account"))
        .description(&apple_id)
        .build();
    let password = adw::PasswordEntryRow::builder()
        .title(gettext("Apple Account password"))
        .build();
    let code = adw::PasswordEntryRow::builder()
        .title(gettext("Trusted-device code"))
        .visible(false)
        .build();
    group.add(&password);
    group.add(&code);
    page.add(&group);
    let note = gtk::Label::builder()
        .label(icloud_access_notice(selected_access))
        .wrap(true)
        .xalign(0.0)
        .build();
    let actions = adw::PreferencesGroup::new();
    actions.add(&note);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_halign(gtk::Align::End);
    let spinner = BusySpinner::new();
    let button = gtk::Button::with_label(&gettext("Sign in again"));
    button.add_css_class("suggested-action");
    button.set_sensitive(false);
    row.append(spinner.widget());
    row.append(&button);
    let problem = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    problem.add_css_class("error");
    actions.add(&problem);
    actions.add(&row);
    page.add(&actions);
    toolbar.set_content(Some(&page));
    dialog.set_child(Some(&toolbar));
    let form = Rc::new(ICloudReauthForm {
        dialog: dialog.clone(),
        account: group,
        note,
        password,
        code,
        button,
        spinner,
        problem,
        session: RefCell::new(None),
        pending: RefCell::new(Some(pending)),
        cancel: CancellationToken::new(),
        busy: Cell::new(false),
    });
    {
        let cancel = form.cancel.clone();
        let weak = Rc::downgrade(&form);
        form.dialog.connect_closed(move |_| {
            cancel.cancel();
            if let Some(form) = weak.upgrade() {
                form.password.set_text("");
                form.code.set_text("");
                form.pending.borrow_mut().take();
                form.session.borrow_mut().take();
            }
        });
    }
    {
        let form = form.clone();
        form.password.clone().connect_changed(move |_| form.check());
    }
    {
        let form = form.clone();
        form.code.clone().connect_changed(move |_| form.check());
    }
    {
        let form = form.clone();
        let ui = ui.clone();
        let runtime = runtime.clone();
        let state = state.clone();
        let label = card.label.clone();
        let id = card.id.clone();
        form.button.clone().connect_clicked(move |_| {
            start_icloud_reauth(&form, &ui, &runtime, &state, &id, &label, requested);
        });
    }
    for row in [&form.password, &form.code] {
        let form = form.clone();
        row.connect_entry_activated(move |_| {
            if form.button.is_sensitive() {
                form.button.emit_clicked();
            }
        });
    }
    dialog.present(Some(&window));
}

fn icloud_access_notice(access: AccessMode) -> String {
    match access {
        AccessMode::ReadOnly => gettext(
            "After sign-in, Cirrove will keep this drive read-only. Pending local changes are retained. This is a local Cirrove policy, not a narrower Apple permission.",
        ),
        AccessMode::ReadWrite => gettext(
            "After sign-in, Cirrove will allow ordinary-file changes and resume pending changes. Native document packages remain protected. This is a local Cirrove policy, not a narrower Apple permission.",
        ),
    }
}

struct ICloudReauthAttempt {
    session: ICloudReadSession,
    pending: PendingICloudReauthentication,
}
enum ICloudReauthOutcome {
    NeedsCode(Box<ICloudReauthAttempt>),
    Done(AccessMode),
}

fn start_icloud_reauth(
    form: &Rc<ICloudReauthForm>,
    ui: &Rc<Window>,
    runtime: &tokio::runtime::Handle,
    state: &Path,
    id: &str,
    label: &str,
    requested: Option<AccessMode>,
) {
    let waiting = form.session.borrow_mut().take();
    let pending = form.pending.borrow_mut().take();
    if waiting.is_none() && pending.is_none() {
        return;
    }
    let verifying_code = waiting.is_some();
    let secret = if verifying_code {
        let code = SecretString::new(form.code.text().to_string().into());
        form.code.set_text("");
        code
    } else {
        let password = SecretString::new(form.password.text().to_string().into());
        form.password.set_text("");
        password
    };
    let initial_status = if verifying_code {
        gettext("Verifying trusted-device code…")
    } else {
        gettext("Signing in to iCloud…")
    };
    form.set_busy(true, &initial_status);
    let cancel = form.cancel.clone();
    let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (send, receive) = tokio::sync::oneshot::channel();
    runtime.spawn_blocking(move || {
        let result = tokio::runtime::Handle::current().block_on(async move {
            tokio::select! { biased;
                _ = cancel.cancelled() => Err(anyhow::anyhow!("iCloud sign-in cancelled")),
                result = async move {
                    let attempt = if let Some(mut attempt) = waiting {
                        attempt.session.verify_trusted_device_code(&secret).await?;
                        attempt
                    } else {
                        let pending = pending.ok_or_else(|| anyhow::anyhow!("iCloud sign-in intent is unavailable"))?;
                        cirrove_auth::DesktopVault::reachable().await?;
                        let mut attempt = ICloudReauthAttempt { session: ICloudReadSession::new()?, pending };
                        if matches!(attempt.session.sign_in(attempt.pending.apple_id(), &secret).await?, SignInStep::NeedsTrustedDeviceCode) {
                            let _ = progress_tx.send(gettext("Requesting trusted-device code…"));
                            attempt.session.request_trusted_device_code().await?;
                            return Ok(ICloudReauthOutcome::NeedsCode(Box::new(attempt)));
                        }
                        attempt
                    };
                    let access = attempt.pending.access();
                    attempt
                        .pending
                        .finish_with_progress(attempt.session, |stage| {
                            let text = match stage {
                                ICloudFinishStage::CheckingDrive => {
                                    gettext("Checking iCloud Drive access…")
                                }
                                ICloudFinishStage::SavingAndMounting => {
                                    gettext("Saving session and reconnecting drive…")
                                }
                            };
                            let _ = progress_tx.send(text);
                        })
                        .await?;
                    Ok::<_, anyhow::Error>(ICloudReauthOutcome::Done(access))
                } => result,
            }
        }).map_err(icloud_sign_in_error);
        let _ = send.send(result);
    });
    let form = form.clone();
    let ui = ui.clone();
    let state = state.to_path_buf();
    let label = label.to_owned();
    let id = id.to_owned();
    glib::spawn_future_local(async move {
        while let Some(stage) = progress_rx.recv().await {
            if form.cancel.is_cancelled() {
                return;
            }
            form.update_busy_message(&stage);
        }
        let result = receive.await;
        if form.cancel.is_cancelled() {
            return;
        }
        match result {
            Ok(Ok(ICloudReauthOutcome::NeedsCode(attempt))) => {
                *form.session.borrow_mut() = Some(*attempt);
                form.password.set_visible(false);
                form.code.set_visible(true);
                form.button.set_label(&gettext("Verify code"));
                form.set_busy(false, "");
                form.code.grab_focus();
            }
            Ok(Ok(ICloudReauthOutcome::Done(access))) => {
                form.dialog.close();
                ui.notify(&if access == AccessMode::ReadWrite {
                    gettext("iCloud is signed in again with changes allowed for ordinary files.")
                } else {
                    gettext("iCloud is signed in again with read-only access.")
                });
                ui.refresh();
            }
            other => {
                *form.session.borrow_mut() = None;
                // Capture a fresh exact account before another password can be
                // entered, never after the next native sign-in has finished.
                let refreshed = accounts::begin_reauthenticate_icloud(state, label, requested)
                    .and_then(|pending| {
                        if pending.account_id() != id {
                            anyhow::bail!(gettext(
                                "This connection changed. Close this dialog and try again."
                            ));
                        }
                        Ok(pending)
                    });
                let refresh_error = refreshed.as_ref().err().map(|error| format!("{error:#}"));
                if let Ok(pending) = &refreshed {
                    form.account.set_description(Some(pending.apple_id()));
                    form.note.set_label(&icloud_access_notice(pending.access()));
                }
                *form.pending.borrow_mut() = refreshed.ok();
                form.code.set_text("");
                form.code.set_visible(false);
                form.password.set_visible(true);
                form.button.set_label(&gettext("Sign in again"));
                if let Some(error) = refresh_error {
                    form.set_busy(false, &error);
                    return;
                }
                match other {
                    Ok(Err(error)) => form.set_busy(false, &error),
                    Err(_) => form.set_busy(false, &gettext("The iCloud sign-in did not finish.")),
                    Ok(Ok(_)) => unreachable!(),
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn same_name_library_rows_activate_the_displayed_drive() {
        adw::init().expect("display");
        let (page, list) = drive_page();
        let window = gtk::Window::builder()
            .default_width(520)
            .default_height(600)
            .child(&page)
            .build();
        window.present();
        let drives = ["home", "library"].map(|id| cirrove_core::CollectionInfo {
            id: id.into(),
            name: "Documents".into(),
            drive_type: "documentLibrary".into(),
            web_url: String::new(),
        });
        let chosen = Rc::new(RefCell::new(Vec::new()));
        for choices in [&drives[..], &drives[1..]] {
            let selected = chosen.clone();
            show_drives(&list, choices, None, move |id| {
                selected.borrow_mut().push(id)
            });
            let row = list
                .row_at_index(choices.len() as i32 - 1)
                .expect("library row")
                .downcast::<adw::ActionRow>()
                .expect("action");
            assert_eq!(row.subtitle().as_deref(), Some("documentLibrary · library"));
            list.emit_by_name::<()>("row-activated", &[&row]);
        }
        assert_eq!(*chosen.borrow(), ["library", "library"]);

        let long = ["A", "B"].map(|suffix| cirrove_core::CollectionInfo {
            id: format!("b!{}{suffix}", "AbCd0123456789".repeat(4)),
            name: "Documents".into(),
            drive_type: "documentLibrary".into(),
            web_url: "https://example.invalid/sites/Project/Documents".into(),
        });
        let selected = chosen.clone();
        show_drives(&list, &long, None, move |id| selected.borrow_mut().push(id));
        let first = list.row_at_index(0).expect("first row");
        let second = list.row_at_index(1).expect("second row");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !second.is_mapped() || second.height() == 0 || !window.is_active() {
            assert!(std::time::Instant::now() < deadline, "drive list not ready");
            glib::MainContext::default().iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let manual = std::env::var("CIRROVE_DRIVE_CHOICE_MANUAL").as_deref() == Ok("1");
        if !manual {
            window.set_focus_visible(true);
        }
        assert!(first.grab_focus());
        assert!(first.is_focus());
        if manual {
            // Observe GTK's normal key handling without forcing a focus ring,
            // moving focus or activating the row on the reviewer's behalf.
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let entered = Rc::new(Cell::new(false));
            let confirmed = entered.clone();
            let tabbed = Cell::new(false);
            let start = first.downgrade();
            let end = second.downgrade();
            keys.connect_key_pressed(move |_, key, _, _| {
                use gtk::gdk::Key;
                if key == Key::Tab && start.upgrade().is_some_and(|row| row.is_focus()) {
                    tabbed.set(true);
                }
                if matches!(key, Key::Return | Key::KP_Enter)
                    && tabbed.get()
                    && end.upgrade().is_some_and(|row| row.is_focus())
                {
                    confirmed.set(true);
                }
                glib::Propagation::Proceed
            });
            window.add_controller(keys);
            eprintln!(
                "Manual drive review (90 s), {}x{}, high contrast {}. Tab from A to B, inspect focus, then press Enter.",
                window.width(),
                window.height(),
                adw::StyleManager::default().is_high_contrast()
            );
            let until = std::time::Instant::now() + std::time::Duration::from_secs(90);
            while chosen.borrow().len() == 2 {
                assert!(window.is_visible(), "manual drive review cancelled");
                assert!(
                    std::time::Instant::now() < until,
                    "manual drive review timed out"
                );
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(entered.get(), "expected Tab on A and Enter on B");
        } else {
            window.emit_move_focus(gtk::DirectionType::TabForward);
        }
        if let Some(path) = std::env::var_os("CIRROVE_DRIVE_CHOICE_SNAPSHOT") {
            // Let the focus transition settle before capturing the frame.
            let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while std::time::Instant::now() < until {
                while glib::MainContext::default().pending() {
                    glib::MainContext::default().iteration(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            eprintln!(
                "drive page {}x{} high contrast {}",
                window.width(),
                window.height(),
                adw::StyleManager::default().is_high_contrast()
            );
            let snapshot = gtk::Snapshot::new();
            gtk::WidgetPaintable::new(Some(&window)).snapshot(
                &snapshot,
                window.width() as f64,
                window.height() as f64,
            );
            window
                .renderer()
                .expect("renderer")
                .render_texture(snapshot.to_node().expect("snapshot"), None)
                .save_to_png(Path::new(&path))
                .expect("drive screenshot");
        }
        assert!(second.is_focus());
        for (row, drive) in [first, second.clone()].iter().zip(&long) {
            let label = detail_label(row.upcast_ref(), &drive.id).expect("complete drive ID");
            let bounds = label.compute_bounds(&window).expect("label allocation");
            assert!(!label.layout().is_ellipsized());
            assert!(
                bounds.x() >= -1.0 && bounds.x() + bounds.width() <= window.width() as f32 + 1.0
            );
            let (width, height) = label.layout().pixel_size();
            assert!(width <= label.width() + 1 && height <= label.height() + 1);
        }
        if !manual {
            window.emit_activate_focus();
        }
        assert_eq!(chosen.borrow().last(), Some(&long[1].id));
        window.close();
    }

    fn detail_label(widget: &gtk::Widget, id: &str) -> Option<gtk::Label> {
        if let Some(label) = widget.downcast_ref::<gtk::Label>()
            && label.text().contains(id)
        {
            return Some(label.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(label) = detail_label(&current, id) {
                return Some(label);
            }
            child = current.next_sibling();
        }
        None
    }

    fn pump_for(duration: std::time::Duration) {
        let until = std::time::Instant::now() + duration;
        while std::time::Instant::now() < until {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn capture_widget_bytes(
        widget: &gtk::Widget,
        window: &adw::ApplicationWindow,
    ) -> Option<Vec<u8>> {
        let width = widget.width().max(1);
        let height = widget.height().max(1);
        let snapshot = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(widget)).snapshot(&snapshot, width as f64, height as f64);
        let node = snapshot.to_node()?;
        let texture = window.renderer()?.render_texture(node, None);
        Some(texture.save_to_png_bytes().to_vec())
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn second_busy_cycle_keeps_spinner_animating() {
        adw::init().expect("display");
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(true);
        }
        let window = adw::ApplicationWindow::builder()
            .default_width(480)
            .default_height(430)
            .content(&gtk::Label::new(Some("host")))
            .build();
        window.present();

        let spinner = super::super::BusySpinner::new();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.append(spinner.widget());
        row.append(&gtk::Button::with_label("Verify code"));
        let dialog = adw::Dialog::builder()
            .title("Sign in to iCloud again")
            .content_width(360)
            .content_height(220)
            .child(&row)
            .build();
        dialog.present(Some(&window));
        pump_for(std::time::Duration::from_millis(250));

        // First busy cycle (password submission), then idle while entering 2FA code.
        spinner.set_spinning(true);
        pump_for(std::time::Duration::from_millis(500));
        spinner.set_spinning(false);
        pump_for(std::time::Duration::from_millis(200));

        // Second busy cycle (2FA code confirmation + ~12s drive check / remount).
        spinner.set_spinning(true);
        pump_for(std::time::Duration::from_millis(450));

        let mut frames = std::collections::BTreeSet::new();
        for _ in 0..7 {
            pump_for(std::time::Duration::from_millis(95));
            if let Some(bytes) = capture_widget_bytes(spinner.widget(), &window) {
                frames.insert(bytes);
            }
        }
        dialog.close();
        window.close();
        assert!(
            frames.len() >= 2,
            "spinner froze on its second busy cycle: captured only {} distinct frame(s)",
            frames.len()
        );
    }
}
