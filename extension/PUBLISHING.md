# Publishing to the Chrome Web Store

Merging a higher `version` in `manifest.json` to main runs `.github/workflows/extension-publish.yml`, which zips the extension, uploads it and submits it for review. It goes live when Google approves. Sign-in uses Workload Identity Federation, so no Google key is stored.

## One-time setup, in order
1. Register as a developer at https://chrome.google.com/webstore/devconsole, with 2-step verification on the Google account.
2. The API cannot create an item: run `make extension-zip`, upload `sup-extension.zip` in the dashboard, fill in the Store listing and Privacy tabs, and submit.
3. In [Google Cloud Shell](https://shell.cloud.google.com), pick or create a project and run:
   ```sh
   curl -fsSLO https://raw.githubusercontent.com/superultrainc/sup/main/scripts/setup-extension-publish.sh
   bash setup-extension-publish.sh PROJECT_ID
   ```
4. In the dashboard, under **Account**, add the service account email the script prints. A publisher can have only one.
5. Run the four `gh variable set` commands it prints. The publisher ID is under Publisher > Settings, the item ID on the item's Package tab. The job is skipped until all four are set.
6. Check sign-in: `gh workflow run extension-publish.yml --repo superultrainc/sup`. With main's version already in the store, a passing run says "nothing to do". Main's version must not be lower than the one uploaded in step 2.
7. Set `CHROME_STORE_ID` in `gpui/src/url_handler.rs` to the item ID.

## When a run fails
- **An earlier version is still in review:** wait, then re-run with `gh workflow run extension-publish.yml`.
- **Upload failed because the version was already uploaded** (a run stopped between upload and submit): submit it in the dashboard, or bump the version.
- **After changing visibility in the dashboard:** publish once by hand before the API works again.
