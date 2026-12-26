use anyhow::{Context, Result, ensure};
use cirrove_service::package_update::{self, PublishedAsset, Update};
use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};
use tokio::process::Command;

const INSTALL_PATH: &str = "/usr/bin/cirrove";
const SUDO: &str = "/usr/bin/sudo";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const PACKAGES: [&str; 3] = ["cirrove", "cirrove-desktop", "cirrove-dolphin"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Platform {
    Arch,
    Ubuntu,
    Fedora,
}

impl Platform {
    fn detect(os_release: &str) -> Option<Self> {
        let id = os_release
            .lines()
            .find_map(|line| line.strip_prefix("ID="))?
            .trim_matches('"');
        match id {
            "arch" | "omarchy" => Some(Self::Arch),
            "ubuntu" => Some(Self::Ubuntu),
            "fedora" => Some(Self::Fedora),
            _ => None,
        }
    }

    fn query(self, package: &str) -> Command {
        let (program, args): (&str, &[&str]) = match self {
            Self::Arch => ("/usr/bin/pacman", &["-Q"]),
            Self::Ubuntu => ("/usr/bin/dpkg-query", &["-W", "-f=${db:Status-Status}"]),
            Self::Fedora => ("/usr/bin/rpm", &["-q"]),
        };
        let mut command = Command::new(program);
        command.args(args).arg(package);
        command
    }

    async fn installed(self, package: &str) -> Result<bool> {
        let output = self.query(package).output().await?;
        if self == Self::Ubuntu {
            return Ok(output.status.success() && output.stdout == b"installed");
        }
        Ok(output.status.success())
    }

    fn package_name(self, name: &str, package: &str, version: &str) -> bool {
        match self {
            Self::Arch => name == format!("{package}-{version}-1-x86_64.pkg.tar.zst"),
            Self::Ubuntu => name == format!("{package}_{version}-1_amd64.deb"),
            Self::Fedora => name
                .strip_prefix(&format!("{package}-{version}-1.fc"))
                .and_then(|ending| ending.strip_suffix(".x86_64.rpm"))
                .is_some_and(|fedora| {
                    (2..=3).contains(&fedora.len())
                        && fedora.bytes().all(|byte| byte.is_ascii_digit())
                }),
        }
    }

    fn release_package<'a>(self, update: &'a Update, package: &str) -> Result<&'a PublishedAsset> {
        let tag = update.tag();
        let mut matches = update
            .assets
            .iter()
            .filter(|asset| self.package_name(&asset.name, package, &tag[1..]));
        let selected = matches
            .next()
            .with_context(|| format!("no release package for {package}"))?;
        ensure!(
            matches.next().is_none(),
            "multiple release packages for {package}"
        );
        selected.sha256()?;
        Ok(selected)
    }

    async fn install(self, packages: &[PathBuf]) -> Result<()> {
        let args = match self {
            Self::Arch => ["/usr/bin/pacman", "-U"],
            Self::Ubuntu => ["/usr/bin/apt", "install"],
            Self::Fedora => ["/usr/bin/dnf", "install"],
        };
        let status = Command::new(SUDO)
            .args(args)
            .args(packages)
            .status()
            .await?;
        ensure!(
            status.success(),
            "the package manager did not complete the update"
        );
        Ok(())
    }
}

pub(super) async fn run(expected_tag: Option<&str>) -> Result<()> {
    let result = check_and_install(expected_tag).await;
    if expected_tag.is_some() && io::stdin().is_terminal() {
        if let Err(error) = &result {
            eprintln!("{error:#}");
        }
        println!("Press Enter to close this window.");
        let _ = io::stdin().read_line(&mut String::new());
    }
    result
}

