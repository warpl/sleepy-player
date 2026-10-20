package app.sleepyplayer.ui

import android.Manifest
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.runtime.LaunchedEffect

class MainActivity : ComponentActivity() {
    private val vm: AppViewModel by viewModels()

    // Google shows its consent screen through this, the first time access is asked for.
    private val signInLauncher =
        registerForActivityResult(ActivityResultContracts.StartIntentSenderForResult()) { vm.onSignInResult(it.data) }

    private val notificationPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // The player's notification (and its lock-screen controls) needs this on Android 13 and later.
        if (Build.VERSION.SDK_INT >= 33) notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)

        setContent {
            SleepyTheme {
                LaunchedEffect(vm.pendingSignIn) {
                    vm.pendingSignIn?.let {
                        signInLauncher.launch(it)
                        vm.pendingSignIn = null
                    }
                }
                SleepyPlayerApp(vm)
            }
        }
    }
}
