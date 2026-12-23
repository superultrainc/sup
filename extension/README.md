# Sup Browser Extension

Opens GitHub pull request links (`github.com/<owner>/<repo>/pull/<n>`) directly in the Sup desktop app via `sup://` deep links — without taking over your macOS default browser.

## What it does
- **External PR links** (Slack, Calendar, Mail, Linear, Terminal): intercepted via `declarativeNetRequest` **before any network request to `github.com` is sent** (zero GitHub webpage load), handed straight to `sup://`, and the stub tab closes once Sup takes focus.
- **Browsing inside GitHub**: leaves you in the browser and adds an **Open in Sup** button to the PR header (optional toggle in the popup to auto-redirect in-GitHub clicks too).
- **No redirect loops**: pressing `O` (*Open in browser*) in Sup opens GitHub with `?sup_web=1`, which bypasses the redirect rule and gets stripped cleanly from the URL bar.
- **Minimal permissions**: `storage`, `activeTab`, and `declarativeNetRequest` scoped strictly to `github.com`.

## Install locally (Chrome, Helium, Dia, Arc, Brave, Edge, Vivaldi)
1. Open `chrome://extensions` (or `arc://extensions` / `brave://extensions`).
2. Turn on **Developer mode** (top right).
3. Click **Load unpacked** and choose this `extension/` folder.

> The first time a PR link redirects to Sup, your browser will ask to confirm opening Sup — check **Always allow** on that prompt.

## Install locally (Firefox / Zen)
1. Open `about:debugging#/runtime/this-firefox`.
2. Click **Load Temporary Add-on…** and select `extension/manifest.json`.

## Test & package
```sh
node --test extension/test.mjs
(cd extension && zip -r ../sup-extension.zip manifest.json background.js content.js lib.js redirect.html redirect.js popup.html popup.css popup.js icons)
```

## Publish
Bumping `version` in `manifest.json` on main submits it to the Chrome Web Store. See [PUBLISHING.md](PUBLISHING.md).
