// Kouneli's Kotlin side (ADR 0008). Dependencies come only from Google's Maven
// and Maven Central, only as gradle/libs.versions.toml approves them, and
// only if gradle/verification-metadata.xml holds their checksums. This file,
// the catalog, the checksums and the wrapper are protected paths.

pluginManagement {
    repositories {
        google()
        mavenCentral()
    }
}

dependencyResolutionManagement {
    repositoriesMode = RepositoriesMode.FAIL_ON_PROJECT_REPOS
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "kouneli-android"

// The API vectors (API-2) through the generated Kotlin, on the host JVM.
include(":vectors")

// The Android library: the bindings, the Bluetooth LE transport (ADR 0007)
// and the data directory helper (ADR 0009).
include(":kouneli")

// A debug-only app the interop suite drives through adb (ADR 0010). Never
// published.
include(":rig")
