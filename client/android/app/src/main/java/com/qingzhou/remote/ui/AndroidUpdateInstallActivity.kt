package com.qingzhou.remote.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.util.Log
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.FileProvider
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

internal class AndroidUpdateInstallActivity : ComponentActivity() {
    private val permission = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        if (packageManager.canRequestPackageInstalls()) install()
        else finish()
    }
    private var requestingPermission = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        requestingPermission = savedInstanceState?.getBoolean("requestingPermission") == true
        if (intent.readUpdate() == null) {
            finish()
        } else if (!requestingPermission) {
            if (packageManager.canRequestPackageInstalls()) {
                install()
            } else {
                try {
                    requestingPermission = true
                    permission.launch(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName")))
                } catch (e: Exception) {
                    Log.w(TAG, "Unable to open app installation settings", e)
                    fail("无法打开安装权限设置。")
                }
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        outState.putBoolean("requestingPermission", requestingPermission)
        super.onSaveInstanceState(outState)
    }

    private fun install() {
        requestingPermission = false
        val update = intent.readUpdate() ?: return finish()
        lifecycleScope.launch {
            val file = try {
                AndroidUpdater.verifiedApk(this@AndroidUpdateInstallActivity, update)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "Unable to validate cached app update", e)
                AndroidUpdateService.invalidate(update)
                fail("更新安装包不可用，请返回轻舟重新下载。")
                return@launch
            }
            try {
                val uri = FileProvider.getUriForFile(this@AndroidUpdateInstallActivity, "$packageName.files", file)
                startActivity(Intent(Intent.ACTION_VIEW).apply {
                    setDataAndType(uri, "application/vnd.android.package-archive")
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                })
                finish()
            } catch (e: Exception) {
                Log.w(TAG, "Unable to open the system installer", e)
                fail("无法打开系统安装界面。")
            }
        }
    }

    private fun fail(message: String) {
        Toast.makeText(this, message, Toast.LENGTH_LONG).show()
        finish()
    }

    companion object {
        private const val TAG = "AndroidUpdateInstaller"

        fun intent(context: Context, update: AndroidUpdate): Intent =
            Intent(context, AndroidUpdateInstallActivity::class.java).putUpdate(update)
    }
}
