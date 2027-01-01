use anyhow::{Context, Result, bail};

#[path = "cirrove/open_in_browser.rs"]
mod open_in_browser;
#[path = "cirrove/plugin.rs"]
mod plugin;
#[path = "cirrove/share.rs"]
mod share;
#[path = "cirrove/update.rs"]
mod update;

async fn require_abandon_capability(socket: &std::path::Path, verb: &str) -> Result<()> {
    if cirrove_service::capabilities(socket)
        .await?
        .capabilities
        .get(verb)
        != Some(&1)
    {
        bail!("this service does not support the requested native Stage recovery action");
    }
    Ok(())
}
fn show_native_abandonment(
    input: &cirrove_service::native_abandon::NativeAbandonRequest,
    receipt: &cirrove_service::native_abandon::NativeAbandonReceipt,
) -> Result<()> {
    if receipt.operation != input.operation
        || receipt.account_id != input.expected_account_id
        || receipt.original.id == receipt.retained_stage.id
    {
        bail!("abandonment receipt binding changed");
    }
    println!(
        "Local abandonment recorded [{}]. Original {:?} and staged document {:?} were active when checked. No document was deleted or moved; current cloud state may differ.",
        receipt.operation, receipt.original.id, receipt.retained_stage.id
    );
    println!(
        "Saved archive and encrypted checkpoint remain retained. Export the saved archive with export-save using this operation UUID. The retained stage is not a confirmed Trash backup."
    );
    Ok(())
}

