package app.sleepyplayer.core

import java.io.File
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.Json

private val json = Json { ignoreUnknownKeys = true; prettyPrint = true }

/** Writes next to the target and renames, so a crash cannot leave half a file. */
private fun writeAtomically(file: File, text: String) {
    file.absoluteFile.parentFile?.mkdirs()
    val tmp = File(file.path + ".tmp")
    tmp.writeText(text)
    if (!tmp.renameTo(file)) {
        file.writeText(text)
        tmp.delete()
    }
}

/**
 * Songs liked from sites the app has no account for (SoundCloud). They are kept in a file of
 * their own, newest first, and listed in "Liked songs" with the YouTube likes.
 */
class LocalLikes(private val file: File, private val now: () -> Long = { System.currentTimeMillis() / 1000 }) {
    private val serializer = ListSerializer(Track.serializer())
    private var tracks: MutableList<Track> =
        runCatching { json.decodeFromString(serializer, file.readText()).toMutableList() }.getOrDefault(mutableListOf())

    val all: List<Track> get() = tracks.toList()

    fun contains(id: String) = tracks.any { it.id == id }

    /** Likes [track], or removes the like if it was liked. Returns whether it is liked now. */
    fun toggle(track: Track): Boolean {
        val at = tracks.indexOfFirst { it.id == track.id }
        val liked = if (at >= 0) {
            tracks.removeAt(at)
            false
        } else {
            tracks.add(0, track.copy(likedAt = now()))
            true
        }
        writeAtomically(file, json.encodeToString(serializer, tracks))
        return liked
    }
}

/**
 * When each YouTube like was made, so YouTube and SoundCloud likes can be listed in one order. The
 * API does not say, so: a like seen for the first time is dated now, except in the very first sync,
 * where nothing is known and every like counts as 0 (old) and keeps the API's order.
 */
class LikeTimes(private val file: File, private val now: () -> Long = { System.currentTimeMillis() / 1000 }) {
    private val serializer = MapSerializer(String.serializer(), Long.serializer())
    private var times: MutableMap<String, Long> =
        runCatching { json.decodeFromString(serializer, file.readText()).toMutableMap() }.getOrDefault(mutableMapOf())

    /** True until the first [update]: the file did not exist yet. */
    private var first = !file.exists()

    fun timeOf(id: String): Long = times[id] ?: 0

    /** Takes in the account's likes (newest first) after a sync. */
    fun update(idsNewestFirst: List<String>) {
        val stamp = now()
        val updated = HashMap<String, Long>()
        for (id in idsNewestFirst) updated[id] = times[id] ?: if (first) 0 else stamp
        times = updated
        first = false
        save()
    }

    /** A like made in the app. */
    fun liked(id: String) {
        times[id] = now()
        first = false
        save()
    }

    fun unliked(id: String) {
        times.remove(id)
        save()
    }

    private fun save() = writeAtomically(file, json.encodeToString(serializer, times))
}

/**
 * The "Liked songs" list: YouTube and SoundCloud likes mixed in the order they were made, newest
 * first. Likes of unknown age (time 0) stay below everything dated, in their own order.
 */
fun mergeLiked(local: List<Track>, youtube: List<Track>, youtubeTime: (String) -> Long): List<Track> =
    (youtube.map { youtubeTime(it.id) to it } + local.map { (it.likedAt ?: 0L) to it })
        .sortedByDescending { it.first } // stable, so equal times keep their order
        .map { it.second }
