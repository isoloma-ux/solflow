plugins {
    id("com.android.application")
}

val gigaAmV4 = providers.gradleProperty("solflowGigaAmV4").orNull == "true"
val gigaAmV4Pilot = providers.gradleProperty("solflowGigaAmV4Pilot").orNull == "true"
require(!gigaAmV4Pilot || gigaAmV4) { "The GigaAM v4 pilot requires -PsolflowGigaAmV4=true" }
val gigaAmV4Sherpa = if (gigaAmV4) {
    val stage = file(providers.gradleProperty("solflowGigaAmV4Sherpa").orNull
        ?: error("Set -PsolflowGigaAmV4Sherpa to the staged Android build of sherpa-onnx PR #4329"))
    val libs = stage.resolve("arm64-v8a")
    require(listOf("libsherpa-onnx-c-api.so", "libsherpa-onnx-jni.so", "libonnxruntime.so")
        .all { libs.resolve(it).isFile }) { "The staged Android Sherpa build is incomplete: $libs" }
    require(stage.resolve("include/sherpa-onnx/c-api/c-api.h").isFile) {
        "Expected the C API header matching the staged Sherpa libraries"
    }
    require(libs.resolve("libsherpa-onnx-c-api.so").readBytes().toString(Charsets.ISO_8859_1)
        .contains("GigaAM-v4 online supports the CPU provider and greedy_search")) {
        "The staged Sherpa C API must contain the GigaAM v4 streaming recognizer from PR #4329"
    }
    require(rootProject.file("../models/gigaam-v4-streaming.json").isFile) {
        "The GigaAM v4 streaming model manifest is missing"
    }
    stage
} else null

val nemotronStage = providers.gradleProperty("solflowNemotronAndroid")
    .orElse(providers.environmentVariable("SOLFLOW_NEMOTRON_ANDROID")).orNull?.let { path ->
        file(path).also { stage ->
            require(stage.resolve("jniLibs/arm64-v8a/libsolflow_nemotron.so").isFile &&
                    stage.resolve("assets/nemotron/Nemotron-3-Diarization.q8_0.gguf").length() == 107012128L) {
                "Incomplete Android Nemotron stage: $stage"
            }
        }
    }

val gigaAmV4Assets = layout.buildDirectory.dir("generated/solflow-gigaam-v4-assets")
if (gigaAmV4) {
    val copyManifest = tasks.register<Sync>("prepareGigaAmV4Assets") {
        from(rootProject.file("../models/gigaam-v4-streaming.json"))
        into(gigaAmV4Assets)
    }
    tasks.configureEach {
        if (name == "preBuild") dependsOn(copyManifest)
    }
}

