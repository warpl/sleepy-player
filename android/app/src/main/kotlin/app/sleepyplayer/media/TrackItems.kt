package app.sleepyplayer.media

import android.net.Uri
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import app.sleepyplayer.core.Track

/** Folders in the browse tree Android Auto shows. */
object Folders {
    const val ROOT = "folder:root"
    const val LIKED = "folder:liked"
    const val PLAYLISTS = "folder:playlists"
    const val PLAYLIST_PREFIX = "folder:playlist:"
}

/** The address the player resolves to the cached audio file; see [PlaybackService]. */
const val TRACK_SCHEME = "sleepy"

fun Track.toMediaItem(): MediaItem =
    MediaItem.Builder()
        .setMediaId(id)
        .setUri(Uri.parse("$TRACK_SCHEME://track/$id"))
        // What the audio cache files the song under, so a replay needs no lookup.
        .setCustomCacheKey(id)
        .setMediaMetadata(
            MediaMetadata.Builder()
                .setTitle(title)
                .setArtist(artist.ifEmpty { source.name.lowercase().replaceFirstChar { it.uppercase() } })
                .setArtworkUri(artUrl?.let(Uri::parse))
                .setIsPlayable(true)
                .setIsBrowsable(false)
                .setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC)
                .build(),
        )
        .build()

fun folderItem(id: String, title: String, subtitle: String? = null): MediaItem =
    MediaItem.Builder()
        .setMediaId(id)
        .setMediaMetadata(
            MediaMetadata.Builder()
                .setTitle(title)
                .setSubtitle(subtitle)
                .setIsPlayable(false)
                .setIsBrowsable(true)
                .setMediaType(MediaMetadata.MEDIA_TYPE_FOLDER_MIXED)
                .build(),
        )
        .build()
