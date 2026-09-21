plugins {
    alias(libs.plugins.connectias.android.library)
    alias(libs.plugins.connectias.android.compose)
}

android {
    namespace = "de.ble1st.connectias.dvd"
    ndkVersion = "28.2.13676358"

    defaultConfig {
        ndk {
            abiFilters += "arm64-v8a"
        }
    }

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
            version = "3.22.1"
        }
    }
}

dependencies {
    implementation(libs.androidx.activity.compose) // BackHandler: leaving fullscreen with the system back gesture
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.lifecycle.runtime.compose) // lifecycle-aware pausing while the app is backgrounded
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.compose.material.icons.extended)
    implementation(libs.timber)
    implementation(libs.libvlc.all)

    testImplementation(libs.junit)
}
