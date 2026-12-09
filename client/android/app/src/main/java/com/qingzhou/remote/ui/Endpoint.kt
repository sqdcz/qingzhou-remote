package com.qingzhou.remote.ui

import com.qingzhou.remote.Prefs
import java.net.URI

internal fun serverEndpoint(input: String, requirePort: Boolean = false): String? {
    val raw = input.trim()
    val authority = if (!raw.startsWith('[') && raw.count { it == ':' } > 1) "[$raw]" else raw
    val uri = runCatching { URI("tcp://" + authority) }.getOrNull() ?: return null
    val host = uri.host ?: return null
    if (uri.rawUserInfo != null || uri.rawQuery != null || uri.rawFragment != null ||
        uri.rawPath.orEmpty().isNotEmpty() || authority.endsWith(':') || host.all { it.isDigit() }) return null
    val port = when {
        uri.port in 1..65535 -> uri.port
        uri.port == -1 && !requirePort -> if (host == Prefs.OFFICIAL_SERVER.substringBefore(':')) 29964 else 21116
        else -> return null
    }
    return "$host:$port"
}

private val decimal = Regex("[0-9]+")
private val hostLabel = Regex("[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?")
private val asciiLetter = Regex("[A-Za-z]")

private fun isIpv4Literal(host: String): Boolean {
    val octets = host.split('.')
    return octets.size == 4 && octets.all {
        decimal.matches(it) && (it.length == 1 || !it.startsWith('0')) && (it.toIntOrNull() ?: -1) in 0..255
    }
}

// Keep address validation aligned with the native direct route, which also accepts DNS hostnames.
private fun isLanAddress(target: String): Boolean {
    val address = target.trim()
    val port = address.substringAfterLast(':', "")
    if (!decimal.matches(port) || (port.toIntOrNull() ?: 0) !in 1..65535) return false
    val host = address.substringBeforeLast(':')
    if (host.startsWith('[') && host.endsWith(']')) {
        val literal = host.substring(1, host.lastIndex)
        val scope = literal.substringAfter('%', "")
        if ('%' in literal && (!decimal.matches(scope) || scope.toUIntOrNull() == null)) return false
        val ip = literal.substringBefore('%')
        val suffix = ip.substringAfterLast(':')
        if ('.' in suffix && !isIpv4Literal(suffix)) return false
        return runCatching { URI("tcp://$host").host == host }.getOrDefault(false)
    }
    if (isIpv4Literal(host)) return true
    val name = host.removeSuffix(".")
    return name.length <= 253 && asciiLetter.containsMatchIn(name) && name.split('.').all(hostLabel::matches)
}

internal enum class ConnectionMethod(val label: String) {
    DeviceId("设备 ID"),
    LanAddress("局域网地址");

    companion object {
        fun forTarget(target: String): ConnectionMethod =
            if (isLanAddress(target)) LanAddress else DeviceId
    }
}

private val deviceIdPattern = Regex("[0-9]{9}")

internal fun connectionFormError(method: ConnectionMethod, target: String, hasNode: Boolean): String? =
    when (method) {
        ConnectionMethod.LanAddress -> when {
            target.isBlank() -> "请输入对方的局域网地址和端口。"
            !isLanAddress(target) -> "请填写主机名或 IP 和端口，例如 192.168.1.20:21118。IPv6 地址请加方括号。"
            else -> null
        }
        ConnectionMethod.DeviceId -> when {
            !deviceIdPattern.matches(target.trim()) -> "请输入对方的 9 位设备 ID。"
            !hasNode -> "通过设备 ID 连接需要配置节点。也可以使用局域网地址直接连接。"
            else -> null
        }
    }
