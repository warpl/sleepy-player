package app.sleepyplayer.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class YtDlpJsonTest {
    @Test
    fun `searches are built per source and links pass through`() {
        assertEquals("ytsearch30:daft punk", YtDlpJson.searchTarget(Source.YOUTUBE, "  daft punk ", 30))
        assertEquals("scsearch30:night", YtDlpJson.searchTarget(Source.SOUNDCLOUD, "night", 30))
        assertEquals("https://soundcloud.com/a/b", YtDlpJson.searchTarget(Source.YOUTUBE, "https://soundcloud.com/a/b", 30))
    }

    @Test
    fun `a search result list is parsed and unavailable entries are skipped`() {
        val tracks = YtDlpJson.parseTracks(
            """{"entries":[{"id":"abc123","title":"Song A","channel":"Artist A","duration":215.0},null,
                            {"id":"def456","title":"Song B","uploader":"Artist B","duration":null}]}""",
        )
        assertEquals(2, tracks.size)
        assertEquals(Track("abc123", "Song A", "Artist A", 215), tracks[0])
        assertEquals("Artist B", tracks[1].artist)
        assertEquals(null, tracks[1].durationSec)
    }

    @Test
    fun `a single video is parsed too`() {
        val tracks = YtDlpJson.parseTracks("""{"id":"xyz","title":"Solo","channel":"Chan","duration":60}""")
        assertEquals(listOf(Track("xyz", "Solo", "Chan", 60)), tracks)
    }

    @Test
    fun `soundcloud entries are recognized and get their own ids`() {
        val tracks = YtDlpJson.parseTracks(
            """{"entries":[
              {"id":"123456","title":"Night Walk","uploader":"Lo Fi Fox","duration":181.4,"ie_key":"Soundcloud",
               "url":"https://api.soundcloud.com/tracks/123456","thumbnails":[{"url":"small"},{"url":"large"}]},
              {"id":"9","title":"By page","uploader":"X","webpage_url":"https://soundcloud.com/x/by-page"},
              {"id":"abc","title":"A YouTube one","channel":"Chan","url":"https://www.youtube.com/watch?v=abc"}]}""",
        )
        assertEquals("sc-123456", tracks[0].id)
        assertEquals(Source.SOUNDCLOUD, tracks[0].source)
        assertEquals("large", tracks[0].thumbnail)
        assertEquals("https://api.soundcloud.com/tracks/123456", tracks[0].pageUrl)
        assertEquals("Lo Fi Fox · SoundCloud", tracks[0].byline)
        assertEquals(Source.SOUNDCLOUD, tracks[1].source, "recognized by its page address")
        assertEquals("abc" to Source.YOUTUBE, tracks[2].id to tracks[2].source)
        assertEquals("Chan", tracks[2].byline, "YouTube needs no label")
    }

    @Test
    fun `soundcloud ids are safe file names`() {
        val track = YtDlpJson.parseTracks(
            """{"id":"soundcloud:tracks:77/../x","title":"t","ie_key":"Soundcloud","url":"https://soundcloud.com/a/b"}""",
        )[0]
        assertTrue(track.id.all { it.isLetterOrDigit() || it == '-' || it == '_' }, track.id)
    }

    @Test
    fun `garbage is rejected`() {
        assertFailsWith<IllegalArgumentException> { YtDlpJson.parseTracks("not json") }
    }

    @Test
    fun `youtube covers come from the id and soundcloud covers from the entry`() {
        assertEquals("https://i.ytimg.com/vi/abc/mqdefault.jpg", Track("abc", "t", "a").artUrl)
        assertEquals(null, Track("sc-1", "t", "a", source = Source.SOUNDCLOUD).artUrl)
        assertEquals("https://music.youtube.com/watch?v=abc", Track("abc", "t", "a").webUrl)
    }
}
