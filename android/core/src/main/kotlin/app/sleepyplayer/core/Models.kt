package app.sleepyplayer.core

import kotlinx.serialization.Serializable

/** Where a song comes from. */
@Serializable
enum class Source { YOUTUBE, SOUNDCLOUD }

/**
 * A playable song. [id] is unique across sources: a YouTube video id as is, or `sc-<n>` for
 * SoundCloud, so it can name the cached audio file.
 */
@Serializable
data class Track(
    val id: String,
    val title: String,
    val artist: String,
    val durationSec: Long? = null,
    val source: Source = Source.YOUTUBE,
    /** Cover art when it is not derived from the id. */
    val thumbnail: String? = null,
    /** The song's own page, needed to download SoundCloud songs. */
    val pageUrl: String? = null,
    /** When it was liked in the app, in Unix seconds (SoundCloud likes only). */
    val likedAt: Long? = null,
    /** YouTube category; "10" is Music. */
    val categoryId: String? = null,
) {
    /** The cover to show. */
    val artUrl: String?
        get() = thumbnail ?: if (source == Source.YOUTUBE) "https://i.ytimg.com/vi/$id/mqdefault.jpg" else null

    /** The page that opens the song on its own site. */
    val webUrl: String?
        get() = when (source) {
            Source.YOUTUBE -> "https://music.youtube.com/watch?v=$id"
            Source.SOUNDCLOUD -> pageUrl
        }

    /** "Artist · SoundCloud" for songs from other sites, just the artist for YouTube. */
    val byline: String
        get() = when {
            source == Source.YOUTUBE -> artist
            artist.isEmpty() -> "SoundCloud"
            else -> "$artist · SoundCloud"
        }
}

data class Playlist(val id: String, val title: String, val count: Int)
