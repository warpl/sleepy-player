package app.sleepyplayer.core

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

private fun tempFile(name: String): File = File.createTempFile("sleepy-$name", ".json").also { it.delete(); it.deleteOnExit() }

private fun soundcloud(n: Int, at: Long? = null) =
    Track("sc-$n", "S$n", "Fox", 180, Source.SOUNDCLOUD, "https://img/$n", "https://soundcloud.com/fox/$n", at)

private fun youtube(id: String) = Track(id, id, "Artist")

class LikesTest {
    @Test
    fun `liking adds newest first and unliking removes`() {
        var clock = 100L
        val likes = LocalLikes(tempFile("toggle")) { clock++ }
        assertTrue(likes.toggle(soundcloud(1)))
        assertTrue(likes.toggle(soundcloud(2)))
        assertEquals(listOf("sc-2", "sc-1"), likes.all.map { it.id })
        assertEquals(listOf<Long?>(101, 100), likes.all.map { it.likedAt }, "each like is dated")

        assertFalse(likes.toggle(soundcloud(1)), "liking again removes the like")
        assertFalse(likes.contains("sc-1"))
        assertEquals(1, likes.all.size, "never listed twice")
    }

    @Test
    fun `likes survive a restart with everything needed to play them`() {
        val file = tempFile("persist")
        LocalLikes(file) { 500 }.toggle(soundcloud(7))
        val reloaded = LocalLikes(file)
        assertEquals(soundcloud(7, 500), reloaded.all.single())
    }

    @Test
    fun `a missing or broken file is an empty list`() {
        val broken = tempFile("broken").also { it.writeText("{not json") }
        assertTrue(LocalLikes(tempFile("missing")).all.isEmpty())
        assertTrue(LocalLikes(broken).all.isEmpty())
    }

    @Test
    fun `the first sync dates every like as old and later syncs date new ones now`() {
        val file = tempFile("times")
        var clock = 1_000L
        val first = LikeTimes(file) { clock }
        first.update(listOf("a", "b"))
        assertEquals(0, first.timeOf("a"))
        assertEquals(0, first.timeOf("b"))

        // Later, in a new run: "n" was liked elsewhere; the others keep their time.
        clock = 2_000
        val later = LikeTimes(file) { clock }
        later.update(listOf("n", "a", "b"))
        assertEquals(2_000, later.timeOf("n"))
        assertEquals(0, later.timeOf("a"))
    }

    @Test
    fun `a like made in the app is dated now and keeps its time through a sync`() {
        val file = tempFile("mine")
        var clock = 10L
        val times = LikeTimes(file) { clock }
        times.update(listOf("old"))
        clock = 777
        times.liked("mine")
        clock = 900
        times.update(listOf("mine", "old"))
        assertEquals(777, times.timeOf("mine"))
        times.unliked("mine")
        assertEquals(0, times.timeOf("mine"))
    }

    @Test
    fun `youtube and soundcloud likes are mixed by when they were liked`() {
        val times = mapOf("y-new" to 500L, "y-mid" to 300L)
        val list = mergeLiked(
            local = listOf(soundcloud(2, 400), soundcloud(1, 100)),
            youtube = listOf("y-new", "y-mid", "old1", "old2").map(::youtube),
            youtubeTime = { times[it] ?: 0 },
        )
        assertEquals(listOf("y-new", "sc-2", "y-mid", "sc-1", "old1", "old2"), list.map { it.id })
    }

    @Test
    fun `likes of unknown age keep their own order`() {
        val list = mergeLiked(emptyList(), listOf("a", "b", "c").map(::youtube)) { 0 }
        assertEquals(listOf("a", "b", "c"), list.map { it.id })
    }
}
