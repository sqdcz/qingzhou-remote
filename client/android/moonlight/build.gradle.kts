plugins {
    id("com.android.library")
}

android {
    namespace = "com.limelight"
    compileSdk = 34
    ndkVersion = "28.2.13676358"

    defaultConfig {
        minSdk = 26
        ndk { abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64") }
        externalNativeBuild {
            ndkBuild { arguments += "PRODUCT_FLAVOR=nonRoot" }
        }
        buildConfigField("boolean", "ROOT_BUILD", "false")
        resValue("string", "app_label", "Moonlight")
        resValue("string", "app_label_root", "Moonlight (Root)")
    }
    buildFeatures {
        buildConfig = true
        resValues = true
    }
    externalNativeBuild {
        ndkBuild { path = file("src/main/jni/Android.mk") }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("org.bouncycastle:bcprov-jdk15on:1.70")
    implementation("org.bouncycastle:bcpkix-jdk15on:1.70")
    implementation("org.jcodec:jcodec:0.2.3")
    implementation("com.squareup.okhttp3:okhttp:3.12.13")
    implementation("com.squareup.okio:okio:1.17.5")
    implementation("org.jmdns:jmdns:3.5.7")
    implementation("com.github.cgutman:ShieldControllerExtensions:1.0.1")
}
