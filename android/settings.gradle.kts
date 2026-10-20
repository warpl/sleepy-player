pluginManagement {
    repositories {
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google.*")
                includeGroupByRegex("androidx.*")
            }
        }
        mavenCentral()
        gradlePluginPortal()
    }
    // Versions for every plugin in one place; a plugin is only downloaded when a module uses it.
    plugins {
        id("com.android.application") version "8.7.3"
        id("org.jetbrains.kotlin.jvm") version "2.0.21"
        id("org.jetbrains.kotlin.android") version "2.0.21"
        id("org.jetbrains.kotlin.plugin.serialization") version "2.0.21"
        id("org.jetbrains.kotlin.plugin.compose") version "2.0.21"
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "sleepy-player-android"

include(":core")
// `-PcoreOnly` skips the Android module, for machines without the Android SDK
// (the logic in :core can still be built and tested there).
if (!providers.gradleProperty("coreOnly").isPresent) {
    include(":app")
}
