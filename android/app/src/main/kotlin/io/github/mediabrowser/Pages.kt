package io.github.mediabrowser

import android.annotation.SuppressLint
import android.app.Activity
import android.net.Uri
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
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewFeature

/** How long a page may take to arrive before it counts as unreachable; Android itself waits minutes. */
private const val LOAD_LIMIT_MS = 15_000L

/** The same once the library has answered: it is there, but videos may be filling the line. */
private const val ANSWERED_LIMIT_MS = 60_000L

private const val RETRY_MS = 5_000L

/** The web program sends it with every answer; an error without it comes from something in between, like a proxy. */
private const val LIBRARY_HEADER = "X-Media-Browser"

/** Android ends an app that hands over much more than this when it goes to the background. */
private const val MAX_STATE_BYTES = 200_000

private const val STATE_PAGE = "page"
private const val STATE_LANDING = "landing"
private const val STATE_HISTORY = "history"

/** How far the current page is. */
private enum class Load {
    /** Asked for. The page before it, if there is one, is still in the WebView. */
    WAITING,

    /** It has replaced the page before it, but isn't drawn yet. */
    ARRIVING,
    SHOWN,

    /** It didn't come, and is asked for again every few seconds. */
    FAILED,
}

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

    private var web: WebView? = null
    private var home = ""

    /** Where the home address led, when the library sends its visitors on to another page of its own. */
    private var landing: String? = null

    /** The current page: on screen, on its way or failed, as `load` says. */
    private var page = ""
    private var load = Load.WAITING

    /** Ends a page that takes too long, or asks again for one that failed; only while the app is in front. */
    private val timer = Handler(Looper.getMainLooper())
    private var inFront = false

    /** The last state of the pages, for when Android takes away their process while a video plays. */
    private var kept: Bundle? = null

    val isOpen get() = page.isNotEmpty()

    /** Opens the library at `home` afresh, without the pages visited before. */
    fun open(home: String) {
        this.home = home
        landing = null
        kept = null
        discard()
        create()
        load(home)
    }

    /** Asks for the current page again. */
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
            load(home)
        }
        return true
    }

    /** Call when the app comes to the front. True when the page has to be loaded again, so isn't on screen yet. */
    fun start(): Boolean {
        inFront = true
        val web = web
        if (web == null) {
            restore(kept ?: return false)
            return true
        }
        web.onResume()
        when (load) {
            Load.WAITING, Load.ARRIVING -> startLimit()
            Load.SHOWN -> Unit
            Load.FAILED -> reload()
        }
        return false
    }

    /**
     * Writes the pages' cookies to disk. They hold what was played on this device, and a TV may end the app while
     * a player is in front, before Android would write them on its own.
     */
    fun keepCookies() = CookieManager.getInstance().flush()

    /** Call when the app leaves the front. */
    fun stop() {
        inFront = false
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

    private fun load(address: String) {
        expect(address)
        web?.loadUrl(address)
    }

    private fun expect(address: String) {
        page = address
        load = Load.WAITING
        startLimit()
    }

    private fun startLimit() = after(if (landing == null) LOAD_LIMIT_MS else ANSWERED_LIMIT_MS, ::giveUp)

    private fun after(delay: Long, action: () -> Unit) {
        timer.removeCallbacksAndMessages(null)
        if (inFront) timer.postDelayed(action, delay)
    }

    /** Gives up a page that hasn't replaced the one before it, which is then current again; false without one. */
    private fun stay(): Boolean {
        val web = web ?: return false
        val current = web.copyBackForwardList().currentItem?.url
        if (current == null || current == page) return false
        web.stopLoading()
        page = current
        show()
        return true
    }

    private fun giveUp() {
        val web = web ?: return
        // A load that ended without a page, such as a download, leaves the page before it as it was.
        if (web.progress == 100 && stay()) return
        // Android doesn't tell the end of a page that a script put into the history.
        if (web.progress == 100 && load == Load.ARRIVING) return show()
        web.stopLoading()
        fail(activity.getString(R.string.no_answer, server()))
    }

    private fun show() {
        timer.removeCallbacksAndMessages(null)
        load = Load.SHOWN
        events.pageShown()
    }

    private fun fail(reason: String) {
        load = Load.FAILED
        after(RETRY_MS, ::reload)
        events.pageFailed(reason)
    }

    /** A page the library's own script moved to, such as one step back, fails without having been expected. */
    private fun fail(address: Uri, reason: Int) {
        if (load == Load.SHOWN) page = address.toString()
        fail(activity.getString(reason, server()))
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
            // One step back then shows the page as it was left, at once, instead of building it again.
            if (WebViewFeature.isFeatureSupported(WebViewFeature.BACK_FORWARD_CACHE)) {
                WebSettingsCompat.setBackForwardCacheEnabled(this, true)
            }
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
            val video = playerRequest(link)
            if (video != null) {
                events.openPlayer(video)
            } else if (link == CHANGE_ADDRESS_LINK) {
                events.changeAddress()
            } else if (request.isRedirect && request.isForMainFrame && !stay()) {
                fail(activity.getString(R.string.leads_elsewhere, server(), request.url.authority))
            }
            return true
        }

        override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
            if (load == Load.FAILED) {
                // Its error stands where a link led. Asked for there again, it replaces the error; asked for by the
                // link, each try would leave one more to go back through.
                if (page != home) page = url
                return
            }
            if (load == Load.WAITING) {
                if (page == home) landing = url.substringBefore('#')
                load = Load.ARRIVING
            }
            page = url
        }

        override fun onPageCommitVisible(view: WebView, url: String) = arrived()

        override fun onPageFinished(view: WebView, url: String) = arrived()

        /** Also called for a page the user has already left, and for Android's own page about an error. */
        private fun arrived() {
            if (load == Load.ARRIVING) show()
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
            if (!request.isForMainFrame) return
            val reason = if (error.errorCode == ERROR_HOST_LOOKUP) R.string.unknown_name else R.string.no_answer
            fail(request.url, reason)
        }

        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, answer: WebResourceResponse) {
            if (!request.isForMainFrame) return
            val isLibrary = answer.responseHeaders.orEmpty().keys.any { it.equals(LIBRARY_HEADER, ignoreCase = true) }
            if (!isLibrary) fail(request.url, R.string.no_answer)
        }

        @SuppressLint("WebViewClientOnReceivedSslError") // Refuses, as the default does, and says so.
        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) {
            handler.cancel()
            // A page's pictures are only asked for once it has arrived; one that fails is no reason to give it up.
            val address = Uri.parse(error.url)
            if (load == Load.WAITING && belongsTo(home, address)) fail(address, R.string.not_trusted)
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            if (view !== web) return true
            discard()
            // In the background, start() brings the pages back: loading them now would take memory from the player.
            if (inFront) {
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
