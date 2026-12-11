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

data class NodePlan(
    val nodes: List<ServerNode>, val parallel: Boolean, val name: String = "我的节点",
    val relays: List<String> = emptyList(), val lockedSignal: String = "", val forcedRelay: String = "",
    val sunshineHosts: List<String> = emptyList(),
) {
    val mode get() = when {
        lockedSignal.isNotEmpty() -> "locked_signal"
        forcedRelay.isNotEmpty() -> "forced_relay"
        parallel -> "automatic"
        else -> "ordered"
    }
    val selected get() = nodes.filter { it.selected }.map { it.address }
    fun registration(): String {
        val signals = if (lockedSignal.isEmpty()) selected else listOf(lockedSignal)
        return when (signals.size) {
            0 -> ""
            1 -> signals.first()
            else -> JSONObject().put("nodes", JSONArray(signals)).put("parallel", parallel).toString()
        }
    }
    fun exportProfile(): String {
        val policy = JSONObject().put("mode", mode)
        if (lockedSignal.isNotEmpty()) policy.put("address", lockedSignal)
        if (forcedRelay.isNotEmpty()) policy.put("address", forcedRelay)
        val profile = JSONObject().put("version", 1).put("name", name)
            .put("signals", JSONArray(selected)).put("relays", JSONArray(relays))
            .put("sunshine_hosts", JSONArray(sunshineHosts)).put("policy", policy)
        return com.qingzhou.remote.core.NativeBridge.nativeImportProfile(profile.toString())
    }

    fun stored(): JSONObject {
        val rows = JSONArray()
        nodes.forEach { rows.put(JSONObject().put("address", it.address).put("selected", it.selected)) }
        return JSONObject().put("nodes", rows).put("parallel", parallel).put("name", name)
            .put("sunshine_hosts", JSONArray(sunshineHosts)).put("relays", JSONArray(relays)).put("lockedSignal", lockedSignal).put("forcedRelay", forcedRelay)
    }
    companion object {
        fun fromStorage(json: JSONObject): NodePlan {
            val rows = json.getJSONArray("nodes")
            val nodes = (0 until rows.length()).map {
                val row = rows.getJSONObject(it)
                ServerNode(row.getString("address"), row.getBoolean("selected"))
            }.distinctBy { it.address }
            return NodePlan(nodes, json.optBoolean("parallel"), json.optString("name", "我的节点"),
                json.optJSONArray("relays")?.let { arr -> List(arr.length()) { arr.getString(it) } }.orEmpty(),
                json.optString("lockedSignal"), json.optString("forcedRelay"),
                json.optJSONArray("sunshine_hosts")?.let { arr -> List(arr.length()) { arr.getString(it) } }.orEmpty())
        }

        fun imported(text: String): NodePlan {
            val json = JSONObject(com.qingzhou.remote.core.NativeBridge.nativeImportProfile(text))
            val policy = json.getJSONObject("policy")
            fun addresses(key: String) = json.getJSONArray(key).let { arr -> List(arr.length()) { arr.getString(it) } }
            val mode = policy.getString("mode")
            return NodePlan(addresses("signals").map { ServerNode(it, true) }, mode != "ordered", json.getString("name"),
                addresses("relays"), if (mode == "locked_signal") policy.getString("address") else "",
                if (mode == "forced_relay") policy.getString("address") else "",
                if (json.has("sunshine_hosts")) addresses("sunshine_hosts") else emptyList())
        }
    }
}

