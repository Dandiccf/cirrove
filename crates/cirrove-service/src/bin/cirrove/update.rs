use anyhow::{Context, Result, bail, ensure};
use cirrove_service::package_update::{self, PublishedAsset, Update, is_strict_release_tag};
use serde::Serialize;
use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

const INSTALL_PATH: &str = "/usr/bin/cirrove";
const OMARCHY_PANEL_HELPER: &str = "/usr/lib/cirrove/cirrove-omarchy-panel";
const SUDO: &str = "/usr/bin/sudo";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const PACKAGES: [&str; 3] = ["cirrove", "cirrove-desktop", "cirrove-dolphin"];

pub(super) struct Options<'a> {
    pub(super) expected_tag: Option<&'a str>,
    pub(super) check_json: bool,
    pub(super) no_close_prompt: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Locale {
    En,
    De,
}

impl Locale {
    fn from_env() -> Self {
        let lc_all = std::env::var("LC_ALL").ok();
        let lc_messages = std::env::var("LC_MESSAGES").ok();
        let lang = std::env::var("LANG").ok();
        Self::from_vars(lc_all.as_deref(), lc_messages.as_deref(), lang.as_deref())
    }

    fn from_vars(lc_all: Option<&str>, lc_messages: Option<&str>, lang: Option<&str>) -> Self {
        let raw = [lc_all, lc_messages, lang]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|v| !v.is_empty())
            .unwrap_or("");
        let lower = raw.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("de")
            && (rest.is_empty() || rest.starts_with(['_', '-', '.', '@']))
        {
            Self::De
        } else {
            Self::En
        }
    }

    fn is_german(self) -> bool {
        self == Self::De
    }

    fn accepts_yes(self, answer: &str) -> bool {
        let trimmed = answer.trim();
        matches!(trimmed, "y" | "Y" | "yes" | "Yes" | "YES")
            || (self.is_german() && matches!(trimmed, "j" | "J" | "ja" | "Ja" | "JA"))
    }

    fn up_to_date(self) -> String {
        match self {
            Self::En => format!("Cirrove {CURRENT} is up to date."),
            Self::De => format!("Cirrove {CURRENT} ist auf dem neuesten Stand."),
        }
    }

    fn available_line(self, tag: &str, url: &str) -> String {
        match self {
            Self::En => format!("Cirrove {tag} is available. See {url}"),
            Self::De => format!("Cirrove {tag} ist verfügbar: {url}"),
        }
    }

    fn preparing_line(self, tag: &str, url: &str) -> String {
        match self {
            Self::En => format!("Preparing Cirrove {tag} ({url})…"),
            Self::De => format!("Cirrove {tag} wird vorbereitet ({url})…"),
        }
    }

    fn invalid_tag_msg(self) -> &'static str {
        match self {
            Self::En => "unexpected release tag",
            Self::De => "ungültige Versionskennung für das Release",
        }
    }

    fn release_changed_msg(self) -> &'static str {
        match self {
            Self::En => "the latest release changed. Check for updates again",
            Self::De => {
                "die neueste veröffentlichte Version hat sich geändert. Bitte erneut nach Updates suchen"
            }
        }
    }

    fn unsupported_arch_msg(self) -> &'static str {
        match self {
            Self::En => "use your distribution's update instructions",
            Self::De => "bitte die Update-Anleitung Ihrer Distribution verwenden",
        }
    }

    fn source_install_msg(self) -> &'static str {
        match self {
            Self::En => "update this source installation using its original installation method",
            Self::De => {
                "diese Quellinstallation bitte über ihre ursprüngliche Installationsmethode aktualisieren"
            }
        }
    }

    fn unsupported_distro_msg(self) -> &'static str {
        match self {
            Self::En => "no package installer for this distribution",
            Self::De => "keine Paketaktualisierung für diese Distribution verfügbar",
        }
    }

    fn not_registered_msg(self) -> &'static str {
        match self {
            Self::En => "Cirrove is not registered with the system package manager",
            Self::De => "Cirrove ist nicht in der System-Paketverwaltung registriert",
        }
    }

    fn prompt_manual_install(self, tag: &str) -> String {
        match self {
            Self::En => format!("Download packages and install Cirrove {tag} now? [y/N] "),
            Self::De => {
                format!("Pakete herunterladen und Cirrove {tag} jetzt installieren? [j/N] ")
            }
        }
    }

    fn cancelled(self) -> &'static str {
        match self {
            Self::En => "Update cancelled.",
            Self::De => "Aktualisierung abgebrochen.",
        }
    }

    fn downloading_package(self, name: &str) -> String {
        match self {
            Self::En => format!("Downloading and verifying {name}…"),
            Self::De => format!("{name} wird heruntergeladen und geprüft…"),
        }
    }

    fn active_blockers_before_install(self, summary: &str) -> String {
        match self {
            Self::En => format!(
                "Cirrove detected the following before installation ({summary}). Close files and restart the service manually after updating."
            ),
            Self::De => format!(
                "Hinweis vor der Installation ({summary}). Schließen Sie Dateien und starten Sie den Dienst nach der Aktualisierung manuell neu."
            ),
        }
    }

    fn starting_package_manager(self) -> &'static str {
        match self {
            Self::En => "Starting system package manager…",
            Self::De => "System-Paketverwaltung wird gestartet…",
        }
    }

    fn installed_version_changed_msg(self) -> &'static str {
        match self {
            Self::En => "the installed version changed. Check for updates again",
            Self::De => {
                "die installierte Version hat sich zwischenzeitlich geändert. Bitte erneut nach Updates suchen"
            }
        }
    }

    fn package_manager_failed_msg(self) -> &'static str {
        match self {
            Self::En => "the package manager did not complete the update",
            Self::De => "die Paketverwaltung hat die Aktualisierung nicht abgeschlossen",
        }
    }

    fn cli_version_mismatch_msg(self, tag: &str) -> String {
        match self {
            Self::En => format!(
                "the package transaction finished, but the installed CLI does not report {tag}"
            ),
            Self::De => format!(
                "die Paketinstallation ist beendet, aber das installierte Programm meldet nicht {tag}"
            ),
        }
    }

    fn installed_log_out(self, tag: &str) -> String {
        match self {
            Self::En => {
                format!("Cirrove {tag} is installed. Log out and back in to start the new version.")
            }
            Self::De => format!(
                "Cirrove {tag} ist installiert. Melden Sie sich ab und wieder an, um die neue Fassung zu starten."
            ),
        }
    }

    fn installed_deferred_restart(self, tag: &str, summary: &str) -> String {
        match self {
            Self::En => format!(
                "Cirrove {tag} is installed. Deferred restarting the Cirrove service because {summary} — close open files and click \"Restart now\" in Cirrove."
            ),
            Self::De => format!(
                "Cirrove {tag} ist installiert. Der Neustart des Cirrove-Dienstes wurde zurückgestellt ({summary}) — schließen Sie geöffnete Dateien und wählen Sie in Cirrove „Jetzt neu starten“."
            ),
        }
    }

    fn installed_and_restarted(self, tag: &str) -> String {
        match self {
            Self::En => {
                format!("Cirrove {tag} is installed and the Cirrove service was restarted.")
            }
            Self::De => {
                format!("Cirrove {tag} ist installiert und der Cirrove-Dienst wurde neu gestartet.")
            }
        }
    }

    fn installed_service_inactive(self, tag: &str) -> String {
        match self {
            Self::En => format!("Cirrove {tag} is installed."),
            Self::De => format!("Cirrove {tag} ist installiert."),
        }
    }

    fn installed_restart_failed(self, tag: &str, error: &anyhow::Error) -> String {
        match self {
            Self::En => format!(
                "Cirrove {tag} is installed. Could not restart the Cirrove service automatically ({error}); click \"Restart now\" in Cirrove or log out and back in."
            ),
            Self::De => format!(
                "Cirrove {tag} ist installiert. Der Cirrove-Dienst konnte nicht automatisch neu gestartet werden ({error}); wählen Sie in Cirrove „Jetzt neu starten“ oder melden Sie sich ab und wieder an."
            ),
        }
    }

    fn press_enter_to_close(self) -> &'static str {
        match self {
            Self::En => "Press Enter to close this window.",
            Self::De => "Drücken Sie die Eingabetaste, um dieses Fenster zu schließen.",
        }
    }
}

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

    async fn install(self, packages: &[PathBuf], locale: Locale) -> Result<()> {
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
        ensure!(status.success(), "{}", locale.package_manager_failed_msg());
        Ok(())
    }
}

