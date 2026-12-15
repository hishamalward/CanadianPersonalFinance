#!/bin/sh
# Build the image on Cloud Build and roll it out. Env vars and secrets on the service are kept.
set -eu
cd "$(dirname "$0")/.."
if [ -f .env.deploy ]; then . ./.env.deploy; fi
: "${PROJECT:?Set PROJECT}" "${REGION:?Set REGION}"
IMAGE=$REGION-docker.pkg.dev/$PROJECT/maple-stash/app:latest

gcloud builds submit --project "$PROJECT" --tag "$IMAGE" --timeout=1800 .
gcloud run deploy maple-stash --project "$PROJECT" --region "$REGION" --image "$IMAGE"
