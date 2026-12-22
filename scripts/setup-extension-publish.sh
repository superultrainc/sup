#!/usr/bin/env bash
# One-time Google Cloud setup for .github/workflows/extension-publish.yml. Safe to re-run.
# Usage (Cloud Shell): bash setup-extension-publish.sh PROJECT_ID
set -euo pipefail

project="${1:-}"
if [ -z "$project" ]; then
  echo "usage: $0 PROJECT_ID" >&2
  exit 2
fi

repo=superultrainc/sup
# Numeric IDs survive renames and cannot be claimed by someone who later takes the name.
repo_id=1136631207
owner_id=165329864
pool=sup-github
provider=sup-main
account=sup-extension-publish
email="$account@$project.iam.gserviceaccount.com"
condition="assertion.repository_id == '$repo_id' && assertion.repository_owner_id == '$owner_id' && assertion.ref == 'refs/heads/main'"
mapping="google.subject=assertion.sub,attribute.repository_id=assertion.repository_id,attribute.repository_owner_id=assertion.repository_owner_id,attribute.ref=assertion.ref"

echo "Enabling APIs in $project" >&2
gcloud services enable --project="$project" \
  chromewebstore.googleapis.com iam.googleapis.com iamcredentials.googleapis.com sts.googleapis.com

if ! gcloud iam service-accounts describe "$email" --project="$project" >/dev/null 2>&1; then
  gcloud iam service-accounts create "$account" --project="$project" \
    --display-name="Sup extension publisher"
fi

pool_flags=(--project="$project" --location=global)
state="$(gcloud iam workload-identity-pools describe "$pool" "${pool_flags[@]}" --format='value(state)' 2>/dev/null || true)"
case "$state" in
  "") gcloud iam workload-identity-pools create "$pool" "${pool_flags[@]}" --display-name="Sup GitHub Actions" ;;
  DELETED) gcloud iam workload-identity-pools undelete "$pool" "${pool_flags[@]}" ;;
esac

provider_flags=("${pool_flags[@]}" --workload-identity-pool="$pool")
settings=(--attribute-mapping="$mapping" --attribute-condition="$condition"
  --issuer-uri=https://token.actions.githubusercontent.com)
state="$(gcloud iam workload-identity-pools providers describe "$provider" "${provider_flags[@]}" --format='value(state)' 2>/dev/null || true)"
if [ "$state" = DELETED ]; then
  gcloud iam workload-identity-pools providers undelete "$provider" "${provider_flags[@]}"
fi
if [ -z "$state" ]; then
  gcloud iam workload-identity-pools providers create-oidc "$provider" "${provider_flags[@]}" "${settings[@]}"
else
  # Reapplied so a hand-edited condition is put back.
  gcloud iam workload-identity-pools providers update-oidc "$provider" "${provider_flags[@]}" "${settings[@]}"
fi

number="$(gcloud projects describe "$project" --format='value(projectNumber)')"
pool_name="projects/$number/locations/global/workloadIdentityPools/$pool"

# A new service account can take a while to be visible to IAM.
for attempt in 1 2 3 4 5 6; do
  if gcloud iam service-accounts add-iam-policy-binding "$email" --project="$project" \
    --role=roles/iam.workloadIdentityUser \
    --member="principalSet://iam.googleapis.com/$pool_name/attribute.repository_id/$repo_id" >/dev/null; then
    break
  fi
  [ "$attempt" -lt 6 ] || exit 1
  sleep 10
done

cat <<DONE

Google Cloud is ready. Two things are left.

1. In https://chrome.google.com/webstore/devconsole, under Account, add this service account:
   $email

2. Set the repository variables (needs admin on $repo). Replace the two IDs first:

gh variable set CWS_WORKLOAD_IDENTITY_PROVIDER --repo $repo --body "$pool_name/providers/$provider"
gh variable set CWS_SERVICE_ACCOUNT --repo $repo --body "$email"
gh variable set CWS_PUBLISHER_ID --repo $repo --body "PUBLISHER_ID"
gh variable set CWS_ITEM_ID --repo $repo --body "ITEM_ID"
DONE
