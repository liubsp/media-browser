package io.github.mediabrowser

import android.content.Intent
import android.net.Uri
import java.net.URISyntaxException

/** The programs a page may open. */
enum class Player(val packageName: String, val label: String) {
    JUST_PLAYER("com.brouken.player", "Just Player"),
    VLC("org.videolan.vlc", "VLC"),
}

/** A film a page asks to open in a player. */
data class PlayerRequest(val player: Player, val film: Uri, val type: String?, val title: String?) {
    /**
     * Carries the address, type and title, and nothing else: given a position, subtitles or a request for a
     * result, Just Player no longer remembers where the film stopped.
     */
    fun intent(): Intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(film, type)
        .setPackage(player.packageName)
        .apply { if (title != null) putExtra("title", title) }
}

/** What a page's link to a player comes to. */
sealed interface PlayerLink {
    data class Film(val request: PlayerRequest) : PlayerLink

    /** The film's address isn't https. Films never travel unencrypted, so it doesn't open. */
    data object Unencrypted : PlayerLink
}

/**
 * Reads an `intent:` link, or gives null when it is anything but a film for one of the players. Only the known
 * parts are taken over, so a link can't name a component, set flags or slip in further extras.
 */
fun playerLink(link: String): PlayerLink? {
    if (!link.startsWith("intent:")) return null
    val asked = try {
        Intent.parseUri(link, Intent.URI_INTENT_SCHEME)
    } catch (_: URISyntaxException) {
        return null
    } catch (_: IllegalArgumentException) {
        return null
    }
    val player = Player.entries.find { it.packageName == asked.`package` } ?: return null
    val film = asked.data ?: return null
    if (asked.action != Intent.ACTION_VIEW) return null
    if (film.scheme != "https" || film.host.isNullOrEmpty()) return PlayerLink.Unencrypted
    return PlayerLink.Film(PlayerRequest(player, film, asked.type, asked.getStringExtra("title")))
}

/**
 * Whether `address` belongs to the library at `home`, and so may open inside the app: https pages of the same
 * host, and plain http only at the very host and port the user chose.
 */
fun belongsTo(home: String, address: Uri): Boolean {
    val library = Uri.parse(home)
    return when (address.scheme) {
        "https" -> address.host.equals(library.host, ignoreCase = true)
        "http" -> library.scheme == "http" && address.host.equals(library.host, ignoreCase = true) &&
            address.httpPort() == library.httpPort()
        else -> false
    }
}

private fun Uri.httpPort() = if (port == -1) 80 else port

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
    // Browsers read an unfinished number address such as 192.168.1 as another, complete one.
    if (host.all { it.isDigit() || it == '.' }) {
        val parts = host.split('.')
        if (parts.size != 4 || parts.any { it.length > 3 || it.toInt() > 255 }) return null
    }
    return buildString {
        append(scheme.lowercase().ifEmpty { "http" }).append("://").append(host.lowercase())
        if (port.isNotEmpty()) append(':').append(port)
        append(path.ifEmpty { "/" })
    }
}
