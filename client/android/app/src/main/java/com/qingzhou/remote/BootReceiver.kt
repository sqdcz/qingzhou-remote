package com.qingzhou.remote

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build

/**
 * 开机后把服务拉起来。
 *
 * 这个 Receiver 默认是**禁用**的（`android:enabled="false"`），
 * 用户在设置里打开"开机自启"时才由 [BootHelper] 启用。
 * 这样没开自启的用户，系统连广播都不会投给它，零开销。
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        val action = intent.action ?: return
        if (action != Intent.ACTION_BOOT_COMPLETED &&
            action != Intent.ACTION_MY_PACKAGE_REPLACED &&
            action != "android.intent.action.QUICKBOOT_POWERON"
        ) {
            return
        }
        val prefs = Prefs(ctx)
        if (!prefs.autostart) return

        val svc = Intent(ctx, KeepAliveService::class.java)
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                ctx.startForegroundService(svc)
            } else {
                ctx.startService(svc)
            }
        }
    }
}
