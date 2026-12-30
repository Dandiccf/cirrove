use super::*;
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault};
use cirrove_plugin_protocol::{
    PluginCollectionChoice, RequestEnvelope, ResponseEnvelope, RpcRequest as Q, RpcResponse as R,
    SealedPluginSecrets, VerifiedPluginAccount, read_frame_sync, write_frame_sync,
};
use cirrove_service::accounts::Settings;
use futures_util::future::BoxFuture;
use secrecy::{ExposeSecret, SecretString};

mod plugin;

#[derive(Default)]
struct Vault(Mutex<std::collections::HashMap<String, SecretString>>);

impl CredentialVault for Vault {
    fn load<'a, 'b, 'f>(
        &'a self,
        key: &'b str,
    ) -> BoxFuture<'f, anyhow::Result<Option<SecretString>>>
    where
        'a: 'f,
        'b: 'f,
        Self: 'f,
    {
        Box::pin(async move { Ok(self.0.lock().unwrap().get(key).cloned()) })
    }
    fn save<'a, 'b, 'f>(
        &'a self,
        key: &'b str,
        value: SecretString,
    ) -> BoxFuture<'f, anyhow::Result<()>>
    where
        'a: 'f,
        'b: 'f,
        Self: 'f,
    {
        Box::pin(async move {
            self.0.lock().unwrap().insert(key.into(), value);
            Ok(())
        })
    }
    fn remove<'a, 'b, 'f>(&'a self, key: &'b str) -> BoxFuture<'f, anyhow::Result<()>>
    where
        'a: 'f,
        'b: 'f,
        Self: 'f,
    {
        Box::pin(async move {
            self.0.lock().unwrap().remove(key);
            Ok(())
        })
    }
}

pub fn serve() -> anyhow::Result<()> {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    loop {
        let (RequestEnvelope { id, request }, payload) = read_frame_sync(&mut input)?;
        let shutdown = matches!(request, Q::Shutdown);
        let response = match request {
            Q::Handshake {
                protocol_version,
                provider_id,
                ..
            } => R::HandshakeOk {
                protocol_version,
                provider_id,
                deletion: Default::default(),
            },
            Q::VerifyAccount { config, .. } => {
                anyhow::ensure!(!config.contains_key("key") && config["region"] == "eu");
                let secrets = SealedPluginSecrets::decode(&payload)?;
                let choices = match secrets.0["key"].expose_secret() {
                    "wait-for-cancel" => continue,
                    " single " => vec!["first"],
                    "multiple" | "updated" => vec!["first", "second&last"],
                    _ => anyhow::bail!("unexpected fixture credential"),
                };
                R::VerifiedAccount {
                    account: VerifiedPluginAccount {
                        account_subject: "subject".into(),
                        display_account: "Fixture".into(),
                        tenant_id: String::new(),
                        collections: choices
                            .into_iter()
                            .map(|id| PluginCollectionChoice {
                                collection: cirrove_core::CollectionInfo {
                                    id: id.into(),
                                    name: "Same <name>".into(),
                                    drive_type: "fixture".into(),
                                    web_url: String::new(),
                                },
                                root_id: format!("{id}-root"),
                            })
                            .collect(),
                    },
                    has_updated_secret_payload: false,
                }
            }
            Q::Node { scope, id } if id == format!("{}-root", scope.collection) => R::NodeOk {
                node: cirrove_core::Node {
                    id,
                    name: "root".into(),
                    parent_id: None,
                    kind: cirrove_core::NodeKind::Folder,
                    size: 0,
                    etag: None,
                    content_version: None,
                    modified_unix: 1,
                    target: None,
                    package: false,
                },
            },
            Q::Shutdown | Q::Cancel { .. } => R::Ack,
            _ => anyhow::bail!("unexpected fixture request"),
        };
        write_frame_sync(&mut output, &ResponseEnvelope { id, response }, &[])?;
        if shutdown {
            return Ok(());
        }
    }
}

pub fn connect_and_manage() {
    isolated("writable");
}
pub fn read_only_form() {
    isolated("readonly");
}

// GLib caches HOME. Re-exec before GTK starts so even the suggested mount is private.
fn isolated(mode: &str) {
    let home = tempfile::tempdir().unwrap();
    assert!(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--plugin-window", mode])
            .env("HOME", home.path())
            .status()
            .unwrap()
            .success()
    );
}

