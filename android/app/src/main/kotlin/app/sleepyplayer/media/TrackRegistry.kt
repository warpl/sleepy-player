package app.sleepyplayer.media

import app.sleepyplayer.core.Track
import java.util.concurrent.ConcurrentHashMap

/**
 * Remembers the songs the app and Android Auto have shown. A song reaches the player by id only
 * (Android Auto sends just that), so this is where its title, source and page address come from.
 */
class TrackRegistry {
    private val tracks = ConcurrentHashMap<String, Track>()
    private val lists = ConcurrentHashMap<String, List<Track>>()
    private val parents = ConcurrentHashMap<String, String>()

    fun put(list: List<Track>) = list.forEach { tracks[it.id] = it }

    operator fun get(id: String): Track? = tracks[id]

    /** Remembers [list] as what was shown under [parentId], so playing one song can queue its neighbours. */
    fun putList(parentId: String, list: List<Track>) {
        put(list)
        lists[parentId] = list
        list.forEach { parents[it.id] = parentId }
    }

    /** The songs of the list that [id] was last shown in, if known. */
    fun siblingsOf(id: String): List<Track>? = parents[id]?.let { lists[it] }
}