async fn check_and_install(expected_tag: Option<&str>) -> Result<()> {
    let Some(update) = package_update::available(CURRENT).await? else {
        println!("Cirrove {CURRENT} is up to date.");
        return Ok(());
    };
    let tag = update.tag();
    println!("Cirrove {tag} is available. See {}", update.release_url());
    ensure!(
        expected_tag.is_none_or(|expected| expected == tag),
        "the latest release changed. Check for updates again"
    );
    if !io::stdin().is_terminal() {
        return Ok(());
    }
    ensure!(
        cfg!(target_arch = "x86_64"),
        "use your distribution's update instructions"
    );
    ensure!(
        std::env::current_exe()? == Path::new(INSTALL_PATH),
        "update this source installation using its original installation method"
    );
    let os_release = std::fs::read_to_string("/etc/os-release")?;
    let platform =
        Platform::detect(&os_release).context("no package installer for this distribution")?;
    ensure!(
        platform.installed(PACKAGES[0]).await?,
        "Cirrove is not registered with the system package manager"
    );
    let mut selected = vec![platform.release_package(&update, PACKAGES[0])?];
    for package in &PACKAGES[1..] {
        if platform.installed(package).await? {
            selected.push(platform.release_package(&update, package)?);
        }
    }

    // Collect and verify every package before starting any system transaction.
    let cache = tempfile::tempdir()?;
    let mut paths = Vec::with_capacity(selected.len());
    for asset in selected {
        println!("Downloading and verifying {}…", asset.name);
        let path = update.download_package(asset, cache.path()).await?;
        paths.push(path);
    }

    println!(
        "Close applications using Cirrove drives and wait for pending transfers before updating."
    );
    print!("Install Cirrove {tag} now? [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "Y" | "yes" | "Yes") {
        println!("Update cancelled.");
        return Ok(());
    }

    // A concurrent package transaction can replace the CLI while this
    // process is still running the older inode.
    ensure!(
        installed_cli_reports(CURRENT).await?,
        "the installed version changed. Check for updates again"
    );
    platform.install(&paths).await?;
    ensure!(
        installed_cli_reports(&tag[1..]).await?,
        "the package transaction finished, but the installed CLI does not report {tag}"
    );
    finish_post_install_restart(&tag).await;
    Ok(())
}

async fn finish_post_install_restart(tag: &str) {
    let systemctl = Path::new("/usr/bin/systemctl");
    let Ok(socket) = cirrove_service::socket_path() else {
        println!("Cirrove {tag} is installed. Log out and back in to start the new version.");
        return;
    };
    let blockers = cirrove_service::post_update::inspect_live_blockers(&socket).await;
    if !blockers.is_idle() {
        if systemctl.is_file() {
            let _ = Command::new(systemctl)
                .args(["--user", "daemon-reload"])
                .status()
                .await;
        }
        println!(
            "Cirrove {tag} is installed. Deferred restarting the Cirrove service because {} — close open files and click \"Restart now\" in Cirrove.",
            blockers.summary()
        );
        return;
    }
    match cirrove_service::post_update::restart_service_with(systemctl, &socket).await {
        Ok(true) => {
            println!("Cirrove {tag} is installed and the Cirrove service was restarted.");
        }
        Ok(false) => {
            println!("Cirrove {tag} is installed.");
        }
        Err(error) => {
            println!(
                "Cirrove {tag} is installed. Could not restart the Cirrove service automatically ({error}); click \"Restart now\" in Cirrove or log out and back in."
            );
        }
    }
}

async fn installed_cli_reports(version: &str) -> Result<bool> {
    let output = Command::new(INSTALL_PATH).arg("--version").output().await?;
    Ok(output.status.success()
        && output.stdout == format!("cirrove-service {version}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_selection_stays_within_the_release_and_platform() {
        assert_eq!(
            Platform::detect("NAME=Omarchy\nID=arch\n"),
            Some(Platform::Arch)
        );
        assert_eq!(Platform::detect("ID=\"fedora\"\n"), Some(Platform::Fedora));
        assert_eq!(Platform::detect("ID=debian\n"), None);
        let version = "0.10.0";
        assert!(Platform::Arch.package_name(
            "cirrove-0.10.0-1-x86_64.pkg.tar.zst",
            "cirrove",
            version
        ));
        assert!(Platform::Ubuntu.package_name(
            "cirrove-desktop_0.10.0-1_amd64.deb",
            "cirrove-desktop",
            version
        ));
        assert!(Platform::Fedora.package_name(
            "cirrove-dolphin-0.10.0-1.fc42.x86_64.rpm",
            "cirrove-dolphin",
            version
        ));
        for name in [
            "../cirrove-0.10.0-1.fc42.x86_64.rpm",
            "cirrove-0.10.0-1.fc../42.x86_64.rpm",
            "cirrove-0.10.0-1.fc42.aarch64.rpm",
            "cirrove-0.9.0-1.fc42.x86_64.rpm",
        ] {
            assert!(!Platform::Fedora.package_name(name, "cirrove", version));
        }
    }
}
