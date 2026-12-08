package com.qingzhou.remote.ui

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import com.qingzhou.remote.NodePlan
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.NativeBridge
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

@Composable
internal fun ProfileImport(plan: NodePlan, invitation: String?, clearInvitation: () -> Unit, onApply: (NodePlan) -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val saved = remember(plan) { com.qingzhou.remote.Prefs(context).savedPlans.filter { it.name != plan.name } }
    var selecting by remember { mutableStateOf(false) }
    var text by rememberSaveable { mutableStateOf("") }
    var error by rememberSaveable { mutableStateOf("") }
    var previewText by rememberSaveable { mutableStateOf("") }
    val preview = remember(previewText) { if (previewText.isEmpty()) null else NodePlan.imported(previewText) }
    fun preparePreview(input: String) {
        runCatching { NodePlan.imported(input) }.onSuccess { previewText = input; error = "" }
            .onFailure { error = it.message ?: "无法解析配置" }
    }
    LaunchedEffect(invitation) {
        if (invitation != null) { preparePreview(invitation); clearInvitation() }
    }
    val scan = rememberLauncherForActivityResult(ScanContract()) { result ->
        result.contents?.let(::preparePreview)
    }
    val file = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) scope.launch {
            runCatching { withContext(Dispatchers.IO) {
                requireNotNull(context.contentResolver.openInputStream(uri)) { "无法打开配置文件" }.use { input ->
                    val buffer = ByteArray(4096)
                    val out = ByteArrayOutputStream()
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        require(out.size() + n <= 44_000) { "配置文件过大" }
                        out.write(buffer, 0, n)
                    }
                    out.toString("UTF-8")
                }
            } }.onSuccess(::preparePreview).onFailure { error = it.message ?: "无法读取文件" }
        }
    }
    Card { Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("节点配置", style = MaterialTheme.typography.titleMedium)
        Text(if (plan.selected.isEmpty()) "尚未选择节点" else "${plan.name} · ${plan.selected.size} 个信令 · ${plan.relays.size} 个中继")
        if (saved.isNotEmpty()) Box {
            TextButton(onClick = { selecting = true }) { Text("切换已保存配置") }
            DropdownMenu(expanded = selecting, onDismissRequest = { selecting = false }) {
                saved.forEach { other -> DropdownMenuItem(text = { Text(other.name) }, onClick = {
                    selecting = false
                    onApply(other)
                }) }
            }
        }
        OutlinedTextField(value = text, onValueChange = { text = it.take(44_000) }, label = { Text("邀请链接或配置 JSON") },
            modifier = Modifier.fillMaxWidth(), maxLines = 3)
        Row {
            TextButton(onClick = { preparePreview(text) }, enabled = text.isNotBlank()) { Text("导入链接") }
            TextButton(onClick = { scan.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                .setPrompt("扫描轻舟节点配置二维码").setBeepEnabled(false)) }) { Text("扫码") }
            TextButton(onClick = { file.launch(arrayOf("*/*")) }) { Text("选择文件") }
        }
        if (plan.selected.isNotEmpty()) ProfileShare(plan)
        if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
    } }
    if (preview != null) AlertDialog(onDismissRequest = { previewText = "" }, title = { Text("使用「${preview.name}」？") },
        text = { Column(Modifier.verticalScroll(rememberScrollState())) {
            Text("确认后将使用以下节点注册此设备。")
            preview.selected.forEach { Text("信令 · $it") }
            preview.sunshineHosts.forEach { Text("Sunshine · $it") }
            preview.relays.forEach { Text("中继 · $it") }
            Text(when { preview.lockedSignal.isNotBlank() -> "锁定信令 · ${preview.lockedSignal}"
                preview.forcedRelay.isNotBlank() -> "强制中继 · ${preview.forcedRelay}"
                preview.parallel -> "自动择路"; else -> "顺序尝试" })
        } }, confirmButton = { TextButton(onClick = { onApply(preview); text = ""; previewText = "" }) { Text("使用配置") } },
        dismissButton = { TextButton(onClick = { previewText = "" }) { Text("取消") } })
}

@Composable
internal fun RouteDiagnostics(deviceKey: String) {
    val context = LocalContext.current
    var jsonText by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri != null) scope.launch {
            val report = jsonText
            runCatching { withContext(Dispatchers.IO) {
                requireNotNull(context.contentResolver.openOutputStream(uri)).bufferedWriter().use { it.write(report) }
            } }.onFailure { error = it.message ?: "保存诊断失败" }
        }
    }
    TextButton(onClick = {
        scope.launch {
            runCatching { withContext(Dispatchers.IO) {
                val report = JSONObject(NativeBridge.nativeRouteDiagnostics(Engine.instance.handle()))
                val last = com.qingzhou.remote.Prefs(context, deviceKey).lastRoute
                if (last.isNotEmpty()) report.put("last_device_route", JSONObject(last))
                report.toString(2)
            } }.onSuccess { jsonText = it; error = "" }.onFailure { error = it.message ?: "读取诊断失败" }
        }
    }) { Text("查看线路诊断") }
    if (error.isNotBlank()) Text(error, color = MaterialTheme.colorScheme.error)
    if (jsonText.isEmpty()) return
    val report = remember(jsonText) { JSONObject(jsonText) }
    fun route(row: JSONObject): String = listOf("path", "signal", "relay").map { row.optString(it) }
        .filter { it.isNotBlank() && it != "null" }.joinToString(" · ")
    AlertDialog(onDismissRequest = { jsonText = "" }, title = { Text("线路诊断") },
        text = { Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("连接阶段 · " + report.optString("stage").ifBlank { "暂无记录" })
            report.optJSONObject("last_failure")?.let { Text("上次失败阶段 · " + it.optString("stage")) }
            report.optJSONObject("last_device_route")?.let { Text("此设备上次成功线路 · " + route(it)) }
            report.optJSONArray("history")?.let { entries ->
                if (entries.length() > 0) Text("最近成功线路", style = MaterialTheme.typography.titleSmall)
                for (i in 0 until entries.length()) entries.optJSONObject(i)?.let { Text(route(it)) }
            }
        } }, confirmButton = { TextButton(onClick = { jsonText = "" }) { Text("关闭") } },
        dismissButton = { TextButton(onClick = { save.launch("qingzhou-route.json") }) { Text("导出 JSON") } })
}
