import java.util.Properties

plugins {
    id("com.android.application")
}

// The file with the signing key's place and passwords (storeFile, storePassword, keyAlias, keyPassword), named by
// `-PmediaBrowserSigning=<file>` or the environment variable ORG_GRADLE_PROJECT_mediaBrowserSigning.
val signingFile = providers.gradleProperty("mediaBrowserSigning").orNull?.let { rootProject.file(it) }

android {
    namespace = "io.github.mediabrowser"
    compileSdk = 36
    buildToolsVersion = "36.1.0"

    defaultConfig {
        applicationId = "io.github.mediabrowser"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }

    val releaseKey = signingFile?.let { file ->
        val values = Properties().apply { file.inputStream().use { load(it) } }
        signingConfigs.create("release") {
            storeFile = file.resolveSibling(values.getProperty("storeFile"))
            storePassword = values.getProperty("storePassword")
            keyAlias = values.getProperty("keyAlias")
            keyPassword = values.getProperty("keyPassword")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            signingConfig = releaseKey ?: signingConfigs.getByName("debug")
        }
    }

    testOptions {
        unitTests.isIncludeAndroidResources = true
    }

    lint {
        warningsAsErrors = true
        // The screens cover each other on purpose.
        disable += "Overdraw"
        // Newer versions are taken deliberately, not whenever one appears.
        disable += setOf("AndroidGradlePluginVersion", "GradleDependency", "NewerVersionAvailable", "OldTargetApi")
    }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.18.1")
}

if (signingFile == null) {
    val unsigned = "No signing key given (-PmediaBrowserSigning=<file>): the release APK gets this machine's debug " +
        "signature and won't install over one signed with the real key."
    tasks.matching { it.name == "packageRelease" }.configureEach {
        doLast { logger.warn("warning: $unsigned") }
    }
}
