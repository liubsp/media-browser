package io.github.mediabrowser

import android.annotation.SuppressLint
import android.app.Activity
import android.net.http.SslError
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Parcel
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.SslErrorHandler
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient

/** How long a page may take to arrive before it counts as unreachable; Android itself waits minutes. */
private const val LOAD_TIMEOUT_MS = 15_000L

/** Android ends an app that hands over much more than this when it goes to the background. */
private const val MAX_STATE_BYTES = 200_000

private const val STATE_PAGE = "page"
private const val STATE_LANDING = "landing"
private const val STATE_HISTORY = "history"

/** The library's web pages, shown in a WebView inside `frame`. */
class Pages(private val activity: Activity, private val frame: ViewGroup, private val events: Events) {
    interface Events {
        /** A page is on screen. */
        fun pageShown()

        /** A page didn't come; `reason` says why, for the user. */
        fun pageFailed(reason: String)

        fun openPlayer(request: PlayerRequest)

        fun changeAddress()
    }

    private val timer = Handler(Looper.getMainLooper())
    private var web: WebView? = null
    private var home = ""

    /** Where the home address led, when the library sends its visitors on to another page of its own. */
    private var landing: String? = null
    private var openingHome = false

    /** The page on screen or on its way. */
    private var page = ""
    private var loading = false

    /** Whether the page on its way has replaced the one before it. */
    private var replaced = false
    private var failed = false
    private var visible = false

    /** The last state of the pages, for when Android takes away their process while a film plays. */
    private var kept: Bundle? = null

    val isOpen get() = page.isNotEmpty()

    /** Opens the library at `home` afresh, without the pages visited before. */
    fun open(home: String) {
        this.home = home
        landing = null
        kept = null
        discard()
        create()
        goHome()
    }

    fun reload() = load(page)

    /** Goes one page back; false on the home page, which is the last. */
    fun back(): Boolean {
        val web = web ?: return false
        if (isHome(page)) return false
        if (stay()) return true
        if (web.canGoBack()) {
            val history = web.copyBackForwardList()
            expect(history.getItemAtIndex(history.currentIndex - 1).url)
            web.goBack()
        } else {
            goHome()
        }
        return true
    }

    /** Call when the app comes to the front. True when the page has to be loaded again, so isn't on screen yet. */
    fun start(): Boolean {
        visible = true
        val web = web
        if (web != null) {
            web.onResume()
            if (loading) startTimer()
            return false
        }
        restore(kept ?: return false)
        return true
    }

    /**
     * Writes the pages' cookies to disk. They hold what was played on this device, and a TV may end the app while
     * a player is in front, before Android would write them on its own.
     */
    fun keepCookies() = CookieManager.getInstance().flush()

    /** Call when the app leaves the front. */
    fun stop() {
        visible = false
        timer.removeCallbacksAndMessages(null)
        web?.onPause()
        keepCookies()
        kept = state()
    }

    fun state(): Bundle? {
        val web = web ?: return kept
        if (!isOpen) return null
        return Bundle().apply {
            putString(STATE_PAGE, page)
            putString(STATE_LANDING, landing)
            val history = Bundle()
            if (web.saveState(history) != null && web.url == page && history.bytes() <= MAX_STATE_BYTES) {
                putBundle(STATE_HISTORY, history)
            }
        }
    }

    fun restore(home: String, state: Bundle) {
        this.home = home
        restore(state)
    }

    fun close() {
        timer.removeCallbacksAndMessages(null)
        discard()
    }

    private fun restore(state: Bundle) {
        landing = state.getString(STATE_LANDING)
        val address = state.getString(STATE_PAGE, home)
        val web = create()
        val history = state.getBundle(STATE_HISTORY)
        if (history != null && web.restoreState(history) != null) expect(address) else load(address)
    }

    private fun goHome() {
        load(home)
        openingHome = true
    }

    private fun load(address: String) {
        expect(address)
        web?.loadUrl(address)
    }

    private fun expect(address: String) {
        page = address
        loading = true
        replaced = false
        failed = false
        openingHome = false
        startTimer()
    }

