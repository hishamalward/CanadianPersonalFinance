#!/bin/sh
# Sends the Google sign-in settings from .env to Cloud Run without printing them.
# Run it yourself after filling GOOGLE_CLIENT_ID, GOOGLE_CLIENT_SECRET and ALLOWED_EMAILS in .env.
set -eu
cd "$(dirname "$0")/.."
if [ -f .env.deploy ]; then . ./.env.deploy; fi
: "${PROJECT:?Set PROJECT}" "${REGION:?Set REGION}"
: "${SA:?Set SA}"

# Strips surrounding quotes and stray whitespace, which Google rejects as part of the value.
val() { sed -n "s/^$1=//p" .env | tail -1 | tr -d '\r' | sed -E "s/^[[:space:]]*[\"']?//; s/[\"']?[[:space:]]*$//"; }
ID=$(val GOOGLE_CLIENT_ID); SECRET=$(val GOOGLE_CLIENT_SECRET); EMAILS=$(val ALLOWED_EMAILS)
[ -n "$ID" ] && [ -n "$SECRET" ] && [ -n "$EMAILS" ] || { echo "Fill GOOGLE_CLIENT_ID, GOOGLE_CLIENT_SECRET and ALLOWED_EMAILS in .env first."; exit 1; }

if gcloud secrets describe google-client-secret --project "$PROJECT" >/dev/null 2>&1; then
  printf '%s' "$SECRET" | gcloud secrets versions add google-client-secret --project "$PROJECT" --data-file=- >/dev/null
else
  printf '%s' "$SECRET" | gcloud secrets create google-client-secret --project "$PROJECT" --replication-policy=automatic --data-file=- >/dev/null
  gcloud secrets add-iam-policy-binding google-client-secret --project "$PROJECT" \
    --member "serviceAccount:$SA" --role roles/secretmanager.secretAccessor --quiet >/dev/null
fi

# "^##^" switches gcloud's list separator so the comma-separated emails stay intact.
gcloud run services update maple-stash --project "$PROJECT" --region "$REGION" \
  --update-secrets GOOGLE_CLIENT_SECRET=google-client-secret:latest \
  --update-env-vars "^##^GOOGLE_CLIENT_ID=$ID##ALLOWED_EMAILS=$EMAILS" >/dev/null
echo "Google sign-in is configured on Cloud Run."