#[derive(Serialize)]
struct UpdateCheckReport {
    installed_version: &'static str,
    can_install: bool,
    update_available: bool,
    tag: String,
    version: String,
    release_url: String,
}

async fn host_can_install_update(update: Option<&Update>) -> bool {
    if !cfg!(target_arch = "x86_64") {
        return false;
    }
    if std::env::current_exe().ok().as_deref() != Some(Path::new(INSTALL_PATH)) {
        return false;
    }
    let Ok(os_release) = std::fs::read_to_string("/etc/os-release") else {
        return false;
    };
    let Some(platform) = Platform::detect(&os_release) else {
        return false;
    };
    if !platform.installed(PACKAGES[0]).await.unwrap_or(false) {
        return false;
    }
    update.is_none_or(|u| platform.release_package(u, PACKAGES[0]).is_ok())
}

async fn print_check_json() -> Result<()> {
    let available = package_update::available(CURRENT).await?;
    let can_install = host_can_install_update(available.as_ref()).await;
    let report = match available {
        Some(update) => UpdateCheckReport {
            installed_version: CURRENT,
            can_install,
            update_available: true,
            tag: update.tag(),
            version: update.version_string(),
            release_url: update.release_url(),
        },
        None => UpdateCheckReport {
            installed_version: CURRENT,
            can_install,
            update_available: false,
            tag: String::new(),
            version: String::new(),
            release_url: String::new(),
        },
    };
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

pub(super) async fn run(options: Options<'_>) -> Result<()> {
    if options.check_json {
        return print_check_json().await;
    }
    let locale = Locale::from_env();
    let result = check_and_install(options.expected_tag, locale).await;
    if options.expected_tag.is_some() && !options.no_close_prompt && io::stdin().is_terminal() {
        if let Err(error) = &result {
            eprintln!("{error:#}");
        }
        println!("{}", locale.press_enter_to_close());
        let _ = io::stdin().read_line(&mut String::new());
    }
    result
}

async fn check_and_install(expected_tag: Option<&str>, locale: Locale) -> Result<()> {
    if let Some(expected) = expected_tag {
        ensure!(
            is_strict_release_tag(expected),
            "{}",
            locale.invalid_tag_msg()
        );
    }
    let Some(update) = package_update::available(CURRENT).await? else {
        println!("{}", locale.up_to_date());
        return Ok(());
    };
    let tag = update.tag();
    ensure!(
        expected_tag.is_none_or(|expected| expected == tag),
        "{}",
        locale.release_changed_msg()
    );
    if expected_tag.is_some() {
        println!("{}", locale.preparing_line(&tag, &update.release_url()));
    } else {
        println!("{}", locale.available_line(&tag, &update.release_url()));
    }
    if !io::stdin().is_terminal() {
        return Ok(());
    }
    ensure!(
        cfg!(target_arch = "x86_64"),
        "{}",
        locale.unsupported_arch_msg()
    );
    ensure!(
        std::env::current_exe()? == Path::new(INSTALL_PATH),
        "{}",
        locale.source_install_msg()
    );
    let os_release = std::fs::read_to_string("/etc/os-release")?;
    let platform =
        Platform::detect(&os_release).with_context(|| locale.unsupported_distro_msg())?;
    ensure!(
        platform.installed(PACKAGES[0]).await?,
        "{}",
        locale.not_registered_msg()
    );
    let mut selected = vec![platform.release_package(&update, PACKAGES[0])?];
    for package in &PACKAGES[1..] {
        if platform.installed(package).await? {
            selected.push(platform.release_package(&update, package)?);
        }
    }

    // When invoked directly from a shell (`cirrove update` without `--tag`), confirm
    // before downloading packages. When launched from a desktop "Install update…"
    // button (`--tag vX.Y.Z`), the user already initiated the update and the system
    // package manager provides the single transaction confirmation.
    if expected_tag.is_none() {
        print!("{}", locale.prompt_manual_install(&tag));
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !locale.accepts_yes(&answer) {
            println!("{}", locale.cancelled());
            return Ok(());
        }
    }

    // Collect and verify every package before starting any system transaction.
    let cache = tempfile::tempdir()?;
    let mut paths = Vec::with_capacity(selected.len());
    for asset in selected {
        println!("{}", locale.downloading_package(&asset.name));
        let path = update.download_package(asset, cache.path()).await?;
        paths.push(path);
    }

    let blockers = match cirrove_service::socket_path() {
        Ok(socket) => cirrove_service::post_update::inspect_live_blockers(&socket).await,
        Err(_) => cirrove_service::post_update::RestartBlockers {
            inspection_incomplete: true,
            ..Default::default()
        },
    };
    if !blockers.is_idle() {
        println!(
            "{}",
            locale.active_blockers_before_install(&blockers.summary_localized(locale.is_german()))
        );
    }

    // A concurrent package transaction can replace the CLI while this
    // process is still running the older inode.
    ensure!(
        installed_cli_reports(CURRENT).await?,
        "{}",
        locale.installed_version_changed_msg()
    );
    println!("{}", locale.starting_package_manager());
    platform.install(&paths, locale).await?;
    if !installed_cli_reports(&tag[1..]).await? {
        bail!("{}", locale.cli_version_mismatch_msg(&tag));
    }
    sync_omarchy_panel_if_present().await;
    finish_post_install_restart(&tag, locale).await;
    Ok(())
}

async fn sync_omarchy_panel_if_present() {
    let helper = Path::new(OMARCHY_PANEL_HELPER);
    if !helper.is_file() {
        return;
    }
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new(helper).arg("sync-if-enabled").output(),
    )
    .await;
}

