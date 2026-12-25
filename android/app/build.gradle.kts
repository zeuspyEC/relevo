import java.util.Properties

plugins { id("com.android.application") }

// Firma local: android/keystore.properties (no se sube al repositorio). Sin ella, se firma con la clave de depuración.
val ks = Properties().apply {
    val f = rootProject.file("keystore.properties")
    if (f.exists()) f.inputStream().use { load(it) }
}

android {
    namespace = "app.relevo"
    compileSdk = 34

    defaultConfig {
        applicationId = "app.relevo"
        minSdk = 26
        targetSdk = 34
        versionCode = 4
        versionName = "2.3.0"
    }

    signingConfigs {
        if (ks.isNotEmpty()) create("local") {
            storeFile = rootProject.file(ks.getProperty("storeFile"))
            storePassword = ks.getProperty("storePassword")
            keyAlias = ks.getProperty("keyAlias")
            keyPassword = ks.getProperty("keyPassword")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = if (ks.isNotEmpty()) signingConfigs.getByName("local") else signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    // Escáner de QR de Google Play services: no pide permiso de cámara a la app.
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
}
