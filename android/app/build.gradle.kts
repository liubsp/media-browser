import java.util.Properties

plugins {
    id("com.android.application")
}

// The file with the signing key's place and passwords (storeFile, storePassword, keyAlias, keyPassword), named by
// `-PmediaBrowserSigning=<file>` or the environment variable ORG_GRADLE_PROJECT_mediaBrowserSigning.
val signingFile = providers.gradleProperty("mediaBrowserSigning").orNull?.let { rootProject.file(it) }

// One version for the programs and the app. Android refuses an update whose code is smaller.
val appVersion = providers.fileContents(rootProject.layout.projectDirectory.file("../Cargo.toml")).asText.get()
    .let { Regex("""(?m)^version = "(\d+)\.(\d+)\.(\d+)"$""").find(it) ?: error("no version in Cargo.toml") }
    .groupValues.drop(1).map { it.toInt() }

android {
    namespace = "io.github.mediabrowser"
    compileSdk = 36
    buildToolsVersion = "36.1.0"

    defaultConfig {
        applicationId = "io.github.mediabrowser"
        minSdk = 26
        targetSdk = 36
        versionCode = appVersion.let { (major, minor, patch) -> major * 1_000_000 + minor * 1_000 + patch }
        versionName = appVersion.joinToString(".")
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
    implementation("androidx.webkit:webkit:1.15.0")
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
