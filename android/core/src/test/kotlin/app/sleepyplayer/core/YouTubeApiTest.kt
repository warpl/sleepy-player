package app.sleepyplayer.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** A fake YouTube: answers from a function and remembers every request. */
class FakeHttp(private val handler: (method: String, url: String, token: String?) -> HttpResponse) : Http {
    val requests = mutableListOf<Triple<String, String, String?>>()

    override fun get(url: String, bearerToken: String?): HttpResponse = answer("GET", url, bearerToken)
    override fun post(url: String, bearerToken: String?): HttpResponse = answer("POST", url, bearerToken)

    private fun answer(method: String, url: String, token: String?): HttpResponse {
        requests += Triple(method, url, token)
        return handler(method, url, token)
    }
}

private fun ok(body: String) = HttpResponse(200, body)

private fun api(http: Http, token: TokenProvider = TokenProvider { "tok" }) = YouTubeApi(http, token, "https://yt.test/v3")

private fun String.endpoint() = substringAfter("/v3/").substringBefore('?')
private fun String.param(name: String) =
    substringAfter('?', "").split('&').map { it.split('=', limit = 2) }.firstOrNull { it[0] == name }?.getOrNull(1)

class YouTubeApiTest {
    private fun video(id: String, title: String, channel: String, duration: String, category: String) =
        """{"id":"$id","snippet":{"title":"$title","channelTitle":"$channel","categoryId":"$category",
            "thumbnails":{"medium":{"url":"https://img/$id"}}},"contentDetails":{"duration":"$duration"}}"""

    @Test
    fun `likes are read with myRating and carry durations categories and clean artists`() {
        val http = FakeHttp { _, url, _ ->
            assertEquals("videos", url.endpoint())
            assertEquals("like", url.param("myRating"))
            ok("""{"items":[${video("v1", "Avenir", "Rowjay Cob - Topic", "PT2M46S", "10")},
                            ${video("v2", "Vlog", "Someone", "PT5M", "22")}]}""")
        }
        val liked = api(http).likedVideos()
        assertEquals(listOf("v1", "v2"), liked.map { it.id })
        assertEquals(166L, liked[0].durationSec)
        assertEquals("Rowjay Cob", liked[0].artist, "the Topic suffix is dropped")
        assertEquals("10", liked[0].categoryId)
        assertEquals("https://img/v1", liked[0].artUrl)
        assertEquals("tok", http.requests[0].third, "the call carries the token")
    }

    @Test
    fun `pages are followed until the list ends`() {
        val http = FakeHttp { _, url, _ ->
            when (url.param("pageToken")) {
                null -> ok("""{"nextPageToken":"P2","items":[${video("a", "A", "X", "PT1M", "10")}]}""")
                "P2" -> ok("""{"items":[${video("b", "B", "X", "PT1M", "10")}]}""")
                else -> error("unexpected page")
            }
        }
        assertEquals(listOf("a", "b"), api(http).likedVideos().map { it.id })
        assertEquals(2, http.requests.size)
    }

    @Test
    fun `a page token that does not advance is an error and not an endless loop`() {
        val http = FakeHttp { _, _, _ -> ok("""{"nextPageToken":"SAME","items":[]}""") }
        assertFailsWith<ApiException.Malformed> { api(http).likedVideos() }
    }

    @Test
    fun `an account without a channel has no playlists instead of an error`() {
        val http = FakeHttp { _, _, _ ->
            HttpResponse(404, """{"error":{"code":404,"message":"Channel not found.","errors":[{"reason":"channelNotFound"}]}}""")
        }
        assertTrue(api(http).playlists().isEmpty())
    }

    @Test
    fun `playlists read their title and size`() {
        val http = FakeHttp { _, _, _ ->
            ok("""{"items":[{"id":"PL1","snippet":{"title":"Mix"},"contentDetails":{"itemCount":7}}]}""")
        }
        assertEquals(listOf(Playlist("PL1", "Mix", 7)), api(http).playlists())
    }

