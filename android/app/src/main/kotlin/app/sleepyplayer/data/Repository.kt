package app.sleepyplayer.data

import android.content.Context
import app.sleepyplayer.auth.GoogleAuth
import app.sleepyplayer.core.LikeTimes
import app.sleepyplayer.core.LocalLikes
import app.sleepyplayer.core.Playlist
import app.sleepyplayer.core.Source
import app.sleepyplayer.core.Track
import app.sleepyplayer.core.YouTubeApi
import app.sleepyplayer.core.mergeLiked
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json

/**
 * Everything the screens and Android Auto show: the liked songs (YouTube likes from the account,
 * SoundCloud likes kept in the app, mixed by when they were liked), playlists and searching.
 */
class Repository(context: Context, private val auth: GoogleAuth, private val ytDlp: YtDlp) {
    private val api = YouTubeApi(OkHttpHttp(), auth)
    private val localLikes = LocalLikes(File(context.filesDir, "liked-local.json"))
    private val likeTimes = LikeTimes(File(context.filesDir, "like-times.json"))
    private val cacheFile = File(context.filesDir, "youtube-likes.json")
    private val json = Json { ignoreUnknownKeys = true }
    private val trackList = ListSerializer(Track.serializer())

    // Likes from the last sync, kept on disk so the list is there at once and offline.
    private var youtubeLikes: List<Track> =
        runCatching { json.decodeFromString(trackList, cacheFile.readText()) }.getOrDefault(emptyList())

    private val _likedIds = MutableStateFlow(likedIdSet())
    private val _playlists = MutableStateFlow<List<Playlist>>(emptyList())

    /** Ids of every liked song, for drawing hearts. */
    val likedIds: StateFlow<Set<String>> = _likedIds.asStateFlow()
    val playlists: StateFlow<List<Playlist>> = _playlists.asStateFlow()

    /** Liked songs, YouTube and SoundCloud mixed, newest first. */
    @Synchronized
    fun likedSongs(): List<Track> = mergeLiked(localLikes.all, youtubeLikes, likeTimes::timeOf)

    /** Fetches likes and playlists from the account. Throws if the sign-in or the network fails. */
    suspend fun refresh() = withContext(Dispatchers.IO) {
        val liked = api.likedVideos()
        val lists = api.playlists()
        synchronized(this@Repository) {
            youtubeLikes = liked
            likeTimes.update(liked.map { it.id })
            cacheFile.writeText(json.encodeToString(trackList, liked))
            _likedIds.value = likedIdSet()
        }
        _playlists.value = lists
    }

    /** Fetches just the playlists (Android Auto asks for them without the app being open). */
    suspend fun loadPlaylists(): List<Playlist> = withContext(Dispatchers.IO) {
        api.playlists().also { _playlists.value = it }
    }

    suspend fun playlistTracks(id: String): List<Track> = withContext(Dispatchers.IO) { api.playlistTracks(id) }

    suspend fun search(source: Source, query: String): List<Track> =
        withContext(Dispatchers.IO) { ytDlp.search(source, query) }

    /**
     * Likes [track], or removes its like. YouTube songs go to the account (and the heart changes at
     * once, going back if YouTube refuses); SoundCloud songs are kept in the app.
     * Returns whether the song is liked now.
     */
    suspend fun toggleLike(track: Track): Boolean = withContext(Dispatchers.IO) {
        when (track.source) {
            Source.SOUNDCLOUD -> synchronized(this@Repository) {
                val liked = localLikes.toggle(track)
                _likedIds.value = likedIdSet()
                liked
            }
            Source.YOUTUBE -> {
                val before = synchronized(this@Repository) { youtubeLikes }
                val wasLiked = before.any { it.id == track.id }
                synchronized(this@Repository) {
                    youtubeLikes = if (wasLiked) before.filter { it.id != track.id } else listOf(track) + before
                    if (wasLiked) likeTimes.unliked(track.id) else likeTimes.liked(track.id)
                    _likedIds.value = likedIdSet()
                }
                try {
                    api.rate(track.id, !wasLiked)
                } catch (e: Exception) {
                    synchronized(this@Repository) {
                        youtubeLikes = before
                        if (wasLiked) likeTimes.liked(track.id) else likeTimes.unliked(track.id)
                        _likedIds.value = likedIdSet()
                    }
                    throw e
                }
                synchronized(this@Repository) { cacheFile.writeText(json.encodeToString(trackList, youtubeLikes)) }
                !wasLiked
            }
        }
    }

    private fun likedIdSet(): Set<String> = (youtubeLikes.map { it.id } + localLikes.all.map { it.id }).toSet()
}
