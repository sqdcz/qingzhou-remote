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
