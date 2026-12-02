package com.qingzhou.remote

import android.content.Context
import android.os.Build
import java.security.SecureRandom

/**
 * 本地偏好：设备 ID、服务器地址、开机自启开关。
 *
 * 设备 ID 是 9 位数字，和桌面端同一规则（保留前导零，所以存字符串）。
 * 一旦生成就不再变——换了 ID 对方就找不到你了。
 */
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

    var server: String
        get() = sp.getString("server", "") ?: ""
        set(v) = sp.edit().putString("server", v).apply()

    /** 上次连过的对方，进首页自动填上，省得每次输 */
    var lastPeer: String
        get() = sp.getString("last_peer", "") ?: ""
        set(v) = sp.edit().putString("last_peer", v).apply()

    var lastPwd: String
        get() = sp.getString("last_pwd", "") ?: ""
        set(v) = sp.edit().putString("last_pwd", v).apply()

    /** 开机自启：开机后保持信令在线，打开 App 就能立刻连 */
    var autostart: Boolean
        get() = sp.getBoolean("autostart", false)
        set(v) = sp.edit().putBoolean("autostart", v).apply()

    val deviceName: String
        get() = (Build.MODEL ?: "Android").let { m ->
            if (m.length > 24) m.substring(0, 24) else m
        }
}
