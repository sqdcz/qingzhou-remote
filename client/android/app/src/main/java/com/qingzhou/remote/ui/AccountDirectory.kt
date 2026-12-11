package com.qingzhou.remote.ui

import android.content.Context
import android.os.SystemClock
import android.util.AtomicFile
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import com.qingzhou.remote.NodePlan
import kotlinx.coroutines.CancellationException
import androidx.compose.runtime.*
import java.io.File
import java.net.HttpURLConnection
import java.net.URI
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

internal fun accountOrigin(input: String): URI {
    val uri = URI(input.trim())
    require(uri.host != null && uri.userInfo == null && uri.rawQuery == null && uri.rawFragment == null &&
        uri.rawPath.orEmpty().trimEnd('/').isEmpty() && uri.port in -1..65535 && uri.port != 0 &&
        (uri.scheme == "https" || (uri.scheme == "http" && uri.host in listOf("localhost", "127.0.0.1", "[::1]")))) {
        "请输入账号网关的 HTTPS 地址"
    }
    return URI(uri.scheme, null, uri.host, uri.port, "/", null, null)
}

internal fun verificationPage(base: URI, path: String): URI {
    val page = base.resolve(path)
    require(page.scheme == base.scheme && page.rawAuthority == base.rawAuthority && page.userInfo == null) {
        "授权页面必须与网关同源"
    }
    return page
}

internal data class DirectoryDevice(val id: String, val name: String, val platform: String, val online: Boolean, val lastSeen: Long)
internal data class TailDevice(val name: String, val addresses: List<String>, val os: String)
internal const val DIRECTORY_SCOPE = "devices:read"
internal const val PROFILE_SCOPE = "profiles:sync"

internal fun hasSyncScope(scope: String): Boolean = PROFILE_SCOPE in scope.split(' ')

internal data class AccountProfile(val revision: Long, val plan: NodePlan?)
internal data class AccountSession(val id: String, val createdAt: Long, val expiresAt: Long, val current: Boolean, val scope: String)
internal class AccountError(val status: Int, val reason: String) : Exception("账号服务返回 HTTP $status") {
    val revisionConflict get() = status == 409 && reason == "revision_conflict"
}

private fun JSONObject.accountProfile(): AccountProfile {
    val revision = getLong("revision")
    val profile = if (get("profile") == JSONObject.NULL) null else getJSONObject("profile")
    check(revision >= 0 && (revision == 0L) == (profile == null)) { "服务器节点版本无效" }
    return AccountProfile(revision, profile?.let { NodePlan.imported(it.toString()) })
}

