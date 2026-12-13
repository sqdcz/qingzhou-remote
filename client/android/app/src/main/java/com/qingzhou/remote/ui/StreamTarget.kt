package com.qingzhou.remote.ui

import java.net.URI

internal const val BRIDGE = "127.0.0.1:47989"
internal fun approvedTarget(actual: String, identity: String, direct: () -> String): String {
    check(actual.isNotBlank()) { "未能读取已批准通道的主机标识" }
    // A direct binding only permits a route optimization for that same host.
    if (!actual.equals(identity, ignoreCase = true)) return BRIDGE
    return direct().ifEmpty { BRIDGE }
}

internal fun canOpenChannel(connected: Boolean, grants: Map<String, Boolean>?) =
    connected && grants?.get("sunshine_stream") == true

internal fun directAllowed(policy: String) = policy in setOf("automatic", "ordered", "locked_signal")

internal data class StreamTarget(val address: String, val identity: String) {
    init { require(identity.matches(Regex("[a-zA-Z0-9-]{1,128}"))) { "主机标识无效" } }

    fun verify(actual: String?) {
        check(identity.equals(actual, ignoreCase = true)) { "当前地址的主机标识已改变，请返回重新核对。" }
    }

    fun endpoint(): URI {
        val host = if (!address.startsWith("[") && address.count { it == ':' } > 1) "[$address]" else address
        return URI("http://$host").also {
            require(it.host != null && it.rawUserInfo == null && it.rawQuery == null &&
                it.rawFragment == null && it.rawPath.isNullOrEmpty() && !host.endsWith(":") &&
                (it.port == -1 || it.port in 1..65535))
        }
    }
}