async fn follow_native_replacement(
    socket: &std::path::Path,
    label: &str,
    account: &str,
    initial: &cirrove_service::jobs::Job,
    expected_operation: Option<uuid::Uuid>,
    selected: Option<(String, String)>,
) -> Result<()> {
    let following = async {
        let mut operation = expected_operation;
        let mut original = initial.native_replace.as_ref().map(|p| p.original.clone());
        loop {
            let snapshot = cirrove_service::status(socket).await.context("replacement observation lost; use list-native-replacements before submitting again")?;
            let job = snapshot
                .accounts
                .iter()
                .filter(|a| a.label == label && a.account_id == account)
                .flat_map(|a| &a.jobs)
                .find(|j| j.id == initial.id)
                .context("replacement observer unavailable; use retained-operation discovery")?;
            if job.kind != cirrove_service::jobs::JobKind::ReplaceNativePackage
                || job.native_import.is_some()
                || job.native_trash.is_some()
                || job.export.is_some()
                || job.working_export.is_some()
            {
                bail!("unexpected replacement job");
            }
            if let Some(progress) = &job.native_replace {
                if operation.is_some_and(|op| op != progress.operation)
                    || original.as_ref().is_some_and(|n| n != &progress.original)
                    || selected.as_ref().is_some_and(|(id, etag)| {
                        &progress.original.id != id || progress.original.etag.as_ref() != Some(etag)
                    })
                {
                    bail!("replacement operation or selected original changed");
                }
                if operation.is_none() {
                    eprintln!("Queued replacement operation {}", progress.operation);
                }
                operation = Some(progress.operation);
                original = Some(progress.original.clone());
            }
            if job.state == cirrove_service::jobs::JobState::Succeeded {
                let receipt = job
                    .native_replace
                    .as_ref()
                    .context("replacement receipt missing")?;
                let current = receipt
                    .current
                    .as_ref()
                    .context("replacement current identity missing")?;
                let backup = receipt
                    .recovery
                    .as_ref()
                    .context("replacement recovery receipt missing")?;
                if operation != Some(receipt.operation)
                    || current.id == receipt.original.id
                    || backup.id != receipt.original.id
                    || current.parent_id != receipt.original.parent_id
                    || current.name != receipt.original.name
                    || backup.parent_id.as_deref()
                        != Some("FOLDER::com.apple.CloudDocs::TRASH_ROOT")
                    || backup.name != receipt.original.name
                    || backup.size != receipt.original.size
                    || [current, backup].iter().any(|n| {
                        n.kind != cirrove_core::NodeKind::Folder
                            || !n.package
                            || n.target.is_some()
                            || n.content_version.is_some()
                            || n.etag.as_ref().is_none_or(String::is_empty)
                    })
                {
                    bail!("replacement completion identity mismatch");
                }
                println!(
                    "Replacement completed [{}]; new document {:?}. Original Trash receipt recorded; current recovery availability may differ.",
                    receipt.operation, current.id
                );
                return Ok(());
            }
            if !job.running() {
                bail!(
                    "{}",
                    job.issue
                        .as_deref()
                        .unwrap_or("replacement unconfirmed; inspect its retained operation")
                );
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    };
    tokio::select! {
        biased;
        _ = tokio::signal::ctrl_c() => {
            let _ = cirrove_service::stop_job(socket, &cirrove_service::StopJobRequest {label:label.into(),id:initial.id.clone()}).await;
            bail!("stopped watching; any queued replacement remains retained and may complete; use list-native-replacements if its ID was not received");
        }
        result = following => result,
    }
}

async fn follow_native_trash(
    socket: &std::path::Path,
    label: &str,
    account: &str,
    initial: &cirrove_service::jobs::Job,
    expected_operation: Option<uuid::Uuid>,
) -> Result<()> {
    let following = async {
        let mut operation = expected_operation;
        loop {
            let snapshot=cirrove_service::status(socket).await.context("native Trash observation lost; use list-native-trash with this account before submitting another removal")?;
            let current=snapshot.accounts.iter().filter(|a|a.label==label && a.account_id==account).flat_map(|a|&a.jobs).find(|job|job.id==initial.id).context("native Trash observer unavailable; use watch-native-trash with the retained operation")?;
            if current.kind != cirrove_service::jobs::JobKind::TrashNativeDocument {
                bail!("unexpected native Trash job");
            }
            if let Some(progress) = &current.native_trash {
                if progress.account_id != account
                    || operation.is_some_and(|op| op != progress.operation)
                {
                    bail!("native Trash account or operation changed");
                }
                if operation.is_none() {
                    eprintln!("Queued operation {}", progress.operation);
                    operation = Some(progress.operation);
                }
            }
            if current.state == cirrove_service::jobs::JobState::Succeeded {
                let receipt = current
                    .native_trash
                    .as_ref()
                    .context("native Trash receipt missing")?;
                if operation != Some(receipt.operation)
                    || !receipt.removal_receipt_recorded
                    || !receipt.metadata_absence_recorded
                {
                    bail!("native Trash completion is not confirmed");
                }
                println!(
                    "Recorded native Trash completion [{}]; historical receipt and metadata absence, current cloud state may differ",
                    receipt.operation
                );
                return Ok(());
            }
            if !current.running() {
                bail!(
                    "{}",
                    current
                        .issue
                        .as_deref()
                        .unwrap_or("native Trash is unconfirmed; inspect its retained operation")
                );
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    };
    tokio::select! {biased;
        _=tokio::signal::ctrl_c()=>{
            let _=cirrove_service::stop_job(socket,&cirrove_service::StopJobRequest{label:label.into(),id:initial.id.clone()}).await;
            bail!("stopped watching; any queued native Trash operation remains retained and may complete");
        }
        result=following=>result,
    }
}

async fn follow_native_import(
    socket: &std::path::Path,
    label: &str,
    initial: &cirrove_service::jobs::Job,
    expected_name: &str,
    expected_operation: Option<uuid::Uuid>,
    expected_account_id: Option<&str>,
) -> Result<()> {
    let following = async {
        let mut operation = expected_operation;
        loop {
            let state = cirrove_service::status(socket).await.context("import observation lost; inspect Cirrove jobs and retained operations before retrying")?;
            let current = state
                .accounts
                .iter()
                .filter(|a| {
                    a.label == label && expected_account_id.is_none_or(|id| a.account_id == id)
                })
                .flat_map(|a| &a.jobs)
                .find(|job| job.id == initial.id)
                .context(
                    "import result unavailable; inspect retained operations before retrying",
                )?;
            if current.kind != cirrove_service::jobs::JobKind::ImportNativePackage {
                bail!("unexpected import job");
            }
            if let Some(progress) = &current.native_import {
                if operation.is_some_and(|id| id != progress.operation) {
                    bail!("import operation changed");
                }
                if operation.is_none() {
                    eprintln!("Queued operation {}", progress.operation);
                    operation = Some(progress.operation);
                }
            }
            if current.state == cirrove_service::jobs::JobState::Succeeded {
                let receipt = current
                    .native_import
                    .as_ref()
                    .context("import receipt missing")?;
                let remote = receipt
                    .remote
                    .as_ref()
                    .context("verified document receipt missing")?;
                if remote.name != expected_name
                    || !remote.package
                    || remote.kind != cirrove_core::NodeKind::Folder
                {
                    bail!("unexpected imported document receipt");
                }
                println!(
                    "Verified native document import [{}]: {}",
                    receipt.operation, remote.name
                );
                break;
            }
            if !current.running() {
                bail!("{}", current.issue.as_deref().unwrap_or("native import is not confirmed; inspect the retained operation before retrying"));
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        Ok(())
    };
    tokio::select! { biased;
        _=tokio::signal::ctrl_c()=>{
            let _=cirrove_service::stop_job(socket,&cirrove_service::StopJobRequest{label:label.into(),id:initial.id.clone()}).await;
            bail!("stopped watching; the retained import may still finish and was not discarded");
        }
        result=following=>result,
    }
}

/// Recover one selected working generation through the daemon, with an exact receipt.
async fn active_working_export(
    socket: &std::path::Path,
    request: cirrove_service::ExportWorkingRequest,
) -> Result<()> {
    let reply = cirrove_service::export_working(socket, &request).await?;
    if let Some(refusal) = reply.refusal {
        bail!("{refusal}");
    }
    let initial = reply.job.context("working export was not accepted")?;
    eprintln!("Working export started [{}]", initial.id);
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    let mut stopping = false;
    loop {
        let status = tokio::select! {
            result = cirrove_service::status(socket) => result?,
            _ = &mut interrupt, if !stopping => {
                let reply = cirrove_service::stop_job(socket, &cirrove_service::StopJobRequest {
                    label: request.label.clone(), id: initial.id.clone(),
                }).await?;
                stopping = true;
                if reply.already_ended {
                    bail!("export finished before cancellation; inspect the destination because its receipt was dismissed");
                }
                continue;
            }
        };
        let current = status
            .accounts
            .iter()
            .filter(|account| request.label.is_empty() || account.label == request.label)
            .flat_map(|account| &account.jobs)
            .find(|job| job.id == initial.id)
            .context(
                "working export result unavailable; inspect the destination before retrying",
            )?;
        if current.state == cirrove_service::jobs::JobState::Succeeded {
            let receipt = request.confirmed_receipt(&initial, current)
                .context("working export receipt does not match the selected version; inspect the destination")?;
            println!("{}", serde_json::to_string_pretty(receipt)?);
            return Ok(());
        }
        if !current.running() {
            bail!(
                "{}",
                current
                    .issue
                    .as_deref()
                    .unwrap_or("working export did not complete")
            );
        }
        // A short interval also bounds interrupt handling when the previous poll finished.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Print what the daemon did, in a sentence rather than as JSON.
///
/// A refusal is an ordinary outcome here, not a crash: the exit status says the
/// request was not carried out, and the message says why in words the caller can
/// act on -- free space, unpin something, raise the budget.
fn report_pin(reply: &cirrove_service::PinReply) -> Result<()> {
    report_pin_change("pinned", reply)
}
/// Watch a job to its end, saying where it has got to while it runs.
///
/// `cirrove pin` answers a question whose answer is "it is kept offline now", so
/// the command waits even though the daemon no longer does. The waiting is the
/// caller's to skip -- Ctrl-C leaves the daemon keeping the folder, which is
/// what someone who walked away wanted.
///
/// Progress goes to standard error so a script reading standard output sees the
/// one sentence it always saw.
async fn follow_job(socket: &std::path::Path, label: &str, id: &str) -> Result<Option<String>> {
    let mut last = String::new();
    loop {
        let status = cirrove_service::status(socket).await?;
        let job = status
            .accounts
            .iter()
            .filter(|account| label.is_empty() || account.label == label)
            .flat_map(|account| account.jobs.iter())
            .find(|job| job.id == id)
            .cloned();
        let Some(job) = job else {
            // Gone from the register is the daemon saying it did what it was
            // asked: a job that ended badly stays there carrying why.
            return Ok(None);
        };
        if !job.running() {
            return Ok(Some(match (&job.state, &job.issue) {
                (cirrove_service::jobs::JobState::Stopped, _) => format!(
                    "stopped keeping {} offline after {} of {} files",
                    job.name, job.files_done, job.files_total
                ),
                (_, Some(issue)) => format!(
                    "kept {} of {} files of {} offline, then gave up: {issue}",
                    job.files_done, job.files_total, job.name
                ),
                (_, None) => format!(
                    "kept {} of {} files of {} offline",
                    job.files_done, job.files_total, job.name
                ),
            }));
        }
        let line = format!(
            "  keeping {} offline: {} of {} files, {} of {}",
            job.name,
            job.files_done,
            job.files_total,
            cirrove_service::human_bytes(job.bytes_done),
            cirrove_service::human_bytes(job.bytes_total)
        );
        if line != last {
            eprintln!("{line}");
            last = line;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

/// Quote opaque IDs in the argument hint, including OneDrive's exclamation marks.
fn pin_argument(id: &str) -> String {
    if !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        id.to_owned()
    } else {
        format!("'{}'", id.replace('\'', "'\\''"))
    }
}

/// `unpin` used to report through `report_pin` and say "pinned", which is the
/// one word an unpin must not say.
fn report_pin_change(verb: &str, reply: &cirrove_service::PinReply) -> Result<()> {
    if let Some(refusal) = &reply.refusal {
        bail!("{refusal}");
    }
    let mut line = format!("{verb} {}", reply.item);
    if reply.files > 1 {
        line.push_str(&format!(", {} files", reply.files));
    }
    if reply.reserved > 0 {
        line.push_str(&format!(", {} bytes reserved", reply.reserved));
    }
    if !reply.complete {
        line.push_str(
            "; part of this folder is not indexed yet and will be kept as it is discovered",
        );
    }
    println!("{line}");
    Ok(())
}
use cirrove_core::{
    CancellationToken, Change, ChangePage, Checkpoint, Cursor, Node, NodeKind, Scope,
};
use cirrove_icloud::{ICloudReadSession, SignInStep};
use cirrove_onedrive::{OneDrive, StaticToken};
use cirrove_service::{private_dir, refresh, socket_path, state_dir, status};
use cirrove_store::Store;
use clap::{Parser, Subcommand};
use secrecy::SecretString;
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    sync::Arc,
};

fn reauth_access(write_access: bool, read_only: bool) -> Option<cirrove_auth::AccessMode> {
    match (write_access, read_only) {
        (true, _) => Some(cirrove_auth::AccessMode::ReadWrite),
        (_, true) => Some(cirrove_auth::AccessMode::ReadOnly),
        _ => None,
    }
}

fn connection_access(write_access: bool) -> cirrove_auth::AccessMode {
    if write_access {
        cirrove_auth::AccessMode::ReadWrite
    } else {
        cirrove_auth::AccessMode::ReadOnly
    }
}

fn microsoft_client_id_help() -> String {
    if cirrove_auth::microsoft::uses_public_client_id() {
        format!(
            "Optional Microsoft Entra application (client) ID; defaults to Cirrove's public app ({}, cirrove.org).",
            cirrove_auth::microsoft::default_client_id()
        )
    } else {
        format!(
            "Optional Microsoft Entra application (client) ID; defaults to this build's configured app ({}).",
            cirrove_auth::microsoft::default_client_id()
        )
    }
}

fn microsoft_registration(
    client_id: Option<String>,
    tenant: String,
) -> cirrove_auth::AppRegistration {
    cirrove_auth::AppRegistration::Microsoft {
        client_id: client_id.map_or_else(
            || cirrove_auth::microsoft::default_client_id().to_owned(),
            |id| id.trim().to_owned(),
        ),
        authority: tenant.trim().to_owned(),
    }
}

fn access_name(access: cirrove_auth::AccessMode) -> &'static str {
    match access {
        cirrove_auth::AccessMode::ReadOnly => "read-only",
        cirrove_auth::AccessMode::ReadWrite => "read-write",
    }
}

async fn icloud_login(apple_id: &str) -> Result<ICloudReadSession> {
    cirrove_auth::DesktopVault::reachable().await?;
    let password =
        SecretString::new(rpassword::prompt_password("Apple account password: ")?.into());
    let mut session = ICloudReadSession::new()?;
    match session.sign_in(apple_id, &password).await? {
        SignInStep::Ready => {}
        SignInStep::NeedsTrustedDeviceCode => {
            session.request_trusted_device_code().await?;
            let code =
                SecretString::new(rpassword::prompt_password("Trusted-device code: ")?.into());
            session.verify_trusted_device_code(&code).await?;
        }
    }
    drop(password);
    Ok(session)
}

#[derive(Parser)]
#[command(version, about = "Cirrove — your clouds, one filesystem")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args)]
struct DaemonSocket {
    /// Control socket of the daemon managing these accounts.
    #[arg(long, value_name = "PATH")]
    socket: Option<PathBuf>,
}

// Keep argument builders separate to bound the stack used by Clap in debug builds.
#[derive(clap::Args)]
struct GoogleArgs {
    #[arg(long)]
    label: String,
    /// Optional private (chmod 600) JSON for a different Desktop OAuth app.
    #[arg(long)]
    client_json: Option<PathBuf>,
    #[arg(long)]
    mount_path: PathBuf,
    /// Select an offered Shared Drive by ID; defaults to My Drive.
    #[arg(long)]
    drive_id: Option<String>,
    #[arg(long)]
    state_dir: Option<PathBuf>,
    #[command(flatten)]
    daemon: DaemonSocket,
    /// Request full Drive consent and mount this connection read-write.
    #[arg(long)]
    write_access: bool,
}

#[derive(clap::Args)]
struct DropboxArgs {
    #[arg(long)]
    label: String,
    /// Use a different public Dropbox app key.
    #[arg(long)]
    app_key: Option<String>,
    #[arg(long)]
    mount_path: PathBuf,
    #[arg(long)]
    state_dir: Option<PathBuf>,
    #[command(flatten)]
    daemon: DaemonSocket,
    /// Choose a mounted shared folder by its Dropbox path or namespace ID.
    #[arg(long, value_name = "PATH_OR_ID")]
    shared_folder: Option<String>,
    /// Request Dropbox write consent and mount this connection read-write.
    #[arg(long)]
    write_access: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Manage external provider plugins.
    #[command(subcommand)]
    Plugin(plugin::Action),
    /// Connect an installed external provider. The plugin receives this account's credentials.
    ConnectPlugin {
        #[command(flatten)]
        args: plugin::Connect,
        #[command(flatten)]
        daemon: DaemonSocket,
    },
    /// Check for a newer regular release and offer to install verified packages.
    Update {
        /// Install only this version if it is still the latest regular release.
        #[arg(long)]
        tag: Option<String>,
        /// Print available-release status as JSON without downloading or installing.
        #[arg(long)]
        check_json: bool,
        /// Omit the final Enter prompt when wrapped by a desktop terminal presenter.
        #[arg(long)]
        no_close_prompt: bool,
    },
    /// Copy one registered stopped synthetic account; opaque bytes only, no replay.
    #[cfg(feature = "icloud-write-probe")]
    OwnedAccountSnapshot {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Offline semantic-v2 proof for one registered native Numbers export.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudEditorSourceProof {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Read one registered retained Numbers item into a fresh read-only reference.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudRetainedNumbersRead {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Capture read-only metadata for a registered fresh browser Numbers document.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudEditorMetadata {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Capture read-only metadata for one receipt-bound ordinary Calc XLSX file.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudCalcMetadata {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Independently read an exact completed ordinary Calc original in Trash.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudCalcTrashOriginal {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Capture read-only metadata for one receipt-bound ordinary Writer DOCX file.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudWriterMetadata {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Independently read an exact completed ordinary Writer original in Trash.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudWriterTrashOriginal {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Capture read-only metadata for one receipt-bound ordinary Impress PPTX file.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudImpressMetadata {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Independently read an exact completed ordinary Impress original in Trash.
    #[cfg(feature = "icloud-write-probe")]
    OwnedIcloudImpressTrashOriginal {
        #[arg(long)]
        registration: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Compare bounded Google adapter reads with the mount and classify shortcuts (GET-only).
    ValidateGoogleRead {
        #[arg(long)]
        label: String,
        #[arg(long, default_value = "3")]
        files: usize,
        /// Largest ordinary file to compare through both paths. The bound keeps
        /// this live check deliberate even when a drive contains large files.
        #[arg(long, default_value = "1048576")]
        max_file_bytes: u64,
        #[arg(long, default_value = "32")]
        shortcuts: usize,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Observe download validators for one file; GET-only, no mount or cloud writes.
    InspectOnedriveRead {
        #[arg(long)]
        label: String,
        #[arg(long)]
        item: String,
        /// The selected account drive is used unless a linked collection is specified.
        #[arg(long)]
        drive: Option<String>,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Compare five bounded experimental-session samples with conservative reads (GET-only).
    ValidateOnedriveReadSession {
        #[arg(long)]
        label: String,
        #[arg(long)]
        item: String,
        #[arg(long)]
        drive: Option<String>,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Developer-only application saves on an isolated, newly created cloud folder.
    ValidateOnedriveWritable {
        #[arg(long)]
        label: String,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Measure real Graph directory updates through an isolated read-only mount.
    ValidateOnedriveFreshness {
        #[arg(long)]
        label: String,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Measure directory listing latency on a cold mount of a real collection,
    /// while its index is still being built and while a download competes.
    ValidateOnedriveNavigation {
        #[arg(long)]
        label: String,
        #[arg(long)]
        drive: Option<String>,
        /// How long to sample. The competing download starts after a third of it.
        #[arg(long, default_value = "300")]
        seconds: u64,
        /// How long to sample the quiet, fully indexed control arm, after the
        /// collection has finished indexing. Zero skips it, which is what every
        /// run before 2026-09-15 did -- and why its figures had nothing to be a
        /// ratio of.
        #[arg(long, default_value = "0")]
        idle_seconds: u64,
        /// Samples per arm. A budget rather than a duration, because the three
        /// arms share one directory tree: the first three-arm run consumed all
        /// 1,548 directories in the collection in its two busy arms and left the
        /// control two samples, which is not a control.
        #[arg(long, default_value = "60")]
        per_arm: usize,
        /// How many readers pull that file at once. One stream moved 1.75 MiB/s
        /// through the VM's user-mode network, which did not reproduce the
        /// interference two host runs measured twice: contention needs a
        /// saturated resource, and one connection through a NAT is not one.
        #[arg(long, default_value = "1")]
        streams: usize,
        /// A file to open and read whole while the index is still being built,
        /// as a mount-relative path. What a person waits for when they open a
        /// document; see docs/benchmarks/waiting-for-a-file-during-the-first-index.json.
        #[arg(long)]
        read_first: Option<String>,
        /// A second file of comparable size, read after the index completes.
        /// A second file rather than the same one, because by then the first is
        /// in the engine's own cache and re-reading it would time the cache.
        #[arg(long)]
        read_later: Option<String>,
        /// A large file to download against the navigation loop.
        #[arg(long)]
        item: Option<String>,
        /// Root item inside --drive. Required for a linked collection, whose root
        /// is not the account's own.
        #[arg(long)]
        root: Option<String>,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Read one file through two cold mounts, with the experimental read path off
    /// and on, and compare the bytes and the Graph metadata requests. GET-only.
    ValidateOnedriveReadBytes {
        #[arg(long)]
        label: String,
        #[arg(long)]
        item: String,
        /// The selected account drive is used unless a linked collection is given.
        #[arg(long)]
        drive: Option<String>,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Watch a mounted view follow remote creates, moves and deletions.
    ValidateOnedriveRemoteChanges {
        #[arg(long)]
        label: String,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Pin a generated file on a real account and read it back through a mount
    /// without touching the provider, with an unpinned control that must.
    ValidateOnedrivePinning {
        #[arg(long)]
        label: String,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Observe catch-up after a reconnection and the periodic recovery refresh,
    /// each with the other mechanism disabled so a discovery is attributable.
    ValidateOnedriveCatchup {
        #[arg(long)]
        label: String,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Verify Graph notifications using one new isolated synthetic cloud folder.
    ValidateOnedriveNotifications {
        #[arg(long)]
        label: String,
        #[arg(long)]
        state_dir: PathBuf,
        /// Also wait for the real 50-minute renewal and verify a fresh notification.
        #[arg(long)]
        check_renewal: bool,
        /// Leave the fixture folder in the drive after a passing run. A failing
        /// run keeps it either way; this is for inspecting one that worked.
        #[arg(long)]
        keep_fixture: bool,
    },
    /// Developer-only rename, move and file deletion inside a new synthetic folder.
    ValidateOnedriveMutations {
        #[arg(long)]
        label: String,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Developer-only cloud writes in a newly created synthetic test folder.
    ValidateOnedriveUploads {
        #[arg(long)]
        label: String,
        /// Separate account state created with connect --write-access.
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Developer-only Google creates and stale-ETag probe in a new test folder.
    ValidateGoogleCreate {
        #[arg(long)]
        label: String,
        /// Separate account state created with connect-google --write-access.
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Developer-only Drive v2 stale-ETag probe on a retained Google test file.
    ValidateGoogleV2Etag {
        #[arg(long)]
        label: String,
        /// UUID of a completed validate-google-create run.
        #[arg(long)]
        run: uuid::Uuid,
        /// Separate account state created with connect-google --write-access.
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Developer-only Drive v2 resumable and durable-worker probe on a retained test file.
    ValidateGoogleV2Content {
        #[arg(long)]
        label: String,
        /// UUID of a completed validate-google-create run.
        #[arg(long)]
        run: uuid::Uuid,
        /// Separate account state created with connect-google --write-access.
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Sign in again to the same account, preserving its selected drive and cache.
    Reauth {
        label: String,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        #[command(flatten)]
        daemon: DaemonSocket,
        /// Explicitly allow changes after sign-in, preserving the drive and cache.
        /// For iCloud and Nextcloud this changes Cirrove's local access policy.
        #[arg(long, conflicts_with = "read_only")]
        write_access: bool,
        /// Explicitly return this account to read-only after sign-in.
        #[arg(long)]
        read_only: bool,
    },
    /// Connect OneDrive or a SharePoint library through browser sign-in.
    Connect {
        #[arg(long)]
        label: String,
        #[arg(long, help = microsoft_client_id_help())]
        client_id: Option<String>,
        /// Microsoft sign-in authority (`common`, `organizations`, `consumers` or tenant UUID).
        #[arg(long, default_value = cirrove_auth::microsoft::DEFAULT_AUTHORITY)]
        tenant: String,
        #[arg(long)]
        mount_path: PathBuf,
        /// Connect directly to this Microsoft Graph drive ID without listing personal drives.
        #[arg(long)]
        drive_id: Option<String>,
        /// Also list libraries from `https://tenant.sharepoint.com/sites/name` or `/teams/name`.
        #[arg(long, conflicts_with = "drive_id")]
        sharepoint_site: Option<cirrove_onedrive::SharePointSite>,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Request write consent and mount this connection read-write.
        #[arg(long, requires = "state_dir")]
        write_access: bool,
    },
    /// Connect Google My Drive or a Shared Drive with Cirrove's Desktop OAuth app.
    ConnectGoogle(GoogleArgs),
    /// Connect a Dropbox home or a mounted shared folder.
    ConnectDropbox(DropboxArgs),
    /// Connect a Nextcloud home through the server's browser login.
    ConnectNextcloud {
        #[arg(long)]
        label: String,
        #[arg(long)]
        server: String,
        #[arg(long)]
        mount_path: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        #[command(flatten)]
        daemon: DaemonSocket,
        /// Allow Cirrove to save changes. Without this flag the mount is read-only.
        #[arg(long)]
        write_access: bool,
    },
    /// Experimental iCloud Drive connection; defaults to locally enforced read-only.
    ConnectIcloud {
        #[arg(long)]
        label: String,
        #[arg(long)]
        apple_id: String,
        #[arg(long)]
        mount_path: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Explicitly allow ordinary-file changes after sign-in. Locally enforced
        /// by Cirrove; does not narrow the native Apple session permission.
        #[arg(long)]
        write_access: bool,
    },
    /// List configured account identities and drive selections; no secrets.
    Accounts {
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Mount this account again, and keep mounting it at every start.
    Enable {
        label: String,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Unmount this account and stop mounting it, without removing anything.
    ///
    /// The account, its credentials, its index and its cache all stay. `enable`
    /// brings it back.
    Disable {
        label: String,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Show the direct OneDrive sharing role and local mount policy for one path.
    ItemAccess {
        label: String,
        /// Mount-relative path. Use . for the root of the mounted drive.
        #[arg(long)]
        path: String,
        /// Also check the receiving folder for a proposed move of a versioned file.
        /// Use . when moving a file to the root of the mounted drive.
        #[arg(long)]
        destination_folder: Option<String>,
        /// Also check OneDrive group roles for each requested item.
        #[arg(long)]
        groups: bool,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Keep an item available offline, reserving cache space for it.
    Pin {
        /// Account label. Omit when only one account is configured.
        #[arg(default_value = "")]
        label: String,
        /// Mount-relative path, for example `Documents/Reports`. The daemon
        /// resolves it, because only it can list a directory the index has not
        /// reached and only it knows which linked collection holds the item.
        #[arg(long)]
        path: Option<String>,
        /// Item ID in the primary drive. Use --path for a linked library.
        #[arg(long)]
        item: Option<String>,
        /// Pin every file beneath a folder as well.
        #[arg(long)]
        recursive: bool,
        /// Minimum reservation in bytes. Files and folders always reserve
        /// at least the indexed content size plus one checksum per block.
        #[arg(long)]
        bytes: Option<u64>,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Show long work that is running -- keeping a folder offline -- and how far
    /// it has got.
    Jobs {
        #[arg(default_value = "")]
        label: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Stop a running job, or clear the record of one that ended. See `jobs`.
    Stop {
        #[arg(default_value = "")]
        label: String,
        /// The job id, as `cirrove jobs` prints it.
        #[arg(long)]
        id: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Show what is pinned and how much of the cache budget it has claimed.
    Pins {
        #[arg(default_value = "")]
        label: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Release a pin and free the cache space it held.
    Unpin {
        #[arg(default_value = "")]
        label: String,
        #[arg(long)]
        path: Option<String>,
        /// Recorded item ID from `cirrove pins`. Use --drive-id if the ID occurs on several drives.
        #[arg(long, conflicts_with = "path", allow_hyphen_values = true)]
        item: Option<String>,
        /// Drive containing the recorded pin, including a linked library.
        #[arg(long, requires = "item", allow_hyphen_values = true)]
        drive_id: Option<String>,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Remove an account and move its local data aside.
    ///
    /// Refuses while the account is enabled, and refuses while it still holds
    /// changes that have not reached the cloud.
    Forget {
        label: String,
        /// Remove the account even though it still holds unsent changes.
        #[arg(long)]
        discard_unsent: bool,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// What Cirrove keeps on this computer, and what of it you can get back.
    ///
    /// Removing the packages deliberately leaves your connections, index and
    /// cache alone. This says what that costs, and offers the one deletion that
    /// is always safe: the data of connections you have already removed, which
    /// `forget` sets aside rather than deletes and which nothing else ever
    /// looks at again.
    LocalData {
        /// Delete the set-aside data of connections you already removed.
        #[arg(long)]
        discard_removed: bool,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Verify desktop credential storage using an isolated synthetic entry.
    KeyringCheck,

    /// Query the local daemon; no cloud requests.
    Status {
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Write diagnostics with versions, status and a service journal excerpt.
    /// Review before sharing. Your connection labels remain visible and
    /// free text may contain personal details.
    Diagnose {
        /// Where to write it. Default: `cirrove-diagnostics-<time>.txt` in the
        /// current directory.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Relative duration for the journal excerpt, such as 15min, 70min or 2h.
        #[arg(long, default_value = "2h")]
        since: String,
        /// Print to standard output instead of a file.
        #[arg(long)]
        stdout: bool,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// What changed lately: remote changes from the cloud and local saves.
    Recent {
        #[arg(default_value = "")]
        label: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// The state of mount-relative paths: kind, pin cover, bytes on disk.
    Paths {
        #[arg(long, default_value = "")]
        label: String,
        #[arg(required = true)]
        paths: Vec<String>,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Open one mounted cloud file or folder on its provider's website.
    ///
    /// Takes an ordinary path inside a mounted drive. Sharing permissions stay
    /// as they are: the page opens for whoever could already see the item.
    OpenInBrowser {
        path: PathBuf,
        /// Print the verified address without starting a browser.
        #[arg(long, visible_alias = "no-open")]
        print_only: bool,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Manage cloud sharing or create a confirmed sharing link for a mounted item.
    Share {
        path: PathBuf,
        /// Print the verified sharing page address without starting a browser.
        #[arg(
            long,
            visible_alias = "no-open",
            conflicts_with_all = ["status", "create_link", "dialog"]
        )]
        print_only: bool,
        /// Show sharing capabilities and any restrictions without mutating grants.
        #[arg(long, conflicts_with_all = ["create_link", "dialog"])]
        status: bool,
        /// Format sharing status (or created link) as JSON.
        #[arg(long, conflicts_with = "dialog")]
        json: bool,
        /// Create a new sharing link after interactive confirmation (or --yes).
        #[arg(long, conflicts_with = "dialog")]
        create_link: bool,
        #[arg(long, value_enum, requires = "create_link")]
        audience: Option<share::AudienceArg>,
        #[arg(long, value_enum, requires = "create_link")]
        access: Option<share::AccessArg>,
        /// Optional future UTC expiration date in strict YYYY-MM-DD format.
        #[arg(long, requires = "create_link")]
        expires: Option<String>,
        /// Confirm sharing link creation without prompting on a TTY.
        #[arg(long, requires = "create_link")]
        yes: bool,
        /// Open the native GTK4/libadwaita Manage Sharing window.
        #[arg(
            long,
            conflicts_with_all = ["print_only", "status", "json", "create_link", "yes"]
        )]
        dialog: bool,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Remove files without the recycle bin. This cannot be undone.
    ///
    /// An ordinary delete -- in any file manager, on any desktop -- puts the
    /// file in the drive's recycle bin, and nothing configures that away. This
    /// is the second gesture, and it exists because POSIX has one `unlink` with
    /// no flag in which "and skip the recycle bin" could live (ADR 0008).
    ///
    /// Folders are refused. The provider's delete on a folder is recursive, and
    /// nothing available can tell whether a child arrived a moment ago; the
    /// recycle bin is the only recovery from that, and this is the one
    /// operation that removes it.
    DeletePermanently {
        #[arg(long, default_value = "")]
        label: String,
        /// Mount-relative paths, as `paths` and `pin` take them.
        #[arg(required = true)]
        paths: Vec<String>,
        /// Skip the question. For scripts that have already asked.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// List retained saves from a disabled account without starting its worker.
    RecoverySaves {
        #[arg(long)]
        label: String,
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long, default_value_t = 200)]
        limit: u32,
    },
    /// List retained working files offline, or use --active for a running account.
    RecoveryWorking {
        #[arg(long)]
        label: String,
        #[arg(long, conflicts_with = "active")]
        state: Option<PathBuf>,
        /// Use the running daemon; the default remains offline recovery.
        #[arg(long)]
        active: bool,
        #[arg(long, requires = "active")]
        socket: Option<PathBuf>,
        #[arg(long)]
        after: Option<uuid::Uuid>,
        #[arg(long, default_value_t = 200)]
        limit: u32,
    },
    /// Recover working bytes offline or with --active; never seals or uploads.
    ExportWorking {
        #[arg(long)]
        label: String,
        #[arg(long, conflicts_with = "active")]
        state: Option<PathBuf>,
        /// Use the running daemon; the default remains offline recovery.
        #[arg(long)]
        active: bool,
        #[arg(long, requires = "active")]
        socket: Option<PathBuf>,
        #[arg(long)]
        file: uuid::Uuid,
        #[arg(long)]
        generation: u64,
        #[arg(long)]
        destination: PathBuf,
    },
    /// Replace one exact selected Pages/Numbers/Keynote PACKAGE with a validated local archive.
    /// Creates a new identity; original Trash receipt is retained. Not a normal editor save.
    ReplaceNativePackage {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        #[arg(long)]
        account_id: uuid::Uuid,
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        path: String,
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        item_id: String,
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        etag: String,
        #[arg(long)]
        archive: PathBuf,
        #[arg(long, required_unless_present = "source_layout", conflicts_with = "source_layout", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        source_root: Option<String>,
        /// Explicit flat Apple Numbers or Pages ZIP; no enclosing document folder.
        #[arg(long, value_parser = ["flat-numbers", "flat-pages"], conflicts_with = "source_root")]
        source_layout: Option<String>,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Resolve one proven pre-handoff conflict locally. Retains cloud stage,
    /// encrypted checkpoint and saved archive; never retries or deletes anything.
    AbandonNativeStage {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        #[arg(long)]
        account_id: uuid::Uuid,
        #[arg(long)]
        operation: uuid::Uuid,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Read a recorded Stage-abandonment outcome, including after restart.
    /// Historical evidence only; does not inspect current cloud state.
    NativeStageAbandonment {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        #[arg(long)]
        account_id: uuid::Uuid,
        #[arg(long)]
        operation: uuid::Uuid,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Observe a saved replacement; never capture, queue or retry it.
    WatchNativeReplacement {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        #[arg(long)]
        account_id: uuid::Uuid,
        #[arg(long)]
        operation: uuid::Uuid,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// List one bounded retained-replacement page; follow next even if empty.
    /// Receipts are historical evidence, not current recovery availability.
    ListNativeReplacements {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        #[arg(long)]
        account_id: uuid::Uuid,
        #[arg(long)]
        after: Option<u64>,
        #[arg(long, default_value_t = 100, value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// List durable native Trash operations after lost replies/restarts; evidence is historical.
    /// Reads one bounded page without enqueueing or retrying any removal.
    ListNativeTrash {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        #[arg(long)]
        account_id: uuid::Uuid,
        #[arg(long)]
        after: Option<u64>,
        #[arg(long, default_value_t = 100, value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Move one exact original native Pages/Numbers/Keynote PACKAGE revision to iCloud recovery; never permanent delete.
    TrashNativeDocument {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        #[arg(long)]
        account_id: uuid::Uuid,
        /// Mount-relative original document path (not a generated package child).
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        path: String,
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        item_id: String,
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        etag: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Observe recorded native Trash completion; historical evidence, not current cloud state.
    /// Never enqueue or replay a removal.
    WatchNativeTrash {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        #[arg(long)]
        account_id: uuid::Uuid,
        #[arg(long)]
        operation: uuid::Uuid,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Import a validated native Pages/Numbers/Keynote archive as a new iCloud document; never overwrites.
    ImportNativePackage {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        /// Bind this import to the selected account UUID shown by status.
        #[arg(long)]
        account_id: Option<uuid::Uuid>,
        #[arg(long)]
        archive: PathBuf,
        /// Exact enclosing directory name inside a wrapped source archive.
        #[arg(long, required_unless_present = "source_layout", conflicts_with = "source_layout", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        source_root: Option<String>,
        /// Explicit flat Apple Numbers or Pages ZIP; no enclosing document folder.
        #[arg(long, value_parser = ["flat-numbers", "flat-pages"], conflicts_with = "source_root")]
        source_layout: Option<String>,
        /// Visible relative destination directory; empty means the drive root.
        #[arg(long, default_value = "")]
        parent: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Observe an existing native import; never submit its archive again.
    WatchNativeImport {
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        label: String,
        /// Exact account UUID shown by status, preventing label reassignment.
        #[arg(long)]
        account_id: uuid::Uuid,
        #[arg(long)]
        operation: uuid::Uuid,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Export an immutable local save without changing its cloud operation.
    ExportSave {
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long)]
        operation: uuid::Uuid,
        #[arg(long)]
        destination: PathBuf,
        #[arg(long, conflicts_with = "offline")]
        socket: Option<PathBuf>,
        /// Recover a disabled, unmounted account without the daemon or credentials.
        #[arg(long)]
        offline: bool,
        #[arg(long, requires = "offline")]
        state: Option<PathBuf>,
    },
    /// Queue copies of refused saves beside the cloud files under new names.
    ///
    /// For example, Report.docx becomes Report (conflicted copy 2026-09-16).docx.
    /// A replacement needs the original drive's file name and parent. A save
    /// that cannot be resolved stays in the journal. Queuing a copy does not
    /// confirm upload or grant write access to the folder.
    KeepBoth {
        /// Check up to 1000 refused OneDrive or iCloud Drive saves without queuing copies.
        #[arg(long)]
        check: bool,
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Try the stuck changes again, where trying again is a sensible thing to do.
    ///
    /// Not all of them, and the difference is the whole of it. A change that
    /// FAILED -- a quota, a permission, a connection that went away -- is one
    /// the cloud never decided about, and trying it again is ordinary. A change
    /// in CONFLICT is one the cloud did decide about: the remote moved, and
    /// re-sending would act on whatever is there now, which is how a rename
    /// nobody made or a deletion of a version nobody saw happens. Those are
    /// counted and left alone. Use `keep-both` for saves and `discard-stuck`
    /// for refused removals.
    RetryStuck {
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Abandon refused file and folder removals. Failed saves are preserved.
    ///
    /// `status` reports these as `stuck_changes`: a delete the provider refused
    /// leaves the item hidden locally and present in the account, and nothing
    /// retries it. This drops the local intent -- it never re-sends anything,
    /// because the conflict means the remote moved and a stale retry would
    /// destroy whatever is there now. The item comes back into view and you can
    /// decide again.
    DiscardStuck {
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Exercise atomic metadata staging with synthetic data, without cloud access.
    Demo {
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Developer-only metadata indexing; does not download or modify cloud files.
    IndexOnedrive {
        #[arg(long)]
        account: String,
        #[arg(long)]
        drive: String,
        /// Private mode-0600 regular file containing a short-lived Graph access token.
        #[arg(long)]
        token_file: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Stage a new baseline after an expired cursor; preserve old index until complete.
        #[arg(long)]
        reset: bool,
    },
}

// The mounted library and the resolved file can belong to different drives.
// Compare the mount with its own initial status, never with the linked file.
async fn recheck_onedrive_mount(
    socket: &std::path::Path,
    original: &cirrove_service::manager::AccountStatus,
) -> Result<()> {
    let snapshot = cirrove_service::status(socket).await?;
    let mut matching = snapshot
        .accounts
        .iter()
        .filter(|row| row.label == original.label);
    anyhow::ensure!(
        original.mounted
            && !original.recovery_only
            && !original.drive_id.is_empty()
            && !original.root_id.is_empty()
            && !original.mount_path.as_os_str().is_empty()
            && matching.next().is_some_and(|now| {
                now.mounted
                    && !now.recovery_only
                    && now.writable_mount != Some(false)
                    && now.provider == original.provider
                    && now.account_id == original.account_id
                    && now.account == original.account
                    && now.tenant == original.tenant
                    && now.drive_id == original.drive_id
                    && now.root_id == original.root_id
                    && now.mount_path == original.mount_path
            })
            && matching.next().is_none(),
        "OneDrive mount changed or unavailable. Check the selection again."
    );
    Ok(())
}

async fn diagnostic_journal<'a>(
    since: &str,
    entries: &'a mut Vec<u8>,
) -> cirrove_service::diagnostics::Journal<'a> {
    use cirrove_service::diagnostics::Journal;
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;

    const LIMIT: usize = 1024 * 1024;
    let Ok(mut child) = tokio::process::Command::new("journalctl")
        .args([
            "--user",
            "-u",
            "cirroved.service",
            "--no-pager",
            "--no-hostname",
            "--quiet",
            "-o",
            "short-iso",
            "--since",
            &format!("-{since}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    else {
        return Journal::Unavailable;
    };
    // Bound both the pipe read and the wait for exit. Only a complete,
    // successful query can be passed to the report redactor.
    let collect = async {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("missing journal pipe"))?;
        stdout.take(LIMIT as u64 + 1).read_to_end(entries).await?;
        if entries.len() > LIMIT {
            return Ok(None);
        }
        child.wait().await.map(Some)
    };
    let reason = match tokio::time::timeout(std::time::Duration::from_secs(5), collect).await {
        Ok(Ok(Some(status))) if status.success() => return Journal::Output(entries),
        Ok(Ok(Some(_))) => return Journal::Failed,
        Ok(Ok(None)) => Journal::TooLarge,
        Ok(Err(_)) => Journal::Failed,
        Err(_) => Journal::Timeout,
    };
    let _ = child.kill().await;
    reason
}

fn print_save_failure(
    state: &str,
    failure: Option<cirrove_service::journal::ReplacementFailure>,
    creation: Option<cirrove_service::journal::CreationFailure>,
) {
    if state != "failed" || (failure.is_some() && creation.is_some()) {
        return;
    }
    if let Some(creation) = creation {
        use cirrove_service::journal::CreationFailure;
        let message = match creation {
            CreationFailure::MissingAddRight => {
                "stopped locally because SharePoint reported no Add right"
            }
            CreationFailure::PermissionBeforeDispatch => "permission check failed before dispatch",
            CreationFailure::Permission => "failed with a permission error",
        };
        println!("    OneDrive creation {message}");
    }
    if let Some(failure) = failure {
        use cirrove_service::journal::ReplacementReason;
        let message = match failure.reason {
            ReplacementReason::Permission if failure.missing_edit_right => {
                println!(
                    "    OneDrive replacement stopped locally during {} because SharePoint reported no Edit right",
                    failure.stage.label()
                );
                return;
            }
            ReplacementReason::Permission => "denied",
            ReplacementReason::Authentication => "requires sign-in",
            ReplacementReason::NotFound => "item not found",
            ReplacementReason::Checkout => "blocked by checkout",
            ReplacementReason::ContentRestricted => "blocked by retention policy",
            ReplacementReason::RetentionUnavailable => "retention check unavailable",
            ReplacementReason::Quota => "quota exceeded",
            ReplacementReason::InsufficientStorage => "insufficient storage",
        };
        println!(
            "    OneDrive replacement {message} during {}",
            failure.stage.label()
        );
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let command = Args::parse().command;
    let validate_session = matches!(&command, Command::ValidateOnedriveReadSession { .. });
    match command {
        Command::Plugin(action) => plugin::run(action).await?,
        Command::ConnectPlugin { args, daemon } => {
            plugin::connect(args, daemon.socket.as_deref()).await?
        }
        Command::Update {
            tag,
            check_json,
            no_close_prompt,
        } => {
            update::run(update::Options {
                expected_tag: tag.as_deref(),
                check_json,
                no_close_prompt,
            })
            .await?
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedAccountSnapshot {
            registration,
            sha256,
        } => {
            let manifest = tokio::task::spawn_blocking(move || {
                cirrove_service::journal::owned_account_snapshot(
                    &registration, &sha256, &cirrove_core::CancellationToken::new(),
                )
            })
            .await
            .map_err(|_| anyhow::anyhow!("owned account snapshot worker unavailable"))?
            .map_err(|_| anyhow::anyhow!("owned account snapshot refused; inspect retained incomplete output before another attempt"))?;
            println!(
                "{}",
                serde_json::json!({"manifest": manifest, "restorability_verified": false})
            );
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudEditorSourceProof {
            registration,
            sha256,
        } => {
            let proof = cirrove_service::validation::icloud_owned_editor_source_proof(
                &registration,
                &sha256,
            )?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudRetainedNumbersRead {
            registration,
            sha256,
        } => {
            let proof = cirrove_service::validation::icloud_owned_retained_numbers_read(
                &registration,
                &sha256,
            )
            .await?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudEditorMetadata {
            registration,
            sha256,
        } => {
            let proof =
                cirrove_service::validation::icloud_owned_editor_metadata(&registration, &sha256)
                    .await?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudCalcMetadata {
            registration,
            sha256,
        } => {
            let proof =
                cirrove_service::validation::icloud_owned_calc_metadata(&registration, &sha256)
                    .await?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudCalcTrashOriginal {
            registration,
            sha256,
        } => {
            let proof = cirrove_service::validation::icloud_owned_calc_trash_original(
                &registration,
                &sha256,
            )
            .await?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudWriterMetadata {
            registration,
            sha256,
        } => {
            let proof =
                cirrove_service::validation::icloud_owned_writer_metadata(&registration, &sha256)
                    .await?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudWriterTrashOriginal {
            registration,
            sha256,
        } => {
            let proof = cirrove_service::validation::icloud_owned_writer_trash_original(
                &registration,
                &sha256,
            )
            .await?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudImpressMetadata {
            registration,
            sha256,
        } => {
            let proof =
                cirrove_service::validation::icloud_owned_impress_metadata(&registration, &sha256)
                    .await?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        #[cfg(feature = "icloud-write-probe")]
        Command::OwnedIcloudImpressTrashOriginal {
            registration,
            sha256,
        } => {
            let proof = cirrove_service::validation::icloud_owned_impress_trash_original(
                &registration,
                &sha256,
            )
            .await?;
            println!("{}", serde_json::to_string(&proof)?);
        }
        Command::ValidateGoogleRead {
            label,
            files,
            max_file_bytes,
            shortcuts,
            state_dir: state,
        } => {
            let state = state.map(Ok).unwrap_or_else(state_dir)?;
            cirrove_service::validation::google_read(
                &state,
                &label,
                files,
                max_file_bytes,
                shortcuts,
            )
            .await?;
        }
        Command::InspectOnedriveRead {
            label,
            item,
            drive,
            state_dir: state,
        }
        | Command::ValidateOnedriveReadSession {
            label,
            item,
            drive,
            state_dir: state,
        } => {
            use cirrove_core::ReadProvider;
            let state = state.map(Ok).unwrap_or_else(state_dir)?;
            let settings = cirrove_service::accounts::Settings::load(&state)?;
            let account = settings
                .accounts
                .iter()
                .find(|a| a.label == label)
                .context("configured account not found")?;
            let provider = cirrove_service::accounts::onedrive_provider(account)?;
            let scope = cirrove_core::Scope {
                account: account.id.clone(),
                provider: cirrove_onedrive::PROVIDER_ID.into(),
                collection: drive.unwrap_or_else(|| account.drive.id.clone()),
            };
            let cancel = CancellationToken::new();
            let node = provider.node(&scope, &item, &cancel).await?;
            if validate_session {
                let report = provider
                    .inspect_read_session(&scope, &node, &cancel)
                    .await?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                if !report.all_samples_match {
                    bail!("read-session samples differ from conservative comparison reads");
                }
            } else {
                let report = provider
                    .inspect_read_validation(&scope, &node, &cancel)
                    .await?;
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
        }
        Command::ValidateOnedriveWritable { label, state_dir } => {
            cirrove_service::validation::onedrive_writable(&state_dir, &label).await?;
        }
        Command::ValidateOnedriveFreshness { label, state_dir } => {
            cirrove_service::validation::onedrive_freshness(&state_dir, &label).await?;
        }
        Command::ValidateOnedriveNavigation {
            label,
            drive,
            seconds,
            idle_seconds,
            per_arm,
            streams,
            read_first,
            read_later,
            item,
            root,
            state_dir: state,
        } => {
            let state = state.map(Ok).unwrap_or_else(state_dir)?;
            cirrove_service::validation::onedrive_navigation(
                &state,
                &label,
                drive,
                seconds,
                idle_seconds,
                per_arm,
                streams,
                item,
                root,
                read_first,
                read_later,
            )
            .await?;
        }
        Command::ValidateOnedriveReadBytes {
            label,
            item,
            drive,
            state_dir: state,
        } => {
            let state = state.map(Ok).unwrap_or_else(state_dir)?;
            cirrove_service::validation::onedrive_read_bytes(&state, &label, &item, drive).await?;
        }
        Command::ValidateOnedrivePinning { label, state_dir } => {
            cirrove_service::validation::onedrive_pinning(&state_dir, &label).await?;
        }
        Command::ValidateOnedriveRemoteChanges { label, state_dir } => {
            cirrove_service::validation::onedrive_remote_changes(&state_dir, &label).await?;
        }
        Command::ValidateOnedriveCatchup { label, state_dir } => {
            cirrove_service::validation::onedrive_catchup(&state_dir, &label).await?;
        }
        Command::ValidateOnedriveNotifications {
            label,
            state_dir,
            check_renewal,
            keep_fixture,
        } => {
            cirrove_service::validation::onedrive_notifications(
                &state_dir,
                &label,
                check_renewal,
                keep_fixture,
            )
            .await?;
        }
        Command::ValidateOnedriveMutations { label, state_dir } => {
            cirrove_service::validation::onedrive_mutations(&state_dir, &label).await?;
        }
        Command::ValidateOnedriveUploads { label, state_dir } => {
            cirrove_service::validation::onedrive_uploads(&state_dir, &label).await?;
        }
        Command::ValidateGoogleCreate { label, state_dir } => {
            cirrove_service::validation::google_create(&state_dir, &label).await?;
        }
        Command::ValidateGoogleV2Etag {
            label,
            run,
            state_dir,
        } => {
            cirrove_service::validation::google_v2_etag(&state_dir, &label, run).await?;
        }
        Command::ValidateGoogleV2Content {
            label,
            run,
            state_dir,
        } => {
            cirrove_service::validation::google_v2_content(&state_dir, &label, run).await?;
        }
        Command::Reauth {
            label,
            state_dir: state,
            daemon: DaemonSocket { socket },
            write_access,
            read_only,
        } => {
            let state = match state {
                Some(path) => path,
                None => state_dir()?,
            };
            let account = cirrove_service::accounts::Settings::load(&state)?
                .accounts
                .into_iter()
                .find(|account| account.label == label)
                .context("unknown account label")?;
            let access = reauth_access(write_access, read_only);
            if matches!(account.registration, cirrove_auth::AppRegistration::ICloud) {
                let pending =
                    cirrove_service::accounts::begin_reauthenticate_icloud(state, label, access)?;
                let mode = pending.access();
                let session = icloud_login(pending.apple_id()).await?;
                pending.finish(session).await?;
                println!(
                    "iCloud is signed in again with {} access (enforced locally by Cirrove).",
                    access_name(mode)
                );
            } else {
                cirrove_service::accounts::reauthenticate_with_socket(
                    state,
                    label,
                    access,
                    socket.as_deref(),
                )
                .await?;
            }
        }
        Command::Connect {
            label,
            client_id,
            tenant,
            mount_path,
            drive_id,
            sharepoint_site,
            state_dir: state,
            write_access,
        } => {
            let state = match state {
                Some(p) => p,
                None => state_dir()?,
            };
            cirrove_service::accounts::connect(
                state,
                label,
                microsoft_registration(client_id, tenant),
                mount_path,
                drive_id,
                sharepoint_site,
                connection_access(write_access),
            )
            .await?;
        }
        Command::ConnectGoogle(GoogleArgs {
            label,
            client_json,
            mount_path,
            drive_id,
            state_dir: state,
            daemon: DaemonSocket { socket },
            write_access,
        }) => {
            let state = state.map(Ok).unwrap_or_else(state_dir)?;
            let access = if write_access {
                cirrove_auth::AccessMode::ReadWrite
            } else {
                cirrove_auth::AccessMode::ReadOnly
            };
            let pending = if let Some(client_json) = client_json {
                cirrove_service::accounts::begin_connect_google_with_access(
                    state,
                    label,
                    client_json,
                    mount_path,
                    access,
                )
                .await?
            } else {
                cirrove_service::accounts::begin_connect(
                    state,
                    label,
                    cirrove_auth::AppRegistration::Google {
                        client_id: cirrove_auth::google::CIRROVE_DESKTOP_CLIENT_ID.into(),
                    },
                    mount_path,
                    access,
                )
                .await?
            };
            println!(
                "Signed in: {} ({})",
                pending.identity().display_name,
                pending.identity().username
            );
            let id = match drive_id {
                Some(id) => id,
                None => pending
                    .drives()
                    .iter()
                    .find(|drive| drive.drive_type == "my_drive")
                    .context("Google returned no My Drive; choose an offered --drive-id")?
                    .id
                    .clone(),
            };
            let account = pending.finish_with_socket(&id, socket.as_deref()).await?;
            if write_access {
                println!(
                    "Connected {} writable at {}",
                    account.label,
                    account.mount_path.display()
                );
            } else {
                println!(
                    "Connected {} read-only at {}",
                    account.label,
                    account.mount_path.display()
                );
            }
        }
        Command::ConnectDropbox(DropboxArgs {
            label,
            app_key,
            mount_path,
            state_dir: state,
            daemon: DaemonSocket { socket },
            shared_folder,
            write_access,
        }) => {
            let state = match state {
                Some(path) => path,
                None => state_dir()?,
            };
            let client_id =
                app_key.unwrap_or_else(|| cirrove_auth::dropbox::default_client_id().into());
            let (pending, drive) = if let Some(selected) = shared_folder {
                let pending = cirrove_service::accounts::begin_connect_dropbox_shared_with_socket(
                    state,
                    label,
                    client_id,
                    mount_path,
                    connection_access(write_access),
                    socket.as_deref(),
                )
                .await?;
                let drive = pending
                    .drives()
                    .iter()
                    .find(|drive| drive.id == selected || drive.name == selected)
                    .with_context(|| {
                        let available = pending
                            .drives()
                            .iter()
                            .map(|drive| drive.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("Dropbox shared folder not found. Available paths: {available}")
                    })?
                    .id
                    .clone();
                (pending, drive)
            } else {
                let pending = cirrove_service::accounts::begin_connect(
                    state,
                    label,
                    cirrove_auth::AppRegistration::Dropbox { client_id },
                    mount_path,
                    connection_access(write_access),
                )
                .await?;
                let drive = pending
                    .drives()
                    .first()
                    .context("Dropbox home unavailable")?
                    .id
                    .clone();
                (pending, drive)
            };
            let account = pending
                .finish_with_socket(&drive, socket.as_deref())
                .await?;
            println!(
                "Connected {} {} at {}",
                account.label,
                if account.access == cirrove_auth::AccessMode::ReadWrite {
                    "writable"
                } else {
                    "read-only"
                },
                account.mount_path.display()
            );
        }
        Command::ConnectNextcloud {
            label,
            server,
            mount_path,
            state_dir: state,
            daemon: DaemonSocket { socket },
            write_access,
        } => {
            let state = match state {
                Some(path) => path,
                None => state_dir()?,
            };
            let account = cirrove_service::accounts::connect_nextcloud_with_socket(
                state,
                label,
                server,
                mount_path,
                connection_access(write_access),
                cirrove_core::CancellationToken::new(),
                socket.as_deref(),
            )
            .await?;
            println!(
                "Connected {} {} at {}",
                account.label,
                access_name(account.access),
                account.mount_path.display()
            );
        }
        Command::ConnectIcloud {
            label,
            apple_id,
            mount_path,
            state_dir: state,
            write_access,
        } => {
            let state = state.map(Ok).unwrap_or_else(state_dir)?;
            if !cirrove_service::accounts::valid_label(&label) {
                bail!("use a label of 1–48 letters, digits, hyphens or underscores");
            }
            cirrove_service::accounts::ensure_mount_outside_state(&state, &mount_path)?;
            cirrove_service::manager::validate_mount_directory(&mount_path)?;
            let canonical_mount = std::fs::canonicalize(&mount_path)?;
            if cirrove_service::accounts::Settings::load(&state)?
                .accounts
                .iter()
                .any(|account| account.label == label || account.mount_path == canonical_mount)
            {
                bail!("this label or mount path is already configured");
            }
            let session = icloud_login(&apple_id).await?;
            let account = cirrove_service::accounts::connect_icloud_with_session_and_access(
                state,
                label,
                mount_path,
                apple_id,
                session,
                connection_access(write_access),
            )
            .await?;
            println!(
                "Connected {} {} at {}. Access is enforced locally by Cirrove; this iCloud path remains experimental.",
                account.label,
                access_name(account.access),
                account.mount_path.display()
            );
        }
        Command::Accounts { state_dir: state } => {
            let state = match state {
                Some(p) => p,
                None => state_dir()?,
            };
            for a in cirrove_service::accounts::Settings::load(&state)?.accounts {
                println!(
                    "{} · {} · {}\n  tenant {} · drive {} ({})\n  {} · {}",
                    a.label,
                    a.identity.display_name,
                    a.identity.username,
                    a.identity.tenant_id,
                    a.drive.name,
                    a.drive.drive_type,
                    a.mount_path.display(),
                    if a.enabled { "enabled" } else { "disabled" }
                );
            }
        }
        Command::Enable {
            label,
            state_dir: state,
        } => {
            let state = match state {
                Some(p) => p,
                None => state_dir()?,
            };
            cirrove_service::accounts::set_enabled(&state, &label, true)?;
        }
        Command::Disable {
            label,
            state_dir: state,
        } => {
            let state = match state {
                Some(p) => p,
                None => state_dir()?,
            };
            cirrove_service::accounts::set_enabled(&state, &label, false)?;
        }
        Command::ItemAccess {
            label,
            path,
            destination_folder,
            groups,
            socket,
        } => {
            use cirrove_service::item_access::{ItemAccessRequest, item_access};
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            let request = ItemAccessRequest {
                expected_item: None,
                expected_engine: None,
                selection: None,
                label,
                path,
                groups,
            };
            let mut reply = item_access(&socket, &request).await?;
            if let Some(reason) = reply.refusal {
                bail!("{reason}");
            }
            let into_trash = destination_folder
                .as_deref()
                .is_some_and(cirrove_service::filesystem::inside_root_trash_path);
            // The service accepts canonical relative paths and "." for root.
            // Only use this comparison after checking both replies and routes.
            let same_parent = destination_folder.as_deref().is_some_and(|folder| {
                request
                    .path
                    .rsplit_once('/')
                    .map_or(".", |(parent, _)| parent)
                    == folder
            });
            let destination = if let Some(path) = destination_folder {
                if reply.selected_shortcut && reply.versioned_file {
                    bail!("Cirrove cannot move a file shortcut. Select the original file instead.");
                }
                anyhow::ensure!(
                    reply.folder_scope.is_none()
                        && reply.target.as_ref().is_none_or(|file| {
                            reply.move_source.is_none()
                                && file.engine_instance == reply.engine_instance.unwrap_or_default()
                        }),
                    "inconsistent OneDrive item in source reply"
                );
                let (source_path, source_scope) = if reply.checked_out == Some(true)
                    || (reply.target.is_none()
                        && (reply.pending_content_update
                            || reply.item_rights.is_some_and(|rights| !rights.delete)
                            || reply.pending_local_changes
                            || reply.retention_check_failed
                            || reply.retention.delete_allowed == Some(false)))
                {
                    let source = reply.move_source.as_ref().context(if reply.checked_out == Some(true) {
                        "The source document is checked out. Update the service to compare source and destination roles."
                    } else {
                        "The source location is unavailable for role comparison."
                    })?;
                    (&source.path, &source.scope)
                } else {
                    let file = reply
                        .target
                        .as_ref()
                        .context("select a versioned OneDrive file as the source")?;
                    (&file.path, &file.scope)
                };
                anyhow::ensure!(
                    reply.versioned_file
                        && source_path == &request.path
                        && source_scope.provider == "onedrive"
                        && !source_scope.account.is_empty()
                        && !source_scope.collection.is_empty(),
                    "select a versioned OneDrive file as the source"
                );
                // An echo on the unbound source signals support for checking
                // the connection before making the destination request.
                let expected_engine = if reply.inquiry.is_some() {
                    Some(
                        reply
                            .engine_instance
                            .filter(|id| !id.is_nil())
                            .context("cannot identify the source connection")?,
                    )
                } else {
                    None
                };
                let mut folder_request = ItemAccessRequest {
                    expected_engine,
                    expected_item: None,
                    selection: None,
                    label: request.label.clone(),
                    path,
                    groups,
                };
                let mut folder = item_access(&socket, &folder_request).await?;
                if let Some(reason) = folder.refusal {
                    bail!("destination folder check failed: {reason}");
                }
                anyhow::ensure!(
                    !folder.versioned_file
                        && folder.target.is_none()
                        && folder.move_source.is_none(),
                    "inconsistent OneDrive item in destination reply"
                );
                let scope = folder
                    .folder_scope
                    .as_ref()
                    .context("select an ordinary destination folder and use an updated service")?;
                anyhow::ensure!(
                    scope.account == source_scope.account
                        && scope.provider == source_scope.provider
                        && !scope.collection.is_empty()
                        && folder.writable_mount == reply.writable_mount
                        && folder.inquiry.is_some() == reply.inquiry.is_some()
                        && folder.engine_instance == reply.engine_instance
                        && reply.engine_instance.is_none_or(|id| !id.is_nil()),
                    "account or mount changed during access checks"
                );
                let different_collection = scope.collection != source_scope.collection;
                // New services can correlate even files with no deletion target.
                // Re-read the source so its original rights cannot survive
                // a change during the destination inquiry.
                if let Some(revision) = &reply.source_revision {
                    let fresh = item_access(
                        &socket,
                        &ItemAccessRequest {
                            expected_engine: Some(
                                expected_engine.context("cannot identify the source connection")?,
                            ),
                            ..request.clone()
                        },
                    )
                    .await?;
                    let location = fresh
                        .target
                        .as_ref()
                        .filter(|f| Some(f.engine_instance) == expected_engine)
                        .map(|f| (&f.path, &f.scope))
                        .or_else(|| fresh.move_source.as_ref().map(|f| (&f.path, &f.scope)));
                    anyhow::ensure!(
                        fresh.refusal.is_none()
                            && fresh.versioned_file
                            && !fresh.selected_shortcut
                            && fresh.writable_mount == reply.writable_mount
                            && fresh.shortcut_path == reply.shortcut_path
                            && fresh.folder_identity == reply.folder_identity
                            && location == Some((source_path, source_scope))
                            && revision.len() == 64
                            && revision.bytes().all(|b| b.is_ascii_hexdigit())
                            && fresh.source_revision.as_ref() == Some(revision),
                        "OneDrive source changed or could not be verified. Select the file again."
                    );
                    reply = fresh;
                    // The destination may have changed during the source check.
                    // Compare the resolved location, but use the latest grants.
                    if let Some(key) = &folder.item_identity {
                        anyhow::ensure!(
                            key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
                            "Cannot identify the OneDrive destination folder."
                        );
                        if groups {
                            folder_request.expected_item = Some(key.clone());
                        }
                        let latest = item_access(&socket, &folder_request).await?;
                        anyhow::ensure!(
                            latest.refusal.is_none()
                                && latest.folder_scope == folder.folder_scope
                                && latest.item_identity == folder.item_identity
                                && latest.folder_identity == folder.folder_identity
                                && latest.selected_shortcut == folder.selected_shortcut
                                && latest.shortcut_path == folder.shortcut_path
                                && latest.writable_mount == folder.writable_mount,
                            "OneDrive destination changed or could not be verified. Select the folder again."
                        );
                        folder = latest;
                    }
                }
                // Legacy replies without a route only display individual roles.
                // Require a bound parent before drawing a rename conclusion.
                if same_parent
                    && reply.shortcut_path.is_some()
                    && !different_collection
                    && reply.shortcut_path == folder.shortcut_path
                {
                    anyhow::ensure!(
                        reply.folder_identity.as_deref().is_some_and(
                            |id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
                        ) && reply.folder_identity == folder.folder_identity,
                        "Cannot verify the current OneDrive folder. Check the selection and service version."
                    );
                }
                anyhow::ensure!(
                    !folder.roles_expired(),
                    "OneDrive destination role expired. Check the folder again."
                );
                let same_route = reply
                    .shortcut_path
                    .as_ref()
                    .zip(folder.shortcut_path.as_ref())
                    .map(|(source, destination)| source == destination);
                Some((folder, different_collection, same_route))
            } else {
                None
            };
            anyhow::ensure!(
                !reply.roles_expired(),
                "OneDrive role expired. Check the selection again."
            );
            println!(
                "Mount: {}",
                if reply.writable_mount {
                    "read-write"
                } else {
                    "read-only"
                }
            );
            // Reading folder metadata or seeing a sharing role never
            // establishes the ability to create a child in that folder.
            let reports_write = |role| {
                matches!(
                    role,
                    cirrove_core::DirectRole::Write | cirrove_core::DirectRole::Owner
                )
            };
            let creation = |folder: &str, role, rights: Option<cirrove_core::ItemRights>| {
                if rights.is_none() {
                    println!(
                        "{folder}: Add right unknown. Sharing roles alone cannot confirm creation."
                    );
                }
                if !reply.writable_mount {
                    "Read-only mount"
                } else if let Some(rights) = rights {
                    if rights.add {
                        "SharePoint reports add rights. Creation unverified"
                    } else {
                        "SharePoint reports no add right"
                    }
                } else if reports_write(role) {
                    "Permission unverified"
                } else {
                    "No direct write grant reported"
                }
            };
            let inheritance = |reported: bool| {
                if reported {
                    "inherited grant reported"
                } else {
                    "inheritance unknown"
                }
            };
            println!(
                "Direct OneDrive role: {:?} ({})",
                reply.direct_role,
                inheritance(reply.inheritance_reported)
            );
            if reply.direct_role == cirrove_core::DirectRole::Unknown
                && !reply.permission_pages.is_some_and(|pages| pages.empty)
            {
                println!("OneDrive can omit your role even when you have access.");
            }
            let print_pages = |label: &str, counts: Option<cirrove_core::PermissionPages>| {
                if let Some(pages) = counts {
                    if pages.empty {
                        println!(
                            "{label}: OneDrive returned no sharing entries. You may still have access."
                        );
                    }
                    if pages.site_groups {
                        println!(
                            "{label}: SharePoint lists site groups. Your membership and effective rights are unverified."
                        );
                    }
                    match pages.repeat {
                        Some(n) => {
                            println!("{label} permission pages: {} (recheck: {n})", pages.initial)
                        }
                        None => println!("{label} permission pages: {}", pages.initial),
                    }
                }
            };
            print_pages("Item", reply.permission_pages);
            // On a read-only mount the operation summaries describe the
            // local restriction, even when SharePoint returned rights.
            let reported_rights =
                |label: &str, folder: bool, rights: Option<cirrove_core::ItemRights>| {
                    if !reply.writable_mount
                        && let Some(rights) = rights
                    {
                        let flag = |value| if value { "yes" } else { "no" };
                        let (action, reported) = if folder {
                            ("Add", rights.add)
                        } else {
                            ("Edit", rights.edit)
                        };
                        println!(
                            "SharePoint reports for {label}: {action} {}, Delete {}",
                            flag(reported),
                            flag(rights.delete)
                        );
                    }
                };
            if reply.folder_scope.is_some() || reply.versioned_file {
                reported_rights("item", reply.folder_scope.is_some(), reply.item_rights);
            }
            if reply.named_edit_link {
                println!("An edit link lists this account. Access through the link is unverified.");
            }
            if reply.selected_shortcut {
                println!("The displayed role applies to the shortcut target.");
            }
            if reply.folder_scope.is_some() {
                if reply.failed_creation_permission {
                    println!(
                        "A previous attempt to create a file in this folder failed with a permission error. Check unresolved saves before trying again."
                    );
                }
                if request.path == "."
                    && reply.item_rights.is_none()
                    && reply.root_without_list_item
                {
                    println!(
                        "SharePoint returned no list item for this root. Check the destination subfolder separately."
                    );
                }
                println!(
                    "Create files or folders: {}",
                    creation("Folder", reply.direct_role, reply.item_rights)
                );
            }
            let checkout_hold =
                reply.checked_out == Some(true) && reply.checkout_blocks_replacement == Some(true);
            if !reply.selected_shortcut
                && request.path != "."
                && (reply.versioned_file || reply.folder_scope.is_some())
            {
                // An unavailable label must not hide a known item refusal.
                let policy_block = |allowed: Option<bool>, denied: bool| {
                    if !reply.writable_mount {
                        Some("Read-only mount")
                    } else if allowed == Some(false) {
                        Some("Blocked by retention")
                    } else if checkout_hold {
                        Some("Held by checkout")
                    } else if reply.retention_check_failed && !denied {
                        Some("Retention policy unknown")
                    } else {
                        None
                    }
                };
                if reply.folder_scope.is_some() {
                    println!(
                        "Rename or move: Cirrove does not support moving or renaming OneDrive folders"
                    );
                } else if let Some(reason) = policy_block(
                    reply.retention.metadata_update_allowed,
                    reply.item_rights.is_some_and(|r| !r.edit || !r.delete),
                ) {
                    println!("Rename or move: {reason}");
                } else if let Some(rights) = reply.item_rights {
                    println!(
                        "Rename: {}",
                        if !rights.edit {
                            "SharePoint reports no edit right"
                        } else if reply.versioned_file && !rights.delete {
                            "SharePoint reports no delete right on the file"
                        } else {
                            "SharePoint reports edit rights. Rename unverified"
                        }
                    );
                    println!(
                        "Move to another folder: {}",
                        if !rights.delete {
                            "SharePoint reports no delete right on the source"
                        } else if !rights.edit {
                            "SharePoint reports no edit right on the source"
                        } else {
                            "Check Add on the destination"
                        }
                    );
                } else {
                    println!("Rename or move: Permission unverified");
                }
                let recycle = policy_block(
                    reply.retention.delete_allowed,
                    reply.item_rights.is_some_and(|r| !r.delete),
                )
                .unwrap_or_else(|| match reply.item_rights.map(|r| r.delete) {
                    Some(false) => "SharePoint reports no delete right",
                    Some(true) => "SharePoint reports delete rights. Recycling unverified",
                    None => "Permission unverified",
                });
                println!("Recycle bin: {recycle}");
            }
            if reply.versioned_file {
                match reply.checked_out {
                    Some(true) => {
                        println!("Publication status: Checked out");
                        let decision = match reply.checkout_blocks_replacement {
                            Some(true) => {
                                "Cirrove holds replacement uploads until it can verify that the checkout belongs to you."
                            }
                            Some(false) => {
                                "Checkout matches your account. Other restrictions may still prevent uploads."
                            }
                            None => "Checkout ownership unknown. Update the service to check it.",
                        };
                        println!("Checkout for replacement: {decision}");
                        println!(
                            "Other people may be unable to edit this document. Cirrove refuses permanent deletion while it is checked out."
                        );
                    }
                    Some(false) => println!("Publication status: Published"),
                    None => println!("Publication status: Unknown"),
                }
                if reply.retention_check_failed {
                    println!(
                        "OneDrive retention policy check failed. Cirrove cannot offer permanent deletion."
                    );
                }
                let restriction = |value| match value {
                    Some(false) => "Blocked",
                    Some(true) => "No restriction reported",
                    None => "Unknown",
                };
                println!(
                    "Retention policy for deletion: {}",
                    restriction(reply.retention.delete_allowed)
                );
                println!(
                    "Retention policy for content updates: {}",
                    restriction(reply.retention.content_update_allowed)
                );
                println!(
                    "Retention policy for metadata updates: {}",
                    restriction(reply.retention.metadata_update_allowed)
                );
                println!(
                    "Retention record lock: {}",
                    match reply.retention.record_locked {
                        Some(true) => "Locked",
                        Some(false) => "Unlocked",
                        None => "Unknown",
                    }
                );
                println!("Retention settings alone do not establish your permissions.");
                if !reply.selected_shortcut {
                    let replacement = if !reply.writable_mount {
                        "Read-only mount"
                    } else if reply.retention.content_update_allowed == Some(false) {
                        "Blocked by retention"
                    } else if checkout_hold {
                        "Held by checkout"
                    } else if reply.checked_out == Some(true)
                        && reply.checkout_blocks_replacement.is_none()
                    {
                        "Checkout ownership unknown"
                    } else if reply.item_rights.is_some_and(|r| !r.edit) {
                        "SharePoint reports no edit right"
                    } else if reply.retention_check_failed {
                        "Retention policy unknown"
                    } else if reply.item_rights.is_some() {
                        "SharePoint reports edit rights. Upload unverified"
                    } else if !reports_write(reply.direct_role) {
                        "No direct write grant reported"
                    } else {
                        "Write permission unverified"
                    };
                    println!("Replacement: {replacement}");
                }
                // A diagnostic inquiry cannot substitute for selecting the
                // mount and rechecking the file at confirmation and dispatch.
                if reply.pending_content_update {
                    println!(
                        "OneDrive reports a pending content update. Wait for it to finish before deleting this file permanently."
                    );
                }
                if reply.pending_local_changes {
                    println!("Resolve local changes to this file before deleting it permanently.");
                }
                let eligible = reply.can_ask_to_destroy()
                    && reply
                        .target
                        .as_ref()
                        .is_some_and(|file| file.path == request.path);
                println!(
                    "Permanent deletion confirmation: {}",
                    if eligible {
                        "Local file checks passed"
                    } else {
                        "Unavailable"
                    }
                );
            }
            let print_group =
                |label: &str, role: Option<cirrove_core::DirectRole>, inherited: bool| {
                    if groups {
                        let role = role.unwrap_or_default();
                        let origin =
                            inheritance(inherited && role != cirrove_core::DirectRole::Unknown);
                        println!("{label} group role: {role:?} ({origin})");
                    }
                };
            print_group(
                "OneDrive",
                reply.group_role,
                reply.group_inheritance_reported,
            );
            if let Some((folder, across_drives, same_route)) = destination {
                let role = folder.direct_role;
                let destination_rights = folder.item_rights;
                if reply.inquiry.is_none() {
                    println!(
                        "The service could not confirm both requested paths. Update the service to verify them."
                    );
                }
                if reply.engine_instance.is_none() {
                    println!(
                        "Connection continuity unknown. Update the service to detect a restart between these checks."
                    );
                }
                println!(
                    "Destination folder role: {role:?} ({})",
                    inheritance(folder.inheritance_reported)
                );
                print_pages("Destination folder", folder.permission_pages);
                reported_rights("destination folder", true, destination_rights);
                if folder.named_edit_link {
                    println!(
                        "A destination folder edit link lists this account. Access through the link is unverified."
                    );
                }
                println!(
                    "Create in destination folder: {}",
                    creation("Destination folder", role, destination_rights)
                );
                if folder.failed_creation_permission {
                    println!(
                        "Destination folder: A previous attempt to create a file in this folder failed with a permission error. Check unresolved saves before trying again."
                    );
                }
                if destination_rights.is_none()
                    && folder.root_without_list_item
                    && folder.inquiry.as_ref().is_some_and(|q| q.path == ".")
                {
                    println!(
                        "Destination folder: SharePoint returned no list item for this root. Check the destination subfolder separately."
                    );
                }
                print_group(
                    "Destination folder",
                    folder.group_role,
                    folder.group_inheritance_reported,
                );
                if !reply.writable_mount {
                    println!("Cirrove cannot move items on a read-only mount.");
                }
                if into_trash {
                    println!("Cirrove cannot move items into the mount's trash directory.");
                }
                if across_drives {
                    println!(
                        "Source and destination are on different drives. Graph cannot move items between drives in one move request."
                    );
                } else if same_route == Some(false) {
                    println!(
                        "Cirrove cannot move items between different shortcut paths on the same drive."
                    );
                } else if same_route.is_none() {
                    println!(
                        "Shortcut paths could not be compared. Update the service to check them."
                    );
                } else if reply.writable_mount
                    && !into_trash
                    && reply.inquiry.is_some()
                    && reply.engine_instance.is_some()
                {
                    // A local rename can succeed while the provider refuses either end.
                    // Keep the source policy and any group roles separate from direct grants.
                    let summary = if reply.retention.metadata_update_allowed == Some(false) {
                        "Blocked by source retention"
                    } else if checkout_hold {
                        "Held by checkout"
                    } else if same_parent && reply.item_rights.is_some_and(|rights| !rights.edit) {
                        "Already in this folder. SharePoint reports no edit right on the file"
                    } else if same_parent && destination_rights.is_some_and(|rights| !rights.add) {
                        "Already in this folder. No Add right reported here. Cirrove blocks the file rename."
                    } else if same_parent && reply.item_rights.is_some_and(|rights| !rights.delete)
                    {
                        "Already in this folder. SharePoint reports no delete right on the file"
                    } else if reply.item_rights.is_some_and(|rights| !rights.delete) {
                        "SharePoint reports no delete right on the source"
                    } else if reply.item_rights.is_some_and(|rights| !rights.edit) {
                        "SharePoint reports no edit right on the source"
                    } else if destination_rights.is_some_and(|rights| !rights.add) {
                        "SharePoint reports no add right on the destination"
                    } else if reply.retention_check_failed {
                        "Source retention policy unknown"
                    } else if same_parent {
                        "Already in this folder. Rename unverified"
                    } else if reply.item_rights.is_some() && destination_rights.is_some() {
                        "SharePoint reports source edit and delete rights and destination add rights. Move unverified"
                    } else {
                        match (reports_write(reply.direct_role), reports_write(role)) {
                            (true, false) => {
                                "No direct write grant reported for the destination folder"
                            }
                            (false, true) => "No direct write grant reported for the source file",
                            (false, false) => {
                                "No direct write grant reported for either the source file or the destination folder"
                            }
                            (true, true) => "Permission unverified",
                        }
                    };
                    println!("Proposed move: {summary}");
                }
            }
            if groups {
                println!("An unknown group role means group access could not be established.");
            }
            println!(
                "Group and link access may differ. This does not confirm permission to move or delete the item."
            );
        }
        Command::Pin {
            label,
            path,
            item,
            recursive,
            bytes,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            let request = cirrove_service::PinRequest {
                label,
                item,
                path,
                recursive,
                bytes,
            };
            let label = request.label.clone();
            let reply = cirrove_service::pin(&socket, &request).await?;
            if let Some(refusal) = &reply.refusal {
                bail!("{refusal}");
            }
            // The reservation is made; the fetching is a job, and this command
            // means "it is kept offline now" -- so it waits for one, and says
            // where the fetch has got to while it does.
            if let Some(job) = &reply.job
                && let Some(ended) = follow_job(&socket, &label, job).await?
            {
                bail!("{ended}");
            }
            report_pin(&reply)?;
        }
        Command::Jobs { label, socket } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            let status = status(&socket).await?;
            let accounts: Vec<_> = status
                .accounts
                .iter()
                .filter(|account| label.is_empty() || account.label == label)
                .collect();
            if accounts.is_empty() {
                bail!("no account matches");
            }
            for account in accounts {
                println!("{}", account.label);
                if account.jobs.is_empty() {
                    println!("  nothing is running");
                }
                for job in &account.jobs {
                    let state = match job.state {
                        cirrove_service::jobs::JobState::Running => if job.kind
                            == cirrove_service::jobs::JobKind::ImportNativePackage
                        {
                            "importing native document"
                        } else if job.kind == cirrove_service::jobs::JobKind::TrashNativeDocument {
                            "observing native document Trash"
                        } else if job.kind == cirrove_service::jobs::JobKind::ExportLocal {
                            "exporting local save"
                        } else {
                            "keeping offline"
                        }
                        .to_owned(),
                        cirrove_service::jobs::JobState::Succeeded => "completed".to_owned(),
                        cirrove_service::jobs::JobState::Stopping => "stopping".to_owned(),
                        cirrove_service::jobs::JobState::Stopped => "stopped".to_owned(),
                        cirrove_service::jobs::JobState::Failed => {
                            format!(
                                "gave up: {}",
                                job.issue.as_deref().unwrap_or("no reason given")
                            )
                        }
                        cirrove_service::jobs::JobState::Unknown => "unknown".to_owned(),
                    };
                    println!(
                        "  {}  {} of {} files, {} of {}  {state}  [{}]",
                        job.name,
                        job.files_done,
                        job.files_total,
                        cirrove_service::human_bytes(job.bytes_done),
                        cirrove_service::human_bytes(job.bytes_total),
                        job.id
                    );
                    if let Some(progress) = &job.native_trash {
                        println!(
                            "    account {}  retained operation {}",
                            progress.account_id, progress.operation
                        );
                    }
                }
            }
        }
        Command::Stop { label, id, socket } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            let reply = cirrove_service::stop_job(
                &socket,
                &cirrove_service::StopJobRequest {
                    label,
                    id: id.clone(),
                },
            )
            .await?;
            if let Some(refusal) = &reply.refusal {
                bail!("{refusal}");
            }
            // Not finding it is not a failure: a person acting on a list they
            // read a moment ago is racing work that finished in between, and the
            // outcome they wanted -- it is not running -- is the one they have.
            println!(
                "{}",
                match (reply.stopped, reply.already_ended) {
                    (true, true) => "that had already ended; cleared it",
                    (true, false) => "asked it to stop",
                    (false, _) => "nothing by that name is running",
                }
            );
        }
        Command::Pins { label, socket } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            let status = status(&socket).await?;
            let accounts: Vec<_> = status
                .accounts
                .iter()
                .filter(|a| label.is_empty() || a.label == label)
                .collect();
            if accounts.is_empty() {
                bail!("no account matches that label");
            }
            for account in accounts {
                println!("{}", account.label);
                if account.pins.is_empty() {
                    println!("  nothing pinned");
                } else {
                    for pin in &account.pins {
                        // resident against reserved is the difference between a
                        // pin that is keeping content and one that is only an
                        // accounting entry, so it leads.
                        println!(
                            "  {}  {} of {} kept  {} block(s){}",
                            pin.path.as_deref().unwrap_or(&pin.item),
                            cirrove_service::human_bytes(pin.resident),
                            cirrove_service::human_bytes(pin.reserved),
                            pin.blocks,
                            if pin.recursive { "  recursive" } else { "" }
                        );
                        if !pin.collection.is_empty() && !pin.item.is_empty() {
                            println!(
                                "    --item {} --drive-id {}",
                                pin_argument(&pin.item),
                                pin_argument(&pin.collection)
                            );
                        }
                    }
                }
                println!("  {}", account.pin_budget.explain());
            }
        }
        Command::Unpin {
            label,
            path,
            item,
            drive_id,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            let reply = if let Some(item) = item {
                let accounts = status(&socket).await?.accounts;
                let mut matching = accounts
                    .iter()
                    .filter(|a| label.is_empty() || a.label == label);
                let account = matching.next().context("no matching account")?;
                if matching.next().is_some() || account.label.is_empty() {
                    bail!("choose one account by its unique label");
                }
                if account.account_id.is_empty() || item.is_empty() {
                    bail!("missing pin identity. Update the service or use --path");
                }
                let mut pins = account.pins.iter().filter(|pin| {
                    pin.item == item
                        && drive_id
                            .as_ref()
                            .is_none_or(|drive| drive == &pin.collection)
                });
                let pin = pins.next().context(
                    "no matching pin. Check cirrove pins, update the service or use --path",
                )?;
                if pins.next().is_some() {
                    bail!("ambiguous pin. Check --drive-id with cirrove pins or use --path");
                }
                if pin.collection.is_empty() {
                    bail!("missing pin drive. Update the service or use --path");
                }
                let request = cirrove_service::RecordedPinRequest {
                    label: account.label.clone(),
                    account: account.account_id.clone(),
                    collection: pin.collection.clone(),
                    item,
                };
                cirrove_service::unpin_recorded(&socket, &request).await?
            } else {
                let request = cirrove_service::PinRequest {
                    label,
                    path,
                    ..Default::default()
                };
                cirrove_service::unpin(&socket, &request).await?
            };
            report_pin_change("unpinned", &reply)?;
        }
        Command::Forget {
            label,
            discard_unsent,
            state_dir: state,
        } => {
            let state = state.map(Ok).unwrap_or_else(state_dir)?;
            println!(
                "{}",
                cirrove_service::accounts::forget(&state, &label, discard_unsent)?
            );
        }
        Command::LocalData {
            discard_removed,
            state_dir: state,
        } => {
            let state = state.map(Ok).unwrap_or_else(state_dir)?;
            if discard_removed {
                let (count, bytes) = cirrove_service::accounts::discard_set_aside(&state)?;
                if count == 0 {
                    println!("Nothing set aside; nothing to delete.");
                } else {
                    println!(
                        "Deleted {count} removed connection(s), freeing {}.",
                        cirrove_service::human_bytes(bytes)
                    );
                }
            }
            let data = cirrove_service::accounts::local_data(&state)?;
            println!("{}", data.state_dir.display());
            for (label, bytes) in &data.live {
                println!("  {label}  {}", cirrove_service::human_bytes(*bytes));
            }
            if !data.set_aside.is_empty() {
                println!("  set aside by an earlier removal, kept in case you want it back:");
                for aside in &data.set_aside {
                    println!(
                        "    {}  {}",
                        aside.name,
                        cirrove_service::human_bytes(aside.bytes)
                    );
                }
            }
            println!(
                "  settings, locks and shared index  {}",
                cirrove_service::human_bytes(data.other_bytes)
            );
            println!(
                "  total  {}",
                cirrove_service::human_bytes(data.total_bytes())
            );
            let reclaimable = data.reclaimable_bytes();
            if reclaimable > 0 {
                println!(
                    "\n{} belongs to connections you already removed. \
                     `cirrove local-data --discard-removed` deletes it; nothing in the cloud is touched.",
                    cirrove_service::human_bytes(reclaimable)
                );
            }
        }
        Command::KeyringCheck => cirrove_service::accounts::keyring_check().await?,

        Command::Status { socket } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            println!("{}", serde_json::to_string_pretty(&status(&socket).await?)?);
        }
        Command::Diagnose {
            out,
            since,
            stdout,
            socket,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            let status_value = match status(&socket).await {
                Ok(status) => Ok(serde_json::to_value(&status)?),
                Err(error) => Err(cirrove_service::diagnostics::StatusFailure::from(&error)),
            };
            let kernel = std::process::Command::new("uname")
                .arg("-r")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .unwrap_or_else(|| "?".into());
            let mut entries = Vec::new();
            let journal = diagnostic_journal(&since, &mut entries).await;
            let hostname = std::process::Command::new("uname")
                .arg("-n")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .unwrap_or_default();
            let text = cirrove_service::diagnostics::bundle(
                env!("CARGO_PKG_VERSION"),
                &kernel,
                &hostname,
                status_value.as_ref().map_err(|&reason| reason),
                journal,
                &since,
            );
            if stdout {
                print!("{text}");
            } else {
                let path = out.unwrap_or_else(|| {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    PathBuf::from(format!("cirrove-diagnostics-{now}.txt"))
                });
                use std::os::unix::fs::OpenOptionsExt;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .with_context(|| format!("cannot write {}", path.display()))?;
                std::io::Write::write_all(&mut file, text.as_bytes())?;
                println!(
                    "wrote {}; read it before sharing it -- names and paths are replaced, but the replacement works on shapes, not meaning",
                    path.display()
                );
            }
        }
        Command::Recent {
            label,
            limit,
            socket,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            let reply =
                cirrove_service::recent(&socket, &cirrove_service::RecentRequest { label, limit })
                    .await?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            println!("From the cloud:");
            if reply.remote.is_empty() {
                println!("  nothing since this service started");
            }
            for change in reply.remote {
                println!(
                    "  {}  {}  {}{}",
                    change.at_unix,
                    if change.removed { "removed" } else { "changed" },
                    change.name,
                    if change.kind == "folder" { "/" } else { "" }
                );
            }
            println!("Saved here:");
            if reply.local.is_empty() {
                println!("  nothing in the journal");
            }
            for change in reply.local {
                println!(
                    "  {}  {}  {} bytes{}",
                    change.state,
                    change.name,
                    change.size,
                    change
                        .operation
                        .map(|id| format!("  [save {id}]"))
                        .unwrap_or_default()
                );
                print_save_failure(
                    &change.state,
                    change.replacement_failure,
                    change.creation_failure,
                );
            }
            // The count in `status` says how many were refused; this says
            // which, which is the difference between knowing and being able to
            // act. `discard-stuck` is the verb that clears them.
            if !reply.stuck.is_empty() {
                println!("Given up on:");
                for change in reply.stuck {
                    println!(
                        "  {}  {}  {}",
                        change.state,
                        change.what,
                        change.path.as_deref().unwrap_or(&change.name)
                    );
                }
            }
            // `status` reports these as `failed_uploads`, a number beside a
            // warning sign. Which file it was about could not be learned from
            // this program at all until now.
            if !reply.failed.is_empty() {
                println!("Saves that never reached the cloud:");
                for change in reply.failed {
                    let export = match (change.operation, change.size) {
                        (Some(id), Some(size)) => format!("  {size} bytes  [save {id}]"),
                        _ => String::new(),
                    };
                    println!(
                        "  {}  {}  {}{export}",
                        change.state,
                        change.what,
                        change.path.as_deref().unwrap_or(&change.name)
                    );
                    print_save_failure(
                        &change.state,
                        change.replacement_failure,
                        change.creation_failure,
                    );
                    // What the cloud has instead. Choosing between your version
                    // and theirs without being told anything about theirs is a
                    // guess; `keep-both` is the answer that needs no choice.
                    if let Some(instead) = &change.instead {
                        println!("      the cloud has: {instead}");
                    }
                }
            }
        }
        Command::Paths {
            label,
            paths,
            socket,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            let reply =
                cirrove_service::paths(&socket, &cirrove_service::PathsRequest { label, paths })
                    .await?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            for state in reply.states {
                let cover = match state.pinned.as_deref() {
                    Some("direct") => "pinned",
                    Some("inherited") => "pinned via folder",
                    _ => "not pinned",
                };
                let cover = if state.cached_only {
                    "current version cached temporarily, repeat pin to keep it"
                } else {
                    cover
                };
                match (state.refusal, state.kind.as_str()) {
                    (Some(refusal), _) => println!("{}  --  {refusal}", state.path),
                    // A folder's size is its subtree's, and nothing of a folder
                    // is "on disk"; the number would only invite the comparison.
                    (None, "folder") => println!("{}  folder  {cover}", state.path),
                    (None, _) => println!(
                        "{}  file  {cover}  {}/{} bytes on disk",
                        state.path, state.resident, state.size
                    ),
                }
            }
        }
        Command::OpenInBrowser {
            path,
            print_only,
            socket,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            open_in_browser::run(&socket, &path, print_only).await?;
        }
        Command::Share {
            path,
            print_only,
            status,
            json,
            create_link,
            audience,
            access,
            expires,
            yes,
            dialog,
            socket,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            share::run(
                &socket,
                &path,
                share::ShareCommandOptions {
                    print_only,
                    status,
                    json,
                    create_link,
                    audience,
                    access,
                    expires,
                    yes,
                    dialog,
                },
            )
            .await?;
        }
        Command::RetryStuck { label, socket } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            let reply = cirrove_service::retry_stuck(&socket, &label).await?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            println!(
                "{} change(s) will be tried again{}",
                reply.queued,
                match reply.conflicts {
                    0 => String::new(),
                    n => format!(
                        ". {n} conflict(s) remain on hold. Use keep-both for saves or discard-stuck for refused removals."
                    ),
                }
            );
        }
        Command::DeletePermanently {
            label,
            paths,
            yes,
            socket,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            use cirrove_service::item_access::{ItemAccessRequest, delete_checked, item_access};
            let accounts = status(&socket).await?.accounts;
            let mut matching = accounts
                .iter()
                .filter(|a| label.is_empty() || a.label == label);
            let account = matching.next().context("no matching account")?;
            if matching.next().is_some() {
                bail!("choose one account with --label");
            }
            let label = account.label.clone();
            let mut targets = Vec::new();
            let mut first_expiry = None;
            if paths.len() > cirrove_service::PATHS_PER_REQUEST {
                bail!("too many selected files");
            }
            if account.provider == "onedrive" {
                anyhow::ensure!(
                    account.mounted
                        && !account.recovery_only
                        && account.writable_mount != Some(false),
                    "Permanent deletion requires a writable OneDrive mount."
                );
                for path in &paths {
                    let request = ItemAccessRequest {
                        expected_item: None,
                        expected_engine: None,
                        selection: Some(cirrove_service::item_access::AccessMount {
                            account: account.account_id.clone(),
                            drive: account.drive_id.clone(),
                            root: account.root_id.clone(),
                            mount: account.mount_path.clone(),
                        }),
                        label: label.clone(),
                        path: path.clone(),
                        groups: false,
                    };
                    let reply = item_access(&socket, &request).await?;
                    if reply.selected_shortcut && reply.versioned_file {
                        bail!("Cirrove cannot permanently delete a file shortcut.");
                    }
                    if reply.checked_out == Some(true) {
                        bail!("Cirrove refuses permanent deletion of checked-out documents.");
                    }
                    if let Some(end) = reply.direct_role_expires_ms {
                        first_expiry = Some(first_expiry.map_or(end, |old: i64| old.min(end)));
                    }
                    if !reply.can_ask_to_destroy() {
                        if reply.pending_content_update {
                            bail!(
                                "OneDrive reports a pending content update. Wait for it to finish before deleting this file permanently."
                            );
                        }
                        if reply.pending_local_changes {
                            bail!(
                                "Resolve local changes to this file before deleting it permanently."
                            );
                        }
                        if reply.retention.delete_allowed == Some(false) {
                            bail!("OneDrive retention policy blocks deletion of this file");
                        }
                        if reply.retention_check_failed {
                            bail!(
                                "OneDrive retention policy check failed. Cirrove cannot offer permanent deletion."
                            );
                        }
                        if reply.item_rights.is_some_and(|rights| !rights.delete) {
                            bail!(
                                "SharePoint reports no delete right for this file. Nothing was deleted."
                            );
                        }
                        if reply.refusal.is_none()
                            && reply.target.is_some()
                            && reply.engine_instance.is_none()
                        {
                            bail!("Update the service before permanently deleting OneDrive files.");
                        }
                        bail!("could not verify a writable OneDrive file and direct write role");
                    }
                    let target = reply
                        .target
                        .filter(|t| t.path == *path && t.scope.account == account.account_id)
                        .context("selected item changed")?;
                    targets.push(target);
                }
                if targets
                    .windows(2)
                    .any(|pair| pair[0].engine_instance != pair[1].engine_instance)
                {
                    bail!("OneDrive connection restarted. Select the files again.");
                }
                // Two folder aliases can resolve to one file. A changed
                // revision between checks does not make it a second file.
                let mut seen = std::collections::HashSet::new();
                if targets
                    .iter()
                    .any(|file| !seen.insert((&file.scope, &file.item)))
                {
                    bail!(
                        "The selection includes the same OneDrive file more than once. Select it only once. Nothing was deleted."
                    );
                }
                recheck_onedrive_mount(&socket, account).await?;
                anyhow::ensure!(
                    !cirrove_service::item_access::role_expired(first_expiry),
                    "OneDrive role expired. Select the files again. Nothing was deleted."
                );
            } else if account.provider != "googledrive" {
                bail!("this provider or service does not support permanent deletion");
            }
            if !yes {
                // Asked here, in the program the person typed into, because the
                // daemon cannot see a dialogue and will not act without being
                // told this happened.
                println!(
                    "This removes {} file(s) without the recycle bin.",
                    paths.len()
                );
                for path in &paths {
                    println!("  {path}");
                }
                print!("There is no way back. Type yes to continue: ");
                use std::io::Write as _;
                std::io::stdout().flush().ok();
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if answer.trim() != "yes" {
                    println!("Nothing was removed.");
                    return Ok(());
                }
            }
            if !targets.is_empty() {
                for (index, target) in targets.into_iter().enumerate() {
                    if !yes || index > 0 {
                        recheck_onedrive_mount(&socket, account).await?;
                    }
                    // A confirmation can outlive any grant in the selection.
                    if cirrove_service::item_access::role_expired(first_expiry) {
                        if index == 0 {
                            bail!(
                                "OneDrive role expired. Select the files again. Nothing was deleted."
                            );
                        }
                        bail!(
                            "OneDrive role expired. Permanent deletion stopped after {index} file(s). Check which files remain."
                        );
                    }
                    let one = delete_checked(&socket, &label, target).await?;
                    if let Some(reason) = one.refusal {
                        bail!("{reason}");
                    }
                    let deletion = one
                        .deletions
                        .first()
                        .context("permanent deletion unconfirmed")?;
                    if let Some(reason) = &deletion.refusal {
                        bail!("{}  --  {reason}", deletion.path);
                    }
                    println!("{}  removed permanently", deletion.path);
                }
                return Ok(());
            }
            let reply = cirrove_service::delete_permanently(&socket, &label, paths).await?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let mut refused = 0;
            for deletion in &reply.deletions {
                match &deletion.refusal {
                    Some(why) => {
                        refused += 1;
                        println!("{}  --  {why}", deletion.path);
                    }
                    None => println!("{}  removed permanently", deletion.path),
                }
            }
            if refused > 0 {
                bail!("{refused} of {} were not removed", reply.deletions.len());
            }
        }
        Command::RecoverySaves {
            label,
            state,
            after,
            limit,
        } => {
            let state = match state {
                Some(state) => state,
                None => state_dir()?,
            };
            let rows = tokio::task::spawn_blocking(move || {
                cirrove_service::accounts::OfflineRecovery::open(&state, &label)?.list(after, limit)
            })
            .await??;
            println!("{}", serde_json::to_string_pretty(&rows)?);
        }
        Command::RecoveryWorking {
            label,
            state,
            active,
            socket,
            after,
            limit,
        } => {
            if active {
                let socket = socket.map(Ok).unwrap_or_else(socket_path)?;
                let reply = cirrove_service::recovery_working(
                    &socket,
                    &cirrove_service::RecoveryWorkingRequest {
                        label,
                        after,
                        limit,
                    },
                )
                .await?;
                if let Some(refusal) = reply.refusal {
                    bail!("{refusal}");
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"files":reply.files,"next":reply.next})
                    )?
                );
                return Ok(());
            }
            let state = match state {
                Some(state) => state,
                None => state_dir()?,
            };
            let (files, next) = tokio::task::spawn_blocking(move || {
                cirrove_service::accounts::OfflineRecovery::open(&state, &label)?
                    .working_list(after, limit)
            })
            .await??;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({"files":files,"next":next}))?
            );
        }
        Command::ExportWorking {
            label,
            state,
            active,
            socket,
            file,
            generation,
            destination,
        } => {
            if active {
                let socket = socket.map(Ok).unwrap_or_else(socket_path)?;
                let destination = if destination.is_absolute() {
                    destination
                } else {
                    std::env::current_dir()?.join(destination)
                };
                return active_working_export(
                    &socket,
                    cirrove_service::ExportWorkingRequest {
                        label,
                        file,
                        generation,
                        destination,
                    },
                )
                .await;
            }
            let state = match state {
                Some(state) => state,
                None => state_dir()?,
            };
            let destination = if destination.is_absolute() {
                destination
            } else {
                std::env::current_dir()?.join(destination)
            };
            let cancel = CancellationToken::new();
            let copy_cancel = cancel.clone();
            let mut task =
                tokio::task::spawn_blocking(move || {
                    cirrove_service::accounts::OfflineRecovery::open(&state, &label)?
                        .export_working(file, generation, &destination, &copy_cancel, |_| {})
                });
            let receipt = tokio::select! {
                result = &mut task => result??,
                _ = tokio::signal::ctrl_c() => { cancel.cancel(); task.await?? }
            };
            println!("{}", serde_json::to_string_pretty(&receipt)?);
        }
        Command::ReplaceNativePackage {
            label,
            account_id,
            path,
            item_id,
            etag,
            archive,
            source_root,
            source_layout,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            if cirrove_service::capabilities(&socket)
                .await?
                .capabilities
                .get("replace-native-package")
                != Some(&1)
            {
                bail!("this service does not support explicit native replacement");
            }
            let account = account_id.to_string();
            let selected = (item_id.clone(), etag.clone());
            let reply=cirrove_service::replace_native_package(&socket,&cirrove_service::ReplaceNativePackageRequest{label:label.clone(),expected_account_id:account.clone(),path,item_id,etag,archive,source_layout:match source_layout.as_deref(){Some("flat-numbers")=>cirrove_service::native_import::PackageSourceLayout::FlatNumbers,Some("flat-pages")=>cirrove_service::native_import::PackageSourceLayout::FlatPages,_=>cirrove_service::native_import::PackageSourceLayout::Wrapped},expected_root:source_root}).await.context("replacement reply unavailable; use list-native-replacements for this account before submitting again")?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let initial = reply.job.context("replacement job was not started")?;
            follow_native_replacement(&socket, &label, &account, &initial, None, Some(selected))
                .await?;
        }
        Command::AbandonNativeStage {
            label,
            account_id,
            operation,
            socket,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            let input = cirrove_service::native_abandon::NativeAbandonRequest {
                label,
                expected_account_id: account_id.to_string(),
                operation,
            };
            require_abandon_capability(&socket, "abandon-native-stage").await?;
            let reply = cirrove_service::native_abandon::abandon_native_stage(&socket, &input)
                .await
                .context(
                    "abandonment reply lost; inspect native-stage-abandonment before resubmitting",
                )?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let initial = reply.job.context("abandonment job unavailable")?;
            eprintln!(
                "Checking retained operation {operation}; no cloud retry or cleanup will be performed."
            );
            let following = async {
                loop {
                    let status = cirrove_service::status(&socket).await?;
                    let job = status
                        .accounts
                        .iter()
                        .filter(|a| {
                            a.label == input.label && a.account_id == input.expected_account_id
                        })
                        .flat_map(|a| &a.jobs)
                        .find(|j| j.id == initial.id)
                        .context("abandonment job unavailable; inspect native-stage-abandonment")?;
                    let progress = job
                        .native_abandon
                        .as_ref()
                        .context("abandonment progress missing")?;
                    if job.kind != cirrove_service::jobs::JobKind::AbandonNativeStage
                        || progress.operation != operation
                        || progress.account_id != input.expected_account_id
                    {
                        bail!("abandonment job binding changed");
                    }
                    if job.state == cirrove_service::jobs::JobState::Succeeded {
                        let receipt = progress
                            .receipt
                            .as_ref()
                            .context("abandonment receipt missing")?;
                        show_native_abandonment(&input, receipt)?;
                        return Ok::<_, anyhow::Error>(());
                    }
                    if !job.running() {
                        bail!(
                            "{}",
                            job.issue.as_deref().unwrap_or(
                                "abandonment not confirmed; inspect native-stage-abandonment"
                            )
                        );
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            };
            tokio::select! {
                result=following=>result?,
                _=tokio::signal::ctrl_c()=>{
                    let _=cirrove_service::stop_job(&socket,&cirrove_service::StopJobRequest{label:input.label.clone(),id:initial.id.clone()}).await;
                    bail!("Stop requested. A local commit may already have completed; inspect native-stage-abandonment. No cloud cleanup requested.");
                }
            }
        }
        Command::NativeStageAbandonment {
            label,
            account_id,
            operation,
            socket,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            require_abandon_capability(&socket, "native-stage-abandonment").await?;
            let input = cirrove_service::native_abandon::NativeAbandonRequest {
                label,
                expected_account_id: account_id.to_string(),
                operation,
            };
            let reply =
                cirrove_service::native_abandon::native_stage_abandonment(&socket, &input).await?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            if let Some(receipt) = reply.receipt {
                show_native_abandonment(&input, &receipt)?;
            } else {
                println!(
                    "No recorded local abandonment for {operation}. No cloud action performed."
                );
            }
        }
        Command::WatchNativeReplacement {
            label,
            account_id,
            operation,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            if cirrove_service::capabilities(&socket)
                .await?
                .capabilities
                .get("watch-native-replacement")
                != Some(&1)
            {
                bail!("this service does not support native replacement observation");
            }
            let account = account_id.to_string();
            let reply = cirrove_service::watch_native_replacement(
                &socket,
                &cirrove_service::WatchNativeReplacementRequest {
                    label: label.clone(),
                    expected_account_id: account.clone(),
                    operation,
                },
            )
            .await
            .context("replacement observation could not attach; no replacement submitted")?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let initial = reply.job.context("replacement watch was not started")?;
            eprintln!("Observing retained replacement {operation}; no replacement submitted.");
            follow_native_replacement(&socket, &label, &account, &initial, Some(operation), None)
                .await?;
        }
        Command::ListNativeReplacements {
            label,
            account_id,
            after,
            limit,
            json,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            if cirrove_service::capabilities(&socket)
                .await?
                .capabilities
                .get("list-native-replacements")
                != Some(&1)
            {
                bail!("this service does not support retained replacement discovery");
            }
            let reply = cirrove_service::list_native_replacements(
                &socket,
                &cirrove_service::ListNativeReplacementsRequest {
                    label,
                    expected_account_id: account_id.to_string(),
                    after,
                    limit,
                },
            )
            .await?;
            if let Some(refusal) = &reply.refusal {
                bail!("{refusal}");
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&reply)?);
            } else {
                println!(
                    "Retained replacements for {account_id}; historical receipts, current recovery availability may differ."
                );
                for item in &reply.operations {
                    println!(
                        "{} {:?} original {:?} revision {:?} current {:?} recovery {:?} handoff receipt {}",
                        item.operation,
                        item.state,
                        item.original.item,
                        item.original.etag,
                        item.current.as_ref().map(|n| &n.item),
                        item.recovery.as_ref().map(|n| &n.item),
                        item.handoff_receipt_recorded
                    );
                }
                if let Some(next) = reply.next {
                    println!("Next page: --after {next}");
                }
            }
        }
        Command::ListNativeTrash {
            label,
            account_id,
            after,
            limit,
            json,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            if cirrove_service::capabilities(&socket)
                .await?
                .capabilities
                .get("list-native-trash")
                != Some(&1)
            {
                bail!("this service does not support discovering retained native Trash operations");
            }
            let reply = cirrove_service::list_native_trash(
                &socket,
                &cirrove_service::ListNativeTrashRequest {
                    label,
                    expected_account_id: account_id.to_string(),
                    after,
                    limit,
                },
            )
            .await?;
            if let Some(refusal) = &reply.refusal {
                bail!("{refusal}");
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&reply)?);
            } else {
                println!(
                    "Recorded native Trash operations for {account_id}; historical evidence, current cloud state may differ."
                );
                for row in &reply.operations {
                    println!(
                        "{}  {:?}  {:?}  item {:?}  original revision {:?}  removal receipt {}  metadata absence {}",
                        row.operation,
                        row.state,
                        row.name,
                        row.item_id,
                        row.etag,
                        row.removal_receipt_recorded,
                        row.metadata_absence_recorded
                    );
                }
                if let Some(next) = reply.next {
                    println!("Next page: --after {next}");
                }
            }
        }
        Command::TrashNativeDocument {
            label,
            account_id,
            path,
            item_id,
            etag,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            if cirrove_service::capabilities(&socket)
                .await?
                .capabilities
                .get("trash-native-document")
                != Some(&1)
            {
                bail!("this service does not support explicit native document Trash");
            }
            let account = account_id.to_string();
            let reply=cirrove_service::trash_native_document(&socket,&cirrove_service::TrashNativeDocumentRequest{label:label.clone(),expected_account_id:account.clone(),path,item_id,etag}).await.context("native Trash reply unavailable; use list-native-trash with this exact account before resubmitting")?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let initial = reply
                .job
                .context("native Trash admission was not started")?;
            eprintln!(
                "Native Trash admission started [{}]. Stopping observation never discards a queued removal.",
                initial.id
            );
            follow_native_trash(&socket, &label, &account, &initial, None).await?;
        }
        Command::WatchNativeTrash {
            label,
            account_id,
            operation,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            if cirrove_service::capabilities(&socket)
                .await?
                .capabilities
                .get("watch-native-trash")
                != Some(&1)
            {
                bail!("this service does not support observing retained native Trash operations");
            }
            let account = account_id.to_string();
            let reply = cirrove_service::watch_native_trash(
                &socket,
                &cirrove_service::WatchNativeTrashRequest {
                    label: label.clone(),
                    expected_account_id: account.clone(),
                    operation,
                },
            )
            .await
            .context("native Trash observer could not attach; no removal was submitted")?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let initial = reply
                .job
                .context("native Trash observation was not started")?;
            eprintln!("Checking retained native Trash [{operation}]. No removal was submitted.");
            follow_native_trash(&socket, &label, &account, &initial, Some(operation)).await?;
        }
        Command::ImportNativePackage {
            label,
            account_id,
            archive,
            source_root,
            source_layout,
            parent,
            name,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            let capabilities = cirrove_service::capabilities(&socket).await?;
            if capabilities.capabilities.get("import-native-package") != Some(&1) {
                bail!("this service does not support native document import");
            }
            if account_id.is_some()
                && capabilities
                    .capabilities
                    .get("import-native-package-account-binding")
                    != Some(&1)
            {
                bail!("this service does not support native import account binding");
            }
            let account_id = account_id.map(|id| id.to_string());
            let archive = if archive.is_absolute() {
                archive
            } else {
                std::env::current_dir()?.join(archive)
            };
            let reply = cirrove_service::import_native_package(
                &socket,
                &cirrove_service::ImportNativePackageRequest {
                    label: label.clone(),
                    expected_account_id: account_id.clone(),
                    archive,
                    source_layout: match source_layout.as_deref() {
                        Some("flat-numbers") => {
                            cirrove_service::native_import::PackageSourceLayout::FlatNumbers
                        }
                        Some("flat-pages") => {
                            cirrove_service::native_import::PackageSourceLayout::FlatPages
                        }
                        _ => cirrove_service::native_import::PackageSourceLayout::Wrapped,
                    },
                    expected_root: source_root,
                    parent,
                    name: name.clone(),
                },
            )
            .await
            .context(
                "import response unavailable; inspect Cirrove jobs before submitting another copy",
            )?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let initial = reply.job.context("import was not accepted")?;
            eprintln!(
                "Native import started [{}]. Closing this command does not discard a queued upload.",
                initial.id
            );
            follow_native_import(
                &socket,
                &label,
                &initial,
                &name,
                None,
                account_id.as_deref(),
            )
            .await?;
        }
        Command::WatchNativeImport {
            label,
            account_id,
            operation,
            socket,
        } => {
            let socket = match socket {
                Some(path) => path,
                None => socket_path()?,
            };
            if cirrove_service::capabilities(&socket)
                .await?
                .capabilities
                .get("watch-native-import")
                != Some(&1)
            {
                bail!("this service does not support observing retained native imports");
            }
            let account_id = account_id.to_string();
            let reply = cirrove_service::watch_native_import(
                &socket,
                &cirrove_service::WatchNativeImportRequest {
                    label: label.clone(),
                    expected_account_id: account_id.clone(),
                    operation,
                },
            )
            .await
            .context("could not attach import observer; no archive was submitted")?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let initial = reply
                .job
                .context("native import observation was not accepted")?;
            if initial
                .native_import
                .as_ref()
                .is_none_or(|p| p.operation != operation)
            {
                bail!("native import observer bound a different saved operation");
            }
            eprintln!("Watching retained native import [{operation}]. No archive was submitted.");
            follow_native_import(
                &socket,
                &label,
                &initial,
                &initial.name,
                Some(operation),
                Some(&account_id),
            )
            .await?;
        }
        Command::ExportSave {
            label,
            operation,
            destination,
            socket,
            offline,
            state,
        } => {
            if offline {
                let state = match state {
                    Some(state) => state,
                    None => state_dir()?,
                };
                let destination = if destination.is_absolute() {
                    destination
                } else {
                    std::env::current_dir()?.join(destination)
                };
                let cancel = CancellationToken::new();
                let copy_cancel = cancel.clone();
                let mut task = tokio::task::spawn_blocking(move || {
                    cirrove_service::accounts::OfflineRecovery::open(&state, &label)?.export(
                        operation,
                        &destination,
                        &copy_cancel,
                        |_| {},
                    )
                });
                let receipt = tokio::select! {
                    result = &mut task => result??,
                    _ = tokio::signal::ctrl_c() => {
                        cancel.cancel();
                        task.await??
                    }
                };
                println!(
                    "Saved {} verified bytes to {} (SHA-256 {}). The cloud operation is unchanged.",
                    receipt.size,
                    receipt.destination.display(),
                    receipt.sha256
                );
                return Ok(());
            }
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            let destination = if destination.is_absolute() {
                destination
            } else {
                std::env::current_dir()?.join(destination)
            };
            let reply = cirrove_service::export_save(
                &socket,
                &cirrove_service::ExportSaveRequest {
                    label: label.clone(),
                    operation,
                    destination,
                },
            )
            .await?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let job = reply.job.context("export was not accepted")?;
            println!(
                "Export started [{}]; use cirrove stop with this job ID to cancel",
                job.id
            );
            loop {
                let status = cirrove_service::status(&socket).await?;
                let current = status
                    .accounts
                    .iter()
                    .flat_map(|a| &a.jobs)
                    .find(|j| j.id == job.id)
                    .context(
                        "export result is unavailable; inspect the destination before trying again",
                    )?;
                if current.state == cirrove_service::jobs::JobState::Succeeded {
                    let receipt = current.export.as_ref().context("export receipt missing")?;
                    if receipt.operation != operation {
                        bail!("unexpected export receipt");
                    }
                    println!(
                        "Saved {} verified bytes to {} (SHA-256 {}). The cloud operation is unchanged.",
                        receipt.size,
                        receipt.destination.display(),
                        receipt.sha256
                    );
                    break;
                }
                if !current.running() {
                    bail!(
                        "{}",
                        current
                            .issue
                            .as_deref()
                            .unwrap_or("export did not complete")
                    );
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
        Command::KeepBoth {
            label,
            socket,
            check,
        } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            if check {
                let report = cirrove_service::check_keep_both(&socket, &label).await?;
                println!(
                    "No copies queued by this check. Refused saves examined: {}",
                    report.considered
                );
                println!("Passed preliminary checks: {}", report.passed);
                println!(
                    "Direct owner without reported Add rights: {}",
                    report.owner_fallback
                );
                println!("Folder disallows new files: {}", report.add_denied);
                println!("Permission to add files unknown: {}", report.add_unknown);
                if report.location_mismatch > 0 {
                    println!(
                        "Name or folder differs from the index: {}",
                        report.location_mismatch
                    );
                    println!("Wait for the file list to update, then check again.");
                }
                println!(
                    "Other or incomplete checks: {}",
                    report.other_checks().expect("validated recovery counts")
                );
                if report.considered == 1000 {
                    println!("Only the latest 1000 refused saves were examined.");
                }
                println!("Upload remains unverified. Export local saves before requesting copies.");
                return Ok(());
            }
            let reply = cirrove_service::keep_both(&socket, &label).await?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            let missed = reply.considered.saturating_sub(reply.kept);
            println!(
                "{} refused save(s) now have a copy queued beside the cloud's version{}",
                reply.kept,
                match missed {
                    0 => String::new(),
                    // Said rather than swallowed: the person is being told their
                    // work is safe, so the exceptions have to be named.
                    n => format!(
                        "; {n} could not be queued. Check the original folder and recovery status"
                    ),
                }
            );
            if reply.add_denied > 0 || reply.add_unknown > 0 {
                println!("Folder disallows new files: {}", reply.add_denied);
                println!("Permission to add files unknown: {}", reply.add_unknown);
                println!("Export the local saves before trying again.");
            }
        }
        Command::DiscardStuck { label, socket } => {
            let socket = match socket {
                Some(p) => p,
                None => socket_path()?,
            };
            let reply = cirrove_service::discard_stuck(&socket, &label).await?;
            if let Some(refusal) = reply.refusal {
                bail!("{refusal}");
            }
            println!(
                "abandoned {} change(s); {} still stuck",
                reply.discarded, reply.remaining
            );
        }
        Command::Demo { state_dir } => {
            private_dir(&state_dir)?;
            let path = state_dir.join("demo.db");
            let mut store = Store::open(&path)?;
            let scope = Scope {
                account: "demo".into(),
                provider: "fixture".into(),
                collection: "sample-drive".into(),
            };
            store.begin(&scope, true)?;
            let node = Node {
                package: false,
                id: "sample-file".into(),
                parent_id: None,
                name: "Welcome.txt".into(),
                kind: NodeKind::File,
                size: 42,
                modified_unix: 0,
                etag: Some("v1".into()),
                content_version: None,
                target: None,
            };
            store.stage(
                &scope,
                None,
                &ChangePage {
                    changes: vec![Change::Upsert(node)],
                    checkpoint: Checkpoint::Continue(Cursor("fixture-page-2".into())),
                },
            )?;
            drop(store);
            let mut store = Store::open(&path)?;
            let cursor = store.begin(&scope, false)?;
            store.stage(
                &scope,
                cursor.as_ref(),
                &ChangePage {
                    changes: vec![],
                    checkpoint: Checkpoint::Complete(Cursor("fixture-delta-1".into())),
                },
            )?;
            println!(
                "Demo complete: resumed a staged page and atomically published {} synthetic file. No cloud access.",
                store.nodes(&scope)?.len()
            );
        }
        Command::IndexOnedrive {
            account,
            drive,
            token_file,
            state_dir: state,
            reset,
        } => {
            if account.is_empty() || drive.is_empty() {
                bail!("account and drive must not be empty");
            }
            let meta = std::fs::symlink_metadata(&token_file)
                .context("cannot inspect access-token file")?;
            if !meta.is_file()
                || meta.file_type().is_symlink()
                || meta.permissions().mode() & 0o077 != 0
                || meta.uid() != std::fs::metadata("/proc/self")?.uid()
                || meta.len() > 65536
            {
                bail!("token file must be an owned private regular file, at most 64 KiB");
            }
            let token =
                std::fs::read_to_string(&token_file).context("cannot read access-token file")?;
            if token.trim().is_empty() {
                bail!("access-token file is empty");
            }
            let provider = OneDrive::new(
                account.clone(),
                Arc::new(StaticToken(SecretString::from(token.trim().to_owned()))),
            )?;
            let state = match state {
                Some(p) => p,
                None => state_dir()?,
            };
            private_dir(&state)?;
            let scope = Scope {
                account,
                provider: cirrove_onedrive::PROVIDER_ID.into(),
                collection: drive,
            };
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                shutdown.cancel();
            });
            let pages = refresh(
                &provider,
                &scope,
                &state.join("metadata.db"),
                reset,
                &cancel,
                None,
            )
            .await?;
            println!(
                "Metadata refresh complete ({pages} pages). No file content downloaded or cloud files modified."
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod icloud_access_tests {
    use super::*;
    #[test]
    fn native_trash_list_cli_has_exact_account_bounded_page_and_no_mutation_inputs() {
        let base = [
            "cirrove",
            "list-native-trash",
            "--label",
            "Cloud",
            "--account-id",
            "11111111-1111-4111-8111-111111111111",
        ];
        assert!(matches!(
            Args::try_parse_from(base).expect("read page").command,
            Command::ListNativeTrash {
                limit: 100,
                after: None,
                ..
            }
        ));
        for limit in ["0", "101", "4294967295"] {
            let mut args = base.to_vec();
            args.extend(["--limit", limit]);
            assert!(Args::try_parse_from(args).is_err());
        }
        for extra in ["--path", "--etag", "--item-id", "--retry", "--permanent"] {
            let mut args = base.to_vec();
            args.extend([extra, "forbidden"]);
            assert!(Args::try_parse_from(args).is_err());
        }
        let mut args = base.to_vec();
        args.extend(["--limit", "1", "--after", "42", "--json"]);
        assert!(matches!(
            Args::try_parse_from(args).expect("bounded page").command,
            Command::ListNativeTrash {
                limit: 1,
                after: Some(42),
                json: true,
                ..
            }
        ));
        assert!(Args::try_parse_from(&base[..4]).is_err());
    }
    #[test]
    fn native_trash_cli_requires_exact_binding_and_watch_cannot_accept_mutation_fields() {
        let args = [
            "cirrove",
            "trash-native-document",
            "--label",
            "Cloud",
            "--account-id",
            "11111111-1111-4111-8111-111111111111",
            "--path",
            "Folder/Own \"quoted\"; $.pages",
            "--item-id",
            "FILE::com.apple.CloudDocs::own",
            "--etag",
            "original-v1",
        ];
        assert!(
            matches!(Args::try_parse_from(args).expect("bound removal").command,Command::TrashNativeDocument{path,..} if path==args[7])
        );
        for missing in [4, 6, 8, 10] {
            let mut incomplete = args.to_vec();
            incomplete.drain(missing..missing + 2);
            assert!(Args::try_parse_from(incomplete).is_err());
        }
        let watch = [
            "cirrove",
            "watch-native-trash",
            "--label",
            "Cloud",
            "--account-id",
            "11111111-1111-4111-8111-111111111111",
            "--operation",
            "22222222-2222-4222-8222-222222222222",
        ];
        assert!(Args::try_parse_from(watch).is_ok());
        for extra in [
            "--path",
            "--item-id",
            "--etag",
            "--archive",
            "--retry",
            "--permanent",
        ] {
            let mut invalid = watch.to_vec();
            invalid.extend([extra, "forbidden"]);
            assert!(Args::try_parse_from(invalid).is_err());
        }
    }
    #[test]
    fn native_import_watch_requires_exact_account_and_operation_without_source_arguments() {
        let args = [
            "cirrove",
            "watch-native-import",
            "--label",
            "Cloud",
            "--account-id",
            "11111111-1111-4111-8111-111111111111",
            "--operation",
            "22222222-2222-4222-8222-222222222222",
        ];
        assert!(Args::try_parse_from(args).is_ok());
        assert!(Args::try_parse_from(&args[..6]).is_err());
        let mut wrong = args.to_vec();
        wrong.extend(["--archive", "/must/not/read.pages"]);
        assert!(Args::try_parse_from(wrong).is_err());
        assert!(
            Args::try_parse_from([
                "cirrove",
                "watch-native-import",
                "--label",
                "Cloud",
                "--operation",
                "22222222-2222-4222-8222-222222222222"
            ])
            .is_err()
        );
    }
    #[test]
    fn native_archive_cli_flat_choice_is_explicit_and_excludes_source_root() {
        for verb in ["import-native-package", "replace-native-package"] {
            let mut args = vec![
                "cirrove",
                verb,
                "--label",
                "Owned",
                "--archive",
                "/var/tmp/source.numbers",
            ];
            if verb == "import-native-package" {
                args.extend(["--name", "Copy.numbers"]);
            } else {
                args.extend([
                    "--account-id",
                    "11111111-1111-4111-8111-111111111111",
                    "--path",
                    "Owned.numbers",
                    "--item-id",
                    "owned-id",
                    "--etag",
                    "v1",
                ]);
            }
            assert!(Args::try_parse_from(&args).is_err());
            let mut flat = args.clone();
            flat.extend(["--source-layout", "flat-numbers"]);
            assert!(Args::try_parse_from(&flat).is_ok());
            flat.extend(["--source-root", "Invented.numbers"]);
            assert!(Args::try_parse_from(flat).is_err());
            let mut unknown = args.clone();
            unknown.extend(["--source-layout", "auto"]);
            assert!(Args::try_parse_from(unknown).is_err());
            args.extend(["--source-root", "Source.numbers"]);
            assert!(Args::try_parse_from(args).is_ok());
        }
    }
    #[test]
    fn native_archive_cli_flat_pages_choice_is_explicit_and_excludes_source_root() {
        for verb in ["import-native-package", "replace-native-package"] {
            let mut args = vec![
                "cirrove",
                verb,
                "--label",
                "Owned",
                "--archive",
                "/var/tmp/source.pages",
            ];
            if verb == "import-native-package" {
                args.extend(["--name", "Copy.pages"]);
            } else {
                args.extend([
                    "--account-id",
                    "11111111-1111-4111-8111-111111111111",
                    "--path",
                    "Owned.pages",
                    "--item-id",
                    "owned-id",
                    "--etag",
                    "v1",
                ]);
            }
            assert!(Args::try_parse_from(&args).is_err());
            let mut flat = args.clone();
            flat.extend(["--source-layout", "flat-pages"]);
            assert!(Args::try_parse_from(&flat).is_ok());
            flat.extend(["--source-root", "Invented.pages"]);
            assert!(Args::try_parse_from(flat).is_err());
            let mut unknown = args.clone();
            unknown.extend(["--source-layout", "auto"]);
            assert!(Args::try_parse_from(unknown).is_err());
            args.extend(["--source-root", "Source.pages"]);
            assert!(Args::try_parse_from(args).is_ok());
        }
    }
    #[test]
    fn native_import_requires_explicit_source_root_and_destination_name() {
        let valid = [
            "cirrove",
            "import-native-package",
            "--label",
            "Cloud",
            "--archive",
            "/local/source.pages",
            "--source-root",
            "Source.pages",
            "--name",
            "Copy.pages",
        ];
        let mut empty_label = valid;
        empty_label[3] = "";
        assert!(Args::try_parse_from(empty_label).is_err());
        assert!(matches!(
            Args::try_parse_from(valid)
                .expect("explicit import")
                .command,
            Command::ImportNativePackage { .. }
        ));
        assert!(
            Args::try_parse_from([
                "cirrove",
                "import-native-package",
                "--label",
                "Cloud",
                "--archive",
                "/local/source.pages",
                "--name",
                "Copy.pages"
            ])
            .is_err()
        );
    }

    use cirrove_auth::AccessMode;

    #[test]
    fn microsoft_connection_defaults_to_builtin_registration_and_accepts_overrides() {
        let args = [
            "cirrove",
            "connect",
            "--label",
            "OneDrive",
            "--mount-path",
            "/tmp/m",
        ];
        let parsed = Args::try_parse_from(args).expect("connect without --client-id or --tenant");
        let Command::Connect {
            client_id,
            tenant,
            write_access,
            ..
        } = parsed.command
        else {
            panic!("wrong command")
        };
        assert!(client_id.is_none());
        assert_eq!(tenant, "common");
        assert_eq!(connection_access(write_access), AccessMode::ReadOnly);
        let default_reg = microsoft_registration(client_id, tenant);
        assert_eq!(
            default_reg,
            cirrove_auth::AppRegistration::Microsoft {
                client_id: cirrove_auth::microsoft::default_client_id().into(),
                authority: "common".into(),
            }
        );
        assert!(default_reg.validate().is_ok());
        let help = microsoft_client_id_help();
        assert!(help.contains(cirrove_auth::microsoft::default_client_id()));
        assert_eq!(
            help.contains("cirrove.org"),
            cirrove_auth::microsoft::uses_public_client_id()
        );

        let custom_client = "00000000-0000-4000-8000-000000000042";
        let custom_tenant = "00000000-0000-4000-8000-000000000099";
        let parsed = Args::try_parse_from(args.into_iter().chain([
            "--client-id",
            custom_client,
            "--tenant",
            custom_tenant,
            "--state-dir",
            "/tmp/s",
            "--write-access",
        ]))
        .expect("connect with explicit client-id and tenant");
        let Command::Connect {
            client_id,
            tenant,
            write_access,
            ..
        } = parsed.command
        else {
            panic!("wrong command")
        };
        let custom_reg = microsoft_registration(client_id, tenant);
        assert_eq!(
            custom_reg,
            cirrove_auth::AppRegistration::Microsoft {
                client_id: custom_client.into(),
                authority: custom_tenant.into(),
            }
        );
        assert!(custom_reg.validate().is_ok());
        assert_eq!(connection_access(write_access), AccessMode::ReadWrite);

        let empty_explicit =
            Args::try_parse_from(args.into_iter().chain(["--client-id", ""])).expect("CLI");
        let Command::Connect {
            client_id, tenant, ..
        } = empty_explicit.command
        else {
            panic!("wrong command")
        };
        assert!(
            microsoft_registration(client_id, tenant)
                .validate()
                .is_err(),
            "an explicit empty --client-id flag must still fail UUID validation"
        );
    }

    #[test]
    fn account_commands_accept_an_explicit_daemon_socket() {
        for command in [
            "reauth Cloud",
            "connect-google --label Cloud --mount-path /mount",
            "connect-dropbox --label Cloud --mount-path /mount",
            "connect-nextcloud --label Cloud --mount-path /mount --server https://example.invalid",
            "connect-plugin ext.test.store --label Cloud --mount-path /mount",
        ] {
            let args = ["cirrove"]
                .into_iter()
                .chain(command.split_whitespace())
                .chain(["--state-dir", "/state", "--socket", "/custom.sock"]);
            Args::try_parse_from(args).unwrap_or_else(|error| panic!("{command}: {error}"));
        }
    }

    #[test]
    fn dropbox_connection_defaults_read_only_and_uses_an_optional_app_override() {
        let args = [
            "cirrove",
            "connect-dropbox",
            "--label",
            "Cloud",
            "--mount-path",
            "/nonexistent/mount",
        ];
        let parsed = Args::try_parse_from(args).expect("CLI");
        let Command::ConnectDropbox(DropboxArgs {
            app_key,
            write_access,
            ..
        }) = parsed.command
        else {
            panic!("wrong command")
        };
        assert!(app_key.is_none());
        assert_eq!(connection_access(write_access), AccessMode::ReadOnly);

        let parsed = Args::try_parse_from(args.into_iter().chain([
            "--write-access",
            "--app-key",
            "fixture-public-key",
        ]))
        .expect("CLI");
        let Command::ConnectDropbox(DropboxArgs {
            app_key,
            write_access,
            ..
        }) = parsed.command
        else {
            panic!("wrong command")
        };
        assert_eq!(app_key.as_deref(), Some("fixture-public-key"));
        assert_eq!(connection_access(write_access), AccessMode::ReadWrite);
    }

    #[test]
    fn dropbox_shared_folder_accepts_explicit_write_access() {
        let args = [
            "cirrove",
            "connect-dropbox",
            "--label",
            "Cloud",
            "--mount-path",
            "/nonexistent/mount",
            "--shared-folder",
            "/Shared documents",
        ];
        let parsed = Args::try_parse_from(args).expect("CLI");
        let Command::ConnectDropbox(DropboxArgs {
            shared_folder,
            write_access,
            ..
        }) = parsed.command
        else {
            panic!("wrong command")
        };
        assert_eq!(shared_folder.as_deref(), Some("/Shared documents"));
        assert!(!write_access);
        let parsed = Args::try_parse_from(args.into_iter().chain(["--write-access"]))
            .expect("writable share");
        assert!(matches!(
            parsed.command,
            Command::ConnectDropbox(DropboxArgs {
                shared_folder: Some(_),
                write_access: true,
                ..
            })
        ));
    }

    #[test]
    fn nextcloud_connection_accepts_explicit_write_access() {
        let args = [
            "cirrove",
            "connect-nextcloud",
            "--label",
            "Cloud",
            "--server",
            "https://nextcloud.example.invalid/",
            "--mount-path",
            "/nonexistent/mount",
        ];
        for expected in [AccessMode::ReadOnly, AccessMode::ReadWrite] {
            let flags = (expected == AccessMode::ReadWrite).then_some("--write-access");
            let parsed = Args::try_parse_from(args.into_iter().chain(flags)).expect("CLI");
            let Command::ConnectNextcloud { write_access, .. } = parsed.command else {
                panic!("wrong command")
            };
            assert_eq!(connection_access(write_access), expected);
        }
    }

    #[test]
    fn icloud_connection_defaults_read_only_and_write_choice_is_explicit() {
        for requested in [false, true] {
            let mut args = vec![
                "cirrove",
                "connect-icloud",
                "--label",
                "Cloud",
                "--apple-id",
                "synthetic@example.invalid",
                "--mount-path",
                "/nonexistent/mount",
            ];
            if requested {
                args.push("--write-access");
            }
            let parsed = Args::try_parse_from(args).expect("CLI");
            let Command::ConnectIcloud { write_access, .. } = parsed.command else {
                panic!("wrong command")
            };
            assert_eq!(
                connection_access(write_access),
                if requested {
                    AccessMode::ReadWrite
                } else {
                    AccessMode::ReadOnly
                }
            );
        }
    }

    #[test]
    fn reauth_preserves_mode_unless_one_explicit_access_flag_is_given() {
        for (flag, expected) in [
            (None, None),
            (Some("--write-access"), Some(AccessMode::ReadWrite)),
            (Some("--read-only"), Some(AccessMode::ReadOnly)),
        ] {
            let mut args = vec!["cirrove", "reauth", "Cloud"];
            if let Some(flag) = flag {
                args.push(flag);
            }
            let parsed = Args::try_parse_from(args).expect("CLI");
            let Command::Reauth {
                write_access,
                read_only,
                ..
            } = parsed.command
            else {
                panic!("wrong command")
            };
            assert_eq!(reauth_access(write_access, read_only), expected);
        }
        assert!(
            Args::try_parse_from([
                "cirrove",
                "reauth",
                "Cloud",
                "--write-access",
                "--read-only"
            ])
            .is_err()
        );
    }
    #[test]
    fn native_stage_abandonment_cli_requires_exact_identity_and_accepts_no_mutation_payload() {
        for verb in ["abandon-native-stage", "native-stage-abandonment"] {
            let base = [
                "cirrove",
                verb,
                "--label",
                "Owned",
                "--account-id",
                "00000000-0000-4000-8000-000000000001",
                "--operation",
                "00000000-0000-4000-8000-000000000002",
            ];
            assert!(Args::try_parse_from(base).is_ok());
            assert!(Args::try_parse_from(&base[..6]).is_err());
            let mut forged = base.to_vec();
            forged.extend(["--archive", "/var/tmp/other.pages"]);
            assert!(Args::try_parse_from(forged).is_err());
        }
    }
    #[test]
    fn native_replacement_cli_requires_bound_original_and_keeps_observers_read_only() {
        let base = [
            "cirrove",
            "replace-native-package",
            "--label",
            "Owned",
            "--account-id",
            "00000000-0000-4000-8000-000000000001",
            "--path",
            "Folder/Owned.pages",
            "--item-id",
            "FILE::com.apple.CloudDocs::owned",
            "--etag",
            "v1",
            "--archive",
            "/var/tmp/source ; $(literal).zip",
            "--source-root",
            "Source.pages",
        ];
        assert!(matches!(
            Args::try_parse_from(base).expect("valid replacement arguments").command,
            Command::ReplaceNativePackage { archive, .. }
                if archive == std::path::Path::new(base[13])
        ));
        for option in [
            "--account-id",
            "--path",
            "--item-id",
            "--etag",
            "--archive",
            "--source-root",
        ] {
            let index = base
                .iter()
                .position(|s| *s == option)
                .expect("required option in fixture");
            let mut args = base.to_vec();
            args.drain(index..index + 2);
            assert!(Args::try_parse_from(args).is_err(), "{option}");
        }
        for verb in ["watch-native-replacement", "list-native-replacements"] {
            let mut args = vec!["cirrove", verb, "--label", "Owned", "--account-id", base[5]];
            if verb.starts_with("watch") {
                args.extend(["--operation", base[5]]);
            }
            assert!(Args::try_parse_from(args.clone()).is_ok());
            args.extend(["--archive", "/var/tmp/not-submitted.zip"]);
            assert!(Args::try_parse_from(args).is_err());
        }
        for limit in ["0", "101"] {
            assert!(
                Args::try_parse_from([
                    "cirrove",
                    "list-native-replacements",
                    "--label",
                    "Owned",
                    "--account-id",
                    base[5],
                    "--limit",
                    limit
                ])
                .is_err()
            );
        }
    }
}