async fn finish_post_install_restart(tag: &str, locale: Locale) {
    let systemctl = Path::new("/usr/bin/systemctl");
    let Ok(socket) = cirrove_service::socket_path() else {
        println!("{}", locale.installed_log_out(tag));
        return;
    };
    let blockers = cirrove_service::post_update::inspect_live_blockers(&socket).await;
    if !blockers.is_idle() {
        if systemctl.is_file() {
            let _ = Command::new(systemctl)
                .args(["--user", "daemon-reload"])
                .output()
                .await;
        }
        println!(
            "{}",
            locale.installed_deferred_restart(tag, &blockers.summary_localized(locale.is_german()))
        );
        return;
    }
    match cirrove_service::post_update::restart_if_idle_with(systemctl, &socket).await {
        Ok(true) => {
            println!("{}", locale.installed_and_restarted(tag));
        }
        Ok(false) => {
            println!("{}", locale.installed_service_inactive(tag));
        }
        Err(error) => {
            println!("{}", locale.installed_restart_failed(tag, &error));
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
    fn locale_detection_honors_lc_precedence_and_german_answers() {
        assert_eq!(
            Locale::from_vars(None, None, Some("de_DE.UTF-8")),
            Locale::De
        );
        assert_eq!(
            Locale::from_vars(None, Some("de_AT.utf8"), Some("en_US.UTF-8")),
            Locale::De
        );
        assert_eq!(
            Locale::from_vars(Some("C"), Some("de_DE.UTF-8"), Some("de_DE.UTF-8")),
            Locale::En
        );
        assert_eq!(Locale::from_vars(None, None, Some("de")), Locale::De);
        assert_eq!(Locale::from_vars(None, None, Some("de@euro")), Locale::De);
        assert_eq!(Locale::from_vars(None, None, Some("denmark")), Locale::En);
        assert_eq!(Locale::from_vars(Some(""), None, Some("de_CH")), Locale::De);

        for yes in ["j", "J", "ja", "Ja", "y", "Y", "yes", "Yes", " j\n"] {
            assert!(Locale::De.accepts_yes(yes), "German must accept {yes:?}");
        }
        for no in ["", "n", "N", "nein", "no", "j/N"] {
            assert!(!Locale::De.accepts_yes(no), "German must reject {no:?}");
        }
        assert!(Locale::En.accepts_yes("y"));
        assert!(!Locale::En.accepts_yes("j"));
    }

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
