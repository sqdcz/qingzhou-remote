package com.qingzhou.remote.core

import org.json.JSONArray
import org.json.JSONObject

/** Rust 发来的事件是 JSON 数组，这里翻译成 [Event]。字段缺失一律按默认值处理。 */
object Json {
    fun parseEvents(s: String): List<Event> {
        if (!s.startsWith("[")) return emptyList()
        return try {
            val arr = JSONArray(s)
            (0 until arr.length()).mapNotNull { i ->
                val o = arr.optJSONObject(i) ?: return@mapNotNull null
                parse(o)
            }
        } catch (_: Throwable) {
            emptyList()
        }
    }

    // The native export also includes node addresses. Only approved stage labels can reach the clipboard.
    internal fun routeFailureStage(report: String): String? {
        val stage = JSONObject(report).optJSONObject("last_failure")?.opt("stage") as? String
        return when (stage) {
            "信令注册", "查询设备", "局域网拨号", "局域网握手", "等待授权", "设备查询", "设备授权",
            "上次成功中继配对", "指定中继分配", "直连握手", "中继连接与握手", "原会话恢复",
            "等待授权", "接收首帧", "中继分配", "中继身份认证", "中继拨号与配对", "局域网授权或首帧" -> stage
            else -> null
        }
    }

    private fun parse(o: JSONObject): Event? = when (o.optString("t")) {
        "online" -> Event.Online(o.optString("server"))
        "offline" -> Event.Offline(o.optString("reason"), o.optInt("retry"))
        "ready" -> Event.Ready(o.optInt("rtt"), o.optString("observed"))
        "connecting" -> Event.Connecting(o.optString("stage"))
        "connected" -> Event.Connected(
            o.optString("peer"), o.optString("path"), o.optInt("w"), o.optInt("h")
        )
        "failed" -> Event.Failed(o.optString("reason"))
        "ended" -> Event.Ended(o.optString("reason"))
        "stats" -> Event.Stats(
            o.optDouble("fps").takeIf { it.isFinite() }?.toFloat(),
            o.optInt("kbps", -1).takeIf { it >= 0 }, o.optInt("rtt", -1).takeIf { it >= 0 },
            o.optInt("w"), o.optInt("h")
        )
        "lan_device" -> Event.LanDevice(
            o.optString("id"), o.optString("name"), o.optString("platform"), o.optString("addr")
        )
        "permissions" -> o.optJSONObject("grants")?.let { grants ->
            Event.Permissions(grants.keys().asSequence().filter { grants.opt(it) is Boolean }.associateWith { grants.getBoolean(it) })
        }
        "clipboard" -> Event.Clipboard(o.optString("text"))
        "incoming_rejected" -> Event.IncomingRejected(o.optString("from"))
        "file_begin" -> Event.FileBegin(
            o.optLong("id"), o.optString("name"), o.optLong("total"), o.optString("dir")
        )
        "file_progress" -> Event.FileProgress(
            o.optLong("id"), o.optString("name"), o.optLong("done"), o.optLong("total"), o.optString("dir")
        )
        "file_done" -> Event.FileDone(
            o.optLong("id"), o.optString("name"), o.optLong("total"), o.optString("dir"), o.optString("path")
        )
        "file_failed" -> Event.FileFailed(o.optLong("id"), o.optString("reason"))
        else -> null
    }
}
