rootProject.name = "umbra-android"

// Android SDK がない環境でも、受信処理のテストは動くようにする
val hasSdk = System.getenv("ANDROID_HOME") != null

dependencyResolutionManagement {
    repositories {
        mavenCentral()
        if (hasSdk) google()
    }
}

include("gate")
if (hasSdk) include("app")
