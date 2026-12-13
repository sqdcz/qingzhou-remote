package com.qingzhou.remote.ui

import android.os.SystemClock
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import java.net.URI
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal const val OFFICIAL_ACCOUNT_URL = "https://xn--eprp19h.xn--0iv.gay"

internal fun hasEmailLoginScope(scope: String): Boolean = DIRECTORY_SCOPE in scope.split(' ') && hasSyncScope(scope)

internal class EmailLoginChallenge private constructor(
    val origin: URI,
    val value: String,
    private val issuedAt: Long,
    private val lifetimeMs: Long,
) {
    fun remainingMs(now: Long): Long = (lifetimeMs - (now - issuedAt)).coerceAtLeast(0)

    fun isExpired(now: Long): Boolean = remainingMs(now) == 0L

    companion object {
        fun fromResponse(origin: URI, value: String, expiresIn: Long, now: Long): EmailLoginChallenge {
            require(value.isNotBlank() && expiresIn > 0) { "账号服务返回了无效的邮件登录请求" }
            return EmailLoginChallenge(origin, value, now, TimeUnit.SECONDS.toMillis(expiresIn))
        }
    }
}

@Composable
internal fun AccountEmailLogin(directory: AccountDirectory) {
    val scope = rememberCoroutineScope()
    var origin by rememberSaveable { mutableStateOf(directory.origin.ifBlank { OFFICIAL_ACCOUNT_URL }) }
    var email by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    var challenge by remember { mutableStateOf<EmailLoginChallenge?>(null) }
    var status by remember { mutableStateOf("") }

    fun expireCode() {
        challenge = null
        code = ""
        status = "验证码已过期，请重新发送。"
    }

    LaunchedEffect(challenge) {
        val sent = challenge ?: return@LaunchedEffect
        delay(sent.remainingMs(SystemClock.elapsedRealtime()))
        if (challenge === sent) expireCode()
    }

    OutlinedTextField(origin, {
        origin = it
        status = ""
    }, Modifier.fillMaxWidth(),
        enabled = !directory.busy && challenge == null, singleLine = true,
        label = { Text("账号网关") }, placeholder = { Text("https://gateway.example.org") })
    TextButton(enabled = !directory.busy && challenge == null, onClick = {
        origin = OFFICIAL_ACCOUNT_URL
        status = ""
    }) { Text("官方 HTTPS") }
    OutlinedTextField(email, { email = it }, Modifier.fillMaxWidth(),
        enabled = !directory.busy && challenge == null, singleLine = true,
        label = { Text("邮箱") }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email))

    val sent = challenge
    if (sent == null) {
        Button(shape = ControlShape, enabled = !directory.busy && origin.isNotBlank() && email.isNotBlank(), onClick = {
            val base = runCatching { accountOrigin(origin) }.getOrNull()
            if (base == null) {
                status = "请输入有效的 HTTPS 网关地址。"
                return@Button
            }
            scope.launch {
                directory.perform({ status = it }) {
                    try {
                        challenge = directory.requestEmailLogin(base, email)
                        status = "请输入邮件中的验证码。"
                    } catch (e: AccountError) {
                        status = when {
                            e.status == 429 -> "请求过于频繁，请稍后重试。"
                            e.status in listOf(404, 405, 501) -> "此网关未提供客户端邮箱登录，请联系管理员升级。"
                            e.status == 503 -> "邮件服务暂不可用，请稍后重试。"
                            e.reason == "invalid_email" -> "请输入有效的邮箱地址。"
                            else -> "暂时无法发送验证码，请检查邮箱地址或稍后重试。"
                        }
                    }
                }
            }
        }) { Text("发送邮件验证码") }
    } else {
        OutlinedTextField(code, { code = it }, Modifier.fillMaxWidth(), enabled = !directory.busy, singleLine = true,
            label = { Text("邮件验证码") }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii))
        Button(shape = ControlShape, enabled = !directory.busy && code.isNotBlank(), onClick = {
            scope.launch {
                directory.perform({ status = it }) {
                    try {
                        directory.verifyEmailLogin(sent, code)
                    } catch (e: AccountError) {
                        when {
                            e.reason == "challenge_expired" || e.status == 410 -> expireCode()
                            e.reason == "session_limit" -> status = "会话数已达上限，请在已登录的客户端撤销一个会话后重试。"
                            e.status == 429 -> status = "请求过于频繁，请稍后重试。"
                            e.status in listOf(400, 401, 403, 422) -> status = "验证码无效，请检查后重试，或重新发送。"
                            else -> status = "暂时无法验证，请稍后重试。"
                        }
                    }
                }
            }
        }) { Text("登录") }
        TextButton(enabled = !directory.busy, onClick = {
            challenge = null
            code = ""
            status = ""
        }) { Text("重新发送或修改邮箱") }
    }
    if (status.isNotEmpty()) Text(status, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
}
