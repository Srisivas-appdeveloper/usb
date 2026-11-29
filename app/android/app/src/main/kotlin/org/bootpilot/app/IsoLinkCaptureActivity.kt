package org.bootpilot.app

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.util.TypedValue
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast

/**
 * Shows the publisher's own download page and waits for it to hand out the
 * link to an image file.
 *
 * The user chooses the edition and language on the page as they would in a
 * browser. When the page starts the download of an `.iso` file, that link
 * is returned to the app instead of being downloaded here; the Rust core
 * then decides whether the link is acceptable and fetches it.
 *
 * The page is shown with a desktop Linux browser identity, because that is
 * what makes it offer the image file directly.
 */
class IsoLinkCaptureActivity : Activity() {
    private lateinit var webView: WebView

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val page = intent.getStringExtra(EXTRA_PAGE)?.let(Uri::parse)
        if (page == null || !isPublisherPage(page)) {
            setResult(RESULT_CANCELED)
            finish()
            return
        }

        val padding =
            TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, 16f, resources.displayMetrics)
                .toInt()
        val hint =
            TextView(this).apply {
                text =
                    "This is Microsoft's page. Choose the edition and language, then press " +
                    "its 64-bit Download button. BootPilot takes the download from there."
                setPadding(padding, padding, padding, padding)
            }
        webView =
            WebView(this).apply {
                // The page does not work without scripts.
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                settings.userAgentString = DESKTOP_LINUX
                settings.allowFileAccess = false
                settings.allowContentAccess = false
                webViewClient =
                    object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(
                            view: WebView,
                            request: WebResourceRequest,
                        ): Boolean {
                            val url = request.url
                            if (isImageLink(url)) {
                                deliver(url)
                                return true
                            }
                            // Stay on the publisher's own pages.
                            return !isPublisherPage(url)
                        }
                    }
                setDownloadListener { url, _, _, _, _ ->
                    val link = Uri.parse(url)
                    if (isImageLink(link)) {
                        deliver(link)
                    } else {
                        Toast.makeText(
                            this@IsoLinkCaptureActivity,
                            "Only the image file can be taken from this page.",
                            Toast.LENGTH_LONG,
                        ).show()
                    }
                }
            }
        val root =
            LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                // Keeps the content clear of the status and navigation bars.
                fitsSystemWindows = true
                addView(
                    hint,
                    LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT,
                    ),
                )
                addView(
                    webView,
                    LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f),
                )
            }
        setContentView(root)
        webView.loadUrl(page.toString())
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (::webView.isInitialized && webView.canGoBack()) {
            webView.goBack()
        } else {
            setResult(RESULT_CANCELED)
            finish()
        }
    }

    override fun onDestroy() {
        if (::webView.isInitialized) {
            webView.stopLoading()
            webView.destroy()
        }
        // Nothing from the visit is kept on the phone.
        CookieManager.getInstance().removeAllCookies(null)
        WebStorage.getInstance().deleteAllData()
        super.onDestroy()
    }

    private fun deliver(link: Uri) {
        setResult(RESULT_OK, Intent().putExtra(EXTRA_LINK, link.toString()))
        finish()
    }

    companion object {
        const val EXTRA_PAGE = "page"
        const val EXTRA_LINK = "link"
        private const val DESKTOP_LINUX =
            "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"

        private fun onPublisherHost(uri: Uri): Boolean {
            val host = uri.host?.lowercase() ?: return false
            return uri.scheme == "https" && (host == "microsoft.com" || host.endsWith(".microsoft.com"))
        }

        /** A page this screen may show. */
        fun isPublisherPage(uri: Uri): Boolean = onPublisherHost(uri)

        /**
         * A first, coarse test for the link this screen waits for. The Rust
         * core applies the exact rules before anything is downloaded.
         */
        fun isImageLink(uri: Uri): Boolean =
            onPublisherHost(uri) && uri.path?.lowercase()?.endsWith(".iso") == true
    }
}
