package app.sleepyplayer.data

import android.content.Context
import app.sleepyplayer.core.Source
import app.sleepyplayer.core.StreamInfo
import app.sleepyplayer.core.Track
import app.sleepyplayer.core.YtDlpJson
import com.yausername.ffmpeg.FFmpeg
import com.yausername.youtubedl_android.YoutubeDL
import com.yausername.youtubedl_android.YoutubeDLRequest
import java.io.File
import java.io.IOException
import java.util.concurrent.CountDownLatch
import kotlin.concurrent.thread

/**
 * yt-dlp on Android (the youtubedl-android library bundles it with its own Python): searching, and
 * saving the audio of a song to the cache so the player can play it.
 */
class YtDlp(private val context: Context) {
    private val ready = CountDownLatch(1)

    @Volatile
    private var initError: String? = null

    private val audioDir: File get() = File(context.cacheDir, "audio").apply { mkdirs() }

    /** Unpacks yt-dlp on a background thread; [search] and [audioFile] wait for it. */
    fun startInit() {
        thread(name = "yt-dlp-init") {
            try {
                YoutubeDL.getInstance().init(context)
                FFmpeg.getInstance().init(context)
            } catch (e: Exception) {
                initError = e.message ?: "yt-dlp could not start"
            } finally {
                ready.countDown()
            }
        }
    }

    private fun await() {
        ready.await()
        initError?.let { throw IOException("yt-dlp could not start: $it") }
    }

    /** Searches [source], or opens a pasted link. Blocking. */
    fun search(source: Source, input: String, limit: Int = 20): List<Track> {
        await()
        val request = YoutubeDLRequest(YtDlpJson.searchTarget(source, input, limit)).apply {
            addOption("-J")
            addOption("--flat-playlist")
            addOption("--skip-download")
            addOption("--no-warnings")
        }
        val out = YoutubeDL.getInstance().execute(request).out
        return YtDlpJson.parseTracks(out)
    }

    /** The page to ask yt-dlp about, and the audio format to ask for. */
    private fun whereFrom(track: Track): Pair<String, String> = when (track.source) {
        Source.YOUTUBE -> "https://www.youtube.com/watch?v=${track.id}" to "bestaudio[ext=m4a]/bestaudio"
        Source.SOUNDCLOUD -> (track.pageUrl ?: throw IOException("This SoundCloud song has no link to download from")) to
            // Plain https files only: a player can stream those as they are.
            "bestaudio[protocol=https][ext=mp3]/bestaudio[protocol=https]/bestaudio"
    }

    /**
     * Where [track]'s audio can be streamed from, without downloading it: the direct address that yt-dlp
     * finds (a second or two, mostly yt-dlp starting up and asking YouTube), or null when the only
     * choice is a playlist format that has to be downloaded. Blocking.
     */
    fun streamInfo(track: Track): StreamInfo? {
        await()
        val (url, format) = whereFrom(track)
        val request = YoutubeDLRequest(url).apply {
            addOption("-J")
            addOption("-f", format)
            addOption("--no-playlist")
            addOption("--no-warnings")
        }
        val out = YoutubeDL.getInstance().execute(request).out
        return YtDlpJson.parseStream(out, System.currentTimeMillis() / 1000)
    }

    /** The song's audio on disk, downloading it first if needed. Blocking, and slow the first time. */
    fun audioFile(track: Track): File {
        cached(track)?.let { return it }
        await()
        val (url, format) = whereFrom(track)
        val request = YoutubeDLRequest(url).apply {
            addOption("-f", format)
            addOption("--no-playlist")
            addOption("--no-part")
            addOption("--no-warnings")
            addOption("-o", File(audioDir, "${track.id}.%(ext)s").absolutePath)
        }
        YoutubeDL.getInstance().execute(request)
        return cached(track) ?: throw IOException("yt-dlp did not save the song")
    }

    private fun cached(track: Track): File? =
        audioDir.listFiles { f -> f.name.startsWith("${track.id}.") && !f.name.endsWith(".part") && f.length() > 0 }?.firstOrNull()

    /** Gets the newest yt-dlp, which YouTube's changes break every few weeks. Returns its version. */
    fun update(): String {
        await()
        YoutubeDL.getInstance().updateYoutubeDL(context)
        return YoutubeDL.getInstance().versionName(context) ?: "unknown"
    }
}
