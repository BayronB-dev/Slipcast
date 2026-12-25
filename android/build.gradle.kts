buildscript {
    dependencies {
        // AGP 9 ya incluye Kotlin; esto lo sube a la versión del catálogo.
        classpath(libs.kotlin.gradle)
    }
}

plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.kotlin.compose) apply false
    alias(libs.plugins.kotlin.serialization) apply false
}
