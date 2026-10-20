package app.sleepyplayer.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** What to hand yt-dlp for a search or a pasted link; the same rules as the desktop app. */
object YtDlpJson {
    /** A pasted address goes through as it is; anything else is a search on [source]. */
    fun searchTarget(source: Source, input: String, limit: Int): String {
        val text = input.trim()
        if (text.startsWith("http://") || text.startsWith("https://")) return text
        return when (source) {
            Source.YOUTUBE -> "ytsearch$limit:$text"
            Source.SOUNDCLOUD -> "scsearch$limit:$text"
        }
    }

    /** yt-dlp's `-J` output: one video, or a playlist-like object with `entries`. */
    fun parseTracks(json: String): List<Track> {
        val root = try {
            Json.parseToJsonElement(json).jsonObject
        } catch (e: Exception) {
            throw IllegalArgumentException("bad yt-dlp output: ${e.message}")
        }
        val entries = root["entries"]
        return if (entries != null && entries !is JsonNull) {
            entries.jsonArray.mapNotNull { if (it is JsonObject) parseTrack(it) else null }
        } else {
            listOfNotNull(parseTrack(root))
        }
    }

    private fun parseTrack(v: JsonObject): Track? {
        val id = v.str("id") ?: return null
        val title = v.str("title") ?: "Untitled"
        val artist = v.str("channel") ?: v.str("uploader") ?: ""
        val duration = v["duration"]?.takeIf { it !is JsonNull }?.jsonPrimitive?.content?.toDoubleOrNull()
            ?.takeIf { it.isFinite() && it > 0 }?.toLong()

        if (isSoundCloud(v)) {
            val thumbnail = v.str("thumbnail")
                ?: v["thumbnails"]?.jsonArray?.lastOrNull()?.jsonObject?.str("url")
            return Track(
                id = "sc-" + id.replace(Regex("[^A-Za-z0-9_-]"), "_"),
                title = title,
                artist = artist,
                durationSec = duration,
                source = Source.SOUNDCLOUD,
                thumbnail = thumbnail,
                pageUrl = v.str("webpage_url") ?: v.str("url"),
            )
        }
        return Track(id = id, title = title, artist = artist, durationSec = duration)
    }

    private fun isSoundCloud(v: JsonObject): Boolean {
        fun key(name: String) = v.str(name)?.lowercase().orEmpty()
        return key("ie_key").startsWith("soundcloud") ||
            key("extractor_key").startsWith("soundcloud") ||
            key("webpage_url").contains("soundcloud.com") ||
            key("url").contains("soundcloud.com")
    }

    private fun JsonObject.str(key: String): String? =
        (this[key] as? JsonElement)?.takeIf { it !is JsonNull }?.jsonPrimitive?.content
}
