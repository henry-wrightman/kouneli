// Kouneli for Android apps (ADR 0006, 0007, 0009): the Kotlin UniFFI writes for
// `kouneli-ffi`, the Bluetooth LE transport, and a start helper that keeps the
// node's keys in the app's no-backup directory. `just android-library`
// passes where the generated Kotlin and the native libraries are.

plugins {
    alias(libs.plugins.android.library)
}

android {
    namespace = "kouneli.android"
    compileSdk = 36
    defaultConfig {
        // As `just android` builds the native libraries for.
        minSdk = 24
    }
    sourceSets.getByName("main") {
        // The generated bindings, and target/android/jniLibs if built.
        kotlin.directories += providers.gradleProperty("kouneli.bindings").orElse("build/no-bindings").get()
        jniLibs.directories += providers.gradleProperty("kouneli.jniLibs").orElse("build/no-jniLibs").get()
    }
    testOptions {
        unitTests.all { it.useJUnitPlatform() }
    }
    lint {
        // Versions change only through the approved catalog (ADR 0008).
        disable += "GradleDependency"
    }
}

// Every resolved version is pinned in gradle.lockfile, and every artifact's
// checksum in ../gradle/verification-metadata.xml (ADR 0008).
dependencyLocking {
    lockAllConfigurations()
}

dependencies {
    implementation(libs.jna) {
        artifact { type = "aar" }
    }
    implementation(libs.coroutines.core)
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.launcher)
}
