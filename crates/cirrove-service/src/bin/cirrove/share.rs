//! `cirrove share`: inspect cloud sharing options, open the provider's sharing
//! page, launch the native Manage Sharing dialog, or create a confirmed link.
use anyhow::{Context, Result, bail};
use cirrove_core::sharing::validate_expiration;
use cirrove_service::sharing::{
    self, CreateShareLinkRequest, ItemSharingReply, ShareAccess, ShareAudience,
};
use clap::ValueEnum;
use std::{
    io::{BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AudienceArg {
    Anyone,
    Organization,
}

impl From<AudienceArg> for ShareAudience {
    fn from(value: AudienceArg) -> Self {
        match value {
            AudienceArg::Anyone => Self::Anyone,
            AudienceArg::Organization => Self::Organization,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AccessArg {
    View,
    Edit,
}

impl From<AccessArg> for ShareAccess {
    fn from(value: AccessArg) -> Self {
        match value {
            AccessArg::View => Self::View,
            AccessArg::Edit => Self::Edit,
        }
    }
}

pub struct ShareCommandOptions {
    pub print_only: bool,
    pub status: bool,
    pub json: bool,
    pub create_link: bool,
    pub audience: Option<AudienceArg>,
    pub access: Option<AccessArg>,
    pub expires: Option<String>,
    pub yes: bool,
    pub dialog: bool,
}

fn audience_name(audience: ShareAudience) -> &'static str {
    match audience {
        ShareAudience::Organization => "organization",
        ShareAudience::Anyone => "anyone",
    }
}

fn access_name(access: ShareAccess) -> &'static str {
    match access {
        ShareAccess::View => "view",
        ShareAccess::Edit => "edit",
    }
}

fn grant_summary(audience: ShareAudience, access: ShareAccess, expires: Option<&str>) -> String {
    let who = match (audience, access) {
        (ShareAudience::Anyone, ShareAccess::View) => "Anyone with this link can view the item.",
        (ShareAudience::Anyone, ShareAccess::Edit) => "Anyone with this link can edit the item.",
        (ShareAudience::Organization, ShareAccess::View) => {
            "People in your organization with this link can view the item."
        }
        (ShareAudience::Organization, ShareAccess::Edit) => {
            "People in your organization with this link can edit the item."
        }
    };
    match expires {
        Some(date) => format!("{who} Expires on {date}."),
        None => format!("{who} No expiration date."),
    }
}

fn open_browser(url: &str) -> Result<()> {
    for (program, arguments) in [("gio", &["open"][..]), ("xdg-open", &[])] {
        let started = Command::new(program)
            .args(arguments)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if started.is_ok_and(|status| status.success()) {
            return Ok(());
        }
    }
    bail!("no browser could be started, repeat with --print-only to show the address")
}

fn launch_desktop_dialog(socket: &Path, resolved_path: &Path) -> Result<()> {
    let args = [
        "--socket",
        socket.to_str().context("socket path is not valid UTF-8")?,
        "--share",
        resolved_path
            .to_str()
            .context("target path is not valid UTF-8")?,
    ];
    match Command::new("cirrove-desktop").args(args).status() {
        Ok(status) if status.success() => return Ok(()),
        Ok(_) => bail!("cirrove-desktop exited unsuccessfully"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).context("could not start cirrove-desktop"),
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("cirrove-desktop");
        if sibling.is_file() {
            let status = Command::new(sibling)
                .args(args)
                .status()
                .context("could not start cirrove-desktop")?;
            if status.success() {
                return Ok(());
            }
            bail!("cirrove-desktop exited unsuccessfully");
        }
    }
    bail!("cirrove-desktop is not installed; install cirrove-desktop or run without --dialog")
}

fn print_status(
    label: &str,
    provider: &str,
    reply: &ItemSharingReply,
    as_json: bool,
) -> Result<()> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(reply)?);
        return Ok(());
    }
    println!(
        "Item: {}",
        reply.item_name.as_deref().unwrap_or("(unnamed)")
    );
    println!("Account: {label} ({provider})");
    if let Some(url) = reply.url.as_deref() {
        println!("Sharing page: {url}");
    }
    if let Some(native) = &reply.native {
        let audiences: Vec<&str> = native
            .audiences
            .iter()
            .copied()
            .map(audience_name)
            .collect();
        let access: Vec<&str> = native
            .access_levels
            .iter()
            .copied()
            .map(access_name)
            .collect();
        println!("Native link creation: available");
        println!("Audiences: {}", audiences.join(", "));
        println!("Access levels: {}", access.join(", "));
        let expiration = match (
            native.supports_expiration,
            native.expiration_required,
            native.max_expiration_days,
        ) {
            (false, _, _) => "not supported".to_owned(),
            (true, true, Some(days)) => format!("required (max {days} days)"),
            (true, true, None) => "required".to_owned(),
            (true, false, Some(days)) => format!("optional (max {days} days)"),
            (true, false, None) => "optional".to_owned(),
        };
        println!("Expiration: {expiration}");
    } else {
        println!("Native link creation: unavailable");
        if let Some(restriction) = reply.restriction.as_deref() {
            println!("Restriction: {restriction}");
        }
    }
    Ok(())
}

