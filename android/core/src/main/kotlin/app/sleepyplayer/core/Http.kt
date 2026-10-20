package app.sleepyplayer.core

data class HttpResponse(val status: Int, val body: String)

/** The little HTTP the YouTube client needs; the app backs it with OkHttp, tests with a fake. */
interface Http {
    fun get(url: String, bearerToken: String?): HttpResponse

    /** A POST with no body (the YouTube API's rating call carries its data in the URL). */
    fun post(url: String, bearerToken: String?): HttpResponse
}

/** Hands out a valid Google access token; [forceRefresh] asks for a new one after a 401. */
fun interface TokenProvider {
    fun token(forceRefresh: Boolean): String
}
