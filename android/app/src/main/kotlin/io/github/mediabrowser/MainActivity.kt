package io.github.mediabrowser

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.DialogInterface
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.TextView

private const val CHANGE_ADDRESS = "io.github.mediabrowser.CHANGE_ADDRESS"
private const val ADDRESS = "address"
private const val PAGES = "pages"
private const val CONNECTING_DELAY_MS = 700L

/** How long a player may take to come to the front; until then the app still gets the keys. */
private const val PLAYER_START_MS = 3_000L

/** Shows the library's pages full screen and hands videos to the player installed on the device. */
class MainActivity : Activity(), Pages.Events {
    private val settings by lazy { getSharedPreferences("settings", MODE_PRIVATE) }
    private lateinit var pages: Pages
    private lateinit var setup: SetupScreen
    private lateinit var pagesFrame: ViewGroup
    private lateinit var status: ViewGroup
    private lateinit var statusTitle: TextView
    private lateinit var statusText: TextView
    private var playerStart = -PLAYER_START_MS
    private var missing: AlertDialog? = null

    private var address: String?
        get() = settings.getString(ADDRESS, null)
        set(value) = settings.edit().putString(ADDRESS, value).apply()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.main)
        pagesFrame = findViewById(R.id.pages)
        status = findViewById(R.id.status)
        statusTitle = findViewById(R.id.status_title)
        statusText = findViewById(R.id.status_text)
        pages = Pages(this, pagesFrame, this)
        setup = SetupScreen(this, ::useAddress)
        findViewById<View>(R.id.try_again).setOnClickListener { retry() }
        findViewById<View>(R.id.change_address).setOnClickListener { changeAddress() }
        keepClearOfSystemBars()

        val home = address
        val state = savedInstanceState?.getBundle(PAGES)
        if (home == null || (savedInstanceState == null && intent.action == CHANGE_ADDRESS)) {
            changeAddress()
        } else {
            showConnecting()
            if (state != null) pages.restore(home, state) else pages.open(home)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.action == CHANGE_ADDRESS) changeAddress()
    }

    override fun onStart() {
        super.onStart()
        if (pages.start()) showConnecting()
        setup.search()
    }

    override fun onResume() {
        super.onResume()
        playerStart = -PLAYER_START_MS
    }

    override fun onPause() {
        pages.keepCookies()
        super.onPause()
    }

    override fun onStop() {
        setup.pause()
        pages.stop()
        super.onStop()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBundle(PAGES, pages.state())
    }

    override fun onDestroy() {
        missing?.dismiss()
        pages.close()
        super.onDestroy()
    }

    @Deprecated("Android's newer way doesn't tell when Back is held; see the manifest.")
    @Suppress("DEPRECATION", "GestureBackNavigation")
    override fun onBackPressed() {
        val home = address
        when {
            setup.isShown && home != null -> {
                setup.hide()
                if (pages.isOpen) arrange() else openPages(home)
            }
            setup.isShown || !pages.back() -> leave()
        }
    }

    private fun leave() {
        if (moveTaskToBack(true)) return
        val homeScreen = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        startActivity(homeScreen.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    override fun onKeyLongPress(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode != KeyEvent.KEYCODE_BACK || setup.isShown) return super.onKeyLongPress(keyCode, event)
        changeAddress()
        return true
    }

    override fun pageShown() {
        if (status.visibility != View.VISIBLE) return
        status.visibility = View.GONE
        arrange()
    }

    override fun pageFailed(reason: String) {
        showStatus(getString(R.string.unreachable), reason + "\n" + getString(R.string.retrying), delay = 0)
    }

    /** Opens one player per press: a second start would load the video again. */
    override fun openPlayer(request: PlayerRequest) {
        val isStarting = SystemClock.uptimeMillis() - playerStart < PLAYER_START_MS
        if (!isStarting && missing?.isShowing != true) start(request)
    }

    private fun start(request: PlayerRequest) {
        pages.keepCookies()
        try {
            startActivity(request.intent())
            playerStart = SystemClock.uptimeMillis()
        } catch (_: ActivityNotFoundException) {
            offerPlayer(request)
        }
    }

    private fun offerPlayer(request: PlayerRequest) {
        val wanted = request.player
        val other = Player.entries.map { request.copy(player = it) }
            .find { it.intent().resolveActivity(packageManager) != null }
        val dialog = AlertDialog.Builder(this).setNegativeButton(R.string.close, null)
        if (other != null) {
            dialog.setTitle(getString(R.string.missing_title, wanted.label))
                .setMessage(getString(R.string.missing_text, wanted.label))
                .setNeutralButton(getString(R.string.open_in, other.player.label)) { _, _ -> start(other) }
            store(wanted)?.let { dialog.setPositiveButton(getString(R.string.install, wanted.label), it) }
        } else {
            dialog.setTitle(R.string.no_player_title).setMessage(R.string.no_player_text)
            val (first, second) = Player.JUST_PLAYER to Player.VLC
            store(first)?.let { dialog.setPositiveButton(getString(R.string.install, first.label), it) }
            store(second)?.let { dialog.setNeutralButton(getString(R.string.install, second.label), it) }
        }
        missing = dialog.show()
    }

    /** Opens the player's page in the device's store, if it has one. */
    private fun store(player: Player): DialogInterface.OnClickListener? {
        val page = Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=${player.packageName}"))
        if (page.resolveActivity(packageManager) == null) return null
        return DialogInterface.OnClickListener { _, _ -> startActivity(page) }
    }

    override fun openTrailer(ways: List<Intent>) {
        pages.keepCookies()
        if (ways.any(::opens) || missing?.isShowing == true) return
        missing = AlertDialog.Builder(this).setTitle(R.string.no_youtube_title).setMessage(R.string.no_youtube_text)
            .setNegativeButton(R.string.close, null).show()
    }

    private fun opens(intent: Intent) = try {
        startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    }

    override fun changeAddress() {
        setup.show(address)
        arrange()
    }

    private fun useAddress(chosen: String) {
        address = chosen
        setup.hide()
        openPages(chosen)
    }

    private fun openPages(home: String) {
        showConnecting()
        arrange()
        pages.open(home)
    }

    private fun retry() {
        showConnecting()
        pages.reload()
    }

    /** Appears after a moment, so that a page that comes at once isn't preceded by a flash of text. */
    private fun showConnecting() {
        val delay = if (status.visibility == View.VISIBLE) 0 else CONNECTING_DELAY_MS
        showStatus(getString(R.string.connecting), address.orEmpty(), delay)
    }

    private fun showStatus(title: String, text: String, delay: Long) {
        statusTitle.text = title
        statusText.text = text
        val content = status.getChildAt(0)
        content.animate().cancel()
        if (delay == 0L) {
            content.alpha = 1f
        } else {
            content.alpha = 0f
            content.animate().alpha(1f).setStartDelay(delay)
        }
        if (status.visibility == View.VISIBLE) return
        status.visibility = View.VISIBLE
        arrange()
    }

    /** Gives the selection to the screen in front and keeps it out of those behind. */
    private fun arrange() {
        val behindSetup = setup.isShown
        val behindStatus = behindSetup || status.visibility == View.VISIBLE
        status.descendantFocusability = focusability(!behindSetup)
        pagesFrame.descendantFocusability = focusability(!behindStatus)
        when {
            behindSetup -> Unit
            behindStatus -> findViewById<View>(R.id.try_again).requestFocus()
            else -> pagesFrame.getChildAt(0)?.requestFocus()
        }
    }

    private fun focusability(reachable: Boolean) =
        if (reachable) ViewGroup.FOCUS_AFTER_DESCENDANTS else ViewGroup.FOCUS_BLOCK_DESCENDANTS

    /** From Android 15 on, windows reach behind the system bars, the camera cutout and the keyboard. */
    private fun keepClearOfSystemBars() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        findViewById<View>(android.R.id.content).setOnApplyWindowInsetsListener { view, insets ->
            val taken = insets.getInsets(
                WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime(),
            )
            view.setPadding(taken.left, taken.top, taken.right, taken.bottom)
            WindowInsets.CONSUMED
        }
    }
}
