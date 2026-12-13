pluginManagement {
    repositories {
        // 国内镜像优先，拉不到再回落到官方源
        maven("https://mirrors.tencent.com/nexus/repository/maven-public/")
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}
dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        maven("https://mirrors.tencent.com/nexus/repository/maven-public/")
        google()
        mavenCentral()
        maven("https://jitpack.io") {
            content { includeModule("com.github.cgutman", "ShieldControllerExtensions") }
        }
    }
}

rootProject.name = "QingzhouRemote"
include(":app", ":moonlight")
