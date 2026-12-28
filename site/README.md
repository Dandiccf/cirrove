# Cirrove public website and OAuth policy pages (`cirrove.org`)

This directory contains the static public website and Google OAuth disclosure
pages served at <https://cirrove.org/> (with `cirrove.com` redirecting via HTTP
301 to `https://cirrove.org/`):

- [`index.html`](index.html) — Product overview, USPs, provider capability matrix,
  Arch / Ubuntu 24.04 APT / Fedora COPR installation hub, desktop integration
  overview, Google Drive scope explanation, and FAQ.
- [`privacy.html`](privacy.html) — Public privacy policy and Google API Services
  Limited Use disclosures (`https://cirrove.org/privacy.html`).
- [`remove-data.html`](remove-data.html) — Four-step local data, desktop keyring
  and Google OAuth revocation guide (`https://cirrove.org/remove-data.html`).
- [`terms.html`](terms.html) — Terms of use (`https://cirrove.org/terms.html`).
- [`CNAME`](CNAME) — Operator-controlled custom domain (`cirrove.org`).

Preview locally from the repository root:

```sh
python3 -m http.server 8000 --directory site
```

Validate all links, required Google user-data disclosures, absence of draft
banners / `noindex` / placeholders, and custom domain configuration with:

```sh
python3 scripts/check-oauth-site.py --release
```

Deployment to GitHub Pages runs through the manually dispatched
[`.github/workflows/oauth-site.yml`](../.github/workflows/oauth-site.yml)
workflow after `check-oauth-site.py --release` passes on `main`.
