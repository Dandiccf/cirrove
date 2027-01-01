# Three packages from one build, the same split as packaging/arch/PKGBUILD:
# cirrove (daemon, CLI, S3, WebDAV and Yazi plugins, user unit), cirrove-desktop (window, tray, entries,
# icons, metainfo, Python extensions), and cirrove-dolphin (KF6 plugins).
# scripts/build-rpm-package.sh rewrites
# Version with the commit it builds and supplies the tarball.
#
# The build uses the cargo on PATH -- a rustup toolchain in CI, since the
# crates need rust 1.98. The offline SRPM adds the locked registry sources
# and requires the build root to supply both Rust tools.

%global debug_package %{nil}
%global s3_plugin /usr/lib/cirrove/plugins/ext.cirrove.s3
%global webdav_plugin /usr/lib/cirrove/plugins/ext.cirrove.webdav
%global app_id io.github.Dandiccf.Cirrove

Name:           cirrove
Version:        1.0.0~dev
Release:        1%{?dist}
Summary:        Cloud drive filesystem that keeps the cloud where it is
License:        Apache-2.0
URL:            https://github.com/Dandiccf/cirrove
Source0:        %{name}-%{version}.tar.gz
%if 0%{?cirrove_offline}
Source1:        %{name}-%{version}-vendor.tar.gz
BuildRequires:  cargo >= 1.98
BuildRequires:  rust >= 1.98
%endif

BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  systemd-rpm-macros
BuildRequires:  cmake
BuildRequires:  pkgconf-pkg-config
BuildRequires:  gtk4-devel >= 4.14
BuildRequires:  libadwaita-devel >= 1.5
BuildRequires:  gettext
BuildRequires:  qt6-qtbase-devel
BuildRequires:  kf6-kio-devel
BuildRequires:  kf6-ki18n-devel
Requires:       fuse3
# Not a Recommends: connecting an account opens a browser and xdg-open is how,
# so without it a fresh install cannot connect an account at all. Arch showed
# this -- there it was an optdepend, so it was simply absent, and the sign-in
# button reported "could not start the browser".
Requires:       xdg-utils
Recommends:     gnome-keyring
Recommends:     bubblewrap
Suggests:       %{name}-desktop
Suggests:       yazi

%description
Cirrove mounts cloud drives as folders. It downloads files when you open them
and uploads changes in the background on writable connections. This package
provides the daemon, user service, command line, S3 and WebDAV providers
and optional Yazi plugin.

%package        desktop
Summary:        Settings window, tray and desktop integration for Cirrove
Requires:       %{name} = %{version}-%{release}
Requires:       gtk4 >= 4.14
Requires:       libadwaita >= 1.5
Suggests:       nemo-python
Suggests:       thunarx-python
Recommends:     nautilus-python
Recommends:     gnome-shell-extension-appindicator

%description    desktop
The settings window, the tray, the desktop entry, the icons, the AppStream
metainfo and the GNOME Files, Nemo and Thunar extensions for Cirrove.

%package        dolphin
Summary:        Dolphin integration for Cirrove
Requires:       %{name}-desktop = %{version}-%{release}
Requires:       kf6-kio
Requires:       kf6-ki18n

%description    dolphin
Status badges and context-menu actions for keeping Cirrove files and folders
available offline in Dolphin.

%prep
%if 0%{?cirrove_offline}
%autosetup -n %{name}-%{version} -a 1
%else
%autosetup -n %{name}-%{version}
%endif

%build
# --workspace: the root's default members exclude the desktop so that a plain
# build needs no GTK; the package builds both halves.
%if 0%{?cirrove_offline}
export CARGO_HOME="$PWD/.cargo-home"
cargo build --frozen --release --workspace
%else
cargo build --locked --release --workspace
%endif
cmake -S packaging/dolphin -B target/dolphin -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=OFF
cmake --build target/dolphin --parallel

