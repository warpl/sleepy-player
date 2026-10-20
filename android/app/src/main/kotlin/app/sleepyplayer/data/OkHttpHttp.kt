package app.sleepyplayer.data

import app.sleepyplayer.core.Http
import app.sleepyplayer.core.HttpResponse
import java.util.concurrent.TimeUnit
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

/** The YouTube client's HTTP, on OkHttp. */
class OkHttpHttp : Http {
    private val client = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .build()

    override fun get(url: String, bearerToken: String?): HttpResponse = call(Request.Builder().url(url), bearerToken)

    // An empty body makes OkHttp send "Content-Length: 0", which Google insists on for POSTs.
    override fun post(url: String, bearerToken: String?): HttpResponse =
        call(Request.Builder().url(url).post(ByteArray(0).toRequestBody()), bearerToken)

    private fun call(builder: Request.Builder, token: String?): HttpResponse {
        if (token != null) builder.header("Authorization", "Bearer $token")
        client.newCall(builder.build()).execute().use { response ->
            return HttpResponse(response.code, response.body?.string().orEmpty())
        }
    }
}
