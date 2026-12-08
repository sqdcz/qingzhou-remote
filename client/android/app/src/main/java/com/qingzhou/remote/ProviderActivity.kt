package com.qingzhou.remote

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.os.Bundle
import android.webkit.CookieManager
import android.webkit.MimeTypeMap
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.LinearLayout
import android.widget.Toast
import java.io.ByteArrayInputStream

class ProviderActivity : Activity() {
    private var browser: WebView? = null

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val provider = WebProvider.values().find { it.name == intent.getStringExtra("provider") }
        val manager = provider?.let(ProviderTarget::nodes)
        val target = if (intent.hasExtra("selection")) manager?.selected(intent.getStringExtra("selection").orEmpty()) else manager
        if (provider == null || target == null) { finish(); return }
        val layout = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        layout.addView(Button(this).apply {
            text = if (target.managesNodes) "返回设置" else "关闭 ${target.provider.title} 会话"
            setOnClickListener { finish() }
        })
        val web = WebView(this)
        browser = web
        layout.addView(web, LinearLayout.LayoutParams(-1, 0, 1f))
        setContentView(layout)
        web.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            allowFileAccess = false
            allowContentAccess = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            mediaPlaybackRequiresUserGesture = false
        }
        CookieManager.getInstance().setAcceptThirdPartyCookies(web, false)
        web.webChromeClient = WebChromeClient()
        web.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                val url = request.url.toString()
                if (!request.isForMainFrame) return request.url.scheme != "https"
                if (target.managesNodes && target.asset(view.url.orEmpty()) == "nodes/index.html") {
                    val selected = target.selected(url)
                    if (selected != null) {
                        // Only the bundled management document can initiate a new session.
                        val open = Intent(this@ProviderActivity, ProviderActivity::class.java)
                            .putExtra("provider", provider.name).putExtra("selection", url)
                        if (request.hasGesture()) startActivity(open) else {
                            AlertDialog.Builder(this@ProviderActivity)
                                .setTitle("打开 " + selected.provider.title + " 会话？")
                                .setMessage(if (selected.assetsDirectory == null) selected.page.toASCIIString() else "使用已选择的信令节点")
                                .setNegativeButton("取消", null)
                                .setPositiveButton("打开") { _, _ -> startActivity(open) }.show()
                        }
                        return true
                    }
                }
                if (target.assetsDirectory != null && target.allowsNavigation(url) && request.url.path == "/viewer") {
                    finish()
                    return true
                }
                return !target.allowsNavigation(url)
            }

            override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                if (!target.allowsNavigation(url)) { view.stopLoading(); finish() }
            }

            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
                val url = request.url.toString()
                if (request.isForMainFrame && !target.allowsNavigation(url)) return missing()
                if (target.assetsDirectory == null) return null
                if (!target.allowsNavigation(url)) return if (target.managesNodes) missing() else null
                val path = target.asset(url) ?: return missing()
                val stream = try { assets.open(path) } catch (_: java.io.IOException) { return missing() }
                val ext = path.substringAfterLast('.')
                val mime = if (ext == "js" || ext == "mjs") "application/javascript" else
                    MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
                return WebResourceResponse(mime, if (ext == "png") null else "UTF-8", stream)
            }

            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                browser = null
                (view.parent as? LinearLayout)?.removeView(view)
                view.destroy()
                Toast.makeText(this@ProviderActivity, "会话页面已关闭，请重新打开", Toast.LENGTH_SHORT).show()
                finish()
                return true
            }
        }
        web.loadUrl(target.page.toASCIIString())
    }

    override fun onPause() { browser?.onPause(); super.onPause() }
    override fun onResume() { super.onResume(); browser?.onResume() }

    override fun onDestroy() {
        browser?.let { web ->
            (web.parent as? LinearLayout)?.removeView(web)
            web.stopLoading()
            web.destroy()
        }
        browser = null
        super.onDestroy()
    }

    private fun missing() = WebResourceResponse("text/plain", "UTF-8", 404, "Not found", emptyMap(), ByteArrayInputStream(byteArrayOf()))

    companion object {
        internal fun open(context: Context, provider: WebProvider) {
            context.startActivity(Intent(context, ProviderActivity::class.java)
                .putExtra("provider", provider.name))
        }
    }
}
