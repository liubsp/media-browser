package io.github.mediabrowser

import android.content.Intent
import android.net.Uri
import java.net.URISyntaxException

/** The programs a page may open. */
enum class Player(val packageName: String, val label: String) {
    JUST_PLAYER("com.brouken.player", "Just Player"),
    VLC("org.videolan.vlc", "VLC"),
}

/** A video a page asks to open in a player. */
data class PlayerRequest(val player: Player, val video: Uri, val type: String?, val title: String?) {
    /**
     * Carries the address, type and title, and nothing else: given a position, subtitles or a request for a
     * result, Just Player no longer remembers where the video stopped.
     *
     * The player gets a task of its own, as from a browser: inside another app's task, VLC closes again at once.
     * Just Player starts anew in it. Left with Home, it would otherwise show the title of the video before.
     */
    fun intent(): Intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(video, type)
        .setPackage(player.packageName)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        .apply { if (player == Player.JUST_PLAYER) addFlags(Intent.FLAG_ACTIVITY_CLEAR_TASK) }
        .apply { if (title != null) putExtra("title", title) }
}

private fun Uri.isWeb() = (scheme == "http" || scheme == "https") && !host.isNullOrEmpty()

/**
 * Reads an `intent:` link, or gives null when it is anything but a video for one of the players. Only the known
 * parts are taken over, so a link can't name a component, set flags or slip in further extras.
 */
fun playerRequest(link: String): PlayerRequest? {
    if (!link.startsWith("intent:")) return null
    val asked = try {
        Intent.parseUri(link, Intent.URI_INTENT_SCHEME)
    } catch (_: URISyntaxException) {
        return null
    } catch (_: IllegalArgumentException) {
        return null
    }
    val player = Player.entries.find { it.packageName == asked.`package` } ?: return null
    val video = asked.data?.takeIf { it.isWeb() } ?: return null
    if (asked.action != Intent.ACTION_VIEW) return null
    return PlayerRequest(player, video, asked.type, asked.getStringExtra("title"))
}

private val TRAILER = Regex("""https://www\.youtube\.com/watch\?v=[A-Za-z0-9_-]+""")

/**
 * What may open a trailer, the best first; nothing for any other link. YouTube's app for TVs and that for phones are
 * asked by name: left to choose, a TV without a browser takes a stand-in for one that shows nothing. Like a player each
 * gets a task of its own.
 */
fun trailerIntents(link: String): List<Intent> {
    if (!TRAILER.matches(link)) return emptyList()
    return listOf("com.google.android.youtube.tv", "com.google.android.youtube", null).map {
        Intent(Intent.ACTION_VIEW, Uri.parse(link)).setPackage(it).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
}

/** The link a page may offer, to be asked for another address of the library. */
const val CHANGE_ADDRESS_LINK = "mediabrowser:change-address"

/** Whether a page belongs to the library at `home`, and so may open inside the app. */
fun belongsTo(home: String, page: Uri): Boolean =
    page.isWeb() && page.host.equals(Uri.parse(home).host, ignoreCase = true)

private val ADDRESS = Regex(
    """(?:(https?)://)?([a-z0-9_-]+(?:\.[a-z0-9_-]+)*|\[[0-9a-f:.]+])(?::(\d{1,5}))?(/.*)?""",
    RegexOption.IGNORE_CASE,
)

/**
 * The full web address for what was typed or announced, or null when it can't be one. `http://` may be left out;
 * spaces are dropped, since on-screen keyboards add them after a dot.
 */
fun homeAddress(input: String): String? {
    val match = ADDRESS.matchEntire(input.filterNot { it.isWhitespace() }) ?: return null
    val (scheme, host, port, path) = match.destructured
    if (port.isNotEmpty() && port.toInt() !in 1..65535) return null
    // Browsers read an unfinished number address such as 192.168.1, or one with leading zeros, as another one.
    val parts = host.split('.')
    val isNumeric = parts.last().run { all { it.isDigit() } || startsWith("0x", ignoreCase = true) }
    if (isNumeric && (parts.size != 4 || parts.any { it.toUByteOrNull()?.toString() != it })) return null
    return buildString {
        val lowerScheme = scheme.lowercase().ifEmpty { "http" }
        append(lowerScheme).append("://").append(host.lowercase())
        // The usual port is left out, as browsers do, so that addresses can be compared.
        val usual = if (lowerScheme == "http") 80 else 443
        if (port.isNotEmpty() && port.toInt() != usual) append(':').append(port.toInt())
        append(path.ifEmpty { "/" })
    }
}
