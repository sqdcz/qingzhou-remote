package com.qingzhou.remote.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.qingzhou.remote.BootHelper
import com.qingzhou.remote.Prefs
import java.net.URI

internal fun serverEndpoint(input: String, requirePort: Boolean = false): String? {
    val raw = input.trim()
    val uri = runCatching { URI("tcp://" + raw) }.getOrNull() ?: return null
    val host = uri.host ?: return null
    if (uri.rawUserInfo != null || uri.rawQuery != null || uri.rawFragment != null ||
        uri.rawPath.orEmpty().isNotEmpty() || raw.endsWith(':')) return null
    val port = when {
        uri.port in 1..65535 -> uri.port
        uri.port == -1 && !requirePort -> if (host == Prefs.OFFICIAL_SERVER.substringBefore(':')) 29964 else 21116
        else -> return null
    }
    return "$host:$port"
}

private const val WEBSITE = "http://120.220.76.234:81/"
private fun openPage(context: Context, url: String) {
    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
        .onFailure { Toast.makeText(context, "没有可用的浏览器", Toast.LENGTH_SHORT).show() }
}

@Composable
internal fun SettingsScreen(prefs: Prefs, server: String, onClose: () -> Unit,
                            serverReady: Boolean, onSelectServer: (String) -> Unit) {
    val context = LocalContext.current
    var address by rememberSaveable { mutableStateOf(prefs.customServer.ifBlank { server }) }
    var autostart by remember { mutableStateOf(prefs.autostart) }
    var rustDeskPeer by rememberSaveable { mutableStateOf("") }
    val endpoint = serverEndpoint(address)
    val version = remember { context.packageManager.getPackageInfo(context.packageName, 0).versionName.orEmpty() }
    val debug = context.packageName.endsWith(".debug")
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onClose) { Text("返回") }
            Text("设置", style = MaterialTheme.typography.headlineSmall)
        }
        Card { Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("轻舟协议 · 信令服务器", style = MaterialTheme.typography.titleMedium)
            Text((if (server == Prefs.OFFICIAL_SERVER) "当前使用官方服务器" else "当前使用自托管服务器") + " · " + server,
                style = MaterialTheme.typography.bodySmall)
            OutlinedTextField(value = address, onValueChange = { address = it }, label = { Text("自托管轻舟服务器地址") },
                singleLine = true, isError = address.isNotBlank() && endpoint == null,
                modifier = Modifier.fillMaxWidth())
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(enabled = serverReady && endpoint != null && endpoint != server,
                    onClick = { endpoint?.let(onSelectServer) }) { Text("保存并连接") }
                TextButton(enabled = serverReady, onClick = {
                    onSelectServer(Prefs.OFFICIAL_SERVER)
                }) { Text("使用轻舟官方节点") }
            }
        } }
        Card { Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("RustDesk 协议", style = MaterialTheme.typography.titleMedium)
            Text("在独立的 RustDesk 客户端中使用已获授权的服务器和设备 ID。")
            OutlinedTextField(value = rustDeskPeer, onValueChange = { value ->
                if (value.length <= 24 && value.all { it in '0'..'9' || it == ' ' }) rustDeskPeer = value
            }, label = { Text("RustDesk 数字设备 ID（可选）") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            TextButton(onClick = {
                val id = rustDeskPeer.replace(" ", "")
                val launch = if (id.isEmpty()) context.packageManager.getLaunchIntentForPackage("com.carriez.flutter_hbb")
                    else Intent(Intent.ACTION_VIEW, Uri.parse("rustdesk://" + id)).setPackage("com.carriez.flutter_hbb")
                if (launch == null || runCatching { context.startActivity(launch) }.isFailure) {
                    Toast.makeText(context, "无法打开 RustDesk，请检查是否已安装官方客户端", Toast.LENGTH_SHORT).show()
                }
            }) { Text(if (rustDeskPeer.isBlank()) "打开本机 RustDesk" else "通过 RustDesk 连接") }
            TextButton(onClick = { openPage(context, "https://rustdesk.com/") }) { Text("RustDesk 官网 ↗") }
        } }
        Card { Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("开机自启", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            Switch(checked = autostart, onCheckedChange = { enabled ->
                BootHelper.setEnabled(context, enabled)
                prefs.autostart = enabled
                autostart = enabled
            })
        } }
        Card { Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text("关于轻舟远程", style = MaterialTheme.typography.titleMedium)
            Text("版本 $version" + if (debug) " · 调试版" else "", style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = { openPage(context, WEBSITE + "?installed=" + Uri.encode(version) + "#updates") }) {
                Text(if (debug) "查看官方正式版" else "检查软件更新")
            }
            TextButton(onClick = { openPage(context, WEBSITE) }) { Text("轻舟官网 ↗") }
            TextButton(onClick = { openPage(context, "https://github.com/sqdcz/qingzhou-remote") }) { Text("GitHub 源码 ↗") }
            TextButton(onClick = { openPage(context, "https://space.bilibili.com/1219488529") }) { Text("B 站主页 ↗") }
        } }
    }
}
