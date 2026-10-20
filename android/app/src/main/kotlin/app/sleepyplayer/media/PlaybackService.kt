package app.sleepyplayer.media

import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.datasource.ResolvingDataSource
import androidx.media3.datasource.cache.CacheDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaLibraryService.LibraryParams
import androidx.media3.session.MediaLibraryService.MediaLibrarySession
import androidx.media3.session.MediaSession
import app.sleepyplayer.AppGraph
import app.sleepyplayer.SleepyApp
import app.sleepyplayer.core.Source
import app.sleepyplayer.core.Track
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.guava.future

/**
 * The player. It runs as a service so music keeps playing with the screen off, and it offers a
 * browse tree (Liked songs, Playlists, search) so that Android Auto can show the library on the
 * car's screen and play from it. The phone's own screens are just another controller of it.
 */
@OptIn(UnstableApi::class)
class PlaybackService : MediaLibraryService() {
    private var session: MediaLibrarySession? = null
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val searches = ConcurrentHashMap<String, List<Track>>()
    private val graph: AppGraph get() = (application as SleepyApp).graph

    override fun onCreate() {
        super.onCreate()

        // A song is queued by id. When the player needs its audio, this finds where to read it from:
        // normally the direct address yt-dlp found (usually looked up already, see [prefetchAhead]),
        // otherwise a file downloaded first. It runs on the player's loading thread.
        val resolver = ResolvingDataSource.Resolver { dataSpec ->
            val id = dataSpec.uri.lastPathSegment ?: throw IOException("No song to play")
            val track = graph.registry[id] ?: throw IOException("Unknown song $id")
            val stream = graph.streams.resolve(track)
            if (stream != null) {
                dataSpec.buildUpon()
                    .setUri(Uri.parse(stream.url))
                    .setHttpRequestHeaders(stream.headers.filterKeys { !it.equals("Accept-Encoding", ignoreCase = true) })
                    .build()
            } else {
                dataSpec.withUri(Uri.fromFile(graph.ytDlp.audioFile(track)))
            }
        }
        val http = DefaultHttpDataSource.Factory()
            .setAllowCrossProtocolRedirects(true)
            .setConnectTimeoutMs(10_000)
            .setReadTimeoutMs(15_000)
        val upstream = ResolvingDataSource.Factory(DefaultDataSource.Factory(this, http), resolver)
        // The cache sits in front, so a song heard before starts instantly and asks yt-dlp for nothing.
        val dataSources = CacheDataSource.Factory()
            .setCache(MediaCache.get(this))
            .setUpstreamDataSourceFactory(upstream)
            .setFlags(CacheDataSource.FLAG_IGNORE_CACHE_ON_ERROR)

        val player = ExoPlayer.Builder(this)
            .setMediaSourceFactory(DefaultMediaSourceFactory(dataSources))
            .setAudioAttributes(
                AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MUSIC).build(),
                /* handleAudioFocus = */ true,
            )
            .setHandleAudioBecomingNoisy(true)
            .build()
        player.addListener(object : Player.Listener {
            override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) = prefetchAhead(player)

            override fun onPlayerError(error: PlaybackException) {
                // Streaming failed (an address YouTube refused, say): try once more, downloading the song first.
                val id = player.currentMediaItem?.mediaId ?: return
                if (graph.streams.fallBackToDownload(id)) player.prepare()
            }
        })
        session = MediaLibrarySession.Builder(this, player, LibraryCallback()).build()
    }

    /** Looks up the next songs while the current one plays, so each starts without a wait. */
    private fun prefetchAhead(player: Player) {
        val next = player.nextMediaItemIndex.takeIf { it != C.INDEX_UNSET }
        // With shuffle on, only the next song is known.
        val after = (player.currentMediaItemIndex + 2).takeIf { !player.shuffleModeEnabled && it < player.mediaItemCount }
        listOfNotNull(next, after).forEach { index ->
            graph.registry[player.getMediaItemAt(index).mediaId]?.let(graph.streams::prefetch)
        }
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

    override fun onTaskRemoved(rootIntent: android.content.Intent?) {
        val player = session?.player
        if (player == null || !player.playWhenReady || player.mediaItemCount == 0) stopSelf()
    }

    override fun onDestroy() {
        session?.run {
            player.release()
            release()
        }
        session = null
        scope.cancel()
        super.onDestroy()
    }

    private inner class LibraryCallback : MediaLibrarySession.Callback {
        override fun onGetLibraryRoot(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> =
            Futures.immediateFuture(LibraryResult.ofItem(folderItem(Folders.ROOT, "Sleepy Player"), params))

        override fun onGetItem(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            mediaId: String,
        ): ListenableFuture<LibraryResult<MediaItem>> {
            val track = graph.registry[mediaId]
            return Futures.immediateFuture(
                if (track != null) LibraryResult.ofItem(track.toMediaItem(), null)
                else LibraryResult.ofError(LibraryResult.RESULT_ERROR_BAD_VALUE),
            )
        }

        override fun onGetChildren(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = scope.future {
            val items = try {
                children(parentId)
            } catch (e: Exception) {
                return@future LibraryResult.ofError<ImmutableList<MediaItem>>(LibraryResult.RESULT_ERROR_UNKNOWN)
            }
            LibraryResult.ofItemList(ImmutableList.copyOf(pageOf(items, page, pageSize)), params)
        }

        override fun onSearch(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            query: String,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<Void>> = scope.future {
            val results = runCatching { graph.repository.search(Source.YOUTUBE, query) }.getOrDefault(emptyList())
            searches[query] = results
            graph.registry.putList("search:$query", results)
            session.notifySearchResultChanged(browser, query, results.size, params)
            LibraryResult.ofVoid()
        }

        override fun onGetSearchResult(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            query: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> {
            val items = searches[query].orEmpty().map(Track::toMediaItem)
            return Futures.immediateFuture(LibraryResult.ofItemList(ImmutableList.copyOf(pageOf(items, page, pageSize)), params))
        }

        // Android Auto sends just the song picked in a list. Queue the rest of that list after it,
        // so "next" works in the car.
        override fun onSetMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
            startIndex: Int,
            startPositionMs: Long,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> = scope.future {
            if (mediaItems.size == 1) {
                val id = mediaItems[0].mediaId
                val siblings = graph.registry.siblingsOf(id)
                if (siblings != null) {
                    val at = siblings.indexOfFirst { it.id == id }.coerceAtLeast(0)
                    siblings.drop(at).take(3).forEach(graph.streams::prefetch)
                    return@future MediaSession.MediaItemsWithStartPosition(siblings.map(Track::toMediaItem), at, C.TIME_UNSET)
                }
            }
            // Start looking up the chosen song and the next two right now, before the player asks.
            val chosen = mediaItems.map { complete(it) }
            chosen.drop(startIndex.coerceAtLeast(0)).take(3).forEach { item -> graph.registry[item.mediaId]?.let(graph.streams::prefetch) }
            MediaSession.MediaItemsWithStartPosition(chosen, startIndex, startPositionMs)
        }

        override fun onAddMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> = Futures.immediateFuture(mediaItems.map { complete(it) }.toMutableList())
    }

    /** A song that arrived as just an id gets its address and details back. */
    private fun complete(item: MediaItem): MediaItem = graph.registry[item.mediaId]?.toMediaItem() ?: item

    private suspend fun children(parentId: String): List<MediaItem> {
        val repo = graph.repository
        return when {
            parentId == Folders.ROOT -> listOf(
                folderItem(Folders.LIKED, "Liked songs"),
                folderItem(Folders.PLAYLISTS, "Playlists"),
            )
            parentId == Folders.LIKED -> {
                if (graph.auth.signedIn && repo.likedSongs().isEmpty()) runCatching { repo.refresh() }
                val songs = repo.likedSongs()
                graph.registry.putList(parentId, songs)
                songs.map(Track::toMediaItem)
            }
            parentId == Folders.PLAYLISTS -> {
                val lists = repo.playlists.value.ifEmpty { if (graph.auth.signedIn) repo.loadPlaylists() else emptyList() }
                lists.map { folderItem(Folders.PLAYLIST_PREFIX + it.id, it.title, "${it.count} songs") }
            }
            parentId.startsWith(Folders.PLAYLIST_PREFIX) -> {
                val songs = repo.playlistTracks(parentId.removePrefix(Folders.PLAYLIST_PREFIX))
                graph.registry.putList(parentId, songs)
                songs.map(Track::toMediaItem)
            }
            else -> emptyList()
        }
    }

    private fun <T> pageOf(items: List<T>, page: Int, pageSize: Int): List<T> {
        if (pageSize <= 0) return items
        val from = (page.toLong() * pageSize).coerceAtMost(items.size.toLong()).toInt()
        return items.subList(from, minOf(from + pageSize, items.size))
    }
}
