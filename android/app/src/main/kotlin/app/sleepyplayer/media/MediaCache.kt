package app.sleepyplayer.media

import android.content.Context
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import androidx.media3.database.StandaloneDatabaseProvider
import androidx.media3.datasource.cache.LeastRecentlyUsedCacheEvictor
import androidx.media3.datasource.cache.SimpleCache
import java.io.File

/**
 * The audio the player has fetched, kept on disk (up to 1 GB, oldest dropped first). A song played
 * before starts at once and needs neither yt-dlp nor the network. There may be only one cache for a
 * folder in a process, hence the single instance.
 */
@OptIn(UnstableApi::class)
object MediaCache {
    private var cache: SimpleCache? = null

    @Synchronized
    fun get(context: Context): SimpleCache =
        cache ?: SimpleCache(
            File(context.cacheDir, "media"),
            LeastRecentlyUsedCacheEvictor(1L shl 30),
            StandaloneDatabaseProvider(context),
        ).also { cache = it }
}
