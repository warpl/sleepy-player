package app.sleepyplayer

import android.app.Application
import app.sleepyplayer.auth.GoogleAuth
import app.sleepyplayer.data.Repository
import app.sleepyplayer.data.StreamResolver
import app.sleepyplayer.data.YtDlp
import app.sleepyplayer.media.TrackRegistry

/** The pieces the screens and the player service share. */
class AppGraph(app: Application) {
    val auth = GoogleAuth(app)
    val ytDlp = YtDlp(app)
    val streams = StreamResolver(ytDlp)
    val registry = TrackRegistry()
    val repository = Repository(app, auth, ytDlp)
}

class SleepyApp : Application() {
    val graph: AppGraph by lazy { AppGraph(this) }

    override fun onCreate() {
        super.onCreate()
        // Unpacks yt-dlp in the background; searching and playing wait for it.
        graph.ytDlp.startInit()
    }
}
