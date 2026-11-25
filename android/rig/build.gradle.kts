// A debug-only app that runs Kouneli nodes for the interop suite (ADR 0010):
// the host drives it through adb, over a control channel on the device's
// 127.0.0.1. Never published; `just interop-android` builds and installs it.

plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "kouneli.rig"
    compileSdk = 36
    defaultConfig {
        applicationId = "kouneli.rig"
        minSdk = 24
        targetSdk = 36
        versionCode = 1
        versionName = "rig"
    }
    lint {
        // Versions change only through the approved catalog (ADR 0008).
        disable += "GradleDependency"
        // The SDK is the approved one, 36, not the newest (ADR 0008).
        disable += "OldTargetApi"
        // A test tool nobody launches by hand needs no icon.
        disable += "MissingApplicationIcon"
    }
}

dependencyLocking {
    lockAllConfigurations()
}

dependencies {
    implementation(project(":kouneli"))
    implementation(libs.coroutines.core)
}