class Prefs(ctx: Context, private val videoPeer: String = "") {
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
        const val OFFICIAL_SERVER = "xn--eprp19h.xn--0iv.gay:21116"
        fun officialPlan() = NodePlan(listOf(ServerNode(OFFICIAL_SERVER, true)), true, "官方服务器")
    }

    val server: String
        get() = sp.getString("server", null)?.takeIf { it.isNotBlank() } ?: ""

    val customServer: String
        get() = sp.getString("custom_server", null) ?: server.takeUnless { it == OFFICIAL_SERVER }.orEmpty()

    fun selectServer(address: String) {
        val custom = if (address == OFFICIAL_SERVER) customServer else address
        sp.edit().putString("server", address).putString("custom_server", custom).apply()
    }

    private fun profileArchive(): JSONObject = runCatching { JSONObject(sp.getString("saved_node_plans", "{}").orEmpty()) }
        .getOrDefault(JSONObject())

    val savedPlans: List<NodePlan>
        get() {
            val archive = profileArchive()
            val plans = archive.keys().asSequence().mapNotNull {
                runCatching { NodePlan.fromStorage(archive.getJSONObject(it)) }.getOrNull()
            }.toList()
            val official = if (sp.getBoolean("saved_official_node_plan", false)) listOf(officialPlan()) else emptyList()
            return (plans + official).distinct().sortedBy { it.name }
        }

    var nodePlan: NodePlan
        get() {
            val stored = sp.getString("node_plan", null)
            if (stored != null) runCatching {
                val json = JSONObject(stored)
                return NodePlan.fromStorage(json)
            }
            if (stored == null && !sp.contains("server") && !sp.contains("custom_server")) return officialPlan()
            return NodePlan(listOf(server, customServer).filter(String::isNotBlank)
                .distinct().map { ServerNode(it, it == server) }, false)
        }
        set(value) {
            val archive = profileArchive()
            val previous = nodePlan
            val official = officialPlan()
            if (previous != official && (value == official ||
                    (previous.name != value.name && previous.selected.isNotEmpty()))) {
                archive.put(previous.name, previous.stored())
            }
            val json = value.stored()
            // 内置官服单独记录，避免覆盖同名的自建配置。
            if (value != official) archive.put(value.name, json)
            val editor = sp.edit().putString("node_plan", json.toString())
                .putString("saved_node_plans", archive.toString())
                .putString("server", value.selected.firstOrNull().orEmpty())
            if (previous == official || value == official) editor.putBoolean("saved_official_node_plan", true)
            editor.apply()
        }

    var methodOrder: List<String>
        get() = (sp.getString("method_order", "").orEmpty().split(',') + listOf("qingzhou", "tailscale", "osmium", "crossdesk", "rustdesk", "moonlight"))
            .filter { it in setOf("qingzhou", "tailscale", "osmium", "crossdesk", "rustdesk", "moonlight") }.distinct()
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

    var recentPeer: String
        get() = sp.getString("recent_peer", "").orEmpty()
        set(v) = sp.edit().putString("recent_peer", v).apply()

    var lastPwd: String
        get() = sp.getString("last_pwd", "") ?: ""
        set(v) = sp.edit().putString("last_pwd", v).apply()

    private val legacyQuality get() = sp.getInt("quality", 1).coerceIn(0, 2)
    private val legacyCustom get() = sp.getBoolean("custom_video", false)

    var lastRoute: String
        get() = sp.getString("last_route/" + videoPeer, "").orEmpty()
        set(value) = sp.edit().putString("last_route/" + videoPeer, value).apply()

    private val peerKey get() = "video/$videoPeer/"
    var videoMode: Int
        get() = sp.getInt(peerKey + "mode", 1).coerceIn(0, 2)
        set(value) = sp.edit().putInt(peerKey + "mode", value.coerceIn(0, 2)).apply()
    private fun videoValue(key: String, presets: List<Int>, legacy: Int): Int =
        sp.getInt(peerKey + videoMode + "/" + key, if (videoMode == 1) legacy else presets[videoMode])
    private fun saveVideo(key: String, value: Int) = sp.edit().putInt(peerKey + videoMode + "/" + key, value).apply()

    var maxEdge: Int
        get() = videoValue("edge", listOf(1280, 1920, 3840), sp.getInt("video_edge", if (legacyCustom)
            sp.getInt("max_edge", 1920) else listOf(1280, 1920, 7680)[legacyQuality])).coerceIn(640, 7680)
        set(value) = saveVideo("edge", value)
    var bitrate: Int
        get() = videoValue("kbps", listOf(2000, 4000, 16000), sp.getInt("video_kbps", if (legacyCustom)
            sp.getInt("bitrate_kbps", 8000) else listOf(1000, 4000, 8000)[legacyQuality])).coerceIn(500, 100000)
        set(value) = saveVideo("kbps", value)
    var fps: Int
        get() = videoValue("fps", listOf(60, 30, 60), sp.getInt("fps", 30)).let { if (it >= 60) 60 else 30 }
        set(value) = saveVideo("fps", value)
    var codecPref: Int
        get() = videoValue("codec", listOf(2, 2, 2), sp.getInt("codec_pref", 2)).coerceIn(0, 2)
        set(value) = saveVideo("codec", value)
    var encodingQuality: Int
        get() = videoValue("quality", listOf(0, 1, 2), legacyQuality).coerceIn(0, 2)
        set(value) = saveVideo("quality", value)

    /** 操作方式：true=触控板（相对移动），false=直接点击（绝对映射） */
    var touchpad: Boolean
        get() = sp.getBoolean(peerKey + "touchpad", sp.getBoolean("touchpad", true))
        set(v) = sp.edit().putBoolean(peerKey + "touchpad", v).apply()

    /** 开机自启：开机后保持信令在线，打开 App 就能立刻连 */
    var autostart: Boolean
        get() = sp.getBoolean("autostart", false)
        set(v) = sp.edit().putBoolean("autostart", v).apply()

    val deviceName: String
        get() = (Build.MODEL ?: "Android").let { m ->
            if (m.length > 24) m.substring(0, 24) else m
        }
}