internal class AccountDirectory(context: Context) {
    private val file = AtomicFile(File(context.noBackupFilesDir, "account-directory.enc"))
    private fun key(): SecretKey {
        val alias = "qingzhou-account-v1"
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(alias, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
        return generator.generateKey()
    }
    private val saved = runCatching {
        val bytes = file.readFully()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, bytes, 0, 12))
        JSONObject(cipher.doFinal(bytes, 12, bytes.size - 12).decodeToString())
    }.getOrElse { JSONObject() }
    var origin by mutableStateOf(saved.optString("origin"))
        private set
    var account by mutableStateOf(saved.optString("account"))
        private set
    var token by mutableStateOf(saved.optString("token"))
        private set
    var scope by mutableStateOf(saved.optString("scope", DIRECTORY_SCOPE))
        private set
    val hasSyncGrant get() = hasSyncScope(scope)
    var sessions by mutableStateOf<List<AccountSession>?>(null)
        private set
    var deviceCode by mutableStateOf(saved.optString("deviceCode"))
        private set
    var userCode by mutableStateOf(saved.optString("userCode"))
        private set
    var browserUrl by mutableStateOf(saved.optString("browserUrl"))
        private set
    var expires by mutableLongStateOf(saved.optLong("expires"))
        private set
    var interval by mutableLongStateOf(saved.optLong("interval", 5))
        private set
    var devices by mutableStateOf(emptyList<DirectoryDevice>())
        private set
    var tailDevices by mutableStateOf(emptyList<TailDevice>())
        private set
    var tailStatus by mutableStateOf("")
        private set
    var notice by mutableStateOf("")
    var busy by mutableStateOf(false)

    private fun savedState() = JSONObject().put("origin", origin).put("account", account).put("token", token)
        .put("deviceCode", deviceCode).put("userCode", userCode).put("browserUrl", browserUrl)
        .put("expires", expires).put("interval", interval).put("scope", scope)

    private fun persist(json: JSONObject = savedState()) {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val sealedBytes = cipher.iv + cipher.doFinal(json.toString().toByteArray())
        val out = file.startWrite()
        try { out.write(sealedBytes); file.finishWrite(out) }
        catch (e: Exception) { file.failWrite(out); throw e }
    }

    private suspend fun request(base: URI, path: String, data: JSONObject? = null, bearer: String = ""): JSONObject = withContext(Dispatchers.IO) {
        val conn = base.resolve(path).toURL().openConnection() as HttpURLConnection
        try {
            conn.instanceFollowRedirects = false
            conn.connectTimeout = 8000
            conn.readTimeout = 8000
            if (bearer.isNotEmpty()) conn.setRequestProperty("Authorization", "Bearer $bearer")
            if (data != null) {
                conn.requestMethod = "POST"
                conn.doOutput = true
                conn.setRequestProperty("Content-Type", "application/json")
                conn.outputStream.use { it.write(data.toString().toByteArray()) }
            }
            val status = conn.responseCode
            if (status !in 200..299) {
                val error = conn.errorStream?.bufferedReader()?.use { it.readText() }.orEmpty()
                throw AccountError(status, runCatching { JSONObject(error).optString("error") }.getOrDefault(""))
            }
            JSONObject(conn.inputStream.bufferedReader().use { it.readText() })
        } finally { conn.disconnect() }
    }

    suspend fun start(input: String) {
        val base = accountOrigin(input)
        val result = request(base, "account/device/start", JSONObject().put("scope", "$DIRECTORY_SCOPE $PROFILE_SCOPE"))
        val url = verificationPage(base, result.getString("verification_uri"))
        val code = result.getString("device_code")
        val display = result.getString("user_code")
        origin = base.toString()
        browserUrl = url.toASCIIString()
        userCode = display
        expires = System.currentTimeMillis() + result.getLong("expires_in").coerceIn(1, 3600) * 1000
        interval = result.optLong("interval", 5).coerceIn(1, 120)
        deviceCode = code
        notice = ""
        persist()
    }

    suspend fun requestEmailLogin(email: String): EmailLoginChallenge {
        check(token.isEmpty() && deviceCode.isEmpty())
        val result = request(officialAccountOrigin, "account/login/email/request", JSONObject().put("email", email.trim()))
        return EmailLoginChallenge.fromResponse(result.getString("challenge"), result.getLong("expires_in"), SystemClock.elapsedRealtime())
    }

    suspend fun verifyEmailLogin(challenge: EmailLoginChallenge, code: String) {
        check(token.isEmpty() && deviceCode.isEmpty())
        if (challenge.isExpired(SystemClock.elapsedRealtime())) throw AccountError(400, "challenge_expired")
        val partial = JSONObject().put("challenge", challenge.value).put("code", code.trim())
        val response = request(officialAccountOrigin, "account/login/email/verify", partial)
        saveSession(officialAccountOrigin, response, requireEmailScope = true)
    }

    suspend fun poll(code: String) {
        val base = accountOrigin(origin)
        val response = request(base, "account/device/token", JSONObject().put("device_code", code))
        if (code != deviceCode) return
        saveSession(base, response)
    }

    private fun saveSession(base: URI, response: JSONObject, requireEmailScope: Boolean = false) {
        val name = response.getString("account")
        val access = response.getString("access_token")
        check(name.isNotBlank() && access.isNotBlank()) { "账号服务返回了空会话" }
        check(response.optString("token_type", "Bearer").equals("Bearer", ignoreCase = true)) { "账号服务返回了未知会话类型" }
        val grant = response.optString("scope", DIRECTORY_SCOPE)
        check(!requireEmailScope || hasEmailLoginScope(grant)) { "账号服务返回了无效的邮件登录权限" }
        persist(savedState().put("origin", base.toString()).put("account", name).put("token", access).put("scope", grant)
            .put("deviceCode", "").put("userCode", "").put("browserUrl", "").put("expires", 0))
        origin = base.toString()
        account = name
        scope = grant
        resetDeviceChallenge()
        token = access
        notice = ""
    }

    private fun resetDeviceChallenge() {
        deviceCode = ""
        userCode = ""
        browserUrl = ""
        expires = 0
    }

    fun clearChallenge() {
        resetDeviceChallenge()
        persist()
    }

    suspend fun refresh() {
        val access = token
        val result = request(accountOrigin(origin), "account/devices", bearer = access)
        val rows = result.getJSONArray("devices")
        check(result.getString("account") == account) { "设备列表账号不匹配" }
        val loaded = List(rows.length()) { index -> rows.getJSONObject(index).let {
            DirectoryDevice(it.getString("id"), it.optString("name"), it.optString("platform"), it.optBoolean("online"), it.optLong("last_seen"))
        } }
        if (token != access) return
        devices = loaded
        notice = ""
        try {
            val tail = request(accountOrigin(origin), "account/tailscale/devices", bearer = access)
            if (access != token) return
            val entries = tail.getJSONArray("devices")
            tailDevices = if (!tail.getBoolean("configured")) emptyList() else List(entries.length()) { i ->
                val entry = entries.getJSONObject(i)
                val addresses = entry.getJSONArray("addresses")
                TailDevice(entry.getString("name"), List(addresses.length()) { addresses.getString(it) }, entry.optString("os"))
            }
            tailStatus = when {
                !tail.getBoolean("configured") -> "管理员尚未绑定此账号的设备来源。"
                tailDevices.isEmpty() -> "暂无已绑定设备。"
                else -> ""
            }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) {
            if (access != token) return
            tailDevices = emptyList()
            if (e is AccountError && e.status == 401) throw e
            tailStatus = "Tailscale 设备来源暂不可用。"
        }
    }

    suspend fun loadProfile(): AccountProfile =
        request(accountOrigin(origin), "account/profile", bearer = token).accountProfile()

    suspend fun uploadProfile(plan: NodePlan, baseRevision: Long): AccountProfile {
        val profile = JSONObject(plan.exportProfile())
        val body = JSONObject().put("base_revision", baseRevision).put("profile", profile)
        return request(accountOrigin(origin), "account/profile", body, token).accountProfile()
    }

    suspend fun loadSessions() {
        val access = token
        val rows = request(accountOrigin(origin), "account/sessions", bearer = access).getJSONArray("sessions")
        val loaded = List(rows.length()) { index -> rows.getJSONObject(index).let {
            AccountSession(it.getString("id"), it.getLong("created_at"), it.getLong("expires_at"),
                it.getBoolean("current"), it.getString("scope"))
        } }
        if (token == access) sessions = loaded
    }

    suspend fun revokeSession(session: AccountSession): Boolean {
        val access = token
        val revoked = try {
            val response = request(accountOrigin(origin), "account/sessions/revoke",
                JSONObject().put("session_id", session.id), access)
            check(response.getBoolean("ok")) { "服务器未确认撤销" }
            true
        } catch (e: AccountError) {
            if (e.status != 404 || e.reason != "session_not_found" || session.current) throw e
            false
        }
        if (token != access) return revoked
        if (session.current) {
            clearLogin()
            notice = "此会话已撤销，本机已退出。"
        } else {
            sessions = sessions?.filterNot { it.id == session.id }
        }
        return revoked
    }

    suspend fun logout() {
        val access = token
        val base = accountOrigin(origin)
        clearLogin()
        try {
            check(request(base, "account/logout", JSONObject(), access).getBoolean("ok")) { "服务器未确认撤销" }
            notice = "已退出账号。"
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) {
            if (e !is AccountError || e.status != 401) notice = "本机已退出，服务器尚未确认撤销。"
        }
    }

    fun clearLogin() {
        token = ""
        account = ""
        scope = DIRECTORY_SCOPE
        sessions = null
        devices = emptyList()
        tailDevices = emptyList()
        tailStatus = ""
        clearChallenge()
    }
}
