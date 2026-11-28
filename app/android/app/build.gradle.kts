import java.util.Properties
import org.jetbrains.kotlin.gradle.tasks.KotlinCompile

plugins {
    id("com.android.application")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

// Release signing is read from android/key.properties (storeFile,
// storePassword, keyAlias, keyPassword). Without that file, release builds
// are signed with the debug key so they can still be installed for testing.
val keyProperties =
    Properties().apply {
        val file = rootProject.file("key.properties")
        if (file.exists()) {
            file.inputStream().use { load(it) }
        }
    }

// The CPU architecture to build for. Releases are arm64-v8a only. The
// virtual USB test passes -PbootpilotAbi=x86_64 to run the same code in an
// x86_64 Android virtual machine.
val abi: String = (findProperty("bootpilotAbi") as String?) ?: "arm64-v8a"
require(abi in setOf("arm64-v8a", "x86_64")) { "Unsupported bootpilotAbi: $abi" }

android {
    namespace = "org.bootpilot.app"
    compileSdk = 36
    ndkVersion = flutter.ndkVersion

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        applicationId = "org.bootpilot.app"
        minSdk = 26
        targetSdk = 36
        versionCode = flutter.versionCode
        versionName = flutter.versionName
        ndk {
            abiFilters += abi
        }
    }

    signingConfigs {
        if (keyProperties.containsKey("storeFile")) {
            create("release") {
                storeFile = rootProject.file(keyProperties.getProperty("storeFile"))
                storePassword = keyProperties.getProperty("storePassword")
                keyAlias = keyProperties.getProperty("keyAlias")
                keyPassword = keyProperties.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        release {
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    // Compress native libraries inside the APK. Stored uncompressed (the
    // default) the Flutter engine alone is 11.6 MB and the APK exceeds the
    // 15 MB budget; compressed, Android unpacks them at install time.
    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }

    // F-Droid and reproducible builds: no Google-signed dependency metadata
    // blob inside the APK.
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

flutter {
    source = "../.."
}

// --- Rust core -------------------------------------------------------------
// The core is compiled for the chosen architecture with cargo-ndk and
// packaged as a JNI library. Requires `cargo install cargo-ndk` and the
// matching Rust target, e.g. `rustup target add aarch64-linux-android`.

val coreDir: File = rootProject.file("../../core")
val rustJniLibsDir: File = layout.buildDirectory.dir("rustJniLibs").get().asFile
val ndkDirectory = androidComponents.sdkComponents.ndkDirectory
val cargoHomeBin = File(System.getProperty("user.home"), ".cargo/bin")

val cargoBuildCore =
    tasks.register<Exec>("cargoBuildCore") {
        group = "build"
        description = "Builds the Rust core for $abi."
        workingDir = coreDir

        inputs.dir(File(coreDir, "crates")).withPropertyName("crates")
        inputs.files(File(coreDir, "Cargo.toml"), File(coreDir, "Cargo.lock"), File(coreDir, ".cargo/config.toml"))
        inputs.property("abi", abi)
        outputs.dir(rustJniLibsDir)

        // Gradle is often started without the user's shell profile, so look
        // for cargo in rustup's default location as well as on PATH.
        val cargo = File(cargoHomeBin, "cargo").takeIf { it.canExecute() }?.absolutePath ?: "cargo"
        environment("PATH", "${cargoHomeBin.absolutePath}${File.pathSeparator}${System.getenv("PATH")}")
        doFirst {
            environment("ANDROID_NDK_HOME", ndkDirectory.get().asFile.absolutePath)
        }
        commandLine(
            cargo, "ndk",
            "--target", abi,
            "--platform", "26",
            "--output-dir", rustJniLibsDir.absolutePath,
            "build", "--release", "--locked", "--package", "bootpilot_api",
        )
    }

android.sourceSets.getByName("main").jniLibs.srcDir(rustJniLibsDir)

// The source set only knows the directory, so the dependency on the task
// that fills it is declared here.
tasks.configureEach {
    if (name.startsWith("merge") && name.endsWith("JniLibFolders")) {
        dependsOn(cargoBuildCore)
    }
}

// macOS "._*" companion files (see ../build.gradle.kts) are not sources.
tasks.withType<KotlinCompile>().configureEach { exclude("**/._*") }
tasks.withType<JavaCompile>().configureEach { exclude("**/._*") }
