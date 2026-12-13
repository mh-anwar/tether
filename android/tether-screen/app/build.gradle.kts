// Tether for Android: shares the phone's screen with Tether on a computer and taps and types for it.
// No libraries beyond the Kotlin standard library, so it builds from source for F-Droid as is.
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// One version for Tether on the computer and on the phone. CI passes the release tag
// (TETHER_VERSION=v1.3.0); any other build reads the workspace's Cargo.toml, which every release
// tag also carries, so a build from a tag's source gives the same version with or without CI.
val tetherVersion: String = System.getenv("TETHER_VERSION")?.trim()?.removePrefix("v")?.ifEmpty { null }
    ?: Regex("""(?m)^version\s*=\s*"([^"]+)"""")
        .find(rootDir.resolve("../../Cargo.toml").readText())?.groupValues?.get(1)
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
        versionCode = versionCodeOf(tetherVersion)
        versionName = tetherVersion
    }

    signingConfigs {
        // CI signs releases with a key from its secrets when they are set; otherwise the release
        // APK is left unsigned and the debug APK is the one to install.
        val store = System.getenv("TETHER_SCREEN_KEYSTORE")
        if (!store.isNullOrEmpty() && file(store).exists()) {
            create("release") {
                storeFile = file(store)
                storePassword = System.getenv("TETHER_SCREEN_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("TETHER_SCREEN_KEY_ALIAS")
                keyPassword = System.getenv("TETHER_SCREEN_KEY_PASSWORD")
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
    dependenciesInfo {
        // F-Droid can't verify Google's signed dependency block; there are no dependencies anyway.
        includeInApk = false
        includeInBundle = false
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}
