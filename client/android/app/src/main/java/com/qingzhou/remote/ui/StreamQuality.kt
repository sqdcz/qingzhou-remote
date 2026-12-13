package com.qingzhou.remote.ui

import android.app.AlertDialog
import android.content.Context
import android.preference.PreferenceManager
import android.view.ContextThemeWrapper
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.AlertDialog as ComposeAlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.layout.Box
import com.limelight.preferences.PreferenceConfiguration
import com.qingzhou.remote.R

private const val NextConnection = "画质修改在下次连接串流时生效。"
private const val Resolution = "list_resolution"
private const val Fps = "list_fps"
private const val Bitrate = "seekbar_bitrate_kbps"
private const val Codec = "video_format"

private data class QualityChoice(val value: String, val label: String = value)

private data class QualitySetting(
    val key: String,
    val label: String,
    val current: QualityChoice,
    val choices: List<QualityChoice>,
)

@Suppress("DEPRECATION")
private fun qualitySettings(context: Context): List<QualitySetting> {
    val prefs = PreferenceManager.getDefaultSharedPreferences(context)
    val config = PreferenceConfiguration.readPreferences(context)
    fun setting(key: String, label: String, value: String, choices: List<QualityChoice>): QualitySetting {
        val current = choices.firstOrNull { it.value == value } ?: QualityChoice(value)
        return QualitySetting(key, label, current, choices)
    }
    val resolutions = listOf(
        QualityChoice("640x360", "360p"), QualityChoice("854x480", "480p"),
        QualityChoice("1280x720", "720p"), QualityChoice("1920x1080", "1080p"),
        QualityChoice("2560x1440", "1440p"), QualityChoice("3840x2160", "4K"),
    )
    val frameRates = listOf(30, 60, 90, 120).map { QualityChoice("$it", "$it fps") }
    fun bitrateLabel(kbps: Int) = "${mbps(kbps)} Mbps"
    val bitrates = listOf(2, 4, 8, 12, 20, 35, 50, 80).map { QualityChoice("${it * 1000}", "$it Mbps") }
    val savedBitrate = prefs.getInt(Bitrate, prefs.getInt("seekbar_bitrate", 0) * 1000)
    val auto = QualityChoice("0", "自动 · ${bitrateLabel(PreferenceConfiguration.getDefaultBitrate(context))}")
    val currentBitrate = if (savedBitrate == 0) auto else QualityChoice("$savedBitrate", bitrateLabel(savedBitrate))
    val codecs = listOf(QualityChoice("auto", "自动"), QualityChoice("neverh265", "H.264"),
        QualityChoice("forceh265", "HEVC"), QualityChoice("forceav1", "AV1"))
    val codec = when (config.videoFormat) {
        PreferenceConfiguration.FormatOption.FORCE_H264 -> "neverh265"
        PreferenceConfiguration.FormatOption.FORCE_HEVC -> "forceh265"
        PreferenceConfiguration.FormatOption.FORCE_AV1 -> "forceav1"
        else -> "auto"
    }
    return listOf(
        setting(Resolution, "分辨率", "${config.width}x${config.height}", resolutions),
        setting(Fps, "帧率", "${config.fps}", frameRates),
        QualitySetting(Bitrate, "码率", currentBitrate, listOf(auto) + bitrates),
        setting(Codec, "编码", codec, codecs),
    )
}

@Suppress("DEPRECATION")
private fun saveQuality(context: Context, setting: QualitySetting, choice: QualityChoice) {
    val editor = PreferenceManager.getDefaultSharedPreferences(context).edit()
    if (setting.key == Bitrate) editor.putInt(setting.key, choice.value.toInt())
    else editor.putString(setting.key, choice.value)
    editor.apply()
}

@Composable
internal fun StreamQualityButton() {
    val context = LocalContext.current
    var open by remember { mutableStateOf(false) }
    TextButton(onClick = { open = true }) { Text("串流画质") }
    if (open) {
        var version by remember { mutableIntStateOf(0) }
        val settings = remember(context, version) { qualitySettings(context) }
        ComposeAlertDialog(
            onDismissRequest = { open = false },
            title = { Text("串流画质") },
            text = {
                Column(Modifier.heightIn(max = 360.dp).verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(NextConnection)
                    settings.forEach { setting ->
                        QualitySettingRow(setting) { choice ->
                            saveQuality(context, setting, choice)
                            version++
                        }
                    }
                }
            },
            confirmButton = { TextButton(onClick = { open = false }) { Text("完成") } },
        )
    }
}

@Composable
private fun QualitySettingRow(setting: QualitySetting, onSelect: (QualityChoice) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(setting.label, Modifier.weight(1f))
        Box {
            OutlinedButton(shape = ControlShape, onClick = { expanded = true }) { Text(setting.current.label) }
            DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
                setting.choices.forEach { choice ->
                    DropdownMenuItem(text = { Text(choice.label) }, onClick = {
                        expanded = false
                        onSelect(choice)
                    })
                }
            }
        }
    }
}

internal fun playbackQualityDialog(context: Context, show: (AlertDialog) -> Unit) {
    val settings = qualitySettings(context)
    val themed = ContextThemeWrapper(context, R.style.Theme_Qingzhou)
    val labels = settings.map { "${it.label} · ${it.current.label}" }.toTypedArray()
    show(AlertDialog.Builder(themed).setTitle("串流画质（下次连接生效）")
        .setItems(labels) { _, index ->
            val setting = settings[index]
            show(AlertDialog.Builder(themed).setTitle(setting.label)
                .setSingleChoiceItems(setting.choices.map { it.label }.toTypedArray(),
                    setting.choices.indexOfFirst { it.value == setting.current.value }) { dialog, choice ->
                    saveQuality(context, setting, setting.choices[choice])
                    dialog.dismiss()
                }
                .setNegativeButton("取消", null).create())
        }
        .setNegativeButton("关闭", null).create())
}
