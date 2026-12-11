package com.qingzhou.remote

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import android.os.Bundle
import android.view.View
import android.content.ClipData
import android.provider.OpenableColumns
import android.widget.Toast
import com.qingzhou.remote.core.Engine
import java.io.File
import kotlin.concurrent.thread
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import com.qingzhou.remote.ui.QingzhouApp
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private var invitation by androidx.compose.runtime.mutableStateOf<String?>(null)

    private fun receiveLink(intent: android.content.Intent?) {
        if (intent?.action == android.content.Intent.ACTION_VIEW) invitation = intent.dataString
    }

    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        receiveLink(intent)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) receiveLink(intent)
        enableEdgeToEdge()
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                Engine.instance.inSession.collect { connected ->
                    if (connected) KeepAliveService.keepSession(this@MainActivity)
                }
            }
        }
        // 不再在这里统一加 systemBarsPadding：那会把会话页也顶下去一条，
        // 刘海区域永远是黑的。内边距交给各页面自己处理（首页走 Scaffold，
        // 会话页直接铺满并收起系统栏）。
        // 文件管理器/其它应用把文件拖进本窗口时，复制到 cache 后走现有文件通道发给电脑。
        // content:// URI 不能直接给 Rust，因此这里做一次本地中转。
        window.decorView.setOnDragListener { _, event ->
            if (event.action == android.view.DragEvent.ACTION_DROP) {
                val clip = event.clipData
                if (clip != null && clip.itemCount > 0) {
                    thread {
                        for (i in 0 until clip.itemCount) {
                            val uri = clip.getItemAt(i).uri ?: continue
                            try {
                                val name = queryName(uri) ?: "dropped-file"
                                val dst = File(cacheDir, "drop").apply { mkdirs() }.resolve(name)
                                contentResolver.openInputStream(uri)?.use { input ->
                                    dst.outputStream().use { input.copyTo(it) }
                                }
                                val id = Engine.instance.sendFile(dst.absolutePath)
                                runOnUiThread {
                                    Toast.makeText(this, if (id > 0) "开始发送 $name" else "发送失败，请先连接电脑", Toast.LENGTH_SHORT).show()
                                }
                            } catch (e: Throwable) {
                                runOnUiThread { Toast.makeText(this, "读取拖入文件失败：${e.message}", Toast.LENGTH_SHORT).show() }
                            }
                        }
                    }
                }
                true
            } else {
                true
            }
        }
        setContent {
            androidx.compose.foundation.layout.Box(Modifier.fillMaxSize()) {
                QingzhouApp(invitation) { invitation = null }
            }
        }
    }

    private fun queryName(uri: android.net.Uri): String? {
        if (uri.scheme == "file") return uri.lastPathSegment
        return contentResolver.query(uri, null, null, null, null)?.use { c ->
            val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (idx >= 0 && c.moveToFirst()) c.getString(idx) else null
        }
    }
}
