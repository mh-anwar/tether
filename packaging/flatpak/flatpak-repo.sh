#!/bin/sh
# Builds Tether's own Flatpak repository, the site GitHub Pages serves (docs/flatpak-repo.md), from
# release bundles:
#
#   packaging/flatpak/flatpak-repo.sh OUT Tether-x86_64.flatpak [Tether-aarch64.flatpak]
#
# Signs with the secret key in $GNUPGHOME whose fingerprint matches tether-repo.asc, so a site
# signed with any other key can't be published by mistake. Needs flatpak, ostree and gpg.
#
# Every run builds the repository afresh with only the newest commit of each architecture. Flatpak
# clients pull just the commit a ref points at, so older commits aren't needed for updates.
set -eu

out=${1:?usage: flatpak-repo.sh OUT BUNDLE...}
shift
[ $# -gt 0 ] || {
	echo "usage: flatpak-repo.sh OUT BUNDLE..." >&2
	exit 1
}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

# The fingerprint of the public key that tether.flatpakref and tether.flatpakrepo carry.
tmpkeys=$(mktemp -d)
trap 'rm -rf "$tmpkeys"' EXIT
want=$(gpg --homedir "$tmpkeys" --batch --quiet --with-colons --import-options show-only \
	--import "$here/tether-repo.asc" | awk -F: '/^fpr/ { print $10; exit }')
have=$(gpg --batch --with-colons --list-secret-keys "$want" 2>/dev/null | awk -F: '/^fpr/ { print $10; exit }')
[ -n "$want" ] && [ "$have" = "$want" ] || {
	echo "The secret key for tether-repo.asc ($want) isn't in ${GNUPGHOME:-~/.gnupg}" >&2
	exit 1
}
# Both files must carry the same key as tether-repo.asc, or installs fail to verify.
key=$(gpg --homedir "$tmpkeys" --batch --quiet --dearmor <"$here/tether-repo.asc" | base64 -w0)
for f in tether.flatpakref tether.flatpakrepo; do
	grep -qx "GPGKey=$key" "$here/$f" || {
		echo "$f doesn't carry the key in tether-repo.asc" >&2
		exit 1
	}
done

sign="--gpg-sign=$want"
[ -n "${GNUPGHOME:-}" ] && sign="$sign --gpg-homedir=$GNUPGHOME"

# Only ever replaces a site this script wrote.
if [ -e "$out" ] && [ -n "$(ls -A "$out")" ] && [ ! -f "$out/repo/config" ]; then
	echo "$out isn't empty and isn't a site from this script; pick another folder" >&2
	exit 1
fi
rm -rf "$out"
mkdir -p "$out"
ostree --repo="$out/repo" init --mode=archive-z2
for bundle in "$@"; do
	# shellcheck disable=SC2086 # $sign is two options
	flatpak build-import-bundle $sign "$out/repo" "$bundle"
done
# shellcheck disable=SC2086
flatpak build-update-repo $sign --prune --generate-static-deltas \
	--title="Tether" --comment="Tether, built and signed by its release workflow" \
	--homepage="https://github.com/mh-anwar/tether" \
	--icon="$(sed -n 's/^Icon=//p' "$here/tether.flatpakrepo")" \
	"$out/repo"

cp "$here/tether.flatpakref" "$here/tether.flatpakrepo" "$here/tether-repo.asc" "$out/"
cp "$here/site/index.html" "$out/index.html"
cp "$root/crates/tether-app/icons/128x128.png" "$out/icon.png"
echo "Wrote $out"