pub fn scenario(writable: bool) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let bundle = tmp.path().join("bundle");
    plugin::bundle(&bundle, "ext.test.store", writable);
    if writable {
        cirrove_service::accounts::plugin::install(&state, &bundle).unwrap();
    }
    if !writable {
        let broken = tmp.path().join("broken");
        plugin::bundle(&broken, "ext.test.broken", false);
        cirrove_service::accounts::plugin::install(&state, &broken).unwrap();
        std::fs::remove_file(broken.join("run")).unwrap();
    }
    let sample = demo::snapshot().unwrap();
    let service = fake_service(&runtime, tmp.path(), sample.status.unwrap());
    let app = application("PluginSetup");
    let vault = Arc::new(Vault::default());
    let ui = Window::new_with_plugin_services(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: service.socket.clone(),
        },
        vault.clone(),
        Box::new(move |_, selected| selected(gio::File::for_path(&bundle))),
    );
    let window = ui.window.upgrade().unwrap();
    let root = window.upcast_ref();
    let saved = || Settings::load(&state).unwrap().accounts;
    let connect = |label: &str, key: &str| {
        pump_until("connect action", || {
            button(root, "Connect a drive").is_some()
        });
        button(root, "Connect a drive").unwrap().emit_clicked();
        pump_until("plugin discovery", || {
            action_row(root, "Install plugin folder…").is_some_and(|row| row.is_sensitive())
        });
        if !writable {
            ActionRowExt::activate(&action_row(root, "Install plugin folder…").unwrap());
            pump_until("new plugin selected", || {
                provider_selector(root).is_some_and(|row| row.selected() >= 5 && row.is_sensitive())
            });
        }
        assert!(
            action_row(root, "Install plugin folder…")
                .unwrap()
                .is_visible()
        );
        let provider = provider_selector(root).unwrap();
        let model = provider
            .model()
            .unwrap()
            .downcast::<gtk::StringList>()
            .unwrap();
        let index = (5..model.n_items())
            .find(|&i| model.string(i).unwrap().contains("ext.test.store"))
            .unwrap();
        assert!(model.string(index).unwrap().contains("Store & Archive"));
        if writable {
            provider.set_selected(index);
        } else {
            assert_eq!(provider.selected(), index);
        }
        let changes = action_row(root, "Allow changes")
            .unwrap()
            .downcast::<adw::SwitchRow>()
            .unwrap();
        assert!(!changes.is_active());
        assert_eq!(changes.is_sensitive(), writable);
        assert!(!entry_row(root, "Tenant (optional)").unwrap().is_visible());
        pump_until("connect button", || button(root, "Connect").is_some());
        let connect = button(root, "Connect").unwrap();
        let secret = entry_row(root, "Key & password").unwrap();
        assert!(secret.is::<adw::PasswordEntryRow>() && secret.text().is_empty());
        assert_eq!(entry_row(root, "Region").unwrap().text(), "eu");
        entry_row(root, "Name").unwrap().set_text(label);
        let endpoint = entry_row(root, "HTTPS endpoint").unwrap();
        assert_eq!(
            endpoint.tooltip_text().as_deref(),
            Some("https://example.invalid")
        );
        entry_row(root, "Prefix (optional)")
            .unwrap()
            .set_text("fixture-prefix");
        endpoint.set_text("https://example.invalid");
        assert!(!connect.is_sensitive());
        secret.set_text(key);
        endpoint.set_text("   ");
        assert!(!connect.is_sensitive());
        endpoint.set_text(" https://example.invalid ");
        pump_until("valid folder", || connect.is_sensitive());
        if !writable {
            let occupied = glib::home_dir().join("Cloud/Cirrove-Occupied");
            std::fs::create_dir_all(&occupied).unwrap();
            std::fs::write(occupied.join("keep"), b"fixture").unwrap();
            entry_row(root, "Name").unwrap().set_text("Occupied");
            pump_until("nonempty mount refused", || {
                !connect.is_sensitive()
                    && action_row(root, "Folder in Files")
                        .unwrap()
                        .has_css_class("error")
            });
        }
        if writable {
            connect.emit_clicked();
        }
    };
    connect("Multi", "multiple");
    if writable {
        pump_until("collection chooser", || displays_text(root, "second&last"));
        assert!(saved().is_empty() && vault.0.lock().unwrap().is_empty());
        let detail = mapped_labels(root)
            .into_iter()
            .find(|l| l.text() == "second&last")
            .unwrap();
        assert!(no_added_hyphens(&detail));
        let row = detail
            .ancestor(adw::ActionRow::static_type())
            .unwrap()
            .downcast::<adw::ActionRow>()
            .unwrap();
        assert!(displays_text(row.upcast_ref(), "Same <name>"));
        ActionRowExt::activate(&row);
        pump_until("first account", || {
            ui.current().is_some_and(|v| v.accounts.len() == 1) && window.visible_dialog().is_none()
        });
        let account = saved().remove(0);
        assert_eq!(account.drive.id, "second&last");
        let AppRegistration::Plugin { config, .. } = account.registration else {
            panic!()
        };
        assert!(!config.contains_key("key"));
        assert_eq!(config["endpoint"], "https://example.invalid");
        expand_all(root);
        pump_until("proactive sign-in", || {
            button(root, "Update credentials…").is_some()
        });
        button(root, "Update credentials…").unwrap().emit_clicked();
        pump_until("rotation form", || {
            button(root, "Update credentials").is_some()
        });
        let endpoint = entry_row(root, "HTTPS endpoint").unwrap();
        assert_eq!(endpoint.text(), "https://example.invalid");
        assert!(!endpoint.is_editable());
        assert!(!entry_row(root, "Region").unwrap().is_editable());
        assert!(!entry_row(root, "Prefix (optional)").unwrap().is_editable());
        assert_eq!(
            entry_row(root, "Prefix (optional)").unwrap().text(),
            "fixture-prefix"
        );
        let secret = entry_row(root, "Key & password").unwrap();
        assert!(secret.text().is_empty());
        secret.set_text("updated");
        button(root, "Update credentials").unwrap().emit_clicked();
        pump_until("credentials updated", || window.visible_dialog().is_none());
        let updated = saved().remove(0);
        assert_ne!(updated.credential_id, account.credential_id);
        {
            let entries = vault.0.lock().unwrap();
            assert_eq!(entries.len(), 1);
            let secrets = SealedPluginSecrets::decode(
                entries[&updated.credential_id].expose_secret().as_bytes(),
            )
            .unwrap();
            assert!(secrets.0["key"].expose_secret() == "updated");
        }
        for (action, mode) in [
            ("Allow changes", AccessMode::ReadWrite),
            ("Make read-only", AccessMode::ReadOnly),
        ] {
            pump_until(action, || {
                button(root, action).is_some_and(|b| b.is_sensitive())
            });
            button(root, action).unwrap().emit_clicked();
            pump_until("access changed", || saved()[0].access == mode);
        }
        {
            let mut status = service.response.lock().unwrap();
            let drive = &mut status.accounts[0];
            drive.provider = "ext.test.store".into();
            drive.account_id.clone_from(&updated.id);
            drive.drive_id.clone_from(&updated.drive.id);
            drive.root_id.clone_from(&updated.root_id);
            drive.mount_path.clone_from(&updated.mount_path);
            drive.account.clone_from(&updated.identity.username);
            drive.tenant.clone_from(&updated.identity.tenant_id);
            drive.state = "sign_in_required".into();
        }
        ui.refresh();
        pump_until("expired session", || {
            button(root, "Sign in again").is_some_and(|b| b.is_sensitive())
        });
        assert!(button(root, "Update credentials…").is_none());
        let before = saved().remove(0).credential_id;
        button(root, "Sign in again").unwrap().emit_clicked();
        pump_until("recovery form", || {
            button(root, "Update credentials").is_some()
        });
        let secret = entry_row(root, "Key & password").unwrap();
        assert!(secret.text().is_empty());
        secret.set_text("wait-for-cancel");
        let update = button(root, "Update credentials").unwrap();
        update.emit_clicked();
        assert!(!update.is_sensitive() && secret.text().is_empty());
        window.visible_dialog().unwrap().close();
        pump_until("cancel rotation", || {
            window.visible_dialog().is_none()
                && button(root, "Sign in again").is_some_and(|b| b.is_sensitive())
        });
        assert_eq!(saved()[0].credential_id, before);
        connect("Single", " single ");
        pump_until("single collection auto-finished", || {
            saved().len() == 2 && window.visible_dialog().is_none()
        });
        assert_eq!(saved()[1].drive.id, "first");
    }
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}
