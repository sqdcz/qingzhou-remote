package com.qingzhou.remote

import java.net.URI
import java.net.URLDecoder
import java.net.URLEncoder
import java.util.Locale

internal enum class WebProvider(val title: String) { OSMIUM("Osmium"), CROSSDESK("CrossDesk") }

/** Nodes and bundled control code run on separate secure origins. Remote logins keep their own origin. */
internal data class ProviderTarget private constructor(val provider: WebProvider, val page: URI, val assetsDirectory: String?) {
    val managesNodes get() = assetsDirectory == "nodes"

    fun allowsNavigation(url: String): Boolean {
        val candidate = parse(url) ?: return false
        return candidate.scheme.equals("https", true) && candidate.rawUserInfo == null &&
            page.host.equals(candidate.host, true) && port(page) == port(candidate)
    }

    fun asset(url: String): String? {
        val directory = assetsDirectory ?: return null
        if (!allowsNavigation(url)) return null
        val path = URI(url).path ?: return null
        if (!path.startsWith("/providers/$directory/") || !path.split('/').drop(1).all { SEGMENT.matches(it) && it != "." && it != ".." }) return null
        return path.removePrefix("/providers/")
    }

    fun selected(url: String): ProviderTarget? {
        if (!managesNodes) return null
        val uri = parse(url) ?: return null
        if (provider == WebProvider.OSMIUM) return if (!allowsNavigation(url)) remoteOsmium(uri) else null
        if (!allowsNavigation(url)) return null
        if (uri.rawPath != "/providers/crossdesk/index.html" || uri.rawQuery != null) return null
        val params = uri.rawFragment.orEmpty().split('&')
        val modes = params.filter { it.startsWith("mode=") }
        if (modes.size > 1 || modes.any { it != "mode=parallel" && it != "mode=sequential" }) return null
        val servers = params - modes.toSet()
        if (servers.size !in 1..32) return null
        val nodes = mutableListOf<String>()
        for (param in servers) {
            if (!param.startsWith("server=")) return null
            val value = runCatching { URLDecoder.decode(param.substringAfter('='), "UTF-8") }.getOrNull() ?: return null
            val node = parse(value) ?: return null
            if (!endpoint(node, "wss")) return null
            nodes += "server=" + URLEncoder.encode(node.toASCIIString(), "UTF-8")
        }
        return ProviderTarget(WebProvider.CROSSDESK,
            URI("https://crossdesk.qingzhou.invalid/providers/crossdesk/index.html#" + (nodes + modes).joinToString("&")), "crossdesk")
    }

    companion object {
        private val SEGMENT = Regex("[A-Za-z0-9_.-]+")
        private fun parse(url: String) = runCatching { URI(url) }.getOrNull()
        private fun port(uri: URI) = if (uri.port == -1) 443 else uri.port
        private fun endpoint(uri: URI, scheme: String) = uri.scheme.equals(scheme, true) &&
            uri.host != null && !uri.host.endsWith(".invalid", true) && uri.rawUserInfo == null &&
            uri.rawQuery == null && uri.rawFragment == null && uri.port in -1..65535 && uri.port != 0

        fun nodes(provider: WebProvider) = ProviderTarget(provider, URI("https://nodes.qingzhou.invalid/providers/nodes/index.html#" +
            provider.name.lowercase(Locale.ROOT)), "nodes")

        private fun remoteOsmium(uri: URI): ProviderTarget? = if (endpoint(uri, "https"))
            ProviderTarget(WebProvider.OSMIUM, uri, null) else null
    }
}
