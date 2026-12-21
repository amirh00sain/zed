plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val rustOut = layout.buildDirectory.dir("rustJniLibs")

android {
    namespace = "app.zed.proxy"
    compileSdk = 34

    defaultConfig {
        applicationId = "app.zed.proxy"
        minSdk = 24
        targetSdk = 34
        versionCode = System.getenv("ZED_VERSION_CODE")?.toIntOrNull() ?: 1
        versionName = System.getenv("ZED_VERSION") ?: "0.1.0"
        ndk { abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64") }
    }

    signingConfigs {
        create("release") {
            val ks = System.getenv("ZED_KEYSTORE")
            if (ks != null) {
                storeFile = file(ks)
                storePassword = System.getenv("ZED_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("ZED_KEY_ALIAS")
                keyPassword = System.getenv("ZED_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Without a release keystore the APK is signed with the debug key so it can still be installed.
            signingConfig = if (System.getenv("ZED_KEYSTORE") != null) signingConfigs.getByName("release")
                            else signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }

    sourceSets["main"].jniLibs.srcDir(rustOut)
}

// Builds ../../android/rust (the zed core + tun2proxy) for every ABI with cargo-ndk.
// Needs: rustup targets aarch64-linux-android armv7-linux-androideabi x86_64-linux-android,
//        `cargo install cargo-ndk`, and ANDROID_NDK_HOME pointing at an NDK (r26 or newer).
val cargoNdk = tasks.register<Exec>("cargoNdk") {
    workingDir = rootProject.projectDir.parentFile
    environment("RUSTFLAGS", "-C link-arg=-Wl,-z,max-page-size=16384")
    commandLine(
        "cargo", "ndk",
        "-t", "arm64-v8a", "-t", "armeabi-v7a", "-t", "x86_64",
        "-o", rustOut.get().asFile.absolutePath,
        "build", "--release", "-p", "zed-android", "--locked",
    )
}
tasks.named("preBuild") { dependsOn(cargoNdk) }
