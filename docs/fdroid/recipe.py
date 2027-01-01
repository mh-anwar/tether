"""Check a working tree or print the single-build F-Droid recipe for a local release tag."""

import argparse
import re
import subprocess
import sys
import tomllib
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
LISTING = "fastlane/metadata/android/en-US"


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", nargs="?", help="vMAJOR.MINOR.PATCH (omit for a local check only)")
    tag = parser.parse_args().tag
    commit = None
    if tag:
        if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
            parser.error("expected a stable release tag, e.g. v1.5.1")
        commit = git("rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}")

    def read(path):
        return git("show", f"{commit}:{path}") if commit else (ROOT / path).read_text().strip()

    version = tomllib.loads(read("Cargo.toml"))["workspace"]["package"]["version"]
    if tag and tag != f"v{version}":
        parser.error(f"{tag} disagrees with Cargo.toml ({version})")
    major, minor, patch = map(int, version.split("."))
    code = major * 10000 + minor * 100 + patch
    gradle = read("android/tether-screen/app/build.gradle.kts")
    if not re.search(rf"(?m)^\s*versionCode = {code}$", gradle):
        parser.error(f"expected versionCode = {code} for {version}")
    summary = read(f"{LISTING}/short_description.txt")
    if not summary or len(summary) >= 80 or summary.endswith("."):
        parser.error("the summary must be under 80 characters with no trailing period")
    if not read(f"{LISTING}/full_description.txt"):
        parser.error("missing listing description")
    if not 1 <= len(read(f"{LISTING}/changelogs/{code}.txt")) <= 500:
        parser.error(f"expected 1–500 characters in changelogs/{code}.txt")
    if not commit:
        print(f"Listing checked for {version} ({code}). No release tag or APK checked.")
        return

    recipe = Path(__file__).with_name("app.tether.screen.yml").read_text()
    for key, value in (
        ("versionName", version), ("versionCode", code), ("commit", commit),
        ("CurrentVersion", version), ("CurrentVersionCode", code),
    ):
        recipe, n = re.subn(rf"(?m)^([ -]*{key}: ).+$", rf"\g<1>{value}", recipe)
        if n != 1:
            parser.error(f"expected one {key} in the recipe")
    sys.stdout.write(recipe)


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        sys.exit(str(error))
