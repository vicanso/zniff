plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val requestedAbis = (findProperty("zniff.abis") as String?)
    ?.split(',')
    ?.map { it.trim() }
    ?.filter { it.isNotEmpty() }
    ?: listOf("arm64-v8a", "armeabi-v7a", "x86_64")

val enableSplitApks = (findProperty("zniff.splitAbi") as String?)?.toBoolean() == true

android {
    namespace = "dev.zniff.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.zniff.app"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.7.2"

        if (!enableSplitApks) {
            ndk {
                abiFilters += requestedAbis
            }
        }
    }

    flavorDimensions += "distribution"
    productFlavors {
        create("play") {
            dimension = "distribution"
            buildConfigField("boolean", "ALLOW_FULL_PACKAGE_QUERY", "false")
            buildConfigField("boolean", "ALLOW_ROOT_CA_HELPER", "false")
            buildConfigField("String", "DISTRIBUTION_CHANNEL", "\"play\"")
        }
        create("github") {
            dimension = "distribution"
            versionNameSuffix = "-github"
            buildConfigField("boolean", "ALLOW_FULL_PACKAGE_QUERY", "true")
            buildConfigField("boolean", "ALLOW_ROOT_CA_HELPER", "true")
            buildConfigField("String", "DISTRIBUTION_CHANNEL", "\"github\"")
        }
    }

    if (enableSplitApks) {
        splits {
            abi {
                isEnable = true
                reset()
                include(*requestedAbis.toTypedArray())
                isUniversalApk = true
            }
        }
    }

    buildTypes {
        debug {
            isMinifyEnabled = false
        }
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    buildFeatures {
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    packaging {
        jniLibs {
            // Rust runner builds `libnsh.so` with `zniff_mobile::MobileApp` + `zniff_mobile::register_components`.
            // Prefer app jniLibs over any runtime `libnsh.so` inside staged `nsh.aar`.
            pickFirsts += listOf("lib/**/libnsh.so")
            useLegacyPackaging = false
        }
    }
}

dependencies {
    // Staged by `scripts/build-android.sh` into `android/app/libs/nsh.aar`
    implementation(fileTree(mapOf("dir" to "libs", "include" to listOf("*.aar", "*.jar"))))

    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.activity:activity-ktx:1.9.3")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation("com.google.zxing:core:3.5.3")
}
