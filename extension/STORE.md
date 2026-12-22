# Chrome Web Store listing

Package: `make extension-zip`, then upload `sup-extension.zip`. The item ID it assigns goes in `CHROME_STORE_ID` in `gpui/src/url_handler.rs`. Bump `version` in `manifest.json` for every later upload.

- **Category:** Developer Tools
- **Language:** English
- **Privacy policy:** https://github.com/superultrainc/sup/blob/main/extension/PRIVACY.md
- **Homepage and support:** https://github.com/superultrainc/sup

## Description
Open GitHub pull request links in Sup, the fast PR review app for macOS.

Click a PR link in Slack, Calendar, Mail or your terminal and it opens in Sup. The GitHub page never loads, and the leftover tab closes itself.

- On github.com you stay in the browser, with an Open in Sup button on each pull request
- Your default browser doesn't change
- Pause it any time from the toolbar

Requires the free Sup app for macOS: https://github.com/superultrainc/sup/releases/latest
Sup is made by SuperUltra Inc. and isn't affiliated with GitHub.

## Single purpose
Opens GitHub pull request links in the Sup desktop app.

## Permission justifications
- **declarativeNetRequest:** redirects pull request URLs on github.com to the extension's page that opens Sup, before GitHub loads.
- **storage:** saves three on/off settings.
- **activeTab:** lets the toolbar popup show "Open #N in Sup" when the current tab is a pull request.
- **Host access to github.com:** needed to redirect pull request links and add the Open in Sup button. No other site is accessed.
- **Remote code:** none.
- **Data collected:** none.
