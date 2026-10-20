package app.sleepyplayer.ui

import android.app.Application
import android.content.ComponentName
import android.content.Intent
import androidx.activity.result.IntentSenderRequest
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import app.sleepyplayer.SleepyApp
import app.sleepyplayer.auth.NeedsSignInException
import app.sleepyplayer.core.ApiException
import app.sleepyplayer.core.Playlist
import app.sleepyplayer.core.Source
import app.sleepyplayer.core.Track
import app.sleepyplayer.media.PlaybackService
import app.sleepyplayer.media.toMediaItem
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.guava.await
import kotlinx.coroutines.launch
import kotlinx.coroutines.tasks.await
import kotlinx.coroutines.withContext

enum class Tab { LIBRARY, SEARCH }

enum class ListKind { LIKED, PLAYLIST }

/** A list of songs opened from the library. */
data class OpenList(val kind: ListKind, val title: String, val tracks: List<Track>, val loading: Boolean = false)

/** Everything the screens show, and what tapping does. The player itself lives in [PlaybackService]. */
class AppViewModel(application: Application) : AndroidViewModel(application) {
    private val graph = (application as SleepyApp).graph
    private val repo = graph.repository
    private val auth = graph.auth
    private var controller: MediaController? = null

    val likedIds = repo.likedIds
    val playlists = repo.playlists

    var tab by mutableStateOf(Tab.LIBRARY)
    var openList by mutableStateOf<OpenList?>(null)
        private set
    var signedIn by mutableStateOf(auth.signedIn)
        private set
    var syncing by mutableStateOf(false)
        private set
    var message by mutableStateOf<String?>(null)

    var searchSource by mutableStateOf(Source.YOUTUBE)
    var query by mutableStateOf("")
    var results by mutableStateOf<List<Track>>(emptyList())
        private set
    var searching by mutableStateOf(false)
        private set

    var nowPlaying by mutableStateOf<Track?>(null)
        private set
    var playing by mutableStateOf(false)
        private set
    var buffering by mutableStateOf(false)
        private set
    var positionMs by mutableStateOf(0L)
        private set
    var durationMs by mutableStateOf(0L)
        private set
    var showPlayer by mutableStateOf(false)

    /** The consent screen to show, when signing in needs one. The activity launches it. */
    var pendingSignIn by mutableStateOf<IntentSenderRequest?>(null)

    private val playerListener = object : Player.Listener {
        override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
            nowPlaying = mediaItem?.let { graph.registry[it.mediaId] }
        }

        override fun onIsPlayingChanged(isPlaying: Boolean) {
            playing = isPlaying
        }

        override fun onPlaybackStateChanged(state: Int) {
            buffering = state == Player.STATE_BUFFERING
        }

        override fun onPlayerError(error: PlaybackException) {
            val why = generateSequence<Throwable>(error) { it.cause }.last().message ?: error.message
            message = "Could not play this song: $why"
        }
    }

    init {
        viewModelScope.launch {
            val token = SessionToken(application, ComponentName(application, PlaybackService::class.java))
            val connected = MediaController.Builder(application, token).buildAsync().await()
            connected.addListener(playerListener)
            controller = connected
            nowPlaying = connected.currentMediaItem?.let { graph.registry[it.mediaId] }
            playing = connected.isPlaying
        }
        // Keep the progress bar moving.
        viewModelScope.launch {
            while (true) {
                controller?.let { c ->
                    positionMs = c.currentPosition.coerceAtLeast(0)
                    durationMs = c.duration.takeIf { it > 0 } ?: 0
                }
                delay(500)
            }
        }
        // The Liked songs list follows hearts clicked anywhere.
        viewModelScope.launch {
            likedIds.collect {
                openList?.takeIf { it.kind == ListKind.LIKED }?.let { openList = it.copy(tracks = repo.likedSongs()) }
            }
        }
        if (signedIn) sync()
    }

    // ---- signing in ----

    fun signIn() {
        viewModelScope.launch {
            try {
                val result = auth.beginSignIn().await()
                if (result.hasResolution()) {
                    pendingSignIn = IntentSenderRequest.Builder(result.pendingIntent!!.intentSender).build()
                } else if (auth.finishSignIn(result)) {
                    signedIn = true
                    sync()
                }
            } catch (e: Exception) {
                fail(e)
            }
        }
    }

    fun onSignInResult(data: Intent?) {
        if (auth.finishSignIn(data)) {
            signedIn = true
            sync()
        } else {
            message = "Sign-in was cancelled."
        }
    }

    fun signOut() {
        auth.signOut()
        signedIn = false
    }

    fun sync() {
        viewModelScope.launch {
            syncing = true
            try {
                repo.refresh()
            } catch (e: Exception) {
                fail(e)
            } finally {
                syncing = false
            }
        }
    }

    // ---- browsing ----

    fun openLiked() {
        tab = Tab.LIBRARY
        openList = OpenList(ListKind.LIKED, "Liked songs", repo.likedSongs())
    }

    fun openPlaylist(playlist: Playlist) {
        openList = OpenList(ListKind.PLAYLIST, playlist.title, emptyList(), loading = true)
        viewModelScope.launch {
            try {
                val tracks = repo.playlistTracks(playlist.id)
                openList = OpenList(ListKind.PLAYLIST, playlist.title, tracks)
            } catch (e: Exception) {
                openList = null
                fail(e)
            }
        }
    }

    fun closeList() {
        openList = null
    }

    fun search() {
        val text = query.trim()
        if (text.isEmpty()) return
        viewModelScope.launch {
            searching = true
            try {
                results = repo.search(searchSource, text)
                if (results.isEmpty()) message = "No results."
            } catch (e: Exception) {
                fail(e)
            } finally {
                searching = false
            }
        }
    }

    // ---- playing ----

    /** Plays [tracks] from [index]; the rest of the list follows. */
    fun play(tracks: List<Track>, index: Int) {
        val c = controller ?: run {
            message = "The player is not ready yet."
            return
        }
        graph.registry.put(tracks)
        c.setMediaItems(tracks.map(Track::toMediaItem), index, 0L)
        c.prepare()
        c.play()
    }

    fun togglePlay() {
        val c = controller ?: return
        if (c.isPlaying) c.pause() else c.play()
    }

    fun next() {
        controller?.seekToNextMediaItem()
    }

    fun previous() {
        val c = controller ?: return
        // Like most players: a restart first, the previous song only near the start.
        if (c.currentPosition > 3000) c.seekTo(0) else c.seekToPreviousMediaItem()
    }

    fun seekTo(fraction: Float) {
        val c = controller ?: return
        if (durationMs > 0) c.seekTo((durationMs * fraction).toLong())
    }

    // ---- likes ----

    /** Likes or unlikes [track]. A new like opens "Liked songs" with it on top. */
    fun toggleLike(track: Track) {
        viewModelScope.launch {
            try {
                if (repo.toggleLike(track)) openLiked()
            } catch (e: Exception) {
                fail(e)
            }
        }
    }

    fun updateYtDlp() {
        viewModelScope.launch {
            message = "Updating yt-dlp…"
            message = try {
                "yt-dlp is up to date (${withContext(Dispatchers.IO) { graph.ytDlp.update() }})."
            } catch (e: Exception) {
                "Could not update yt-dlp: ${e.message}"
            }
        }
    }

    private fun fail(error: Exception) {
        if (error is NeedsSignInException || error is ApiException.Unauthorized) signedIn = false
        message = error.message ?: error.toString()
    }

    override fun onCleared() {
        controller?.run {
            removeListener(playerListener)
            release()
        }
        super.onCleared()
    }
}
