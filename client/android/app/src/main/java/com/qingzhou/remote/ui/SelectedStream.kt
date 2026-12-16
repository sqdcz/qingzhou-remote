package com.qingzhou.remote.ui

import android.content.Context
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import com.limelight.Game
import com.qingzhou.remote.core.NativeBridge
import com.limelight.binding.PlatformBinding
import com.limelight.computers.ComputerDatabaseManager
import com.limelight.computers.IdentityManager
import com.limelight.nvstream.http.ComputerDetails
import com.limelight.nvstream.http.NvApp
import com.limelight.nvstream.http.NvHTTP
import com.limelight.nvstream.http.PairingManager
import com.limelight.utils.ServerHelper
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.security.cert.X509Certificate

private data class StreamHost(val clientId: String, val computer: ComputerDetails, val apps: List<NvApp>,
                              val warning: String? = null)

// Do not poll the saved address list. Different peers share the same loopback gateway.

private suspend fun StreamTarget.load(
    context: Context, pin: String?, confirmedId: String?, confirmed: ConfirmedPairing? = null,
): StreamHost = withContext(Dispatchers.IO) {
    val uri = endpoint()
    val endpoint = ComputerDetails.AddressTuple(uri.host, if (uri.port == -1) NvHTTP.DEFAULT_HTTP_PORT else uri.port)
    val client = IdentityManager(context).uniqueId
    val crypto = PlatformBinding.getCryptoProvider(context)
    fun connection(cert: X509Certificate?) = NvHTTP(endpoint, 0, client, cert, crypto)
    val plain = connection(null)
    val info = plain.getServerInfo(true)
    val details = plain.getComputerDetails(info)
    verify(details.uuid)
    val db = ComputerDatabaseManager(context)
    try {
        val saved = db.getComputerByUUID(details.uuid)
        val cert = if (pin == null) {
            saved?.serverCert ?: return@withContext StreamHost(client, details, emptyList())
        } else {
            check(confirmedId == details.uuid) { "主机已改变，请重新核对。" }
            ensureActive()
            val pairing = plain.pairingManager
            val outcome = if (confirmed == null) pairing.pair(info, pin)
                else pairing.pair(info, pin, "qz-${confirmed.request}", confirmed.certificate)
            when (outcome) {
                PairingManager.PairState.PAIRED -> checkNotNull(pairing.pairedCert)
                PairingManager.PairState.PIN_WRONG -> error("PIN 不正确，请重新配对。")
                PairingManager.PairState.ALREADY_IN_PROGRESS -> error("主机已有配对请求，请稍后再试。")
                else -> error("配对失败，请确认电脑端已接受本次请求。")
            }
        }
        ensureActive()
        val secure = connection(cert)
        val paired = try {
            secure.getComputerDetails(secure.getPairedServerInfo(details.uuid))
        } catch (e: java.io.IOException) {
            return@withContext StreamHost(client, details, emptyList(),
                "无法验证主机证书或标识。请检查线路，只有确认电脑已更换证书时才重新配对。")
        }
        if (paired.pairState != PairingManager.PairState.PAIRED) {
            return@withContext StreamHost(client, details, emptyList(), "电脑未确认配对，请重新核对并配对。")
        }
        paired.serverCert = cert
        paired.activeAddress = endpoint
        paired.manualAddress = endpoint
        if (pin != null) {
            ensureActive()
            check(db.updateComputer(paired)) { "无法保存配对，请重试。" }
        }
        StreamHost(client, paired, secure.appList.sortedByDescending { it.appName.equals("Desktop", true) })
    } finally {
        db.close()
    }
}

@Composable
internal fun SelectedStream(target: StreamTarget, handle: Long = 0L) = key(target, handle) {
    val context = LocalContext.current
    var host by remember { mutableStateOf<StreamHost?>(null) }
    var pin by remember { mutableStateOf<String?>(null) }
    var appPairing by remember { mutableStateOf(false) }
    val useAppPairing = handle != 0L && target.address == BRIDGE && NativeBridge.nativeSupportsStreamPairing(handle)
    var request by remember { mutableIntStateOf(0) }
    var busy by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(request) {
        val confirmed = host?.computer?.uuid
        error = null
        var temporary: ConfirmedPairing? = null
        try {
            if (appPairing) {
                temporary = withContext(Dispatchers.IO) {
                    ConfirmedPairing.fromNative(NativeBridge.nativeRequestStreamPairing(handle))
                }
            }
            host = target.load(context.applicationContext, temporary?.pin ?: pin, confirmed, temporary)
            error = host?.warning
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (pin == null && !appPairing) host = null
            error = if (appPairing) "未完成电脑端确认。请在电脑的轻舟会话页批准配对后重试。"
                else if (e is IllegalStateException) e.message ?: "无法核验主机"
                else "无法验证主机或读取应用。请检查连接，如主机证书已更换，请先向电脑端核实。"
        } finally {
            temporary?.let { NativeBridge.nativeCancelStreamPairing(handle, it.request) }
            pin = null
            appPairing = false
            busy = false
        }
    }
    fun refresh(pair: Boolean) {
        if (busy) return
        busy = true
        appPairing = pair && useAppPairing
        pin = if (pair && !appPairing) PairingManager.generatePinString() else null
        request++
    }
    val current = host
    current?.let { Text(it.computer.name, style = MaterialTheme.typography.titleMedium) }
    if (busy) {
        Text(if (appPairing) "请在电脑的轻舟会话页确认此设备"
            else pin?.let { "请在已核对的电脑端输入 PIN：$it" } ?: "正在核验串流主机…")
    } else {
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        if (current?.computer?.serverCert == null || error != null) {
            if (useAppPairing) {
                Text("核对电脑名称后，向电脑发送配对请求。")
            } else {
                Text("请与电脑端核对主机标识，再在对应电脑上确认 PIN。")
                Text(target.identity, style = MaterialTheme.typography.bodySmall)
            }
            if (current != null) Button(shape = ControlShape, onClick = { refresh(true) }) {
                Text(if (useAppPairing) "请求电脑确认"
                    else if (current.warning == null) "已核对主机，继续" else "已核对电脑，重新配对")
            }
        } else {
            Text(if (current.apps.any { it.appName.equals("Desktop", true) })
                "选择桌面或应用" else "选择要打开的应用")
            if (current.apps.isEmpty()) Text("电脑尚未提供应用，请在电脑端配置后刷新。")
            val running = current.computer.runningGameId
            if (running != 0) Text("主机正在串流，仅可继续当前应用。")
            current.apps.forEach { app ->
                Button(shape = ControlShape, enabled = running == 0 || running == app.appId, onClick = {
                    selectPlaybackTraffic(handle != 0L && target.address == BRIDGE)
                    registerPlaybackControls()
                    context.startActivity(ServerHelper.createStartIntent(context, app, current.computer, current.clientId)
                        .putExtra(Game.EXTRA_SELECTED_HOST, target.identity))
                }) { Text(if (app.appName.equals("Desktop", true)) "桌面" else app.appName) }
            }
        }
        TextButton(onClick = { refresh(false) }) { Text("刷新") }
    }
}
