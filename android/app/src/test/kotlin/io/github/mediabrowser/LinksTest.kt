package io.github.mediabrowser

import android.content.Intent
import android.net.Uri
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LinksTest {
    private fun link(
        address: String = "media.example:8090/media/abc/Test%20Film%20(2024).mkv",
        parts: String = "scheme=https;action=android.intent.action.VIEW;type=video/x-matroska;" +
            "package=com.brouken.player;S.title=Test%20Film",
    ) = "intent://$address#Intent;$parts;end"

    private fun request(link: String) = (playerLink(link) as PlayerLink.Film).request

    @Test
    fun `a film link opens its player with the exact address, type and title`() {
        for (name in listOf("com.brouken.player", "org.videolan.vlc")) {
            val intent = request(link().replace("com.brouken.player", name)).intent()
            assertEquals(name, intent.`package`)
            assertEquals(Intent.ACTION_VIEW, intent.action)
            assertEquals("https://media.example:8090/media/abc/Test%20Film%20(2024).mkv", intent.dataString)
            assertEquals("video/x-matroska", intent.type)
            assertEquals("Test Film", intent.getStringExtra("title"))
        }
    }

    @Test
    fun `a film that isn't on https is refused as unencrypted, however the link spells it`() {
        val https = "scheme=https;"
        for (link in listOf(
            link().replace(https, "scheme=http;"),
            link().replace(https, "scheme=HTTP;"),
            link().replace(https, "scheme=Http;"),
            link().replace(https, "scheme= https;"),
            link().replace(https, ""),
            link().replace(https, "scheme=;"),
            link().replace(https, "scheme=https;scheme=http;"),
            link().replace(https, "scheme=file;"),
            link().replace(https, "scheme=content;"),
            link().replace(https, "scheme=rtsp;"),
            link().replace("intent://", "intent:http://").replace(https, ""),
            link().replace("intent://", "intent:http://"),
            link().replace("intent://", "intent:https://"),
            link(address = ""),
        )) {
            assertEquals(link, PlayerLink.Unencrypted, playerLink(link))
        }
    }

    @Test
    fun `whatever a link says, the player gets https or nothing`() {
        for (scheme in listOf("http", "https", "HTTP", "HTTPS", "", "http:https", "https:http")) {
            for (second in listOf("", "scheme=http;", "scheme=https;", "scheme=HTTP;")) {
                for (start in listOf("intent://", "intent:http://", "intent:https://", "intent:HTTP://")) {
                    val link = link().replace("scheme=https;", "scheme=$scheme;$second").replace("intent://", start)
                    val opened = playerLink(link) as? PlayerLink.Film ?: continue
                    assertTrue(link, opened.request.intent().dataString!!.startsWith("https://media.example:8090/"))
                }
            }
        }
    }

    @Test
    fun `nothing else in a link reaches the player`() {
        val intent = request(
            link().replace(
                ";end",
                ";component=com.brouken.player/.Other;launchFlags=0x10000001;i.position=5000;B.return_result=true;" +
                    "S.subs=http%3A%2F%2Fx;category=android.intent.category.HOME;SEL;package=com.other;end",
            ),
        ).intent()
        assertEquals(setOf("title"), intent.extras!!.keySet())
        assertNull(intent.component)
        assertNull(intent.selector)
        assertNull(intent.categories)
        assertEquals(0, intent.flags)
    }

    @Test
    fun `links that aren't a film for a known player are refused`() {
        val refused = listOf(
            link().replace("com.brouken.player", "com.android.settings"),
            link().replace("package=com.brouken.player;", ""),
            link().replace("package=com.brouken.player;", "component=com.brouken.player/.PlayerActivity;"),
            link().replace("intent.action.VIEW", "intent.action.DELETE"),
            link().replace(";end", ";launchFlags=oops;end"),
            link().removeSuffix("end"),
            "http://media.example/",
            "market://details?id=com.brouken.player",
            "android-app://com.brouken.player/http/media.example/film.mkv",
            "",
        )
        for (link in refused) assertNull(link, playerLink(link))
    }

    @Test
    fun `only pages of the library's host open inside the app`() {
        val home = "http://media.example:8080/"
        for (page in listOf("http://media.example:8080/film/1", "https://MEDIA.example/", "https://media.example:1/")) {
            assertTrue(page, belongsTo(home, Uri.parse(page)))
        }
        for (page in listOf(
            "http://other.example:8080/", "https://other.example/", "http://media.example/", "http://media.example.evil.example/", "http://media.example@evil.example/",
            "file:///sdcard/x.html", "javascript:alert(1)", "content://media.example/x", "about:blank",
        )) {
            assertFalse(page, belongsTo(home, Uri.parse(page)))
        }
        assertFalse(belongsTo("https://media.example/", Uri.parse("http://media.example/")))
        assertFalse(belongsTo("https://media.example:80/", Uri.parse("http://media.example/")))
    }

    @Test
    fun `typed addresses are completed`() {
        val expected = mapOf(
            "192.168.1.20:8080" to "http://192.168.1.20:8080/",
            "192.168.1.20" to "http://192.168.1.20/",
            " 192.168. 1.20:8080 " to "http://192.168.1.20:8080/",
            "Media-Box" to "http://media-box/",
            "HTTPS://Media.Example/Library" to "https://media.example/Library",
            "http://media_box.lan:80/a?b=c" to "http://media_box.lan:80/a?b=c",
            "[fd00::1]:8080" to "http://[fd00::1]:8080/",
        )
        for ((typed, address) in expected) assertEquals(typed, address, homeAddress(typed))
    }

    @Test
    fun `unfinished or foreign addresses are refused`() {
        for (typed in listOf(
            "", "http://", "192.168.1.", "192.168.1", "192.168.1.300", "1921681020", "media..example", ".example",
            "media.example:", "media.example:0", "media.example:70000", "ftp://media.example", "file:///etc/hosts",
            "javascript:alert(1)", "user:secret@media.example", "?",
        )) {
            assertNull(typed, homeAddress(typed))
        }
    }
}
