plugins {
    kotlin("jvm") version "2.5.0"
}

kotlin {
    jvmToolchain(21)
    compilerOptions { allWarningsAsErrors = true }
}

dependencies {
    testImplementation(kotlin("test"))
}

tasks.test {
    useJUnitPlatform()
    val testdata = rootDir.resolve("../testdata/sync")
    inputs.dir(testdata)
    systemProperty("umbra.testdata", testdata.path)
    // Rust のテストが書き出したやりとり。README.md の「開発」を参照
    System.getenv("UMBRA_TRACES")?.let { inputs.file(it) }
    testLogging { exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL }
}