    private fun startTimer() {
        timer.removeCallbacksAndMessages(null)
        timer.postDelayed(::giveUp, LOAD_TIMEOUT_MS)
    }

    /** Gives up a page that hasn't replaced the one before it, which is then current again; false without one. */
    private fun stay(): Boolean {
        val web = web ?: return false
        val current = web.copyBackForwardList().currentItem?.url
        if (current == null || current == page) return false
        web.stopLoading()
        timer.removeCallbacksAndMessages(null)
        page = current
        loading = false
        failed = false
        events.pageShown()
        return true
    }

    private fun giveUp() {
        val web = web ?: return
        if (web.progress == 100) return
        web.stopLoading()
        fail(activity.getString(R.string.no_answer, server()))
    }

    private fun fail(reason: String) {
        timer.removeCallbacksAndMessages(null)
        loading = false
        failed = true
        events.pageFailed(reason)
    }

    private fun isHome(address: String): Boolean {
        val plain = address.substringBefore('#')
        return plain == home || plain == landing
    }

    /** The library's address as the user knows it. */
    private fun server() = home.removeSuffix("/")

    private fun discard() {
        web?.let {
            frame.removeView(it)
            it.destroy()
        }
        web = null
    }

    // The pages are the user's own and need scripts to move the selection.
    @SuppressLint("SetJavaScriptEnabled")
    private fun create(): WebView = WebView(activity).also {
        it.setBackgroundColor(activity.getColor(R.color.background))
        it.defaultFocusHighlightEnabled = false
        it.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            textZoom = 100 // The pages have sizes of their own; a larger system font would cut off their tiles.
            allowContentAccess = false
            allowFileAccess = false
            setNeedInitialFocus(false) // Keeps the selection when a screen that covered the page goes away.
            val version = activity.packageManager.getPackageInfo(activity.packageName, 0).versionName
            userAgentString = "$userAgentString MediaBrowserApp/$version"
        }
        it.webViewClient = Client()
        frame.addView(it, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
        web = it
    }

    private inner class Client : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            if (belongsTo(home, request.url)) {
                if (request.isForMainFrame && !request.isRedirect) expect(request.url.toString())
                return false
            }
            val link = request.url.toString()
            val film = playerRequest(link)
            if (film != null) {
                events.openPlayer(film)
            } else if (link == CHANGE_ADDRESS_LINK) {
                events.changeAddress()
            } else if (request.isRedirect && request.isForMainFrame && !stay()) {
                fail(activity.getString(R.string.leads_elsewhere, server(), request.url.authority))
            }
            return true
        }

        override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
            if (failed) return
            replaced = true
            page = url
            if (openingHome) landing = url.substringBefore('#')
            openingHome = false
        }

        override fun onPageCommitVisible(view: WebView, url: String) = arrived()

        override fun onPageFinished(view: WebView, url: String) = arrived()

        /** Also called for a page the user has already left, and for Android's own page about an error. */
        private fun arrived() {
            if (failed || !replaced) return
            loading = false
            timer.removeCallbacksAndMessages(null)
            events.pageShown()
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
            if (!request.isForMainFrame) return
            val reason = if (error.errorCode == ERROR_HOST_LOOKUP) R.string.unknown_name else R.string.no_answer
            fail(activity.getString(reason, server()))
        }

        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, answer: WebResourceResponse) {
            // What a reverse proxy answers while the library behind it is off.
            if (request.isForMainFrame && answer.statusCode in 502..504) {
                fail(activity.getString(R.string.no_answer, server()))
            }
        }

        @SuppressLint("WebViewClientOnReceivedSslError") // Refuses, as the default does, and says so.
        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) {
            handler.cancel()
            if (loading) fail(activity.getString(R.string.not_trusted, server()))
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            if (view !== web) return true
            discard()
            // In the background, start() brings the pages back: loading them now would take memory from the player.
            if (visible) {
                create()
                fail(activity.getString(R.string.page_stopped, server()))
            }
            return true
        }
    }
}

private fun Bundle.bytes(): Int {
    val parcel = Parcel.obtain()
    try {
        parcel.writeBundle(this)
        return parcel.dataSize()
    } finally {
        parcel.recycle()
    }
}
