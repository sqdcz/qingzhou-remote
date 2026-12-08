package com.qingzhou.remote

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.os.Build
import android.os.IBinder
import com.qingzhou.remote.core.Engine

/**
 * 常驻服务：保持信令在线。
 *
 * 开机自启之后，如果只拉起一个 Activity，用户锁屏/切走后系统很快就会回收，
 * 等于没启动。前台服务是 Android 上唯一被允许长期存活的形态，
 * 代价是必须显示一条常驻通知——这也是所有远程控制类 App 的共同做法
 * （用户能随时看到"它还在跑"，反而是好事）。
 */
class KeepAliveService : Service() {

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        startForeground(NOTI_ID, buildNotification())

        val prefs = Prefs(this)
        val plan = prefs.nodePlan
        val server = plan.registration()
        if (server.isNotBlank()) {
            Engine.instance.start(server, prefs.deviceId, prefs.deviceName, filesDir.absolutePath, noBackupFilesDir.absolutePath, plan.lockedSignal, plan.forcedRelay, plan.mode == "automatic")
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // 被系统杀掉后自动重建：自启的意义就在这里
        return START_STICKY
    }

    private fun buildNotification(): Notification {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val mgr = getSystemService(NotificationManager::class.java)
            if (mgr.getNotificationChannel(CHANNEL) == null) {
                mgr.createNotificationChannel(
                    NotificationChannel(CHANNEL, "轻舟远程", NotificationManager.IMPORTANCE_MIN).apply {
                        description = "保持与服务器的连接"
                        setShowBadge(false)
                    }
                )
            }
        }
        val open = PendingIntent.getActivity(
            this, 0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val b = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return b
            .setContentTitle("轻舟远程正在待命")
            .setContentText("点开即可连接电脑")
            .setSmallIcon(android.R.drawable.stat_sys_upload_done)
            .setContentIntent(open)
            .setOngoing(true)
            .build()
    }

    companion object {
        private const val CHANNEL = "qz_keepalive"
        private const val NOTI_ID = 1001
    }
}
