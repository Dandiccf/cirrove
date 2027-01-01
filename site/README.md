# Cirrove public website and OAuth policy pages (`cirrove.org`)

This directory contains the static public website and Google OAuth disclosure
pages served at <https://cirrove.org/> (with `cirrove.com` redirecting via HTTP
301 to `https://cirrove.org/`):

- [`index.html`](index.html) — Product overview, USPs, provider capability matrix,
  signed Arch and Omarchy Pacman repository, signed Ubuntu 24.04 and
  26.04 LTS APT repositories (`noble` and `resolute`),
  Fedora 44 and 45 offline COPR installation hub, desktop integration
  overview, Google Drive scope explanation, and FAQ.
- [`privacy.html`](privacy.html) — Public privacy policy and Google API Services
  Limited Use disclosures (`https://cirrove.org/privacy.html`).
- [`remove-data.html`](remove-data.html) — Four-step local data, desktop keyring
  and Google OAuth revocation guide (`https://cirrove.org/remove-data.html`).
- [`terms.html`](terms.html) — Terms of use (`https://cirrove.org/terms.html`).
- [`CNAME`](CNAME) — Operator-controlled custom domain (`cirrove.org`).

Keep the installation commands in sync with the [README](../README.md#install-cirrove).
For Arch, compare the primary fingerprint, key verification block and literal
`$arch` server path with the [channel instructions](https://github.com/Dandiccf/cirrove-arch).
Keep the Pacman configuration separate from shell commands in the copy buttons.
The COPR chroots are `fedora-43-x86_64` (transition), `fedora-44-x86_64` and
`fedora-45-x86_64`. CI targets `ubuntu:24.04`, `ubuntu:26.04` and `fedora:45`.
The [desktop VM records](../docs/distribution.md#real-desktops-in-virtual-machines)
cover Ubuntu 24.04 and Fedora 44. Preserve the Fedora 42 filenames for
GitHub Release RPMs from 0.5.0 through 0.9.2.

Preview locally from the repository root:

```sh
python3 -m http.server 8000 --directory site
```

Validate all links, required Google user-data disclosures, absence of draft
banners / `noindex` / placeholders, and custom domain configuration with:

```sh
python3 scripts/check-oauth-site.py --release
```

The [GitHub Pages workflow](../.github/workflows/oauth-site.yml) runs on
changes to `site/` on `main` or by manual dispatch. It deploys only after
`check-oauth-site.py --release` passes.
