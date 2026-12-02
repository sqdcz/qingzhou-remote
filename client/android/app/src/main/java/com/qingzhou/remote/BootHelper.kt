package com.qingzhou.remote

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager

/**
 * 开机自启的开关。
 *
 * Android 上没有"注册表 Run 键"这种一行搞定的事，但有个更干净的等价物：
 * **启用/禁用开机广播接收器**。
 *
 * `setComponentEnabledSetting` 让组件在系统层面不可见，BootReceiver 就收不到
 * BOOT_COMPLETED，等于彻底关掉自启；启用后又恢复。比"收到广播再判断开关"
 * 更可靠——后者在某些国产 ROM 上会被当成自启行为拦掉。
 */
object BootHelper {
    fun setEnabled(ctx: Context, on: Boolean) {
        val c = ComponentName(ctx, BootReceiver::class.java)
        val state = if (on) {
            PackageManager.COMPONENT_ENABLED_STATE_ENABLED
        } else {
            PackageManager.COMPONENT_ENABLED_STATE_DISABLED
        }
        runCatching {
            ctx.packageManager.setComponentEnabledSetting(
                c, state, PackageManager.DONT_KILL_APP
            )
        }
    }

    fun isEnabled(ctx: Context): Boolean {
        val c = ComponentName(ctx, BootReceiver::class.java)
        val s = runCatching {
            ctx.packageManager.getComponentEnabledSetting(c)
        }.getOrDefault(PackageManager.COMPONENT_ENABLED_STATE_DEFAULT)
        return s != PackageManager.COMPONENT_ENABLED_STATE_DISABLED
    }
}
