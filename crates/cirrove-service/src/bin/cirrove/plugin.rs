use anyhow::{Context, Result, ensure};
use cirrove_auth::DesktopVault;
use cirrove_plugin_host::{SandboxPolicy, TrustedPlugin, VerifyOptions};
use cirrove_service::accounts::plugin::{self, Connection, Fields};
use clap::{Args, Subcommand};
use serde_json::json;
use std::{
    io::{BufRead, IsTerminal, Read},
    path::{Path, PathBuf},
};

#[derive(Subcommand)]
pub(super) enum Action {
    /// List trusted user and system plugins and recheck executable pins.
    List {
        #[arg(long)]
        state_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Trust a reviewed plugin in place and pin its executable digest.
    Install {
        dir: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Run third-party code with a read-only test account. Review it first.
    Verify {
        dir: PathBuf,
        #[command(flatten)]
        fields: Input,
        #[arg(long)]
        json: bool,
    },
    /// Forget a user installation without deleting the original directory.
    Remove {
        provider_id: String,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
}

#[derive(Args)]
pub(super) struct Connect {
    provider_id: String,
    #[arg(long)]
    label: String,
    #[arg(long)]
    mount_path: PathBuf,
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Required when the provider offers more than one collection.
    #[arg(long)]
    collection: Option<String>,
    #[arg(long)]
    write_access: bool,
    #[command(flatten)]
    fields: Input,
}

#[derive(Args)]
pub(super) struct Input {
    /// Set a public configuration field.
    #[arg(long, value_name = "KEY=VALUE")]
    field: Vec<String>,
    /// Visible in process arguments and shell history. Prefer --secret-stdin.
    #[arg(long, value_name = "KEY=VALUE")]
    secret: Vec<String>,
    /// Read a secret from the named environment variable.
    #[arg(long, value_name = "KEY=VARIABLE")]
    secret_env: Vec<String>,
    /// Read one line per key from standard input, in flag order.
    #[arg(long, value_name = "KEY")]
    secret_stdin: Vec<String>,
}

impl Input {
    fn read(self) -> Result<Fields> {
        let mut fields = Fields::default();
        for arg in self.field {
            let (key, value) = arg.split_once('=').context("expected --field KEY=VALUE")?;
            ensure!(
                fields.config.insert(key.into(), value.into()).is_none(),
                "duplicate public field"
            );
        }
        let mut insert = |key: &str, value: String| -> Result<()> {
            ensure!(
                !key.is_empty()
                    && !fields.config.contains_key(key)
                    && fields.secrets.0.insert(key.into(), value.into()).is_none(),
                "invalid or duplicate secret field"
            );
            Ok(())
        };
        for arg in self.secret {
            let (key, value) = arg.split_once('=').context("expected --secret KEY=VALUE")?;
            insert(key, value.to_owned())?;
        }
        for arg in self.secret_env {
            let (key, var) = arg
                .split_once('=')
                .context("expected --secret-env KEY=VARIABLE")?;
            insert(
                key,
                std::env::var(var).map_err(|_| anyhow::anyhow!("secret variable unavailable"))?,
            )?;
        }
        if !self.secret_stdin.is_empty() {
            let mut input = std::io::stdin().lock();
            for key in self.secret_stdin {
                if input.is_terminal() {
                    insert(&key, rpassword::prompt_password("Plugin secret: ")?)?;
                    continue;
                }
                let mut line = String::new();
                let n = input.by_ref().take(65537).read_line(&mut line)?;
                ensure!(
                    (1..=65536).contains(&n),
                    "missing or oversized secret input"
                );
                if line.ends_with('\n') {
                    line.pop();
                    if line.ends_with('\r') {
                        line.pop();
                    }
                }
                insert(&key, line)?;
            }
        }
        Ok(fields)
    }
}

fn state(dir: Option<PathBuf>) -> Result<PathBuf> {
    dir.map_or_else(cirrove_service::state_dir, Ok)
}

pub(super) async fn run(action: Action) -> Result<()> {
    match action {
        Action::Install { dir, state_dir } => {
            let entry = plugin::install(&state(state_dir)?, &dir)?;
            println!("Installed {}  SHA-256 {}", entry.provider_id, entry.sha256);
        }
        Action::Remove {
            provider_id,
            state_dir,
        } => {
            plugin::remove(&state(state_dir)?, &provider_id)?;
            println!("Removed {provider_id} from the user registry");
        }
        Action::List { state_dir, json } => {
            let plugins = plugin::installed(&state(state_dir)?)?;
            if json {
                let entries: Vec<_> = plugins
                    .iter()
                    .map(|p| {
                        json!({
                            "provider_id":p.entry().provider_id,
                            "display_name":p.manifest().display_name,
                            "plugin_version":p.manifest().plugin_version,
                            "sha256":p.entry().sha256,
                            "enabled":p.entry().enabled,
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string(&entries)?);
            } else {
                for p in plugins {
                    println!(
                        "{}  {}  SHA-256 {}",
                        p.entry().provider_id,
                        p.manifest().display_name.escape_default(),
                        p.entry().sha256
                    );
                }
            }
        }
        Action::Verify { dir, fields, json } => {
            let plugin = TrustedPlugin::for_verification(&dir)?;
            let mut fields = fields.read()?;
            fields.prepare(plugin.manifest())?;
            let report = plugin
                .verify_conformance(VerifyOptions {
                    policy: SandboxPolicy::AutoPreferBubblewrap,
                    config: fields.config,
                    secrets: fields.secrets,
                    ..Default::default()
                })
                .await?;
            if json {
                println!(
                    "{}",
                    json!({"provider_id":report.provider_id,"isolation":format!("{:?}",report.isolation),"checks":report.checks})
                );
            } else {
                println!(
                    "Verified {} with {:?} isolation, {} checks passed",
                    report.provider_id,
                    report.isolation,
                    report.checks.len()
                );
            }
        }
    }
    Ok(())
}

pub(super) async fn connect(args: Connect, socket: Option<&Path>) -> Result<()> {
    let account = plugin::connect_with_socket(
        &state(args.state_dir)?,
        Connection {
            provider_id: args.provider_id,
            label: args.label,
            mount_path: args.mount_path,
            collection: args.collection,
            access: super::connection_access(args.write_access),
            fields: args.fields.read()?,
        },
        &DesktopVault,
        socket,
    )
    .await?;
    println!(
        "Connected {} ({})",
        account.label,
        super::access_name(account.access)
    );
    Ok(())
}
