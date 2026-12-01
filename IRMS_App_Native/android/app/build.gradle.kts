plugins {
    id("com.android.application")
}

// Java sources and the icon that build-apk.ps1 assembles from the Rust dependencies and ui/assets.
val generated = layout.projectDirectory.dir("build/irms-generated")

android {
    namespace = "com.irms.app.nativeapp"
    compileSdk = 36
    defaultConfig {
        // Development id. The id of a published app is the owner's decision.
        applicationId = "com.irms.app.native.dev"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = providers.gradleProperty("irmsVersion").getOrElse("0.0.0") + "-dev"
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
    // Only a debug-signed build exists; there is no release signing configuration.
}