pub async fn run(socket: &Path, path: &Path, options: ShareCommandOptions) -> Result<()> {
    let daemon_status = cirrove_service::status(socket).await?;
    let (resolved_path, request) = sharing::select_mounted_path(&daemon_status, path)?;

    if options.dialog {
        let _: PathBuf = resolved_path.clone();
        return launch_desktop_dialog(socket, &resolved_path);
    }

    let reply = sharing::item_sharing(socket, &request).await?;
    let page_url = reply
        .url
        .clone()
        .context("service returned no verified sharing page")?;

    if options.status || (options.json && !options.create_link && !options.print_only) {
        return print_status(
            &request.selection.label,
            &request.selection.provider,
            &reply,
            options.json,
        );
    }

    if options.create_link {
        let Some(native) = reply.native else {
            if let Some(restriction) = reply.restriction {
                bail!("{restriction}");
            }
            bail!("native sharing link creation is not available for this item");
        };
        let audience = match options.audience {
            Some(chosen) => ShareAudience::from(chosen),
            None => *native
                .audiences
                .first()
                .context("provider offered no sharing audiences")?,
        };
        if !native.audiences.contains(&audience) {
            bail!(
                "audience '{}' is not available for this item",
                audience_name(audience)
            );
        }
        let access = match options.access {
            Some(chosen) => ShareAccess::from(chosen),
            None => {
                if native.access_levels.contains(&ShareAccess::View) {
                    ShareAccess::View
                } else {
                    *native
                        .access_levels
                        .first()
                        .context("provider offered no sharing access levels")?
                }
            }
        };
        if !native.access_levels.contains(&access) {
            bail!(
                "access '{}' is not available for this item",
                access_name(access)
            );
        }
        if let Err(err) = validate_expiration(
            options.expires.as_deref(),
            native.supports_expiration,
            native.expiration_required,
            native.max_expiration_days,
            SystemTime::now(),
        ) {
            let refusal: sharing::Refusal = err.into();
            bail!("{refusal}");
        }

        let item_name = reply.item_name.as_deref().unwrap_or(request.path.as_str());
        let summary = grant_summary(audience, access, options.expires.as_deref());
        eprintln!("Item: {item_name}");
        eprintln!(
            "Provider: {} ({})",
            request.selection.provider, request.selection.label
        );
        eprintln!("Audience: {}", audience_name(audience));
        eprintln!("Access: {}", access_name(access));
        eprintln!(
            "Expiration: {}",
            options.expires.as_deref().unwrap_or("none")
        );
        eprintln!("Summary: {summary}");

        if !options.yes {
            if !std::io::stdin().is_terminal() {
                bail!("refusing to create a sharing link on non-interactive input without --yes");
            }
            eprint!("Create this sharing link? [y/N]: ");
            std::io::stderr().flush()?;
            let mut answer = String::new();
            std::io::stdin().lock().read_line(&mut answer)?;
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                bail!("sharing link creation cancelled");
            }
        }

        let pinned_server = reply.server.clone();
        let created = sharing::create_share_link(
            socket,
            &CreateShareLinkRequest {
                selection: request.selection,
                path: request.path,
                confirmation: native.confirmation,
                audience,
                access,
                expires_on: options.expires,
            },
            pinned_server.as_deref(),
        )
        .await?;
        if options.json {
            println!("{}", serde_json::json!({"url": created.as_str()}));
        } else {
            println!("{created}");
        }
        return Ok(());
    }

    if options.print_only {
        println!("{page_url}");
        return Ok(());
    }
    open_browser(&page_url)?;
    println!("opened sharing in the browser");
    Ok(())
}
