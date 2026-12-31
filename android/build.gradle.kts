buildscript {
    repositories {
        mavenCentral()
        if (System.getenv("ANDROID_HOME") != null) google()
    }
    dependencies {
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.5.0")
        if (System.getenv("ANDROID_HOME") != null) classpath("com.android.tools.build:gradle:9.5.3")
    }
}
