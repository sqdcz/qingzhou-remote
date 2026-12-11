package com.qingzhou.remote

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.IBinder
import android.util.Log
import com.qingzhou.remote.core.Engine
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Holds the process for a connected controller session or opted-in boot standby. */
class KeepAliveService : Service() {
    private var bootStandby = false
    private var sessionObserver: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val prefs = Prefs(this)
        val engine = Engine.instance
        val startStandby = intent?.action != ACTION_SESSION && prefs.autostart
        bootStandby = (bootStandby || startStandby) && prefs.autostart
        var shownConnected = engine.inSession.value
        startForeground(NOTI_ID, buildNotification(shownConnected))

        if (startStandby && !shownConnected) {
            val plan = prefs.nodePlan
            val server = plan.registration()
            if (server.isNotBlank()) {
                engine.start(server, prefs.deviceId, prefs.deviceName, filesDir.absolutePath, noBackupFilesDir.absolutePath, plan.lockedSignal, plan.forcedRelay, plan.mode == "automatic")
            }
        }

        sessionObserver?.cancel()
        if (!shownConnected && !bootStandby) {
            stopSelfResult(startId)
            return START_NOT_STICKY
        }
        sessionObserver = CoroutineScope(Dispatchers.Main.immediate).launch {
            engine.inSession.collect { connected ->
                if (!connected && !(bootStandby && prefs.autostart)) {
                    stopSelfResult(startId)
                } else if (connected != shownConnected) {
                    shownConnected = connected
                    getSystemService(NotificationManager::class.java)
                        .notify(NOTI_ID, buildNotification(connected))
                }
            }
        }
        return if (bootStandby) START_STICKY else START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        val engine = Engine.instance
        if (engine.inSession.value) engine.disconnect()
        if (!(bootStandby && Prefs(this).autostart)) stopSelf()
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        sessionObserver?.cancel()
        super.onDestroy()
    }

    private fun buildNotification(connected: Boolean): Notification {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val mgr = getSystemService(NotificationManager::class.java)
            if (mgr.getNotificationChannel(CHANNEL) == null) {
                mgr.createNotificationChannel(
                    NotificationChannel(CHANNEL, "轻舟远程", NotificationManager.IMPORTANCE_LOW).apply {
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
            .setContentTitle(if (connected) "轻舟远程会话进行中" else "轻舟远程正在待命")
            .setContentText(if (connected) "点按返回远程会话" else "点开即可连接电脑")
            .setSmallIcon(android.R.drawable.stat_sys_upload_done)
            .setContentIntent(open)
            .setOngoing(true)
            .build()
    }

    companion object {
        private const val CHANNEL = "qz_keepalive"
        private const val NOTI_ID = 1001
        private const val ACTION_SESSION = "com.qingzhou.remote.ACTIVE_SESSION"

        internal fun keepSession(context: Context) {
            try {
                context.startForegroundService(Intent(context, KeepAliveService::class.java).setAction(ACTION_SESSION))
            } catch (error: IllegalStateException) {
                Log.w("QZ-Session", "Foreground session start was denied", error)
            } catch (error: SecurityException) {
                Log.w("QZ-Session", "Foreground session permission was denied", error)
            }
        }
    }
}