%install
install -Dm755 target/release/cirroved %{buildroot}%{_bindir}/cirroved
install -Dm755 target/release/cirrove %{buildroot}%{_bindir}/cirrove
install -Dm755 target/release/cirrove-provider-s3 -t %{buildroot}%{s3_plugin}
install -Dm644 crates/cirrove-s3/manifest.json -t %{buildroot}%{s3_plugin}
install -Dm755 target/release/cirrove-provider-webdav -t %{buildroot}%{webdav_plugin}
install -Dm644 crates/cirrove-webdav/manifest.json -t %{buildroot}%{webdav_plugin}
install -Dm755 packaging/yazi/cirrove-yazi-plugin -t %{buildroot}/usr/lib/cirrove/
install -Dm755 packaging/yazi/cirrove.yazi/helper.py -t %{buildroot}%{_datadir}/cirrove/yazi/cirrove.yazi/
install -Dm644 packaging/yazi/cirrove.yazi/main.lua -t %{buildroot}%{_datadir}/cirrove/yazi/cirrove.yazi/
# The unit in the tree runs %%h/.local/bin/cirroved for a developer install; a
# package puts the binary in /usr/bin and the unit must say so.
mkdir -p %{buildroot}%{_userunitdir}
sed 's|%%h/.local/bin/cirroved|/usr/bin/cirroved|' packaging/systemd/cirroved.service \
  > %{buildroot}%{_userunitdir}/cirroved.service
grep -q '^ExecStart=/usr/bin/cirroved ' %{buildroot}%{_userunitdir}/cirroved.service

install -Dm755 target/release/cirrove-desktop %{buildroot}%{_bindir}/cirrove-desktop
install -Dm755 target/release/cirrove-tray %{buildroot}%{_bindir}/cirrove-tray
install -Dm644 packaging/desktop/%{app_id}.desktop -t %{buildroot}%{_datadir}/applications/
install -Dm644 packaging/desktop/%{app_id}.Tray.desktop -t %{buildroot}%{_sysconfdir}/xdg/autostart/
install -Dm644 packaging/icons/scalable/apps/*.svg -t %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/
install -Dm644 packaging/icons/symbolic/apps/*.svg -t %{buildroot}%{_datadir}/icons/hicolor/symbolic/apps/
install -Dm644 packaging/metainfo/%{app_id}.metainfo.xml -t %{buildroot}%{_metainfodir}/
install -Dm644 packaging/nautilus/cirrove.py -t %{buildroot}%{_datadir}/nautilus-python/extensions/
install -Dm644 packaging/nemo/cirrove.py -t %{buildroot}%{_datadir}/nemo-python/extensions/
install -Dm644 packaging/thunar/cirrove.py -t %{buildroot}%{_datadir}/thunarx-python/extensions/
bash packaging/omarchy/stage-panel.sh "%{buildroot}" io.github.dandiccf.cirrove
# Translations. The window binds its catalogue relative to its own binary, so
# /usr/bin/cirrove-desktop finds /usr/share/locale without being told.
for po in po/*.po; do
  lang=$(basename "$po" .po)
  install -d %{buildroot}%{_datadir}/locale/$lang/LC_MESSAGES
  msgfmt --check -o %{buildroot}%{_datadir}/locale/$lang/LC_MESSAGES/cirrove.mo "$po"
done
DESTDIR=%{buildroot} cmake --install target/dolphin --prefix /usr

%files
%license LICENSE
%{_bindir}/cirroved
%{_bindir}/cirrove
%{_userunitdir}/cirroved.service
%dir /usr/lib/cirrove
/usr/lib/cirrove/cirrove-yazi-plugin
%dir %{_datadir}/cirrove
%dir %{_datadir}/cirrove/yazi
%dir %{_datadir}/cirrove/yazi/cirrove.yazi
%{_datadir}/cirrove/yazi/cirrove.yazi/helper.py
%{_datadir}/cirrove/yazi/cirrove.yazi/main.lua
%dir /usr/lib/cirrove/plugins
%dir %{s3_plugin}
%{s3_plugin}/cirrove-provider-s3
%{s3_plugin}/manifest.json
%dir %{webdav_plugin}
%{webdav_plugin}/cirrove-provider-webdav
%{webdav_plugin}/manifest.json

%files desktop
/usr/lib/cirrove/cirrove-omarchy-panel
%{_datadir}/cirrove/omarchy
%license LICENSE
%{_bindir}/cirrove-desktop
%{_bindir}/cirrove-tray
%{_datadir}/applications/%{app_id}.desktop
%config %{_sysconfdir}/xdg/autostart/%{app_id}.Tray.desktop
# Globbed to match the install above. Enumerating them meant that adding an
# icon failed the build with "installed but unpackaged", which is a true
# statement about the spec and a confusing one about the change. What each
# package must actually contain is asserted by scripts/build-rpm-package.sh.
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}*.svg
%{_datadir}/icons/hicolor/symbolic/apps/%{app_id}*.svg
%{_metainfodir}/%{app_id}.metainfo.xml
%{_datadir}/nautilus-python/extensions/cirrove.py
%{_datadir}/nemo-python/extensions/cirrove.py
%{_datadir}/thunarx-python/extensions/cirrove.py
%{_datadir}/locale/*/LC_MESSAGES/cirrove.mo

