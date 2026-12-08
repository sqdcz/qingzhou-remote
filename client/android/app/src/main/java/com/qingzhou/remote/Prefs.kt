package com.qingzhou.remote

import android.content.Context
import android.os.Build
import java.security.SecureRandom
import org.json.JSONArray
import org.json.JSONObject

/**
 * 本地偏好：设备 ID、服务器地址、开机自启开关。
 *
 * 设备 ID 是 9 位数字，和桌面端同一规则（保留前导零，所以存字符串）。
 * 一旦生成就不再变——换了 ID 对方就找不到你了。
 */
data class ServerNode(val address: String, val selected: Boolean)

data class NodePlan(val nodes: List<ServerNode>, val parallel: Boolean) {
    val selected get() = nodes.filter { it.selected }.map { it.address }
    fun registration(): String = if (selected.size == 1) selected.first() else JSONObject()
        .put("nodes", JSONArray(selected)).put("parallel", parallel).toString()
}

class Prefs(ctx: Context) {
    private val sp = ctx.getSharedPreferences("qingzhou", Context.MODE_PRIVATE)

    var deviceId: String
        get() {
            val v = sp.getString("device_id", null)
            if (!v.isNullOrBlank()) return v
            val n = StringBuilder()
            val rnd = SecureRandom()
            repeat(9) { n.append(rnd.nextInt(10)) }
            val id = n.toString()
            sp.edit().putString("device_id", id).apply()
            return id
        }
        set(v) = sp.edit().putString("device_id", v).apply()

    companion object {
        const val OFFICIAL_SERVER = "120.220.76.234:29964"
    }

    val server: String
        get() = sp.getString("server", null)?.takeIf { it.isNotBlank() } ?: OFFICIAL_SERVER

    val customServer: String
        get() = sp.getString("custom_server", null) ?: server.takeUnless { it == OFFICIAL_SERVER }.orEmpty()

    fun selectServer(address: String) {
        val custom = if (address == OFFICIAL_SERVER) customServer else address
        sp.edit().putString("server", address).putString("custom_server", custom).apply()
    }

    var nodePlan: NodePlan
        get() {
            val stored = sp.getString("node_plan", null)
            if (stored != null) runCatching {
                val json = JSONObject(stored)
                val rows = json.getJSONArray("nodes")
                val nodes = (0 until rows.length()).map {
                    val row = rows.getJSONObject(it)
                    ServerNode(row.getString("address"), row.getBoolean("selected"))
                }.distinctBy { it.address }
                if (nodes.any { it.selected }) return NodePlan(nodes, json.optBoolean("parallel"))
            }
            return NodePlan(listOf(server, customServer, OFFICIAL_SERVER).filter(String::isNotBlank)
                .distinct().map { ServerNode(it, it == server) }, false)
        }
        set(value) {
            require(value.selected.isNotEmpty())
            val nodes = JSONArray()
            value.nodes.forEach { nodes.put(JSONObject().put("address", it.address).put("selected", it.selected)) }
            sp.edit().putString("node_plan", JSONObject().put("nodes", nodes).put("parallel", value.parallel).toString())
                .putString("server", value.selected.first()).apply()
        }

    var methodOrder: List<String>
        get() = (sp.getString("method_order", "").orEmpty().split(',') + listOf("qingzhou", "tailscale", "osmium", "crossdesk", "rustdesk"))
            .filter { it in setOf("qingzhou", "tailscale", "osmium", "crossdesk", "rustdesk") }.distinct()
        set(value) = sp.edit().putString("method_order", value.joinToString(",")).apply()
    var expandedMethods: Set<String>
        get() = sp.getStringSet("expanded_methods", setOf("qingzhou"))!!.toSet()
        set(value) = sp.edit().putStringSet("expanded_methods", value.toSet()).apply()
    var pendingTailnet: String?
        get() = sp.getString("pending_tailnet", null)
        set(value) = sp.edit().putString("pending_tailnet", value).apply()

    /** 上次连过的对方，进首页自动填上，省得每次输 */
    var lastPeer: String
        get() = sp.getString("last_peer", "") ?: ""
        set(v) = sp.edit().putString("last_peer", v).apply()

    var lastPwd: String
        get() = sp.getString("last_pwd", "") ?: ""
        set(v) = sp.edit().putString("last_pwd", v).apply()

    private val legacyQuality get() = sp.getInt("quality", 1).coerceIn(0, 2)
    private val legacyCustom get() = sp.getBoolean("custom_video", false)

    var maxEdge: Int
        get() = sp.getInt("video_edge", if (legacyCustom) sp.getInt("max_edge", 1920)
            else listOf(1280, 1920, 7680)[legacyQuality]).coerceIn(640, 7680)
        set(v) = sp.edit().putInt("video_edge", v).apply()
    var bitrate: Int
        get() = sp.getInt("video_kbps", if (legacyCustom) sp.getInt("bitrate_kbps", 8000)
            else listOf(1000, 4000, 8000)[legacyQuality]).coerceIn(500, 100000)
        set(v) = sp.edit().putInt("video_kbps", v).apply()

    /** 目标帧率：30 或 60。局域网下 60 明显更跟手，跨网建议留 30 */
    var fps: Int
        get() = sp.getInt("fps", 30).let { if (it >= 60) 60 else 30 }
        set(v) = sp.edit().putInt("fps", if (v >= 60) 60 else 30).apply()

    /** 编码偏好：0=自动，1=H.264，2=JPEG */
    var codecPref: Int
        get() = sp.getInt("codec_pref", 2).coerceIn(0, 2)
        set(v) = sp.edit().putInt("codec_pref", v.coerceIn(0, 2)).apply()

    /** 操作方式：true=触控板（相对移动），false=直接点击（绝对映射） */
    var touchpad: Boolean
        get() = sp.getBoolean("touchpad", true)
        set(v) = sp.edit().putBoolean("touchpad", v).apply()

    /** 开机自启：开机后保持信令在线，打开 App 就能立刻连 */
    var autostart: Boolean
        get() = sp.getBoolean("autostart", false)
        set(v) = sp.edit().putBoolean("autostart", v).apply()

    val deviceName: String
        get() = (Build.MODEL ?: "Android").let { m ->
            if (m.length > 24) m.substring(0, 24) else m
        }
}
