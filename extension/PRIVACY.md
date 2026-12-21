# Privacy Policy — Sup — Open GitHub PRs

Last updated: December 21, 2026

**Sup — Open GitHub PRs** (published by SuperUltra Inc.) does not collect, store, transmit, sell, or share any personal data, browsing history, or telemetry.

## What the extension accesses
- **GitHub pull request URLs (`https://github.com/*/*/pull/*`)**: Matched locally in your browser using Chrome's `declarativeNetRequest` API solely to redirect pull request links to the `sup://` deep-link handler on your local machine.
- **Extension settings (`chrome.storage.sync` / `chrome.storage.local`)**: Stores only your three local boolean preferences (`enabled`, `autoCloseTab`, `interceptInGitHub`) and a local flag recording whether the first handoff succeeded.
- **Active tab (`activeTab`)**: Used only when you click the toolbar icon so the popup can show an **Open #N in Sup** button if the current tab is a GitHub pull request.

## Network requests & third parties
- The extension makes **zero** network requests to SuperUltra servers or any third-party analytics/tracking service.
- No remote code is downloaded or executed.

## Contact
Questions or issues: https://github.com/superultrainc/sup/issues
