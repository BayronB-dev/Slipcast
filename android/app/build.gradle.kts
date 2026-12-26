import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

// La clave de firma vive fuera del proyecto. Sin ella se firma con la de depuración.
val firma = Properties().apply {
    val archivo = file(System.getenv("MIRROR_FIRMA") ?: "D:/dev/claves/mirror.properties")
    if (archivo.exists()) archivo.inputStream().use(::load)
}

// Una sola versión para todo el proyecto: la de Cargo.toml. Android solo admite una app nueva si su número crece.
val (mayor, menor, parche) = providers.fileContents(rootProject.layout.projectDirectory.file("../Cargo.toml")).asText.get()
    .substringAfter("[workspace.package]").substringAfter("version = \"").substringBefore('"')
    .split('.').map(String::toInt)

android {
    namespace = "dev.mirror.app"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    buildToolsVersion = "36.0.0"
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "com.getslipcast.app"
        minSdk = 30
        // Con 36 no hace falta pedir permiso para usar la red local en Android 17.
        targetSdk = 36
        versionCode = mayor * 10_000 + menor * 100 + parche
        versionName = "$mayor.$menor.$parche"
        ndk { abiFilters += "arm64-v8a" }
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    signingConfigs {
        if (!firma.isEmpty) {
            create("propia") {
                storeFile = file(firma.getProperty("archivo"))
                storePassword = firma.getProperty("clave")
                keyAlias = firma.getProperty("alias")
                keyPassword = firma.getProperty("clave")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("propia") ?: signingConfigs.getByName("debug")
        }
    }

    androidResources {
        // Los de values y values-es. Sin esto, las bibliotecas traen cien más, y un celular en francés mezclaría el suyo con el inglés.
        localeFilters += listOf("en", "es")
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        resources.excludes += "/META-INF/{AL2.0,LGPL2.1}"
    }

    lint {
        abortOnError = true
        checkReleaseBuilds = false
    }
}

/** Pone el identificador de la app en los accesos directos: así solo está escrito en [applicationId]. */
abstract class Atajos : DefaultTask() {
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE) abstract val plantilla: RegularFileProperty
    @get:Input abstract val app: Property<String>
    @get:OutputDirectory abstract val recursos: DirectoryProperty

    @TaskAction
    fun escribir() = recursos.file("xml/quick_atajos.xml").get().asFile.run {
        parentFile.mkdirs()
        writeText(plantilla.get().asFile.readText().replace("\${applicationId}", app.get()))
    }
}

androidComponents.onVariants { variante ->
    val atajos = tasks.register<Atajos>("${variante.name}Atajos") {
        plantilla = layout.projectDirectory.file("src/main/plantillas/quick_atajos.xml")
        app = variante.applicationId
    }
    variante.sources.res?.addGeneratedSourceDirectory(atajos, Atajos::recursos)
}

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.material3)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.compose)
    implementation(libs.lifecycle.service)
    implementation(libs.core.ktx)
    implementation(libs.coroutines.android)
    implementation(libs.serialization.json)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)
    implementation(libs.zxing)

    testImplementation(libs.junit)
    testImplementation(libs.coroutines.test)
    testImplementation(libs.kotlin.reflect)

    androidTestImplementation(libs.test.runner)
    androidTestImplementation(libs.test.rules)
    androidTestImplementation(libs.test.ext)
    androidTestImplementation(libs.uiautomator)
}

// Lo que algunas pruebas leen del disco: sin declararlo, Gradle no las repetiría si solo cambia eso.
tasks.withType<Test>().configureEach {
    inputs.file("../../design/escena.pruebas.json").withPathSensitivity(PathSensitivity.NONE)
    inputs.files(
        fileTree("src/main") { include("AndroidManifest.xml", "plantillas/*", "res/values*/*.xml", "res/raw*/*.json", "res/drawable/icono_fondo.xml") },
    ).withPathSensitivity(PathSensitivity.RELATIVE)
}

// Capturas de las pantallas sin celular: gradle :app:testDebugUnitTest -Pcapturas --tests '*Capturas*'
// Con -Pidioma=en, las mismas en inglés.
// Aparte, porque Robolectric descarga un Android entero y alargaría las pruebas de siempre.
if (providers.gradleProperty("capturas").isPresent) {
    android {
        sourceSets.getByName("test").kotlin.directories.add("src/capturas/java")
        testOptions.unitTests {
            isIncludeAndroidResources = true
            all {
                it.maxHeapSize = "1536m"
                it.systemProperty("roborazzi.test.record", "true")
                it.systemProperty("robolectric.pixelCopyRenderMode", "hardware")
                it.systemProperty("maven.repo.local", "${gradle.gradleUserHomeDir}/m2")
                it.systemProperty("capturas", providers.gradleProperty("capturas").get())
                it.systemProperty("idioma", providers.gradleProperty("idioma").getOrElse("es"))
            }
        }
    }
    dependencies {
        testImplementation(libs.robolectric)
        testImplementation(libs.roborazzi)
        testImplementation(libs.roborazzi.core)
        testImplementation(libs.compose.test.junit4)
        debugImplementation(libs.compose.test.manifest)
    }
}
