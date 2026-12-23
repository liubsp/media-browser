package io.github.mediabrowser

import android.app.Activity
import android.app.AlertDialog
import android.content.ComponentName
import android.content.DialogInterface
import android.content.Intent
import android.content.IntentFilter
import android.net.Uri
import android.net.http.SslCertificate
import android.net.http.SslError
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.RoboCookieManager
import android.webkit.SslErrorHandler
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.widget.TextView
import java.time.Duration
import java.util.Date
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowAlertDialog
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowWebView

private const val HOME = "http://media.example:8080/"
private const val FILM = "http://media.example:8080/film/1"
private const val PLAY = "intent://media.example:8090/media/abc/Film.mkv#Intent;scheme=https;" +
    "action=android.intent.action.VIEW;type=video/x-matroska;package=com.brouken.player;S.title=Film;end"

/** The app as its user meets it; the test plays the web, the network and the installed players. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [Web::class, Cookies::class])
class MainActivityTest {
    private val app = RuntimeEnvironment.getApplication()
    private lateinit var controller: ActivityController<MainActivity>

    private val activity get() = controller.get()
    private val web get() = activity.findViewById<ViewGroup>(R.id.pages).getChildAt(0) as WebView
    private val client get() = shadowOf(web).webViewClient
    private val asked get() = Shadow.extract<Web>(web).asked
    private val hasLeft get() = shadowOf(activity).isTaskMovedToBack
    private val status get() = activity.findViewById<View>(R.id.status)
    private val showsPage get() = status.visibility == View.GONE
    private val isUnreachable get() =
        !showsPage && activity.findViewById<TextView>(R.id.status_title).text == app.getString(R.string.unreachable)

    @Before
    fun setUp() {
        Cookies.atFlush = {}
        shadowOf(app).checkActivities(true)
        remember(HOME)
    }

    private fun remember(address: String?) {
        app.getSharedPreferences("settings", Activity.MODE_PRIVATE).edit().putString("address", address).commit()
    }

    private fun start(state: Bundle? = null) {
        controller = Robolectric.buildActivity(MainActivity::class.java)
        if (state == null) controller.setup() else controller.setup(state)
    }

    private fun leave() = controller.pause().stop()

    private fun comeBack() = controller.restart().start().resume()

    private fun pass(seconds: Long) = ShadowLooper.shadowMainLooper().idleFor(Duration.ofSeconds(seconds))

    /** The page asked for replaces the one before it. */
    private fun arrive(address: String) {
        if (web.copyBackForwardList().currentItem?.url != address) shadowOf(web).pushEntryToHistory(address)
        client.doUpdateVisitedHistory(web, address, false)
        client.onPageFinished(web, address)
    }

    private fun press(link: String) = client.shouldOverrideUrlLoading(web, Request(link))

    private fun answerError(address: String, status: Int, headers: Map<String, String>) {
        client.onReceivedHttpError(web, Request(address), WebResourceResponse("", "", status, "Error", headers, null))
        arrive(address)
    }

    /** What a proxy answers while the library behind it is off. */
    private fun fail(address: String) = answerError(address, 404, mapOf("Server" to "proxy"))

    private fun startAtFilm() {
        start()
        arrive(HOME)
        press(FILM)
        arrive(FILM)
    }

    @Suppress("DEPRECATION")
    private fun back() = activity.onBackPressed()

    private fun install(vararg players: Player) = players.forEach {
        val screen = ComponentName(it.packageName, "Play")
        shadowOf(app.packageManager).addActivityIfNotPresent(screen)
        shadowOf(app.packageManager).addIntentFilterForActivity(screen, IntentFilter(Intent.ACTION_VIEW).apply {
            addCategory(Intent.CATEGORY_DEFAULT)
            addDataScheme("https")
            addDataType("video/*")
        })
    }

    private fun installStore() {
        val screen = ComponentName("store", "Page")
        shadowOf(app.packageManager).addActivityIfNotPresent(screen)
        shadowOf(app.packageManager).addIntentFilterForActivity(screen, IntentFilter(Intent.ACTION_VIEW).apply {
            addCategory(Intent.CATEGORY_DEFAULT)
            addDataScheme("market")
        })
    }

    @Test
    fun `Back goes through the pages and leaves at home`() {
        startAtFilm()
        back()
        assertFalse(hasLeft)
        arrive(HOME)
        back()
        assertTrue(hasLeft)
    }

    @Test
    fun `Back leaves at home where home leads to another page and failed at first`() {
        start()
        fail(HOME)
        pass(6)
        arrive("http://media.example:8080/films")
        assertTrue(showsPage)
        back()
        assertTrue(hasLeft)
    }

    @Test
    fun `Back from an unreachable page asks only for the page before it`() {
        start()
        arrive(HOME)
        press(FILM)
        fail(FILM)
        back()
        val before = asked.size
        pass(10)
        assertEquals(before, asked.size)
    }

    @Test
    fun `an unreachable page is asked for again only while the app is in front`() {
        startAtFilm()
        press("$FILM?again")
        fail("$FILM?again")
        assertTrue(isUnreachable)
        leave()
        val before = asked.size
        pass(60)
        assertEquals(before, asked.size)
        comeBack()
        assertEquals(before + 1, asked.size)
        arrive("$FILM?again")
        assertTrue(showsPage)
        pass(60)
        assertEquals(before + 1, asked.size)
    }

    @Test
    fun `an error that isn't the library's own counts as unreachable and is tried again`() {
        for (status in listOf(403, 404, 500, 502)) {
            start()
            answerError(HOME, status, mapOf("Server" to "proxy"))
            assertTrue("$status", isUnreachable)
            val before = asked.size
            pass(6)
            assertEquals("$status", before + 1, asked.size)
            arrive(HOME)
            assertTrue("$status", showsPage)
        }
    }

    @Test
    fun `an error page of the library's own is shown`() {
        for (status in listOf(404, 500, 502, 503, 504)) {
            startAtFilm()
            press("$FILM?gone")
            answerError("$FILM?gone", status, mapOf("x-media-browser" to "1"))
            assertTrue("$status", showsPage)
        }
    }

    @Test
    fun `a load that ends without a page is noticed`() {
        start()
        pass(60)
        assertTrue(isUnreachable)
    }

    @Test
    fun `a page that is only slow gets more time once the library has answered`() {
        start()
        arrive(HOME)
        Shadow.extract<Web>(web).percent = 10
        press(FILM)
        pass(30)
        assertFalse(isUnreachable)
        pass(60)
        assertTrue(isUnreachable)
    }

    @Test
    fun `a bad certificate counts for the page, not for a picture on it`() {
        fun refuse(address: String) {
            val certificate = SslCertificate("a", "b", Date(), Date())
            client.onReceivedSslError(web, Shadow.newInstanceOf(SslErrorHandler::class.java),
                SslError(SslError.SSL_UNTRUSTED, certificate, address))
        }
        start()
        client.doUpdateVisitedHistory(web, HOME, false)
        refuse("https://pictures.example/poster.jpg")
        refuse("https://media.example:8090/poster.jpg")
        client.onPageFinished(web, HOME)
        assertTrue(showsPage)

        remember("https://media.example/")
        start()
        refuse("https://media.example/")
        assertTrue(isUnreachable)
    }

    @Test
    fun `the page the app was ended on is opened again, with the pages before it`() {
        startAtFilm()
        leave()
        val state = Bundle()
        controller.saveInstanceState(state)
        start(state)
        assertEquals(FILM, web.url)
        arrive(FILM)
        back()
        assertFalse(hasLeft)
        assertEquals(HOME, web.url)
    }

    @Test
    fun `cookies are on disk before a player opens`() {
        install(Player.JUST_PLAYER)
        startAtFilm()
        var before = false
        Cookies.atFlush = { before = before || shadowOf(app).peekNextStartedActivity() == null }
        press(PLAY)
        assertTrue(before)
        assertNotNull(shadowOf(app).nextStartedActivity)
    }

    @Test
    fun `one press opens one player, and the next works after coming back`() {
        install(Player.JUST_PLAYER)
        startAtFilm()
        press(PLAY)
        press(PLAY)
        assertNotNull(shadowOf(app).nextStartedActivity)
        assertNull(shadowOf(app).nextStartedActivity)
        leave()
        comeBack()
        press(PLAY)
        assertNotNull(shadowOf(app).nextStartedActivity)
    }

    @Test
    fun `without a player one question comes, and it offers Just Player first`() {
        installStore()
        startAtFilm()
        press(PLAY.replace(Player.JUST_PLAYER.packageName, Player.VLC.packageName))
        pass(10)
        press(PLAY)
        assertEquals(1, ShadowAlertDialog.getShownDialogs().size)
        (ShadowAlertDialog.getLatestDialog() as AlertDialog).getButton(DialogInterface.BUTTON_POSITIVE).performClick()
        pass(1)
        assertEquals("market://details?id=com.brouken.player", shadowOf(app).nextStartedActivity.dataString)
    }

    @Test
    fun `a missing player's film opens in the one that is there`() {
        install(Player.VLC)
        startAtFilm()
        press(PLAY)
        (ShadowAlertDialog.getLatestDialog() as AlertDialog).getButton(DialogInterface.BUTTON_NEUTRAL).performClick()
        pass(1)
        val started = shadowOf(app).nextStartedActivity
        assertEquals(Player.VLC.packageName, started.`package`)
        assertEquals("https://media.example:8090/media/abc/Film.mkv", started.dataString)
    }

    private val found get() = activity.findViewById<ViewGroup>(R.id.found)

    private fun service(name: String, address: String? = null) = NsdServiceInfo().apply {
        serviceName = name
        serviceType = "_media-browser._tcp"
        if (address != null) setAttribute("url", address)
    }

    private fun announce(name: String) = shadowOf(app.getSystemService(NsdManager::class.java))
        .getDiscoveryListeners("_media-browser._tcp")!!.last().onServiceFound(service(name)).also { pass(0) }

    private fun answer(name: String, address: String) {
        shadowOf(app.getSystemService(NsdManager::class.java)).getResolveListeners(service(name))
            ?.lastOrNull()?.onServiceResolved(service(name, address))
        pass(0)
    }

    @Test
    fun `a library that is announced but gone doesn't hide the one that runs`() {
        remember(null)
        start()
        announce("Gone")
        announce("Home")
        pass(6)
        answer("Home", HOME)
        assertEquals("Home\n$HOME", (found.getChildAt(0) as TextView).text.toString())
    }

    @Test
    fun `a library that is announced but gone doesn't end the search for good`() {
        remember(null)
        start()
        announce("Gone")
        leave()
        comeBack()
        announce("Home")
        answer("Home", HOME)
        assertEquals(1, found.childCount)
    }

    @Test
    fun `a search that couldn't start is started again`() {
        remember(null)
        start()
        val services = shadowOf(app.getSystemService(NsdManager::class.java))
        val first = services.getDiscoveryListeners("_media-browser._tcp")!!.single()
        first.onStartDiscoveryFailed("_media-browser._tcp", NsdManager.FAILURE_INTERNAL_ERROR)
        pass(10)
        announce("Home")
        answer("Home", HOME)
        assertEquals(1, found.childCount)
    }

    @Test
    fun `a name from the network can't pass for an address`() {
        remember(null)
        start()
        val name = "Home\nhttp://media.example/\u2028\u202e and a good deal more of it"
        announce(name)
        answer(name, "http://evil.example/")
        val lines = (found.getChildAt(0) as TextView).text.lines()
        assertEquals(2, lines.size)
        assertEquals("http://evil.example/", lines[1])
        assertFalse(lines[0].any { it == '\u2028' || it == '\u202e' })
        assertTrue(lines[0].length <= 32)
    }
}

private class Request(private val address: String) : WebResourceRequest {
    override fun getUrl(): Uri = Uri.parse(address)
    override fun isForMainFrame() = true
    override fun isRedirect() = false
    override fun hasGesture() = true
    override fun getMethod() = "GET"
    override fun getRequestHeaders() = emptyMap<String, String>()
}

/** Notes what is asked for, also by going back or restoring. */
@Implements(WebView::class)
class Web : ShadowWebView() {
    val asked = mutableListOf<String>()
    var percent = 100

    @Implementation
    override fun loadUrl(url: String) {
        asked += url
        super.loadUrl(url)
    }

    @Implementation
    fun getProgress() = percent
}

@Implements(CookieManager::class)
class Cookies {
    companion object {
        var atFlush = {}

        @JvmStatic
        @Implementation
        fun getInstance(): CookieManager = object : RoboCookieManager() {
            override fun flush() = atFlush()
        }
    }
}
