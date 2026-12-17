import java.util.Properties
import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

val silberlingNdkVersion = "28.2.13676358"
val silberlingMinSdk = 26
val rustAbis = listOf("arm64-v8a", "x86_64")

/** Builds `rust/` with cargo-ndk into a jniLibs-shaped directory that AGP packages as-is. */
abstract class CargoNdkTask : DefaultTask() {
    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val rustSources: ConfigurableFileCollection

    @get:Internal
    abstract val rustDir: DirectoryProperty

    @get:Input
    abstract val abis: ListProperty<String>

    @get:Input
    abstract val minApi: Property<Int>

    @get:Input
    abstract val ndkDir: Property<String>

    @get:Input
    abstract val cargoExecutable: Property<String>

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @get:Inject
    abstract val execOperations: ExecOperations

    @TaskAction
    fun build() {
        val out = outputDir.get().asFile
        out.deleteRecursively()
        out.mkdirs()
        val cargo = cargoExecutable.get()
        execOperations.exec {
            workingDir = rustDir.get().asFile
            environment("ANDROID_NDK_HOME", ndkDir.get())
            environment("PATH", File(cargo).parent + File.pathSeparator + System.getenv("PATH"))
            commandLine(
                listOf(cargo, "ndk") +
                    abis.get().flatMap { listOf("-t", it) } +
                    listOf("-P", minApi.get().toString(), "-o", out.absolutePath, "build", "--release")
            )
        }
    }
}

// Release-Signing wird NICHT im Repo abgelegt. Die Werte kommen wahlweise aus
// Umgebungsvariablen oder aus einer lokalen, nicht versionierten keystore.properties-Datei
// neben diesem build.gradle.kts. Fehlen sie, bricht jeder Release-Build ab (checkReleaseSigning):
// ein still mit dem Debug-Key signiertes Release wäre entweder nicht als Update installierbar
// oder machte den Debug-Key zur echten App-Identität. Debug-Builds brauchen keine Secrets.
val keystorePropertiesFile = rootProject.file("app/keystore.properties")
val keystoreProperties = Properties().apply {
    if (keystorePropertiesFile.exists()) {
        keystorePropertiesFile.inputStream().use { load(it) }
    }
}

fun releaseSigningValue(key: String): String? =
    System.getenv(key)?.takeIf { it.isNotBlank() }
        ?: keystoreProperties.getProperty(key)?.takeIf { it.isNotBlank() }

val releaseStorePath = releaseSigningValue("SILBERLING_KEYSTORE_PATH")
val releaseStorePassword = releaseSigningValue("SILBERLING_KEYSTORE_PASSWORD")
val releaseKeyAlias = releaseSigningValue("SILBERLING_KEY_ALIAS")
val releaseKeyPassword = releaseSigningValue("SILBERLING_KEY_PASSWORD")
val hasReleaseSigningSecrets = listOf(
    releaseStorePath,
    releaseStorePassword,
    releaseKeyAlias,
    releaseKeyPassword
).all { !it.isNullOrBlank() }

android {
    namespace = "de.ble1st.silberling"
    ndkVersion = silberlingNdkVersion
    compileSdk {
        version = release(37)
    }

    defaultConfig {
        applicationId = "de.ble1st.silberling"
        minSdk = silberlingMinSdk
        targetSdk = 37
        versionCode = 1
        versionName = "0.1"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        ndk {
            abiFilters += rustAbis
        }
    }

    if (hasReleaseSigningSecrets) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseStorePath!!)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
                enableV3Signing = true
            }
        }
    }

    buildTypes {
        release {
            optimization {
                enable = true
            }
            if (hasReleaseSigningSecrets) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }
    buildFeatures {
        compose = true
        // BuildConfig.DEBUG blendet die Absturz-Tests im Logs-Tab zur Compile-Zeit aus Release-Builds aus.
        buildConfig = true
    }
    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
        jniLibs {
            // Unstripped so Rust panic backtraces on the device resolve to file:line.
            keepDebugSymbols += "**/libsilberling_core.so"
        }
    }
}

/** Lässt jeden Release-Build scheitern, solange die Signing-Secrets fehlen (siehe oben). */
val checkReleaseSigning = tasks.register("checkReleaseSigning") {
    val secretsPresent = hasReleaseSigningSecrets
    doLast {
        if (!secretsPresent) {
            throw GradleException(
                "Release-Signing fehlt: SILBERLING_KEYSTORE_PATH/_PASSWORD, SILBERLING_KEY_ALIAS/_PASSWORD " +
                    "als Umgebungsvariablen oder in app/keystore.properties setzen. " +
                    "Kein Rückfall auf die Debug-Signatur."
            )
        }
    }
}
tasks.matching { it.name == "preReleaseBuild" }.configureEach { dependsOn(checkReleaseSigning) }

androidComponents {
    onVariants { variant ->
        val taskName = "cargoNdk" + variant.name.replaceFirstChar { it.uppercase() }
        val cargoTask = tasks.register<CargoNdkTask>(taskName) {
            group = "rust"
            description = "Baut rust/ mit cargo-ndk für ${rustAbis.joinToString()}"
            val rust = rootProject.layout.projectDirectory.dir("rust")
            rustDir.set(rust)
            rustSources.from(rust.asFileTree.matching { exclude("target/**") })
            abis.set(rustAbis)
            minApi.set(silberlingMinSdk)
            ndkDir.set(sdkComponents.sdkDirectory.map { it.dir("ndk/$silberlingNdkVersion").asFile.absolutePath })
            val homeCargo = File(System.getProperty("user.home"), ".cargo/bin/cargo")
            cargoExecutable.set(if (homeCargo.exists()) homeCargo.absolutePath else "cargo")
        }
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargoTask, CargoNdkTask::outputDir)
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.material)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.ui)
    implementation(libs.androidx.ui.graphics)
    implementation(libs.androidx.ui.tooling.preview)
    implementation(libs.androidx.material3)
    implementation(libs.androidx.material.icons.extended)
    implementation(libs.androidx.navigation.compose)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.libvlc.all)

    debugImplementation(libs.androidx.ui.tooling)

    testImplementation(libs.junit)
    androidTestImplementation(platform(libs.androidx.compose.bom))
    androidTestImplementation(libs.androidx.junit)
    androidTestImplementation(libs.androidx.espresso.core)
}

// Lizenzen: LICENSE und THIRD-PARTY-NOTICES.md aus dem Repo-Wurzelverzeichnis als
// App-Assets bereitstellen (eine einzige Quelle im Repo); der Lizenzbildschirm
// unter Einstellungen zeigt sie an.
val lizenzVerzeichnis = layout.buildDirectory.dir("generated/lizenzen")
val kopiereLizenzen = tasks.register<Copy>("kopiereLizenzen") {
    from(rootProject.rootDir) {
        include("LICENSE", "THIRD-PARTY-NOTICES.md")
    }
    into(lizenzVerzeichnis)
}

android {
    sourceSets.getByName("main") {
        assets.srcDir(lizenzVerzeichnis.get())
    }
}

tasks.named("preBuild") {
    dependsOn(kopiereLizenzen)
}
