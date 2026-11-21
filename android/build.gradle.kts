// Puts every plugin on one classpath, so the Android plugin's built-in
// Kotlin and the JVM module's use the same Kotlin (ADR 0008).
plugins {
    alias(libs.plugins.kotlin.jvm) apply false
    alias(libs.plugins.android.library) apply false
    alias(libs.plugins.android.application) apply false
}
