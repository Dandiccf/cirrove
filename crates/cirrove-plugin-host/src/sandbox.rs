use crate::TrustedPlugin;
use anyhow::{Context, Result, ensure};
use secrecy::zeroize::Zeroizing;
use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
    process::Stdio,
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::AsyncReadExt,
    process::{Child, ChildStdin, ChildStdout, Command},
    task::JoinHandle,
    time::timeout,
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxPolicy {
    #[default]
    RequireBubblewrap,
    /// Allows the plugin to run with the user's filesystem access if namespaces are unavailable.
    AutoPreferBubblewrap,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isolation {
    Bubblewrap,
    EnvironmentOnly,
}

pub(crate) struct Process {
    pub output: ChildStdout,
    pub child: Child,
    pub isolation: Isolation,
    stderr: JoinHandle<bool>,
    _scratch: TempDir,
}

fn configure(command: &mut Command, dir: &Path, isolation: Isolation) {
    command
        .kill_on_drop(true)
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env(
            "TMPDIR",
            if isolation == Isolation::Bubblewrap {
                Path::new("/var/tmp")
            } else {
                dir
            },
        );
    for name in ["SSL_CERT_FILE", "SSL_CERT_DIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
}

fn wrapped(dir: &Path, plugin: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/bwrap");
    configure(&mut cmd, dir, Isolation::Bubblewrap);
    cmd.args([
        "--die-with-parent",
        "--new-session",
        "--unshare-ipc",
        "--unshare-uts",
        "--unshare-pid",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
    ]);
    for path in [
        "/usr",
        "/lib",
        "/lib64",
        "/bin",
        "/etc/ssl",
        "/etc/ca-certificates",
        "/etc/resolv.conf",
        "/etc/hosts",
        "/etc/nsswitch.conf",
    ] {
        if Path::new(path).exists() {
            cmd.args(["--ro-bind", path, path]);
        }
    }
    cmd.arg("--bind")
        .arg(dir)
        .args(["/var/tmp", "--ro-bind"])
        .arg(plugin)
        .args(["/plugin", "--chdir", "/var/tmp"]);
    cmd
}

pub(crate) fn contains_canary(bytes: &[u8], canary: &[u8]) -> bool {
    // Match even a truncated prefix or UUID fragment, across read boundaries.
    canary
        .windows(8)
        .any(|needle| bytes.windows(8).any(|w| w == needle))
}

impl Process {
    pub async fn spawn(
        plugin: &TrustedPlugin,
        policy: SandboxPolicy,
        canary: Option<String>,
    ) -> Result<Self> {
        let fs = Command::new("/usr/bin/findmnt")
            .env_clear()
            .args(["-no", "FSTYPE", "-T", "/var/tmp"])
            .output()
            .await?;
        let kind = std::str::from_utf8(&fs.stdout)?.trim();
        ensure!(
            fs.status.success() && !matches!(kind, "tmpfs" | "ramfs" | ""),
            "scratch requires a disk filesystem"
        );
        let scratch = tempfile::Builder::new()
            .prefix("cirrove-plugin-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/var/tmp")?;
        let dir = &scratch.path().join("work");
        std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        let image = scratch.path().join("verified");
        let check = plugin.clone();
        let path = image.clone();
        tokio::task::spawn_blocking(move || check.stage(&path)).await??;
        let plugin_dir = plugin
            .entry
            .manifest_path
            .parent()
            .context("plugin directory")?;
        let mut probe = wrapped(dir, plugin_dir);
        probe
            .args(["--", "/usr/bin/true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let available =
            matches!(timeout(Duration::from_secs(3),probe.status()).await,Ok(Ok(s)) if s.success());
        let (mut cmd, isolation) = if available {
            let mut cmd = wrapped(dir, plugin_dir);
            let executable = Path::new("/plugin").join(&plugin.manifest.executable);
            cmd.arg("--ro-bind")
                .arg(&image)
                .arg(&executable)
                .arg("--")
                .arg(executable);
            (cmd, Isolation::Bubblewrap)
        } else {
            ensure!(
                policy == SandboxPolicy::AutoPreferBubblewrap,
                "bubblewrap unavailable"
            );
            let mut cmd = Command::new(&image);
            configure(&mut cmd, dir, Isolation::EnvironmentOnly);
            (cmd, Isolation::EnvironmentOnly)
        };
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut err = child.stderr.take().context("no stderr")?;
        // Never retain or forward raw diagnostics. Drain continuously even after a match.
        let stderr = tokio::spawn(async move {
            let mut buf = Zeroizing::new([0u8; 4103]);
            let mut tail = 0;
            let mut leak = false;
            loop {
                match err.read(&mut buf[tail..]).await {
                    Ok(0) => return leak,
                    Err(_) => return true,
                    Ok(n) => {
                        let end = tail + n;
                        if let Some(key) = &canary {
                            leak |= contains_canary(&buf[..end], key.as_bytes());
                        }
                        tail = end.min(7);
                        buf.copy_within(end - tail..end, 0);
                    }
                }
            }
        });
        Ok(Self {
            output: child.stdout.take().context("no stdout")?,
            child,
            isolation,
            stderr,
            _scratch: scratch,
        })
    }
    pub fn take_input(&mut self) -> Result<ChildStdin> {
        self.child.stdin.take().context("no stdin")
    }
    pub async fn finish(&mut self) -> Result<()> {
        let status = timeout(Duration::from_secs(2), self.child.wait()).await??;
        ensure!(
            !timeout(Duration::from_secs(2), &mut self.stderr).await??,
            "plugin diagnostics failed canary check"
        );
        ensure!(status.success(), "plugin failed to exit cleanly");
        Ok(())
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        self.stderr.abort();
    }
}
