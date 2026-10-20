package app.sleepyplayer.core

import java.net.URLEncoder
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** What went wrong talking to YouTube. */
sealed class ApiException(message: String) : Exception(message) {
    /** The sign-in is no longer valid: sign in again. */
    class Unauthorized : ApiException("Your Google sign-in expired. Sign in again.")

    class QuotaExceeded : ApiException("YouTube's daily quota is used up; try again tomorrow.")

    /** YouTube could not find [what], and said why. */
    class NotFound(what: String) : ApiException("YouTube could not find $what")

    class Http(val status: Int, detail: String) : ApiException("YouTube error $status: $detail")

    class Malformed(detail: String) : ApiException("Unexpected answer from YouTube: $detail")
}

/**
 * The part of the YouTube Data API v3 the app uses, with the account's own sign-in. Blocking: call it
 * from a background thread.
 */
class YouTubeApi(
    private val http: Http,
    private val tokens: TokenProvider,
    private val baseUrl: String = "https://www.googleapis.com/youtube/v3",
) {
    /** Everything the account has liked, newest first. Works for accounts with no YouTube channel. */
    fun likedVideos(): List<Track> =
        pages("videos", mapOf("part" to "snippet,contentDetails", "myRating" to "like"))
            .mapNotNull(::videoToTrack)

    /** The account's own playlists. An account without a channel has none. */
    fun playlists(): List<Playlist> =
        try {
            pages("playlists", mapOf("part" to "snippet,contentDetails", "mine" to "true")).mapNotNull { item ->
                val obj = item.jsonObject
                val id = obj.string("id") ?: return@mapNotNull null
                val title = obj["snippet"]?.jsonObject?.string("title") ?: "Untitled"
                val count = obj["contentDetails"]?.jsonObject?.get("itemCount")?.jsonPrimitive?.content?.toIntOrNull() ?: 0
                Playlist(id, title, count)
            }
        } catch (e: ApiException.NotFound) {
            emptyList()
        }

    /** A playlist's playable songs in order, with durations. Deleted and private videos are skipped. */
    fun playlistTracks(playlistId: String): List<Track> {
        val entries = pages("playlistItems", mapOf("part" to "snippet,contentDetails", "playlistId" to playlistId))
        val tracks = entries.mapNotNull { item ->
            val obj = item.jsonObject
            val videoId = obj["contentDetails"]?.jsonObject?.string("videoId") ?: return@mapNotNull null
            val snippet = obj["snippet"]?.jsonObject ?: return@mapNotNull null
            // Deleted and private videos stay listed, with no owner.
            val owner = snippet.string("videoOwnerChannelTitle") ?: return@mapNotNull null
            Track(
                id = videoId,
                title = snippet.string("title") ?: "Untitled",
                artist = cleanArtist(owner),
                thumbnail = thumbnailOf(snippet),
            )
        }
        return withDetails(tracks)
    }

    /** Likes a video, or removes the like. Setting a rating twice is harmless. */
    fun rate(videoId: String, like: Boolean) {
        val rating = if (like) "like" else "none"
        val url = "$baseUrl/videos/rate?id=${enc(videoId)}&rating=$rating"
        send { token -> http.post(url, token) }
    }

    // ---- internals ----

    /** Fills in duration and category, which playlist items do not carry. */
    private fun withDetails(tracks: List<Track>): List<Track> {
        val details = HashMap<String, Track>()
        for (batch in tracks.chunked(50)) {
            val body = getJson("videos", mapOf("part" to "snippet,contentDetails", "id" to batch.joinToString(",") { it.id }))
            for (item in body["items"]?.jsonArray.orEmpty()) videoToTrack(item)?.let { details[it.id] = it }
        }
        return tracks.map { t -> details[t.id]?.let { d -> t.copy(durationSec = d.durationSec, categoryId = d.categoryId) } ?: t }
    }

    /** Follows `nextPageToken` until the list ends. */
    private fun pages(endpoint: String, params: Map<String, String>): List<JsonElement> {
        val all = ArrayList<JsonElement>()
        var pageToken: String? = null
        repeat(MAX_PAGES) {
            val query = params + ("maxResults" to "50") + (pageToken?.let { mapOf("pageToken" to it) } ?: emptyMap())
            val body = getJson(endpoint, query)
            all += body["items"]?.jsonArray.orEmpty()
            val next = body.string("nextPageToken") ?: return all
            if (next == pageToken) throw ApiException.Malformed("the page token did not advance")
            pageToken = next
        }
        throw ApiException.Malformed("more than $MAX_PAGES pages")
    }

    private fun getJson(endpoint: String, query: Map<String, String>): JsonObject {
        val url = "$baseUrl/$endpoint?" + query.entries.joinToString("&") { (k, v) -> "${enc(k)}=${enc(v)}" }
        val response = send(endpoint) { token -> http.get(url, token) }
        return try {
            Json.parseToJsonElement(response.body).jsonObject
        } catch (e: Exception) {
            throw ApiException.Malformed(e.message ?: "not JSON")
        }
    }

    /** One authenticated request: refreshes the token once on 401 and turns failures into [ApiException]s. */
    private fun send(what: String = "that", call: (String) -> HttpResponse): HttpResponse {
        var response = call(tokens.token(false))
        if (response.status == 401) response = call(tokens.token(true))
        if (response.status in 200..299) return response
        throw classify(response, what)
    }

    private fun classify(response: HttpResponse, what: String): ApiException {
        val error = runCatching { Json.parseToJsonElement(response.body).jsonObject["error"]?.jsonObject }.getOrNull()
        val message = error?.string("message").orEmpty()
        val reason = error?.get("errors")?.jsonArray?.firstOrNull()?.jsonObject?.string("reason").orEmpty()
        return when {
            response.status == 401 -> ApiException.Unauthorized()
            reason in QUOTA_REASONS -> ApiException.QuotaExceeded()
            response.status == 404 -> ApiException.NotFound("\"$what\" (${listOf(reason, message).filter { it.isNotEmpty() }.joinToString(": ")})")
            else -> ApiException.Http(response.status, listOf(reason, message).filter { it.isNotEmpty() }.joinToString(": ").ifEmpty { "no details" })
        }
    }

    private fun videoToTrack(item: JsonElement): Track? {
        val obj = item.jsonObject
        val id = obj.string("id") ?: return null
        val snippet = obj["snippet"]?.jsonObject ?: return null
        val channel = snippet.string("channelTitle") ?: return null
        return Track(
            id = id,
            title = snippet.string("title") ?: "Untitled",
            artist = cleanArtist(channel),
            durationSec = obj["contentDetails"]?.jsonObject?.string("duration")?.let(::parseIso8601Duration),
            thumbnail = thumbnailOf(snippet),
            categoryId = snippet.string("categoryId"),
        )
    }

    private fun thumbnailOf(snippet: JsonObject): String? {
        val thumbs = snippet["thumbnails"]?.jsonObject ?: return null
        return listOf("medium", "high", "default", "standard", "maxres").firstNotNullOfOrNull { thumbs[it]?.jsonObject?.string("url") }
    }

    private fun enc(s: String) = URLEncoder.encode(s, "UTF-8")

    private companion object {
        const val MAX_PAGES = 200
        val QUOTA_REASONS = setOf("quotaExceeded", "dailyLimitExceeded", "rateLimitExceeded")
    }
}

private fun JsonObject.string(key: String): String? = this[key]?.takeIf { it !is kotlinx.serialization.json.JsonNull }?.jsonPrimitive?.content

private fun JsonArray?.orEmpty(): List<JsonElement> = this ?: emptyList()

/** YouTube names artist channels "<Artist> - Topic". */
fun cleanArtist(channelTitle: String): String = channelTitle.removeSuffix(" - Topic").trim()

/** "PT3M7S" to 187; null for anything it cannot read, such as a live stream's "P0D". */
fun parseIso8601Duration(text: String): Long? {
    val match = Regex("""^P(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:(\d+)S)?)?$""").matchEntire(text) ?: return null
    val (d, h, m, s) = match.destructured
    val seconds = (d.toLongOrNull() ?: 0) * 86_400 + (h.toLongOrNull() ?: 0) * 3600 + (m.toLongOrNull() ?: 0) * 60 + (s.toLongOrNull() ?: 0)
    return seconds.takeIf { it > 0 }
}
