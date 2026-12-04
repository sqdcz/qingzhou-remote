package com.qingzhou.remote

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import com.qingzhou.remote.ui.QingzhouApp

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // 不再在这里统一加 systemBarsPadding：那会把会话页也顶下去一条，
        // 刘海区域永远是黑的。内边距交给各页面自己处理（首页走 Scaffold，
        // 会话页直接铺满并收起系统栏）。
        setContent {
            androidx.compose.foundation.layout.Box(Modifier.fillMaxSize()) {
                QingzhouApp()
            }
        }
    }
}
