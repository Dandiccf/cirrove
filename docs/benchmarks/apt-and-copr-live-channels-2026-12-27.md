# Pre-registered acceptance protocol and results: public signed APT and Fedora COPR update channels (2026-12-27)

## Status

Pre-registered before live repository deployment and before booting the Ubuntu
24.04 or Fedora 44 acceptance VMs, in accordance with `AGENTS.md` measurement
discipline and [apt-and-copr-publication-plan.md](../apt-and-copr-publication-plan.md).
Executed and closed on 27 December 2026 across both live HTTPS endpoints.

## Question

Do Cirrove's public signed APT repository (`noble` / `amd64` on HTTPS GitHub
Pages `https://dandiccf.github.io/cirrove-apt`) and public Fedora COPR
repository (`x86_64`, `--enable-net off`,
`https://copr.fedorainfracloud.org/coprs/dandiccf/cirrove/`) satisfy every
security, dependency-split, mandatory-access-control, pending-edit upgrade,
`N`/`N-1` rollback, and clean uninstall criterion required to close the two
Milestone 6 repository checkboxes in
[product-milestones.md](../product-milestones.md#6-installable-onedrive-10)?

## Arms and packages under test

1. **Signed APT arm (`Ubuntu 24.04 LTS`, `amd64`):**
   - `N-1`: CI-attested `cirrove_0.5.1-1_amd64.deb` (`df236f79775d2373f89f72f0d73fa1a4b7b88dd0ae3d2d1da6906dc8e398a7d2`) and `cirrove-desktop_0.5.1-1_amd64.deb` (`00d8b2ade97859f1a2209bfe430232635885e47afd86bc323f7b64c461cb9448`) from `v0.5.1`.
   - `N`: CI-attested `cirrove_0.6.0-1_amd64.deb` (`c1b3755b5588a7fa7884f72fae6d844d0b6932967bb824eb7477151951a6bcc5`) and `cirrove-desktop_0.6.0-1_amd64.deb` (`c5490e390494c7acbe9e06d7a6e6955dc82a820a41acc8cbae920dafad063cc8`) from `v0.6.0`.
   - Key hierarchy: Two-tier Ed25519 OpenPGP hierarchy (`[C]` offline master key + `[S]` 365-day signing subkey with `sec#` primary-secret absence verified), scoped exclusively via DEB822 `Signed-By: /usr/share/keyrings/cirrove-archive-keyring.gpg`.
   - Metadata refresh: 72-hour scheduled GitHub Actions `Valid-Until` (+7d) re-signing workflow plus daily independent HTTPS expiry monitor (`>= 72h` remaining validity).

2. **Fedora COPR arm (`Fedora 44 Workstation`, `x86_64`, SELinux `Enforcing`):**
   - `N-1`: Offline SRPM built from `v0.5.1` sources (`0.5.1-1`) with `--offline-srpm --copr` vendor binary pruning (`0` prebuilt binaries across 361 selected crates) and zero embedded OAuth client secrets (`CIRROVE_GOOGLE_DESKTOP_CLIENT_SECRET` unset), built on COPR with `--enable-net off`.
   - `N`: Offline SRPM built from `v0.6.0` (`6efe7f62`) with `--offline-srpm --copr`, passing `scripts/rpm-source-inventory.py --enforce-copr-policy` (`0` prebuilt binaries across all 352 selected crates), built on COPR with `--enable-net off` for `fedora-43-x86_64` and `fedora-44-x86_64`.

## Endpoints and written predictions

1. **Key & provenance integrity:**
   - Prediction: Operational signer keyring reports `sec#` (no primary master private key present); `gpgv` validates both `InRelease` and `Release.gpg`; `Acquire-By-Hash: yes` and `Valid-Until` (+7 days) are present; COPR builds succeed completely offline (`--enable-net off`) with `gpgcheck=1`.
2. **Headless daemon dependency split:**
   - Prediction: Installing `cirrove` alone (`apt-get install --no-install-recommends cirrove` on `ubuntu:24.04` and `dnf install --setopt=install_weak_deps=False cirrove` on Fedora) pulls `fuse3` and `xdg-utils` and zero GTK4, libadwaita, Qt6 or KF6 libraries.
3. **Desktop session, MAC enforcement, reboot & pending-edit upgrade (`N-1 -> N`):**
   - Prediction:
     - Ubuntu 24.04 VM reports `aa-enabled` = `Yes` and zero AppArmor `DENIED` entries for Cirrove.
     - Fedora 44 VM reports `getenforce` = `Enforcing` and zero SELinux `AVC` denials for Cirrove.
     - Installing `0.5.1-1` (`N-1`) from the live HTTPS channel, starting `cirroved.service`, rebooting, queuing a local edit while provider egress is blocked, upgrading live to `0.6.0-1` (`N`) via `apt-get install --only-upgrade` / `dnf upgrade --refresh`, and restarting `cirroved.service` preserves `/proc/<pid>/exe` -> `/usr/bin/cirroved`, retains keyring credentials, pins, and queued journal state (`stuck_changes == 0`), and delivers pending work once connectivity resumes.
4. **Retained `N -> N-1` rollback & clean package removal:**
   - Prediction: Both `0.6.0-1` and `0.5.1-1` remain installable from the live channel (`apt-get install --allow-downgrades cirrove=0.5.1-1 cirrove-desktop=0.5.1-1` / `dnf downgrade cirrove cirrove-desktop cirrove-dolphin`); downgrading mounts cleanly on matching schema (9 / 21) without corrupting `~/.local/state/cirrove`; `apt-get purge` / `dnf remove` removes all files under `/usr` and `/etc` while preserving user state and keyring grants.

## Host isolation check

- Staging and temporary directories resided on `btrfs` (never `/tmp` tmpfs), verified via `findmnt -no FSTYPE -T` (`btrfs` for `.local-state/apt-channel`, `.local-state/copr-channel` and `/var/tmp`).
- Both acceptance VMs took clean internal `qcow2` snapshots (`pre_v1_channel_trial_20261227`) before testing, connected solely to a disposable local HTTPS Nextcloud 34.0.7 container (`nextcloud.vm.test:18443`), and restored and removed those temporary snapshots afterward.
- Live host `cirroved`, `~/Cloud/Cirrove-*` mounts and `~/.local/state/cirrove` were untouched throughout.

---

## Results (27 December 2026)

### 1. Public signed APT channel (`https://dandiccf.github.io/cirrove-apt`)

#### Key hierarchy, Sigstore provenance and automated metadata refresh

| Property | Observed result |
| --- | --- |
| Master OpenPGP identity (`[C]`, Ed25519, 3y) | `D97F2D9EBE1D724CD4594B5A39DF0708C1C8EFCE` (`Cirrove APT Archive <dandiccf@users.noreply.github.com>`) |
| Emergency master revocation certificate | Pre-generated offline (`0400`) before subkey export |
| Operational signing subkey (`[S]`, Ed25519, 365d) | `0418105DACA6B22797CB494EF7D0EBF505EF9C57` |
| Operational keyring primary-secret absence | `gpg --with-colons -K` field 15 = `#` (`sec#`), confirming zero master secret material in operational signer |
| Public keyring `cirrove-archive-keyring.gpg` SHA-256 | `2630806a8075e664092dc1a5b9b4514fdea2effd83b0f418a89eb62b6aeddf85` |
| ASCII-armored `cirrove-archive-keyring.asc` SHA-256 | `99907ed1f1cab2cd460d562404303274e05e13eaaf1cefb391aa6c52a5ed4960` |
| CI `.deb` Sigstore OIDC attestation check | All 4 `.deb` packages (`0.5.1-1` and `0.6.0-1`, core + desktop) passed `gh attestation verify` against `Dandiccf/cirrove/.github/workflows/ci.yml` on `refs/heads/main` |
| Local negative controls (`scripts/test-apt-channel.sh`) | Passed `stage`, `unsigned` (rejected by APT), `sign` (`Acquire-By-Hash: yes` transition + key rotation phases + expired `Valid-Until` rejection) and `check` on `btrfs` |
| Dedicated publication repository | `https://github.com/Dandiccf/cirrove-apt` deploying static HTTPS Pages via `actions/upload-pages-artifact` + `actions/deploy-pages` (zero `.deb` blobs committed to `Dandiccf/cirrove`) |
| 72h `Valid-Until` refresh & daily monitor workflows | `publish-apt.yml` (`0 6 */3 * *` UTC, verifies `gh attestation verify` + `sec#` + `gpgv` before deploying) and `monitor-apt-expiry.yml` (`15 8 * * *` UTC, enforces `>= 259200s` / 72h remaining validity over HTTPS) both executed and passed |
| Live dual-version `dists/noble/InRelease` SHA-256 | `790d873f16233f0d526e8b8fd6a583cc5be921405dcef3ab17f315816b2938d5` (`0.6.0-1` + retained `0.5.1-1`, `Acquire-By-Hash: yes`, `+7d` `Valid-Until`) |

#### Ubuntu 24.04.4 LTS clean-container and Desktop-VM acceptance (`Section 2.6`)

| Checklist gate | Observed result |
| --- | --- |
| Headless dependency split (`ubuntu:24.04` container) | `apt-get install -y --no-install-recommends cirrove` installed `fuse3` and `xdg-utils`; `dpkg -l` matched **0** `libgtk-4`, `libadwaita`, `qt6` or `kf6` packages; `cirrove --version` printed `cirrove-service 0.6.0` |
| AppArmor baseline (`Ubuntu 24.04.4 LTS` Desktop VM) | `aa-enabled` = `Yes` |
| Fresh `N-1` (`0.5.1-1`) install via DEB822 `Signed-By` | Verified master fingerprint `D97F2D9EBE1D724CD4594B5A39DF0708C1C8EFCE` using a temporary `gpg --homedir` (fresh Ubuntu 24.04 Desktop ships `wget` without `curl` and has no pre-created `~/.gnupg`); installed `/usr/share/keyrings/cirrove-archive-keyring.gpg` and `/etc/apt/sources.list.d/cirrove.sources`; `apt-get install -y cirrove cirrove-desktop` installed `0.5.1-1` from `https://dandiccf.github.io/cirrove-apt`; `desktop-file-validate` and `appstreamcli validate --no-net` passed; single `/usr/share/nautilus-python/extensions/cirrove.py` verified |
| Desktop session, keyring, FUSE, pin & reboot on `0.5.1-1` | Connected disposable HTTPS Nextcloud 34.0.7 (`nc-apt-test`) via Login Flow v2 (`gnome-keyring` secret stored), mounted `/home/tester/Nextcloud-Test`, pinned `Channel-Pin-Seed.txt` (`reserved = resident = 77`, `blocks = 1`), rebooted VM; post-reboot `cirroved.service` was `active`, `cirrove-tray` registered on `org.kde.StatusNotifierWatcher`, pin remained resident, and `journalctl -b` recorded **0** Cirrove AppArmor `DENIED` entries |
| Live APT upgrade `0.5.1-1 -> 0.6.0-1` with pending offline edit | Blocked `10.0.2.2:18443` via `iptables -I OUTPUT ... -j REJECT`, wrote `"Updated offline across APT 0.5.1-1 -> 0.6.0-1 upgrade\n"` to pinned `Channel-Pin-Seed.txt` (`unconfirmed_changes = 1`, `stuck_changes = 0`), published `0.6.0-1` with `--previous 0.5.1-1`, ran `sudo apt-get update && sudo apt-get install -y --only-upgrade cirrove cirrove-desktop`, restarted `cirroved.service` while still offline (`/proc/6734/exe -> /usr/bin/cirroved`, `version = "0.6.0"`, local edit still readable from mount), then removed the `iptables` block: queued upload delivered automatically (`unconfirmed_changes = 0`, `failed_uploads = 0`, `stuck_changes = 0`) and independent server readback matched byte-for-byte |
| Retained `0.6.0-1 -> 0.5.1-1` rollback from live APT | `apt-cache madison cirrove` listed both `0.6.0-1` and `0.5.1-1`; `sudo apt-get install -y --allow-downgrades cirrove=0.5.1-1 cirrove-desktop=0.5.1-1` and `systemctl --user restart cirroved.service` started `0.5.1` cleanly (both builds share metadata schema 9 and journal schema 21), remounted `nc-apt-test` `ready` with `pins = 1` and `stuck_changes = 0` |
| Clean `apt-get purge` and user-data preservation | `sudo apt-get purge -y cirrove-desktop cirrove` removed all package-owned Cirrove files under `/usr` and `/etc` (and after removing the manually installed `/etc/apt/sources.list.d/cirrove.sources` and `/usr/share/keyrings/cirrove-archive-keyring.gpg` left **0** `*cirrove*` files under `/usr` or `/etc`), while preserving `/home/tester/.local/state/cirrove/accounts.json` (`0600`) |

**Correction / collateral defect observation recorded during Ubuntu 24.04 trial:**
While `10.0.2.2:18443` was `REJECT`-blocked on `0.5.1-1`, creating a brand-new
unindexed file on Nextcloud (`Offline-Pending-Upgrade.txt`) transitioned that
fresh create to `conflict` (`0 bytes`) before `0.6.0-1` was installed. Editing
the existing pinned file (`Channel-Pin-Seed.txt`) queued cleanly as
`unconfirmed_changes = 1` across the `0.5.1-1 -> 0.6.0-1` upgrade and uploaded
intact once the `iptables` block was removed. Subsequent pre-dispatch hardening
in `crates/cirrove-nextcloud` and `crates/cirrove-service` preserves
`CreateNotSent` across pre-PUT budget, cancellation, cooldown, credential and
parent-revalidation failures (returning transient pre-dispatch failures to
`Pending`, while authentication/permission refusals settle as `Failed` and
recycled parent identities settle as `Conflict`); a transport failure inside
`reqwest::RequestBuilder::send()` itself occurs after clearing `CreateDispatch`
and still enters conservative `VerifyRequired -> Conflict` retention for
unindexed Nextcloud creates because WebDAV `PUT` carries no pre-assigned item
ID before receipt.

---

### 2. Public Fedora COPR channel (`https://copr.fedorainfracloud.org/coprs/dandiccf/cirrove/`)

#### Toolchain floor, zero-prebuilt-binary SRPM gate and offline COPR builds

| Property | Observed result |
| --- | --- |
| Active COPR `x86_64` chroots | `fedora-43-x86_64` (`rust-1.100.0`) and `fedora-44-x86_64` (`rust-1.100.1`), both natively satisfying `rust >= 1.98` and `cargo >= 1.98` without auxiliary toolchain repositories (`fedora-42-x86_64` is retired on Fedora COPR; Fedora 42 `.rpm` packages remain on GitHub Releases) |
| Build-time network isolation & OAuth secret boundary | COPR project configured with `--enable-net off` and `--appstream on`; both SRPMs built with `CIRROVE_GOOGLE_DESKTOP_CLIENT_SECRET` and `CIRROVE_DROPBOX_APP_KEY` unset |
| `0.5.1-1` (`N-1`) `--offline-srpm --copr` SHA-256 | `70c9598e128b014a81040bbc42c7151410ad45ed17fbe5355802846b65617023` (`cirrove-0.5.1-1.fc42.src.rpm`), `361/454` selected crates, **0** prebuilt binaries (`--enforce-copr-policy` exit 0), COPR Build `11600389` succeeded offline on `fedora-43-x86_64` and `fedora-44-x86_64` |
| `0.6.0-1` (`N`) `--offline-srpm --copr` SHA-256 | `3f8d892e7626d5d6e106a93e0213cebc5d8c1937b486a828e2b07fa70e1ed5f4` (`cirrove-0.6.0-1.fc42.src.rpm`), `352/447` selected crates, **0** prebuilt binaries (`--enforce-copr-policy` exit 0), COPR Build `11600412` succeeded offline on `fedora-43-x86_64` and `fedora-44-x86_64` |
| COPR repository signing key | `0x4DE2E8C2`, fingerprint `92E2FAA906BDE3EDEA800BD7D97F3B384DE2E8C2` (`pubkey.gpg` SHA-256 `29dcc863115cda0698f2d730720fc4b253ed6666da7cf8da2fade1acfccba1c3`), enforced with `gpgcheck=1` over HTTPS |

#### Fedora 44 Workstation SELinux-Enforcing VM acceptance (`Section 3.6`)

| Checklist gate | Observed result |
| --- | --- |
| SELinux baseline | `getenforce` = `Enforcing`; `/etc/selinux/config` sets `SELINUX=enforcing` |
| Headless daemon split check | `dnf repoquery --requires cirrove` required only `fuse3`, `xdg-utils`, `glibc` and `libgcc` (**0** `gtk4`, `libadwaita`, `kf6-*` or `qt6-*` dependencies); installing `cirrove-0.5.1-1.fc44.x86_64` with `--setopt=install_weak_deps=False` pulled only `cirrove` (`cirrove --version` -> `cirrove-service 0.5.1`) |
| Desktop & Dolphin `N-1` (`0.5.1-1`) install | Installed `cirrove`, `cirrove-desktop` and `cirrove-dolphin` `0.5.1-1.fc44.x86_64` from `copr:copr.fedorainfracloud.org:dandiccf:cirrove`; SELinux contexts verified (`system_u:object_r:bin_t:s0` on `/usr/bin/cirrove*`, `system_u:object_r:systemd_unit_file_t:s0` on `/usr/lib/systemd/user/cirroved.service`); `desktop-file-validate`, `appstreamcli validate --no-net` and both KF6 Dolphin plugins (`kfileitemaction/cirrove_dolphin.so`, `overlayicon/cirrove_dolphin_overlay.so`) verified |
| Session startup, keyring, FUSE, pin, reboot & SELinux check on `0.5.1-1` | Connected `nc-copr-test` (`gnome-keyring`), mounted `/home/tester/Nextcloud-Test`, pinned `Channel-Pin-Seed.txt`, rebooted Fedora 44 VM; post-reboot `cirroved.service` (`active`) and `cirrove-tray` started cleanly, pinned file remained resident (`77/77` bytes), and `sudo ausearch --input-logs -m AVC,USER_AVC,SELINUX_ERR -ts boot` plus `journalctl -b` recorded **0** Cirrove SELinux denials |
| Live COPR upgrade `0.5.1-1 -> 0.6.0-1` with pending offline edit | Blocked `10.0.2.2:18443` via `nft` (`inet cirrove_trial`), wrote `"Updated offline across COPR 0.5.1-1 -> 0.6.0-1 upgrade\n"` to `Channel-Pin-Seed.txt`, ran `sudo dnf upgrade --refresh -y cirrove cirrove-desktop cirrove-dolphin` (`0.5.1-1.fc44 -> 0.6.0-1.fc44`), restarted `cirroved.service` while offline (`/proc/3852/exe -> /usr/bin/cirroved`, `0.6.0`, local edit preserved), deleted `nft` block, and verified automatic upload completion (`unconfirmed_changes = 0`, `failed_uploads = 0`, `stuck_changes = 0`) and byte-for-byte server match |
| Live COPR rollback `0.6.0-1 -> 0.5.1-1` via `dnf downgrade` | `dnf --refresh list --showduplicates` confirmed live COPR `repodata` retained **both** `0.5.1-1.fc44` and `0.6.0-1.fc44` for `cirrove`, `cirrove-desktop` and `cirrove-dolphin`; `sudo dnf downgrade -y cirrove cirrove-desktop cirrove-dolphin` and `systemctl --user restart cirroved.service` (`/proc/4552/exe -> /usr/bin/cirroved`) downgraded cleanly to `0.5.1` with `mounted = True`, `pins = 1` and `stuck_changes = 0` |
| Final SELinux & clean removal check | `ausearch --input-logs` and `journalctl -b` recorded **0** Cirrove AVC denials across the entire install/reboot/upgrade/downgrade session; `sudo dnf remove -y cirrove-dolphin cirrove-desktop cirrove && sudo dnf copr remove -y dandiccf/cirrove` left **0** `*cirrove*` files under `/usr` or `/etc` while preserving `/home/tester/.local/state/cirrove/accounts.json` (`0600`) |
