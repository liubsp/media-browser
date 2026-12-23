package io.github.mediabrowser

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.TextView

private const val CHANGE_ADDRESS = "io.github.mediabrowser.CHANGE_ADDRESS"
private const val ADDRESS = "address"
private const val PAGES = "pages"
private const val RETRY_MS = 5_000L
private const val CONNECTING_DELAY_MS = 700L

/** Shows the library's pages full screen and hands films to the player installed on the device. */
class MainActivity : Activity(), Pages.Events {
    private val settings by lazy { getSharedPreferences("settings", MODE_PRIVATE) }
    private val retries = Handler(Looper.getMainLooper())
    private lateinit var pages: Pages
    private lateinit var setup: SetupScreen
    private lateinit var pagesFrame: ViewGroup
    private lateinit var status: ViewGroup
    private lateinit var statusTitle: TextView
    private lateinit var statusText: TextView
    private var unreachable = false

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
        if (unreachable) pages.reload()
        setup.search()
    }

    override fun onStop() {
        retries.removeCallbacksAndMessages(null)
        setup.pause()
        pages.stop()
        super.onStop()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBundle(PAGES, pages.state())
    }

    override fun onDestroy() {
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
            setup.isShown || status.visibility == View.VISIBLE || !pages.back() -> moveTaskToBack(true)
        }
    }

    override fun onKeyLongPress(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode != KeyEvent.KEYCODE_BACK || setup.isShown) return super.onKeyLongPress(keyCode, event)
        changeAddress()
        return true
    }

    override fun pageShown() {
        retries.removeCallbacksAndMessages(null)
        unreachable = false
        if (status.visibility != View.VISIBLE) return
        status.visibility = View.GONE
        arrange()
    }

    override fun pageFailed(reason: String) {
        unreachable = true
        showStatus(getString(R.string.unreachable), reason + "\n" + getString(R.string.retrying), delay = 0)
        retries.removeCallbacksAndMessages(null)
        retries.postDelayed(pages::reload, RETRY_MS)
    }

    override fun playerLinkOpened(link: PlayerLink) = when (link) {
        is PlayerLink.Film -> openPlayer(link.request)
        PlayerLink.Unencrypted -> refuseUnencrypted()
    }

    private fun refuseUnencrypted() {
        AlertDialog.Builder(this)
            .setTitle(R.string.unencrypted_title)
            .setMessage(R.string.unencrypted_text)
            .setPositiveButton(R.string.close, null)
            .show()
    }

    private fun openPlayer(request: PlayerRequest) {
        try {
            startActivity(request.intent())
        } catch (_: ActivityNotFoundException) {
            offerPlayer(request)
        }
    }

    private fun offerPlayer(request: PlayerRequest) {
        val wanted = request.player
        val other = Player.entries.map { request.copy(player = it) }
            .find { it.intent().resolveActivity(packageManager) != null }
        val store = Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=${wanted.packageName}"))
        AlertDialog.Builder(this)
            .setTitle(getString(R.string.missing_title, wanted.label))
            .setMessage(getString(R.string.missing_text, wanted.label))
            .setNegativeButton(R.string.close, null)
            .apply {
                if (store.resolveActivity(packageManager) != null) {
                    setPositiveButton(getString(R.string.install, wanted.label)) { _, _ -> startActivity(store) }
                }
                if (other != null) {
                    setNeutralButton(getString(R.string.open_in, other.player.label)) { _, _ -> openPlayer(other) }
                }
            }
            .show()
    }

    private fun changeAddress() {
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
        pages.open(home)
    }

    private fun retry() {
        showConnecting()
        pages.reload()
    }

    /** Appears after a moment, so that a page that comes at once isn't preceded by a flash of text. */
    private fun showConnecting() {
        retries.removeCallbacksAndMessages(null)
        unreachable = false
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
