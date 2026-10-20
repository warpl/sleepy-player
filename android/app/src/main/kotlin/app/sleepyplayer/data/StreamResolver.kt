package app.sleepyplayer.data

import app.sleepyplayer.core.StreamInfo
import app.sleepyplayer.core.Track
import java.io.IOException
import java.util.concurrent.Callable
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.Future

/**
 * Finds the streaming address of songs ahead of time. Asking yt-dlp is the slow part of starting a
 * song, so it is done for the songs that will play next while the current one plays, and for the song
 * just chosen the moment it is chosen. An answer is remembered for a few hours, and a song that is
 * already being looked up is not asked for twice.
 */
class StreamResolver(private val ytDlp: YtDlp) {
    private val pool = Executors.newFixedThreadPool(3) { r -> Thread(r, "stream-resolver").apply { isDaemon = true } }
    private val pending = ConcurrentHashMap<String, Future<StreamInfo?>>()

    /** Songs that could not be streamed, which are downloaded before they play instead. */
    private val downloadOnly = ConcurrentHashMap.newKeySet<String>()

    /** Starts looking [track] up if nobody has yet. Does not wait. */
    fun prefetch(track: Track) {
        if (track.id !in downloadOnly) start(track)
    }

    /** The streaming address, waiting for the lookup if it is still running; null if it must be downloaded. */
    fun resolve(track: Track): StreamInfo? {
        if (track.id in downloadOnly) return null
        val lookup = start(track)
        return try {
            lookup.get().also { if (it == null) downloadOnly += track.id }
        } catch (e: ExecutionException) {
            pending.remove(track.id)
            throw IOException(e.cause?.message ?: "Could not find this song", e.cause)
        }
    }

    /** The stream failed to play: from now on download this song first. False if that was already so. */
    fun fallBackToDownload(id: String): Boolean {
        pending.remove(id)
        return downloadOnly.add(id)
    }

    private fun start(track: Track): Future<StreamInfo?> =
        pending.compute(track.id) { _, old ->
            val usable = old != null && !(old.isDone && isStale(old))
            if (usable) old else pool.submit(Callable { ytDlp.streamInfo(track) })
        }!!

    private fun isStale(lookup: Future<StreamInfo?>): Boolean =
        try {
            val info = lookup.get()
            info == null || !info.isFresh(System.currentTimeMillis() / 1000)
        } catch (e: Exception) {
            true
        }
}
