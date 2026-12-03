#!/bin/sh
# Writes the manifest for the Flathub repo: the same build as io.github.mh_anwar.Tether.yml, but the
# source is a release tag of the public git repo instead of this checkout (Flathub builds only from
# public sources pinned to a commit). The local manifest stays the default for CI and hand builds.
#
#   packaging/flatpak/flathub-manifest.sh v1.1.0 [OUT]
#
# Run it from a checkout of the Flathub repo: OUT defaults to io.github.mh_anwar.Tether.yml in the
# current folder. Commit it there with cargo-sources.json generated from the same tag (cargo-sources.sh).
set -eu

tag=${1:?usage: flathub-manifest.sh <tag> [out]}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
manifest="$here/io.github.mh_anwar.Tether.yml"
out=${2:-io.github.mh_anwar.Tether.yml}

# Flathub wants both tag and commit, so a moved tag fails the build instead of building other code.
commit=$(git -C "$root" rev-parse --verify --quiet "refs/tags/$tag^{commit}") || {
	echo "No tag $tag in $root" >&2
	exit 1
}
# The repo address lives in one place, the metainfo's vcs-browser link.
url=$(sed -n 's|.*<url type="vcs-browser">\(.*\)</url>.*|\1|p' "$here/io.github.mh_anwar.Tether.metainfo.xml")
[ -n "$url" ] || {
	echo "No vcs-browser url in the metainfo" >&2
	exit 1
}

mkdir -p "$(dirname "$out")"
# Writing over the local manifest would lose the checkout build.
if [ "$(cd "$(dirname "$out")" && pwd)/$(basename "$out")" = "$manifest" ]; then
	echo "Refusing to overwrite $manifest; run this from the Flathub repo or pass OUT" >&2
	exit 1
fi
# Replace the `type: dir` source block (up to the cargo-sources comment) with a pinned git source.
# x-checker-data lets Flathub's external data checker open a PR when a new vX.Y.Z tag appears.
awk -v url="$url.git" -v tag="$tag" -v commit="$commit" '
	/^      - type: dir$/ {
		print "      - type: git"
		print "        url: " url
		print "        tag: " tag
		print "        commit: " commit
		print "        x-checker-data:"
		print "          type: git"
		print "          tag-pattern: ^v([\\d.]+)$"
		skip = 1
		next
	}
	skip && /^      # Generated from Cargo.lock/ { skip = 0 }
	!skip { print }
' "$manifest" >"$out"

grep -q "commit: $commit" "$out" || {
	echo "The source block in $manifest changed shape; update this script" >&2
	exit 1
}
echo "Wrote $out ($tag, $commit)"
