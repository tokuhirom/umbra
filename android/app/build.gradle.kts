plugins {
    id("com.android.application")
}

android {
    namespace = "io.github.tokuhirom.umbra"
    compileSdk = 36
    defaultConfig {
        applicationId = "io.github.tokuhirom.umbra"
        minSdk = 33
        targetSdk = 36
        versionCode = 1
        versionName = "0.1"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }
}

kotlin { compilerOptions { allWarningsAsErrors = true } }

dependencies { implementation(project(":gate")) }
