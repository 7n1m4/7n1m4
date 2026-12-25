// SPDX-License-Identifier: MIT

import groovy.json.JsonSlurper
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val workspace = rootDir.resolve("../../..").canonicalFile
val nativeManifest = rootDir.resolve("native/Cargo.toml")
val previewRoot = rootDir.resolve("../../../target/android-preview")
val supportedAbis = setOf("arm64-v8a", "armeabi-v7a", "x86_64")
val abis = providers.gradleProperty("animaAbis")
    .orElse("arm64-v8a,armeabi-v7a,x86_64")
    .get().split(',').map(String::trim).distinct()
require(abis.isNotEmpty() && abis.all { it in supportedAbis }) {
    "animaAbis must select arm64-v8a, armeabi-v7a and/or x86_64."
}
val rustFeatures = providers.gradleProperty("animaRustFeatures").orElse("")
    .get().split(',').map(String::trim).filter(String::isNotEmpty).distinct()
require(rustFeatures.all { it in setOf("whisper-local", "kokoro", "local-llm") }) {
    "Unsupported Android native engine feature."
}
require("local-llm" !in rustFeatures || "whisper-local" !in rustFeatures) {
    "local-llm and whisper-local must be built as separate variants."
}
val extraNativeLibraries = providers.gradleProperty("animaNativeLibs").orNull
    ?.let { rootProject.file(it) }
val previewVersion = providers.gradleProperty("animaVersionName").orElse("0.1.0").get()
val previewCode = providers.gradleProperty("animaVersionCode").orElse("2").get().toInt()
require(previewCode > 1) { "The preview versionCode must exceed the retained 0.1.0+1 build. Create no downgrade package." }

// Resolve the Android host and its notices together from the same locked, offline checkout.
val metadataText = providers.exec {
    workingDir(workspace)
    commandLine("python3", "scripts/anima_notices.py", "sources")
}.standardOutput.asText.get()
val metadata = JsonSlurper().parseText(metadataText) as Map<*, *>
val runeHostSources = file(metadata["rune"] as String).resolve("crates/rune/android/src/main/java")
val noticeAssets = previewRoot.resolve("assets")
val stageNotices = tasks.register<Sync>("stageNativeNotices") {
    into(noticeAssets)
    for ((name, source) in metadata["notices"] as Map<*, *>) {
        val path = name as String
        from(source as String) {
            into("notices/" + path.substringBeforeLast('/', ""))
            rename { path.substringAfterLast('/') }
        }
    }
}

android {
    namespace = "org.moeru.airi.anima_control"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.moeru.airi.anima_control"
        minSdk = 26
        targetSdk = 36
        versionCode = previewCode
        versionName = previewVersion
        ndk {
            abiFilters.addAll(abis)
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        buildConfig = false
    }

    buildTypes {
        getByName("debug") {
            applicationIdSuffix = ".preview"
            versionNameSuffix = "-preview"
            signingConfig = null
        }
        getByName("release") {
            applicationIdSuffix = ".preview"
            versionNameSuffix = "-preview"
            signingConfig = null
            isMinifyEnabled = false
            isShrinkResources = false
        }
    }

    sourceSets {
        getByName("main") {
            java.srcDir(runeHostSources)
            assets.srcDir(noticeAssets)
            extraNativeLibraries?.let { jniLibs.srcDir(it) }
        }
        getByName("debug").jniLibs.srcDir(previewRoot.resolve("jni/debug"))
        getByName("release").jniLibs.srcDir(previewRoot.resolve("jni/release"))
    }

    packaging {
        jniLibs.useLegacyPackaging = false
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

// cargo-ndk stages target-native libc++_shared alongside the app. Other runtime
// libraries (notably target-built ONNX Runtime) are supplied as <ABI>/lib*.so.
for (variant in listOf("debug", "release")) {
    val output = previewRoot.resolve("jni/$variant")
    val rustBuild = tasks.register<Exec>("buildRust${variant.replaceFirstChar(Char::uppercaseChar)}") {
        workingDir(workspace)
        environment("CARGO_TARGET_DIR", previewRoot.resolve("cargo").absolutePath)
        environment("CARGO_INCREMENTAL", "0")
        environment("AWS_LC_SYS_USE_SYSTEM", "0")
        // Do not carry a desktop linker's flags into the Android cross-link.
        environment(
            "CARGO_ENCODED_RUSTFLAGS",
            "-C\u001fdebuginfo=0\u001f-C\u001flink-arg=-Wl,-z,max-page-size=16384",
        )
        environment("VERSION", "$previewVersion-preview")
        for (key in listOf("BRANCH", "COMMIT", "BUILT_ON")) {
            environment(key, providers.environmentVariable(key).orElse("unstamped").get())
        }
        val cargo = mutableListOf(
            "cargo", "ndk", "--platform", "26", "--link-libcxx-shared",
            "--output-dir", output.absolutePath,
        )
        abis.forEach { cargo.addAll(listOf("--target", it)) }
        cargo.addAll(listOf(
            "build", "--manifest-path", nativeManifest.absolutePath,
            "--locked", "--offline", "--no-default-features",
        ))
        if (variant == "release") cargo.add("--release")
        if (rustFeatures.isNotEmpty()) cargo.addAll(listOf("--features", rustFeatures.joinToString(",")))
        commandLine(cargo)
        outputs.dir(output)
        // Cargo owns dependency freshness, including native and embedded asset inputs.
        outputs.upToDateWhen { false }
        doFirst {
            if ("kokoro" in rustFeatures) {
                require(extraNativeLibraries != null && abis.all {
                    extraNativeLibraries.resolve("$it/libonnxruntime.so").isFile
                }) {
                    "kokoro requires -PanimaNativeLibs=<ABI-root> with target-built libonnxruntime.so for each selected ABI."
                }
            }
            delete(output)
        }
    }
    tasks.configureEach {
        if (name == "pre${variant.replaceFirstChar(Char::uppercaseChar)}Build") {
            dependsOn(rustBuild, stageNotices)
        }
    }
}
