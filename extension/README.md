# Sup Browser Extension

Opens GitHub pull request links (`github.com/<owner>/<repo>/pull/<n>`) directly in the Sup desktop app via `sup://` deep links — without taking over your macOS default browser.

## What it does
- **External PR links** (Slack, Calendar, Mail, Linear, Terminal): opens the PR directly in Sup and closes the temporary browser tab once Sup takes focus.
- **Browsing inside GitHub**: leaves you in the browser and adds an **Open in Sup** button to the PR header (optional toggle in the popup to auto-redirect in-GitHub clicks too).
- **No redirect loops**: pressing `O` (*Open in browser*) in Sup opens GitHub with `?sup_web=1`, which the extension respects and strips from the URL bar.
- **Minimal permissions**: only `storage` and `activeTab`, scoped to `github.com`.

## Install locally (Chrome, Helium, Dia, Arc, Brave, Edge, Vivaldi)
1. Open `chrome://extensions` (or `arc://extensions` / `brave://extensions`).
2. Turn on **Developer mode** (top right).
3. Click **Load unpacked** and choose this `extension/` folder.

> The first time a PR link redirects to Sup, your browser will ask to confirm opening Sup — check **Always allow github.com to open links of this type in the associated app**.

## Install locally (Firefox / Zen)
1. Open `about:debugging#/runtime/this-firefox`.
2. Click **Load Temporary Add-on…** and select `extension/manifest.json`.

## Test & package
```sh
node --test extension/test.mjs
(cd extension && zip -r ../sup-extension.zip manifest.json background.js content.js lib.js popup.html popup.css popup.js icons)
```
