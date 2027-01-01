#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# The direct APK uses an EC certificate. Keep the RSA upload key local to the bundle task.
set -euo pipefail
cd "$(dirname "$0")"
if [[ ! -s "${TETHER_PLAY_KEYSTORE:?Missing Play upload keystore}" ]]; then
    echo "Play upload keystore is missing or empty" >&2
    exit 1
fi
: "${TETHER_PLAY_CERT_SHA256:?Missing Play upload certificate fingerprint}"
TETHER_SCREEN_KEYSTORE="$(realpath "$TETHER_PLAY_KEYSTORE")" \
TETHER_SCREEN_KEYSTORE_PASSWORD="${TETHER_PLAY_KEYSTORE_PASSWORD:?Missing Play store password}" \
TETHER_SCREEN_KEY_ALIAS="${TETHER_PLAY_KEY_ALIAS:?Missing Play key alias}" \
TETHER_SCREEN_KEY_PASSWORD="${TETHER_PLAY_KEY_PASSWORD:?Missing Play key password}" \
    ./gradlew --no-daemon --no-configuration-cache :app:bundleRelease
java VerifyBundle.java app/build/outputs/bundle/release/app-release.aab