%files dolphin
%license LICENSE
%{_libdir}/qt6/plugins/kf6/kfileitemaction/cirrovefileitemaction.so
%{_libdir}/qt6/plugins/kf6/overlayicon/cirroveoverlayicon.so

%changelog
* Thu Dec 31 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.9.3-1
- Upgrade the Omarchy bar widget to io.github.dandiccf.cirrove with opt-in Folio user-plugin sync, reversible duplicate-tray hiding, pending-journal migration from cirrove.tray and seven language catalogs.
- Ship the Folio 4.6 plugin in cirrove-desktop under /usr/share/folio/plugins/cirrove with drive sidebar places, status badges, offline actions, sharing links and seven language catalogs.
- Add dual-suite signed APT staging for Ubuntu 24.04 (noble) and Ubuntu 26.04 LTS (resolute) and target Fedora 45 and Ubuntu 26.04 in CI.

* Thu Dec 31 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.9.2-1
- Add external plugin setup, folder registration, collection selection, credential updates and access controls to cirrove-desktop with all 652 messages translated into German.
- Bundle the pure-Rust HTTPS WebDAV plugin (ext.cirrove.webdav) with optional Bubblewrap isolation, conditional file changes using strong ETags and SHA-256 read-back verification when needed.
- Recheck daemon ownership during plugin enrollment and credential rotation and retain the account lease through startup.

* Wed Dec 30 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.9.1-1
- Ship Nemo and Xfce Thunar extensions in cirrove-desktop with optional Python loaders and a separate GTK 4 sharing dialog.
- Include the opt-in Yazi plugin in cirrove with terminal status and sharing options over headless SSH.
- Honor XDG_DATA_HOME during developer installation, cleanup and translation lookup. Check cirrove.org and README release links against the Arch recipe.

* Wed Dec 30 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.9.0-1
- Add writable OneDrive/SharePoint folder rename and move, Personal keep-both preview and GTK4 SharePoint site URL discovery; Google Drawings (.gdraw) exports, Workspace domain sharing and shortcut write protection; confirmed Dropbox view links and writable mounted shared folders; Nextcloud root-ETag watching, WebDAV permission enforcement and iCloud Open in Browser; and the v1 external provider plugin platform with the packaged S3-compatible plugin (ext.cirrove.s3) and coding-agent specification.

* Tue Dec 29 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.8.0-1
- Add Manage Sharing across GNOME Files, KDE Dolphin, Folio, Strata, native GTK4 dialog and cirrove share for confirmed OneDrive/Google Drive sharing links and verified Nextcloud/Dropbox browser sharing handoffs, bundle Cirrove's public Microsoft Entra sign-in registration (cirrove.org) with optional custom client/tenant overrides, and complete German sharing localization.

* Mon Dec 28 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.7.0-1
- Add Open in Browser across CLI and file managers, Google Slides (.gslides) exports, mounted folder rename/move for Google Drive, Dropbox and iCloud Drive, Dropbox nested mkdir and case-only renames, Nextcloud chunked upload v2 (> 10 MiB), Omarchy panel update controls, and cross-provider journal/recovery hardening.

* Sat Dec 26 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.6.0-1
- Automatically restart idle service after updates, fix SNI NewStatus(s) signal and iCloud 2FA dialog spinner/progress, harden OAuth loopback callbacks, openat2 disposal and XDG_STATE_HOME systemd routing, and validate live OneDrive Personal conflict recovery.

* Sat Dec 26 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.5.1-1
- Refine desktop settings, add daily update checks, SharePoint drive-id and OneDrive item-access checks, and harden local recovery, accessibility and German translations.

* Mon Dec 21 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.5.0-1
- Refresh the desktop, add package updates and improve browser sign-in confirmation.

* Mon Dec 21 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.4.0-1
- Add opt-in Nextcloud writes and read-only mounted Dropbox shares.

* Mon Dec 21 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.3.0-1
- Add Dropbox with optional writes and a read-only Nextcloud preview.

* Sun Dec 20 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.2.0-1
- Cirrove 0.2.0 release.

* Sun Sep 13 2026 Christian Dandachi <dandiccf@users.noreply.github.com> - 0.1.0~dev-1
- Development build from the tree.
