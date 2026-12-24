// Tether for Android: shares the phone's screen with Tether on a computer and taps and types for it,
// and keeps two-factor codes for it. One library, zxing-android-embedded (Apache-2.0, on Maven
// Central, no Google Play Services) for scanning QR codes, so it still builds from source for F-Droid.
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// One version for Tether on the computer and on the phone. CI passes the release tag
// (TETHER_VERSION=v1.3.0); any other build reads the workspace's Cargo.toml, which every release
// tag also carries, so a build from a tag's source gives the same version with or without CI.
// Read through Gradle providers so the configuration cache tracks these inputs cleanly.
val cargoTomlText = providers.fileContents(rootProject.layout.projectDirectory.file("../../Cargo.toml")).asText
val tetherVersion: String = providers.environmentVariable("TETHER_VERSION").orNull
    ?.trim()?.removePrefix("v")?.ifEmpty { null }
    ?: Regex("""(?m)^version\s*=\s*"([^"]+)"""")
        .find(cargoTomlText.get())?.groupValues?.get(1)
    ?: error("No version: set TETHER_VERSION or build inside the Tether repository")

/** 1.2.3 -> 10203; a pre-release (1.3.0-rc1) shares its release's code, so it never outranks it. */
fun versionCodeOf(v: String): Int {
    val parts = v.substringBefore('-').split('.').map { it.toIntOrNull() ?: error("Bad version $v") }
    require(parts.size == 3 && parts[1] < 100 && parts[2] < 100) { "Version must be MAJOR.MINOR.PATCH below .100.100: $v" }
    return parts[0] * 10000 + parts[1] * 100 + parts[2]
}

android {
    namespace = "app.tether.screen"
    compileSdk = 36

    defaultConfig {
        // Kept from the first release: changing it would make Android treat this as another app.
        applicationId = "app.tether.screen"
        minSdk = 29
        targetSdk = 36
        // Written out because F-Droid's update check reads it from this file without running Gradle.
        // Raise it with the version in Cargo.toml; the check below stops a build where they differ.
        versionCode = 10401
        check(versionCode == versionCodeOf(tetherVersion)) {
            "versionCode is $versionCode, but version $tetherVersion needs ${versionCodeOf(tetherVersion)}: change it in app/build.gradle.kts"
        }
        versionName = tetherVersion
    }

    signingConfigs {
        // CI signs releases with a key from its secrets when they are set; otherwise the release
        // APK is left unsigned and the debug APK is the one to install.
        val store = providers.environmentVariable("TETHER_SCREEN_KEYSTORE").orNull
        if (!store.isNullOrEmpty() && file(store).exists()) {
            create("release") {
                storeFile = file(store)
                storePassword = providers.environmentVariable("TETHER_SCREEN_KEYSTORE_PASSWORD").orNull
                keyAlias = providers.environmentVariable("TETHER_SCREEN_KEY_ALIAS").orNull
                keyPassword = providers.environmentVariable("TETHER_SCREEN_KEY_PASSWORD").orNull
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
            // Reproducible builds: the same source gives the same APK wherever it is built, so
            // F-Droid can verify and ship the release signed with this project's key.
            vcsInfo.include = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    lint {
        abortOnError = true
        warningsAsErrors = false
    }
    testOptions {
        // Android's own classes are stubs on the computer; the tests use only plain JVM code.
        unitTests.isReturnDefaultValues = true
    }
    dependenciesInfo {
        // F-Droid can't verify Google's signed dependency block.
        includeInApk = false
        includeInBundle = false
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

dependencies {
    // The camera screen for scanning two-factor QR codes; depends only on zxing core.
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    testImplementation("junit:junit:4.13.2")
    // Android's org.json is a stub in unit tests; this is the same API, for the importer's tests.
    testImplementation("org.json:json:20240303")
}
