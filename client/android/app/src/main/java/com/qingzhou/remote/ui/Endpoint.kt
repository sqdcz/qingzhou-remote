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