    @Test
    fun `playlist songs skip deleted videos and get durations from a second call`() {
        val http = FakeHttp { _, url, _ ->
            when (url.endpoint()) {
                "playlistItems" -> ok(
                    """{"items":[
                        {"snippet":{"title":"Song One","videoOwnerChannelTitle":"Artist - Topic"},"contentDetails":{"videoId":"s1"}},
                        {"snippet":{"title":"Deleted video"},"contentDetails":{"videoId":"gone"}},
                        {"snippet":{"title":"Song Two","videoOwnerChannelTitle":"Band"},"contentDetails":{"videoId":"s2"}}]}""",
                )
                "videos" -> {
                    assertEquals("s1,s2", url.param("id")?.replace("%2C", ","))
                    ok("""{"items":[${video("s1", "Song One", "Artist", "PT3M", "10")},${video("s2", "Song Two", "Band", "PT4M10S", "10")}]}""")
                }
                else -> error("unexpected")
            }
        }
        val tracks = api(http).playlistTracks("PL1")
        assertEquals(listOf("s1", "s2"), tracks.map { it.id })
        assertEquals(listOf(180L, 250L), tracks.map { it.durationSec })
        assertEquals("Artist", tracks[0].artist)
    }

    @Test
    fun `a rejected token is refreshed once and the call retried`() {
        val tokens = mutableListOf<Boolean>()
        val http = FakeHttp { _, _, token -> if (token == "fresh") ok("""{"items":[]}""") else HttpResponse(401, "{}") }
        val provider = TokenProvider { force -> tokens += force; if (force) "fresh" else "stale" }
        assertTrue(api(http, provider).likedVideos().isEmpty())
        assertEquals(listOf(false, true), tokens)
    }

    @Test
    fun `a token that stays rejected means sign in again`() {
        val http = FakeHttp { _, _, _ -> HttpResponse(401, "{}") }
        assertFailsWith<ApiException.Unauthorized> { api(http).likedVideos() }
        assertEquals(2, http.requests.size, "one retry, not a loop")
    }

    @Test
    fun `liking is a POST with the rating in the address`() {
        val http = FakeHttp { _, _, _ -> HttpResponse(204, "") }
        api(http).rate("abc", true)
        api(http).rate("abc", false)
        assertEquals("POST", http.requests[0].first)
        assertEquals("like", http.requests[0].second.param("rating"))
        assertEquals("none", http.requests[1].second.param("rating"))
        assertEquals("abc", http.requests[0].second.param("id"))
    }

    @Test
    fun `quota errors are told apart`() {
        val http = FakeHttp { _, _, _ ->
            HttpResponse(403, """{"error":{"code":403,"message":"q","errors":[{"reason":"quotaExceeded"}]}}""")
        }
        assertFailsWith<ApiException.QuotaExceeded> { api(http).likedVideos() }
    }

    @Test
    fun `a not found error says which request and why`() {
        val http = FakeHttp { _, _, _ ->
            HttpResponse(404, """{"error":{"code":404,"message":"Playlist not found.","errors":[{"reason":"playlistNotFound"}]}}""")
        }
        val message = assertFailsWith<ApiException.NotFound> { api(http).playlistTracks("PLgone") }.message.orEmpty()
        assertTrue("playlistItems" in message && "playlistNotFound" in message, message)
    }

    @Test
    fun `durations are read from the ISO form`() {
        assertEquals(187L, parseIso8601Duration("PT3M7S"))
        assertEquals(3723L, parseIso8601Duration("PT1H2M3S"))
        assertEquals(86_400L + 60, parseIso8601Duration("P1DT1M"))
        assertNull(parseIso8601Duration("P0D"), "live streams have no length")
        assertNull(parseIso8601Duration("soon"))
    }

    @Test
    fun `durations are shown as the player shows them`() {
        assertEquals("0:05", formatDuration(5))
        assertEquals("3:35", formatDuration(215))
        assertEquals("1:02:03", formatDuration(3723))
    }
}
