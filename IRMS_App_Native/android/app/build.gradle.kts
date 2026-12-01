plugins {
    id("com.android.application")
}

// Java sources and the icon that build-apk.ps1 assembles from the Rust dependencies and ui/assets.
val generated = layout.projectDirectory.dir("build/irms-generated")
val irmsRelease = providers.gradleProperty("irmsRelease").getOrElse("false") == "true"
val irmsVersion = providers.gradleProperty("irmsVersion").getOrElse("0.0.0")
val irmsVersionCode = providers.gradleProperty("irmsVersionCode").getOrElse("1").toInt()

android {
    namespace = "com.irms.app.nativeapp"
    compileSdk = 36
    defaultConfig {
        // Debug builds keep the development id (installable next to the release app). Release builds
        // (build-apk.ps1 -Release, which sets -PirmsRelease=true) use the published id.
        applicationId = if (irmsRelease) "com.irms.app.native" else "com.irms.app.native.dev"
        minSdk = 26
        targetSdk = 35
        versionCode = if (irmsRelease) irmsVersionCode else 1
        versionName = irmsVersion + if (irmsRelease) "" else "-dev"
        manifestPlaceholders["appLabel"] = if (irmsRelease) "IRMS" else "IRMS Dev"
    }
    signingConfigs {
        if (irmsRelease) {
            // Only the names of the environment variables live here; the values never reach disk.
            create("release") {
                storeFile = file(System.getenv("IRMS_ANDROID_KEYSTORE") ?: "missing.jks")
                storePassword = System.getenv("IRMS_ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("IRMS_ANDROID_KEY_ALIAS") ?: "irms"
                keyPassword = System.getenv("IRMS_ANDROID_KEYSTORE_PASSWORD")
                enableV2Signing = true
                enableV3Signing = true
            }
        }
    }
    buildTypes {
        getByName("release") {
            // Off: the JNI layer finds the btleplug and jni-utils classes by name.
            isMinifyEnabled = false
            if (irmsRelease) signingConfig = signingConfigs.getByName("release")
        }
    }
    sourceSets {
        getByName("main") {
            java.srcDir(generated.dir("java"))
            res.srcDir(generated.dir("res"))
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}

// A release build without its signing inputs must stop, not fall back to the debug key.
gradle.taskGraph.whenReady {
    if (irmsRelease && allTasks.any { it.name.contains("Release") }) {
        val keystore = System.getenv("IRMS_ANDROID_KEYSTORE")
        if (keystore.isNullOrBlank() || !file(keystore).isFile || System.getenv("IRMS_ANDROID_KEYSTORE_PASSWORD").isNullOrEmpty()) {
            throw GradleException("Release signing needs IRMS_ANDROID_KEYSTORE (existing .jks) and IRMS_ANDROID_KEYSTORE_PASSWORD.")
        }
    }
}
