// The API vectors (API-2) through the Kotlin UniFFI writes for `kouneli-ffi`,
// against the host library (ADR 0008). `just kotlin-check` builds the
// library, writes its Kotlin and the vectors' JSON, and passes their paths.

plugins {
    alias(libs.plugins.kotlin.jvm)
}

fun required(name: String): String =
    providers.gradleProperty(name).orNull
        ?: throw GradleException("pass -P$name; `just kotlin-check` does")

// Every resolved version is pinned in gradle.lockfile, and every artifact's
// checksum in ../gradle/verification-metadata.xml (ADR 0008).
dependencyLocking {
    lockAllConfigurations()
}

dependencies {
    implementation(libs.jna)
    implementation(libs.coroutines.core)
    testImplementation(libs.serialization.json)
    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.launcher)
}

// The generated bindings: `cargo xtask bindgen --out <kouneli.bindings>`.
sourceSets.main {
    kotlin.srcDir(providers.gradleProperty("kouneli.bindings").orElse("build/no-bindings"))
}

tasks.test {
    useJUnitPlatform()
    // The vectors' JSON and the native library come in as paths, which Gradle
    // doesn't fingerprint, so a change to either alone would leave this task
    // up to date and skip the tests. They take seconds: always run them.
    outputs.upToDateWhen { false }
    doFirst {
        systemProperty("jna.library.path", required("kouneli.library"))
        systemProperty("kouneli.vectors", required("kouneli.vectors"))
    }
    testLogging {
        events("passed", "skipped", "failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
