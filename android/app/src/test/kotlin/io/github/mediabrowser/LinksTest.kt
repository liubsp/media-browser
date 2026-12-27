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

    @Test
    fun `a video link opens its player with the exact address, type and title`() {
        for (name in listOf("com.brouken.player", "org.videolan.vlc")) {
            val intent = playerRequest(link().replace("com.brouken.player", name))!!.intent()
            assertEquals(name, intent.`package`)
            assertEquals(Intent.ACTION_VIEW, intent.action)
            assertEquals("https://media.example:8090/media/abc/Test%20Film%20(2024).mkv", intent.dataString)
            assertEquals("video/x-matroska", intent.type)
            assertEquals("Test Film", intent.getStringExtra("title"))
            // Only Just Player is started afresh for every video.
            val startsAfresh = intent.flags and Intent.FLAG_ACTIVITY_CLEAR_TASK != 0
            assertEquals(name, name == "com.brouken.player", startsAfresh)
        }
    }

    /** As the web program writes a name into a link: everything but letters, digits and -._~ in percent form. */
    private fun encoded(name: String) = Uri.encode(name).replace(Regex("[!'()*]")) { "%%%02X".format(it.value[0].code) }

    @Test
    fun `the player gets the address of any name byte for byte, and its title`() {
        for (name in listOf(
            "What #1?", "100% Wolf", "50%25 off", "Fast; Furious;end", "It's \"Quoted\" & <b>", "Party \uD83C\uDF89",
            "Северный перрон", "雪の灯台", "a+b=c", "S.title=x;scheme=file", "intent#Intent;end",
        )) {
            for (text in listOf(encoded(name), Uri.encode(name))) {
                val path = "media.example:8090/media/abc/$text.mkv"
                val link = link(path).replace("S.title=Test%20Film", "S.title=$text")
                val intent = playerRequest(link)!!.intent()
                assertEquals(name, "https://$path", intent.dataString)
                assertEquals(name, name, intent.getStringExtra("title"))
            }
        }
    }

    @Test
    fun `a video on plain http opens too`() {
        assertEquals("http", playerRequest(link().replace("scheme=https;", "scheme=http;"))!!.video.scheme)
    }

    @Test
    fun `only http and https addresses open, however the link spells them`() {
        val https = "scheme=https;"
        for (link in listOf(
            link().replace(https, "scheme=HTTP;"),
            link().replace(https, "scheme= https;"),
            link().replace(https, ""),
            link().replace(https, "scheme=;"),
            link().replace(https, "scheme=https;scheme=file;"),
            link().replace(https, "scheme=file;"),
            link().replace(https, "scheme=content;"),
            link().replace(https, "scheme=rtsp;"),
            link().replace(https, "scheme=javascript;"),
            link().replace("intent://", "intent:file:///sdcard/").replace(https, ""),
            link().replace("intent://", "intent:http://"),
            link(address = ""),
        )) {
            assertNull(link, playerRequest(link))
        }
    }

    @Test
    fun `whatever a link says, the player gets a web address of the named server or nothing`() {
        for (scheme in listOf("http", "https", "HTTPS", "file", "", "file:https", "https:file")) {
            for (second in listOf("", "scheme=http;", "scheme=file;", "scheme=content;")) {
                for (start in listOf("intent://", "intent:http://", "intent:file://", "intent:FILE://")) {
                    val link = link().replace("scheme=https;", "scheme=$scheme;$second").replace("intent://", start)
                    val address = (playerRequest(link) ?: continue).intent().dataString!!
                    assertTrue(link, Regex("https?://media\\.example:8090/.*").matches(address))
                }
            }
        }
    }

    @Test
    fun `nothing else in a link reaches the player`() {
        val intent = playerRequest(
            link().replace(
                ";end",
                ";component=com.brouken.player/.Other;launchFlags=0x10000001;i.position=5000;B.return_result=true;" +
                    "S.subs=http%3A%2F%2Fx;category=android.intent.category.HOME;SEL;package=com.other;end",
            ),
        )!!.intent()
        assertEquals(setOf("title"), intent.extras!!.keySet())
        assertNull(intent.component)
        assertNull(intent.selector)
        assertNull(intent.categories)
        assertEquals(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK, intent.flags)
    }

    @Test
    fun `links that aren't a video for a known player are refused`() {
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
        for (link in refused) assertNull(link, playerRequest(link))
    }

    @Test
    fun `a trailer opens at YouTube, and no other address does`() {
        val trailer = "https://www.youtube.com/watch?v=aB-9_x"
        val intents = trailerIntents(trailer)
        assertEquals("com.google.android.youtube.tv", intents.first().`package`)
        for (intent in intents) {
            assertEquals(Intent.ACTION_VIEW, intent.action)
            assertEquals(trailer, intent.dataString)
        }
        for (link in listOf(
            "http://www.youtube.com/watch?v=aB-9_x", "https://www.youtube.com.evil.example/watch?v=aB-9_x",
            "https://evil.example/https://www.youtube.com/watch?v=aB-9_x", "$trailer&list=x", "$trailer#x", "$trailer\n",
            "https://www.youtube.com/watch?v=", "https://www.youtube.com/", "intent:$trailer", "",
        )) {
            assertTrue(link, trailerIntents(link).isEmpty())
        }
    }

    @Test
    fun `only pages of the library's host open inside the app`() {
        val home = "http://media.example:8080/"
        for (page in listOf("http://media.example:8080/film/1", "https://MEDIA.example/")) {
            assertTrue(page, belongsTo(home, Uri.parse(page)))
        }
        for (page in listOf(
            "http://other.example:8080/", "https://other.example/",
            "http://media.example.evil.example/", "http://media.example@evil.example/",
            "file:///sdcard/x.html", "javascript:alert(1)", "content://media.example/x", "about:blank",
        )) {
            assertFalse(page, belongsTo(home, Uri.parse(page)))
        }
    }

    @Test
    fun `typed addresses are completed`() {
        val expected = mapOf(
            "192.168.1.20:8080" to "http://192.168.1.20:8080/",
            "192.168.1.20" to "http://192.168.1.20/",
            " 192.168. 1.20:8080 " to "http://192.168.1.20:8080/",
            "Media-Box" to "http://media-box/",
            "HTTPS://Media.Example/Library" to "https://media.example/Library",
            "http://media_box.lan:81/a?b=c" to "http://media_box.lan:81/a?b=c",
            "http://media.example:80/a" to "http://media.example/a",
            "https://media.example:443" to "https://media.example/",
            "[fd00::1]:8080" to "http://[fd00::1]:8080/",
        )
        for ((typed, address) in expected) assertEquals(typed, address, homeAddress(typed))
    }

    @Test
    fun `unfinished or foreign addresses are refused`() {
        for (typed in listOf(
            "", "http://", "192.168.1.", "192.168.1", "192.168.1.300", "192.168.1.020", "192.168.1.0x14", "1921681020",
            "media..example", ".example",
            "media.example:", "media.example:0", "media.example:70000", "ftp://media.example", "file:///etc/hosts",
            "javascript:alert(1)", "user:secret@media.example", "?",
        )) {
            assertNull(typed, homeAddress(typed))
        }
    }
}
