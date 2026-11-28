import java.nio.file.Files

allprojects {
    repositories {
        google()
        mavenCentral()
    }
}

// Where the Flutter tool expects build output: <repo>/app/build.
val flutterBuildDir: Directory =
    rootProject.layout.buildDirectory
        .dir("../../build")
        .get()

// On exFAT and FAT volumes macOS stores file metadata in "._*" companion
// files, and the Android Gradle plugin fails when it meets them among its
// intermediates. A checkout on such a volume builds in the user's cache
// directory instead, and the finished APKs are copied back to where the
// Flutter tool looks for them.
val buildsOffVolume: Boolean =
    System.getProperty("os.name").startsWith("Mac") &&
        Files.getFileStore(rootDir.toPath()).type().lowercase() in setOf("exfat", "msdos")

val newBuildDir: Directory =
    if (buildsOffVolume) {
        val checkoutId = Integer.toHexString(rootDir.absolutePath.hashCode())
        val cacheDir = File(System.getProperty("user.home"), "Library/Caches/bootpilot-build-$checkoutId")
        rootProject.layout.projectDirectory.dir(cacheDir.absolutePath)
    } else {
        flutterBuildDir
    }
rootProject.layout.buildDirectory.value(newBuildDir)

subprojects {
    val newSubprojectBuildDir: Directory = newBuildDir.dir(project.name)
    project.layout.buildDirectory.value(newSubprojectBuildDir)
}
subprojects {
    project.evaluationDependsOn(":app")
}

if (buildsOffVolume) {
    project(":app").tasks.matching { it.name.startsWith("assemble") }.configureEach {
        doLast {
            copy {
                from(newBuildDir.dir("app/outputs/flutter-apk"))
                into(flutterBuildDir.dir("app/outputs/flutter-apk"))
            }
        }
    }
}

tasks.register<Delete>("clean") {
    delete(rootProject.layout.buildDirectory)
}
