plugins {
    id("com.android.library") version "8.7.3" apply false
    id("com.android.application") version "8.7.3" apply false
    id("org.jetbrains.kotlin.android") version "2.0.21" apply false
    // Kotlin 2.0 起，Compose 编译器是独立插件，必须显式声明
    id("org.jetbrains.kotlin.plugin.compose") version "2.0.21" apply false
}