android {
    namespace = "com.handy.voice"
    sourceSets.getByName("main").assets.srcDir("../../desktop/ui/map")
    sourceSets.getByName("main").assets.srcDir("../../desktop/ui/guide")
    if (gigaAmV4Sherpa != null) {
        sourceSets.getByName("main").assets.srcDir(gigaAmV4Assets.get().asFile)
        sourceSets.getByName("main").jniLibs.setSrcDirs(listOf(gigaAmV4Sherpa))
    }
    if (nemotronStage != null) {
        sourceSets.getByName("main").assets.srcDir(nemotronStage.resolve("assets"))
        sourceSets.getByName("main").jniLibs.srcDir(nemotronStage.resolve("jniLibs"))
    }
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = if (gigaAmV4Pilot) "com.handy.voice.gigaamtest" else "com.handy.voice"
        manifestPlaceholders["solFlowAppLabel"] = if (gigaAmV4Pilot) "Sol Flow Test" else "@string/app_name"
        minSdk = 26
        targetSdk = 36
        // Версия общая для всех систем: релиз один на троих, и проверка
        // обновлений сравнивает номер с тегом. Раньше телефон жил своей
        // нумерацией (2.2) и потому считал 0.2.x старее себя.
        versionCode = 52
        versionName = "1.3.0"
        buildConfigField("boolean", "GIGAAM_V4_STREAMING", gigaAmV4.toString())
        buildConfigField("boolean", "NEMOTRON_DIARIZATION", (nemotronStage != null).toString())
        buildConfigField("boolean", "GIGAAM_V4_PILOT", gigaAmV4Pilot.toString())

        ndk {
            // Только arm64: 32-битных телефонов, которым нужна была бы armeabi-v7a,
            // на практике уже не осталось, а каждая лишняя ABI удваивает размер APK.
            abiFilters += "arm64-v8a"
        }

        externalNativeBuild {
            cmake {
                arguments += listOf(
                    "-DANDROID_STL=c++_shared",
                    "-DGGML_CPU_ARM_ARCH=armv8.2-a+dotprod+fp16",
                )
                arguments += "-DSOLFLOW_GIGAAM_V4=${if (gigaAmV4) "ON" else "OFF"}"
                if (gigaAmV4Sherpa != null) {
                    arguments += "-DSOLFLOW_GIGAAM_V4_SHERPA=${gigaAmV4Sherpa.absolutePath}"
                }
            }
        }

        // Ключи Яндекс OAuth — из одного файла на все три платформы в корне
        // репозитория (десктоп читает его же). Пустые — синхронизация в
        // настройках объясняет, что ключи не заданы.
        val yandex = groovy.json.JsonSlurper()
            .parse(rootProject.file("../yandex-oauth.json")) as Map<*, *>
        buildConfigField("String", "YANDEX_CLIENT_ID", "\"${yandex["client_id"] ?: ""}\"")
        buildConfigField("String", "YANDEX_CLIENT_SECRET", "\"${yandex["client_secret"] ?: ""}\"")

        // Ключи Google — в репозиторий не попадают (защита GitHub), CI пишет
        // файл из секрета; без файла — пустые ключи и «не настроено».
        val googleFile = rootProject.file("../google-oauth.json")
        val google = if (googleFile.exists()) groovy.json.JsonSlurper().parse(googleFile) as Map<*, *> else emptyMap<String, String>()
        buildConfigField("String", "GOOGLE_CLIENT_ID", "\"${google["client_id"] ?: ""}\"")
        buildConfigField("String", "GOOGLE_CLIENT_SECRET", "\"${google["client_secret"] ?: ""}\"")
    }

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
            version = "3.31.6"
        }
    }

    // Ключ подписи берётся из переменных окружения — так его не нужно
    // держать в репозитории. Без них собирается отладочная подпись, и
    // сборка на чужой машине не ломается.
    val keystorePath = System.getenv("ANDROID_KEYSTORE_FILE")
    if (!gigaAmV4Pilot && keystorePath != null && file(keystorePath).exists()) {
        signingConfigs.create("release") {
            storeFile = file(keystorePath)
            storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
            keyAlias = System.getenv("ANDROID_KEY_ALIAS") ?: "solflow"
            keyPassword = System.getenv("ANDROID_KEY_PASSWORD")
                ?: System.getenv("ANDROID_KEYSTORE_PASSWORD")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Свой ключ, если он есть: только подписанные им сборки ставятся
            // поверх друг друга. Отладочный годится для проверок на своём
            // телефоне, но живёт год — на нём нельзя строить обновления.
            signingConfig = signingConfigs.findByName("release")
                ?: signingConfigs.getByName("debug")
        }
        debug {
            // Нативный код в debug компилируется с -O0, и ggml от этого
            // замедляется примерно в 25 раз (0.4x realtime против 11x).
            // Для отладки Kotlin этого достаточно, но замерять скорость
            // можно только на release-сборке.
            isJniDebuggable = true
        }
    }

    buildFeatures {
        viewBinding = true
        // Версия и код сборки уходят в отчёт о проблеме на экране «О проекте».
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

}

kotlin {
    compilerOptions {
        // JNI sherpa-onnx ищет у колбэка прогресса специализированный
        // invoke(IIJ)Integer — такой метод даёт только старый классовый
        // кодоген лямбд. Новый invokedynamic после desugaring оставляет
        // лишь generic-вариант, и диаризация падала с NoSuchMethodError.
        freeCompilerArgs.add("-Xlambdas=class")
    }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.constraintlayout:constraintlayout:2.2.0")
    implementation("androidx.recyclerview:recyclerview:1.3.2")
    // Потянуть список встреч вниз — синхронизация с Диском.
    implementation("androidx.swiperefreshlayout:swiperefreshlayout:1.1.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    // Синхронизация фоном: с задержкой после правок и раз в час.
    implementation("androidx.work:work-runtime-ktx:2.10.0")
}
