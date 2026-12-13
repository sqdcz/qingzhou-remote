package com.qingzhou.remote.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import com.qingzhou.remote.NodePlan
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.launch

@Composable
internal fun AccountSyncPanel(directory: AccountDirectory, plan: NodePlan, onApply: (NodePlan) -> Unit) {
    val scope = rememberCoroutineScope()
    var remote by remember { mutableStateOf<AccountProfile?>(null) }
    var confirmation by remember { mutableStateOf<SyncConfirmation?>(null) }
    var status by remember { mutableStateOf("") }
    DeviceCard("节点配置同步") {
        if (!directory.hasSyncGrant) {
            Text("当前账号会话仅能查看设备。请在支持同步的网关重新授权，以获取节点同步权限。")
        } else {
            Text("手动同步当前配置的节点地址、顺序和选路规则。密码、访问密钥和设备授权留在原处。")
            Text(if (plan.selected.isEmpty()) "本机尚未选择节点" else "本机 · ${plan.name}", style = MaterialTheme.typography.bodySmall)
            TextButton(enabled = !directory.busy, onClick = {
                scope.launch { directory.perform({ status = it }) {
                    remote = null
                    remote = directory.loadProfile()
                } }
            }) { Text("查看服务器配置") }
            remote?.let { preview ->
                val remotePlan = preview.plan
                if (remotePlan == null) {
                    Text("服务器尚未保存节点配置。")
                } else {
                    Text("服务器 · ${remotePlan.name} · 版本 ${preview.revision}")
                    TextButton(enabled = !directory.busy, onClick = {
                        confirmation = SyncConfirmation.Restore(remotePlan, plan)
                    }) { Text("从服务器恢复") }
                }
                TextButton(enabled = !directory.busy && plan.selected.isNotEmpty(), onClick = {
                    confirmation = SyncConfirmation.Upload(plan, preview)
                }) { Text("上传当前配置") }
            }
            if (status.isNotEmpty()) Text(status, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
        }
    }
    when (val action = confirmation) {
        is SyncConfirmation.Restore -> {
            AlertDialog(onDismissRequest = { confirmation = null }, title = { Text("恢复节点配置？") },
                text = {
                    Column(Modifier.verticalScroll(rememberScrollState())) {
                        Text("应用服务器上的「${action.from.name}」，替换本机当前使用的配置和选路规则。")
                        SyncPlanPreview(action.from)
                    }
                },
                confirmButton = { TextButton(enabled = plan == action.local && !directory.busy, onClick = {
                    onApply(action.from)
                    confirmation = null
                    status = "已恢复服务器节点配置。"
                }) { Text("确认恢复") } },
                dismissButton = { TextButton(onClick = { confirmation = null }) { Text("取消") } })
        }
        is SyncConfirmation.Upload -> {
            val before = action.remote.plan
            AlertDialog(onDismissRequest = { confirmation = null }, title = { Text("上传节点配置？") },
                text = {
                    Column(Modifier.verticalScroll(rememberScrollState())) {
                        Text(if (before == null) "将「${action.local.name}」保存为此账号的服务器配置。"
                             else "将「${action.local.name}」上传，覆盖服务器上的「${before.name}」（版本 ${action.remote.revision}）。")
                        SyncPlanPreview(action.local)
                    }
                },
                confirmButton = { TextButton(enabled = plan == action.local && !directory.busy, onClick = {
                    confirmation = null
                    scope.launch { directory.perform({ status = it }) {
                        // A conflict or an interrupted request requires a fresh review before another write.
                        remote = null
                        val uploaded = directory.uploadProfile(action.local, action.remote.revision)
                        remote = uploaded
                        status = "已上传节点配置 · 版本 ${uploaded.revision}。"
                    } }
                }) { Text("确认上传") } },
                dismissButton = { TextButton(onClick = { confirmation = null }) { Text("取消") } })
        }
        null -> Unit
    }
}

@Composable
private fun SyncPlanPreview(plan: NodePlan) {
    plan.selected.forEach { Text("信令 · $it") }
    plan.relays.forEach { Text("中继 · $it") }
    plan.sunshineHosts.forEach { Text("Sunshine · $it") }
    Text(when {
        plan.lockedSignal.isNotEmpty() -> "锁定信令 · ${plan.lockedSignal}"
        plan.forcedRelay.isNotEmpty() -> "强制中继 · ${plan.forcedRelay}"
        plan.parallel -> "自动择路"
        else -> "顺序尝试"
    })
}

private sealed interface SyncConfirmation {
    data class Restore(val from: NodePlan, val local: NodePlan) : SyncConfirmation
    data class Upload(val local: NodePlan, val remote: AccountProfile) : SyncConfirmation
}

@Composable
internal fun AccountSessionsPanel(directory: AccountDirectory) {
    val scope = rememberCoroutineScope()
    val dateFormat = remember { DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT) }
    var confirming by remember { mutableStateOf<AccountSession?>(null) }
    var status by remember { mutableStateOf("") }
    var limit by remember { mutableIntStateOf(8) }
    DeviceCard("账号会话") {
        if (!directory.hasSyncGrant) {
            Text("查看和撤销登录会话需要新版授权。请在支持此功能的网关重新登录授权。")
            return@DeviceCard
        }
        TextButton(enabled = !directory.busy, onClick = {
            scope.launch { directory.perform({ status = it }) {
                try { directory.loadSessions() }
                catch (e: AccountError) {
                    if (e.status != 404) throw e
                    status = "此网关版本未提供会话列表，请联系管理员升级。"
                }
            } }
        }) { Text(if (directory.sessions == null) "查看会话" else "刷新会话") }
        directory.sessions?.let { sessions ->
            if (sessions.isEmpty()) Text("暂无有效会话。")
            sessions.take(limit).forEach { session ->
                HorizontalDivider()
                Text(if (session.current) "本机会话" else "会话 ${session.id.takeLast(8)}")
                Text("创建 · ${dateFormat.format(Date(session.createdAt * 1000))}", style = MaterialTheme.typography.bodySmall)
                Text("到期 · ${dateFormat.format(Date(session.expiresAt * 1000))}", style = MaterialTheme.typography.bodySmall)
                val permissions = if (hasSyncScope(session.scope)) "查看设备、同步节点、管理会话" else "查看设备"
                Text(permissions, style = MaterialTheme.typography.bodySmall)
                TextButton(enabled = !directory.busy, onClick = { confirming = session }) { Text("撤销会话") }
            }
            if (limit < sessions.size) TextButton(onClick = { limit += 8 }) { Text("显示更多会话") }
        }
        if (status.isNotEmpty()) Text(status, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
    }
    confirming?.let { session ->
        AlertDialog(onDismissRequest = { confirming = null }, title = { Text("撤销账号会话？") },
            text = { Text(if (session.current) "撤销后，本机将退出此账号。" else "会话 ${session.id.takeLast(8)} 将失效，对应客户端需要重新授权。") },
            confirmButton = { TextButton(enabled = !directory.busy, onClick = {
                confirming = null
                scope.launch { directory.perform({ status = it }) {
                    val revoked = directory.revokeSession(session)
                    if (!session.current) status = if (revoked) "会话已撤销。" else "此会话已失效。"
                } }
            }) { Text("确认撤销") } },
            dismissButton = { TextButton(onClick = { confirming = null }) { Text("取消") } })
    }
}
