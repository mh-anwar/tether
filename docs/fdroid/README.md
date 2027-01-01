# Tether for F-Droid

The Android application ID is `app.tether.screen`. The [recipe](app.tether.screen.yml) mirrors the
latest published release when this draft was prepared, **1.5.0**. It supplies the signing certificate
pin to Android CI. The listing fixes and [10600 notes](../../fastlane/metadata/android/en-US/changelogs/10600.txt)
are for **1.6.0**. Wait for a tagged release containing them and its signed `tether-android.apk`
before generating submission metadata. Never submit the older draft or a test artifact.

## Before requesting inclusion

1. Check the [inclusion policy](https://f-droid.org/en/docs/Inclusion_Policy/). The repository began
   in November, but the [Android app first appeared on the main branch](https://github.com/mh-anwar/tether/commit/7eb9bf5cc4e2a6636ac31093c8de8c9f9af26e8b)
   on 2026-12-07 UTC. Plan for **2027-06-07 UTC** if public development continues. An earlier
   submission needs a documented exception, such as evidence of actual users or another F-Droid
   app maintained by the author. Download totals alone cannot establish individual users.
2. Search [published packages](https://f-droid.org/packages/app.tether.screen/),
   [fdroiddata](https://gitlab.com/fdroid/fdroiddata/-/merge_requests?scope=all&state=all&search=app.tether.screen)
   and [requests for packaging](https://gitlab.com/fdroid/rfp/-/issues?scope=all&state=all&search=app.tether.screen)
   by package and name. Coordinate on any existing request.
3. Obtain author approval for the listing text, screenshots and submission. Review them against the
   release, including pairing, Accessibility, screen sharing, two-factor codes and the optional
   adb-granted permission for Wireless debugging. Use only fictional data in pictures.

## Prepare the release

Keep the [Fastlane listing](../../fastlane/metadata/android/en-US/) at the repository root. F-Droid
[looks there or in the recipe's exact subdirectory](https://f-droid.org/en/docs/All_About_Descriptions_Graphics_and_Screenshots/).
Here the Gradle module is `android/tether-screen/app`. Its parent is not a supported location.
Add `changelogs/<versionCode>.txt` before tagging, with up to 500 characters. Keep the summary
under 80 characters with no final period.

From the Tether root, with Python 3.11 or later, check the current source without making a release.

```sh
python3 docs/fdroid/recipe.py
```

After release, verify the local tag against the published tag and download the direct APK from
that release. Check `apksigner verify --print-certs tether-android.apk` against the
`AllowedAPKSigningKeys` SHA-256 fingerprint. Keep the existing direct APK certificate. The
[Play upload key](../companion-app.md#internal-testing-on-google-play) and Play-signed APKs
are separate from this process.

Generate the single-build recipe from the latest stable tag, replacing the example as needed.
The script reads the tagged files and resolves an annotated tag to its full commit hash. It
doesn't contact GitHub, sign anything or establish reproducibility.

```sh
python3 docs/fdroid/recipe.py v1.6.0
```

Only after that succeeds, review the printed YAML and put it in a clean fdroiddata branch as
`metadata/app.tether.screen.yml`. Keep just the newest release. Update the local recipe from
the same reviewed output, preserving the one-line certificate pin used by Android CI.

## Verify and submit

Follow the [fdroiddata guide](https://gitlab.com/fdroid/fdroiddata/-/blob/master/CONTRIBUTING.md)
in the current F-Droid build environment. Run these from fdroiddata without any signing credentials.

```sh
fdroid readmeta
fdroid rewritemeta app.tether.screen
fdroid checkupdates app.tether.screen
fdroid lint -f app.tether.screen
fdroid build -v -l app.tether.screen
```

Inspect the diff, build log and generated listing. Confirm the correct tag, version, icon, four
screenshots and release notes. Require a successful [reproducibility check](https://f-droid.org/en/docs/Reproducible_Builds/)
against the exact upstream APK. With `Binaries` and `AllowedAPKSigningKeys`, F-Droid verifies the
rebuilt APK using the upstream signature and skips a mismatched release. Two local unsigned builds
matching each other cannot establish this.

Use the current [new app template](https://gitlab.com/fdroid/fdroiddata/-/blob/master/.gitlab/merge_request_templates/Default.md)
for **New app: Tether**. Explain the Linux integration, standalone code support and permissions.
Attach reviewed screenshots and reference any prior request. Include only the metadata YAML in
fdroiddata. Review the pipeline and address or explain all warnings before requesting inclusion.
