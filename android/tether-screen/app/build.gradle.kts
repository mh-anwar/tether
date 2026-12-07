// Tether Screen: shares the phone's screen with Tether on a computer and taps and types for it.
// No libraries beyond the Kotlin standard library, so it builds from source for F-Droid as is.
plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "app.tether.screen"
    compileSdk = 35

    defaultConfig {
        applicationId = "app.tether.screen"
        minSdk = 29
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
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
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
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
