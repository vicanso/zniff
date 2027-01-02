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

val releaseKeystorePath = ((findProperty("zniff.keystoreFile") as String?)
    ?: System.getenv("ANDROID_KEYSTORE_FILE"))?.trim()?.takeIf { it.isNotEmpty() }
val releaseKeystorePassword = ((findProperty("zniff.keystorePassword") as String?)
    ?: System.getenv("ANDROID_KEYSTORE_PASSWORD"))?.takeIf { it.isNotEmpty() }
val releaseKeyAlias = ((findProperty("zniff.keyAlias") as String?)
    ?: System.getenv("ANDROID_KEY_ALIAS"))?.trim()?.takeIf { it.isNotEmpty() }
val releaseKeyPassword = ((findProperty("zniff.keyPassword") as String?)
    ?: System.getenv("ANDROID_KEY_PASSWORD"))?.takeIf { it.isNotEmpty() }
    ?: releaseKeystorePassword
val hasReleaseSigning = releaseKeystorePath != null &&
    releaseKeystorePassword != null &&
    releaseKeyAlias != null &&
    releaseKeyPassword != null

android {
    namespace = "dev.zniff.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.zniff.app"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.10.0"
        val commercialEnabled =
            ((findProperty("zniff.commercial") as String?) ?: System.getenv("ZNIFF_COMMERCIAL"))
                ?.trim()
                ?.lowercase() in setOf("1", "true", "yes")
        buildConfigField("boolean", "COMMERCIAL_ENABLED", commercialEnabled.toString())
        (findProperty("zniff.versionName") as String?)?.trim()?.takeIf { it.isNotEmpty() }?.let {
            versionName = it
        }
        (findProperty("zniff.versionCode") as String?)?.trim()?.toIntOrNull()?.takeIf { it > 0 }?.let {
            versionCode = it
        }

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

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseKeystorePath!!)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
                enableV1Signing = true
                enableV2Signing = true
                enableV3Signing = true
            }
        }
    }

    buildTypes {
        debug {
            isMinifyEnabled = false
        }
        release {
            isMinifyEnabled = false
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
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

    // Scoped strictly to Google Play flavor (`github` keeps zero GMS dependencies).
    "playImplementation"("com.android.billingclient:billing-ktx:7.1.1")
}
