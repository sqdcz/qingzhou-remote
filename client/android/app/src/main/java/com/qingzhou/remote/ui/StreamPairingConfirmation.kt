package com.qingzhou.remote.ui

internal class ConfirmedPairing(val request: String, val pin: String, val certificate: ByteArray) {
    companion object {
        fun fromNative(value: String): ConfirmedPairing {
            val fields = value.split(':')
            check(fields.size == 3 && fields[0].matches(Regex("[0-9a-f]{32}")) &&
                fields[1].matches(Regex("[0-9]{4}")) && fields[2].matches(Regex("[0-9a-f]{64}"))) {
                "电脑端未返回有效的配对确认"
            }
            val certificate = fields[2].chunked(2).map { it.toInt(16).toByte() }.toByteArray()
            return ConfirmedPairing(fields[0], fields[1], certificate)
        }
    }
}
