package app.sleepyplayer.auth

import android.content.Context
import android.content.Intent
import app.sleepyplayer.core.TokenProvider
import com.google.android.gms.auth.GoogleAuthUtil
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.AuthorizationResult
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.api.Scope
import com.google.android.gms.tasks.Tasks
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/** The sign-in screen has to be shown: the user has not granted access yet, or it was withdrawn. */
class NeedsSignInException : Exception("Sign in with Google first.")

/**
 * Google sign-in for the YouTube scope, through Google Play services. There is no client secret or
 * redirect to set up in the app: Google recognizes it by its package name and signing key (see
 * `android/README.md`). Access tokens last about an hour; asking again returns a fresh one without
 * showing anything once access has been granted.
 */
class GoogleAuth(private val context: Context) : TokenProvider {
    private val prefs = context.getSharedPreferences("auth", Context.MODE_PRIVATE)
    private val client = Identity.getAuthorizationClient(context)
    private val request = AuthorizationRequest.builder()
        .setRequestedScopes(listOf(Scope(YOUTUBE_SCOPE)))
        .build()

    @Volatile
    private var cached: Pair<String, Long>? = null

    /** True once the user has granted access (and has not signed out). */
    val signedIn: Boolean get() = prefs.getBoolean(KEY_SIGNED_IN, false)

    /** Starts the sign-in. If [AuthorizationResult.hasResolution] the caller must show its pending intent. */
    fun beginSignIn() = client.authorize(request)

    /** Finishes a sign-in that needed the consent screen; returns false if the user backed out. */
    fun finishSignIn(data: Intent?): Boolean {
        val token = runCatching { client.getAuthorizationResultFromIntent(data).accessToken }.getOrNull()
        return remember(token)
    }

    /** Remembers a token from a sign-in that did not need the consent screen. */
    fun finishSignIn(result: AuthorizationResult): Boolean = remember(result.accessToken)

    fun signOut() {
        // Dropping the token talks to Google, which cannot happen on the screen's thread.
        cached?.first?.let { token -> thread(name = "clear-token") { forget(token) } }
        cached = null
        prefs.edit().putBoolean(KEY_SIGNED_IN, false).apply()
    }

    /** Blocking: call from a background thread. */
    override fun token(forceRefresh: Boolean): String {
        val now = System.currentTimeMillis()
        cached?.let { (token, until) ->
            if (!forceRefresh && until > now) return token
            if (forceRefresh) forget(token)
        }
        val result = Tasks.await(client.authorize(request), 30, TimeUnit.SECONDS)
        val token = result.accessToken
        if (result.hasResolution() || token == null) {
            prefs.edit().putBoolean(KEY_SIGNED_IN, false).apply()
            throw NeedsSignInException()
        }
        cached = token to (now + TOKEN_LIFETIME_MS)
        return token
    }

    /** Tells Play services this token is no good, so the next request gets a new one. Blocking. */
    private fun forget(token: String) {
        runCatching { GoogleAuthUtil.clearToken(context, token) }
    }

    private fun remember(token: String?): Boolean {
        if (token == null) return false
        cached = token to (System.currentTimeMillis() + TOKEN_LIFETIME_MS)
        prefs.edit().putBoolean(KEY_SIGNED_IN, true).apply()
        return true
    }

    private companion object {
        const val YOUTUBE_SCOPE = "https://www.googleapis.com/auth/youtube"
        const val KEY_SIGNED_IN = "signed_in"
        /** A little less than the hour Google gives. */
        const val TOKEN_LIFETIME_MS = 50 * 60 * 1000L
    }
}
