plugins {
    id("com.android.application")
}

android {
    namespace = "ie.fairspoken.android"
    compileSdk = 36

    defaultConfig {
        applicationId = "ie.fairspoken.android"
        // Android 13 is the first version that lets an accessibility service
        // type into the focused box without reading the screen.
        minSdk = 33
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    testOptions {
        unitTests.all {
            // RealHostTest runs only when these name a server.
            it.environment("BARK_HOST_URL", System.getenv("BARK_HOST_URL") ?: "")
            it.environment("BARK_HOST_PASSWORD", System.getenv("BARK_HOST_PASSWORD") ?: "")
            it.environment("BARK_HOST_WAV", System.getenv("BARK_HOST_WAV") ?: "")
        }
    }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    // Android's own org.json is only a stub in unit tests.
    testImplementation("org.json:json:20250517")
}
