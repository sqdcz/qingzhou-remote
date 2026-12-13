package com.qingzhou.remote.ui

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.IBinder
import android.os.SystemClock
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

internal sealed interface AndroidUpdateStatus {
    data object Idle : AndroidUpdateStatus
    data class Downloading(val update: AndroidUpdate, val progress: Int = 0) : AndroidUpdateStatus
    data class Ready(val update: AndroidUpdate) : AndroidUpdateStatus
    data object Cancelled : AndroidUpdateStatus
    data object Failed : AndroidUpdateStatus
}

internal class AndroidUpdateService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val notifications get() = getSystemService(NotificationManager::class.java)
    private var download: Job? = null
    private var lastStartId = 0

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStartId = startId
        if (intent?.action == CANCEL) {
            if (download == null) stopSelf(startId) else download?.cancel()
            return START_NOT_STICKY
        }
        if (download != null) return START_NOT_STICKY

        val candidate = intent?.readUpdate()
        if (candidate == null) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        notifications.createNotificationChannel(
            NotificationChannel(PROGRESS_CHANNEL, "软件下载", NotificationManager.IMPORTANCE_LOW),
        )
        notifications.createNotificationChannel(
            NotificationChannel(RESULT_CHANNEL, "软件更新结果", NotificationManager.IMPORTANCE_DEFAULT),
        )
        notifications.cancel(RESULT_ID)
        startForeground(PROGRESS_ID, progressNotification(candidate, 0))
        mutableStatus.value = AndroidUpdateStatus.Downloading(candidate)
        download = scope.launch {
            try {
                var lastNotification = SystemClock.elapsedRealtime()
                AndroidUpdater.prepare(this@AndroidUpdateService, candidate) { percent ->
                    val previous = mutableStatus.value as? AndroidUpdateStatus.Downloading
                    if (previous?.progress != percent) {
                        mutableStatus.value = AndroidUpdateStatus.Downloading(candidate, percent)
                        val now = SystemClock.elapsedRealtime()
                        if (percent == 0 || percent == 100 || now - lastNotification >= 500) {
                            notifySafely(PROGRESS_ID, progressNotification(candidate, percent))
                            lastNotification = now
                        }
                    }
                }
                coroutineContext.ensureActive()
                mutableStatus.value = AndroidUpdateStatus.Ready(candidate)
                val install = PendingIntent.getActivity(this@AndroidUpdateService, RESULT_ID,
                    AndroidUpdateInstallActivity.intent(this@AndroidUpdateService, candidate),
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
                notifySafely(RESULT_ID, NotificationCompat.Builder(this@AndroidUpdateService, RESULT_CHANNEL)
                    .setSmallIcon(android.R.drawable.stat_sys_download_done)
                    .setContentTitle("轻舟 ${candidate.version} 更新已就绪")
                    .setContentText("点按打开系统安装界面")
                    .setContentIntent(install)
                    .setAutoCancel(true)
                    .build())
            } catch (e: CancellationException) {
                mutableStatus.value = AndroidUpdateStatus.Cancelled
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "Unable to prepare app update", e)
                mutableStatus.value = AndroidUpdateStatus.Failed
                notifySafely(RESULT_ID, NotificationCompat.Builder(this@AndroidUpdateService, RESULT_CHANNEL)
                    .setSmallIcon(android.R.drawable.stat_notify_error)
                    .setContentTitle("轻舟更新失败")
                    .setContentText("请返回应用重试下载")
                    .setAutoCancel(true)
                    .build())
            } finally {
                download = null
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf(lastStartId)
            }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    private fun progressNotification(update: AndroidUpdate, percent: Int): Notification {
        val cancel = PendingIntent.getService(this, PROGRESS_ID, cancelIntent(this), PendingIntent.FLAG_IMMUTABLE)
        return NotificationCompat.Builder(this, PROGRESS_CHANNEL)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle("正在更新轻舟 ${update.version}")
            .setContentText(if (percent == 100) "正在校验安装包…" else "正在下载 $percent%")
            .setProgress(100, percent, percent == 100)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(android.R.drawable.ic_menu_close_clear_cancel, "取消下载", cancel)
            .build()
    }

    private fun notifySafely(id: Int, notification: Notification) {
        try {
            notifications.notify(id, notification)
        } catch (e: SecurityException) {
            Log.d(TAG, "Update notification unavailable", e)
        }
    }

    companion object {
        private const val TAG = "AndroidUpdateService"
        private const val PROGRESS_CHANNEL = "app_update_download"
        private const val RESULT_CHANNEL = "app_update_result"
        private const val PROGRESS_ID = 13029
        private const val RESULT_ID = 13030
        private const val CANCEL = "com.qingzhou.remote.CANCEL_UPDATE"
        private val mutableStatus = MutableStateFlow<AndroidUpdateStatus>(AndroidUpdateStatus.Idle)
        val status = mutableStatus.asStateFlow()

        fun start(context: Context, update: AndroidUpdate) {
            ContextCompat.startForegroundService(context, Intent(context, AndroidUpdateService::class.java).putUpdate(update))
        }

        fun invalidate(update: AndroidUpdate) {
            mutableStatus.compareAndSet(AndroidUpdateStatus.Ready(update), AndroidUpdateStatus.Failed)
        }

        fun cancel(context: Context) {
            context.startService(cancelIntent(context))
        }

        private fun cancelIntent(context: Context) = Intent(context, AndroidUpdateService::class.java).setAction(CANCEL)
    }
}

internal fun Intent.putUpdate(update: AndroidUpdate): Intent = apply {
    putExtra("version", update.version)
    putExtra("url", update.uri.toASCIIString())
    putExtra("size", update.size)
    putExtra("sha256", update.hash)
}

internal fun Intent.readUpdate(): AndroidUpdate? = runCatching {
    val version = requireNotNull(getStringExtra("version"))
    val uri = UpdatePolicy.officialUrl(requireNotNull(getStringExtra("url")))
    val size = getLongExtra("size", -1)
    val hash = requireNotNull(getStringExtra("sha256"))
    UpdatePolicy.validateMetadata(size, hash)
    AndroidUpdate(version, uri, size, hash)
}.getOrNull()
