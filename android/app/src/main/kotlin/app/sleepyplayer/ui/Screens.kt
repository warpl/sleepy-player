package app.sleepyplayer.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.FavoriteBorder
import androidx.compose.material.icons.filled.LibraryMusic
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.SkipNext
import androidx.compose.material.icons.filled.SkipPrevious
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.sleepyplayer.core.Playlist
import app.sleepyplayer.core.Source
import app.sleepyplayer.core.Track
import app.sleepyplayer.core.formatDuration
import coil.compose.AsyncImage

@Composable
fun SleepyPlayerApp(vm: AppViewModel) {
    val likedIds by vm.likedIds.collectAsState()
    val playlists by vm.playlists.collectAsState()
    val snackbar = remember { SnackbarHostState() }

    LaunchedEffect(vm.message) {
        vm.message?.let {
            snackbar.showSnackbar(it)
            vm.message = null
        }
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbar) },
        bottomBar = {
            Column {
                MiniPlayer(vm, likedIds)
                NavigationBar(containerColor = MaterialTheme.colorScheme.surface) {
                    NavigationBarItem(
                        selected = vm.tab == Tab.LIBRARY,
                        onClick = { vm.tab = Tab.LIBRARY },
                        icon = { Icon(Icons.Filled.LibraryMusic, null) },
                        label = { Text("Library") },
                    )
                    NavigationBarItem(
                        selected = vm.tab == Tab.SEARCH,
                        onClick = { vm.tab = Tab.SEARCH },
                        icon = { Icon(Icons.Filled.Search, null) },
                        label = { Text("Search") },
                    )
                }
            }
        },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize()) {
            when (vm.tab) {
                Tab.LIBRARY -> LibraryScreen(vm, likedIds, playlists)
                Tab.SEARCH -> SearchScreen(vm, likedIds)
            }
        }
    }

    if (vm.showPlayer && vm.nowPlaying != null) NowPlayingSheet(vm, likedIds)
}

// ---- library ----

@Composable
private fun LibraryScreen(vm: AppViewModel, likedIds: Set<String>, playlists: List<Playlist>) {
    val list = vm.openList
    if (list != null) {
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = vm::closeList) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                Text(list.title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                if (list.loading) CircularProgressIndicator(Modifier.size(24.dp).padding(end = 4.dp), strokeWidth = 2.dp)
            }
            TrackList(vm, list.tracks, likedIds, empty = if (list.loading) "" else "No songs here yet.")
        }
        return
    }

    LazyColumn(Modifier.fillMaxSize(), contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp)) {
        item { AccountCard(vm) }
        item { Spacer(Modifier.height(12.dp)) }
        item { NavRow("Liked songs", "${likedIds.size}", onClick = vm::openLiked) }
        if (playlists.isNotEmpty()) {
            item {
                Text("PLAYLISTS", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 20.dp, bottom = 4.dp))
            }
            playlists.forEach { playlist ->
                item(key = playlist.id) { NavRow(playlist.title, "${playlist.count}", onClick = { vm.openPlaylist(playlist) }) }
            }
        }
        item {
            TextButton(onClick = vm::updateYtDlp, modifier = Modifier.padding(top = 24.dp)) { Text("Update yt-dlp") }
        }
    }
}

@Composable
private fun AccountCard(vm: AppViewModel) {
    Surface(shape = RoundedCornerShape(14.dp), color = MaterialTheme.colorScheme.surfaceVariant, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp)) {
            if (vm.signedIn) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Signed in to YouTube", fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                    if (vm.syncing) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    else IconButton(onClick = vm::sync) { Icon(Icons.Filled.Refresh, "Sync") }
                }
                TextButton(onClick = vm::signOut) { Text("Sign out") }
            } else {
                Text("Sign in to see your YouTube likes and playlists.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.height(10.dp))
                Button(onClick = vm::signIn, modifier = Modifier.fillMaxWidth()) { Text("Sign in with Google") }
            }
        }
    }
}

@Composable
private fun NavRow(title: String, count: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(count, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

// ---- search ----

@Composable
private fun SearchScreen(vm: AppViewModel, likedIds: Set<String>) {
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Source.entries.forEach { source ->
                FilterChip(
                    selected = vm.searchSource == source,
                    onClick = { vm.searchSource = source },
                    label = { Text(if (source == Source.YOUTUBE) "YouTube" else "SoundCloud") },
                )
            }
        }
        OutlinedTextField(
            value = vm.query,
            onValueChange = { vm.query = it },
            singleLine = true,
            placeholder = { Text("Search, or paste a link") },
            trailingIcon = {
                if (vm.searching) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                else IconButton(onClick = vm::search) { Icon(Icons.Filled.Search, "Search") }
            },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { vm.search() }),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        )
        TrackList(vm, vm.results, likedIds, empty = "")
    }
}

// ---- songs ----

@Composable
private fun TrackList(vm: AppViewModel, tracks: List<Track>, likedIds: Set<String>, empty: String) {
    if (tracks.isEmpty() && empty.isNotEmpty()) {
        Text(empty, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(16.dp))
    }
    LazyColumn(Modifier.fillMaxSize()) {
        itemsIndexed(tracks, key = { index, track -> "$index-${track.id}" }) { index, track ->
            TrackRow(
                track = track,
                liked = track.id in likedIds,
                playing = vm.nowPlaying?.id == track.id,
                onClick = { vm.play(tracks, index) },
                onLike = { vm.toggleLike(track) },
            )
        }
    }
}

@Composable
private fun TrackRow(track: Track, liked: Boolean, playing: Boolean, onClick: () -> Unit, onLike: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Cover(track, 48)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(
                track.title,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                color = if (playing) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
            )
            Text(track.byline, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        track.durationSec?.let { Text(formatDuration(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        HeartButton(liked, onLike)
    }
}

@Composable
private fun Cover(track: Track, size: Int) {
    Box(Modifier.size(size.dp).clip(RoundedCornerShape((size / 8).dp)), contentAlignment = Alignment.Center) {
        Surface(color = MaterialTheme.colorScheme.surfaceVariant, modifier = Modifier.fillMaxSize()) {}
        Text("♪", color = MaterialTheme.colorScheme.onSurfaceVariant)
        track.artUrl?.let { AsyncImage(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop) }
    }
}

@Composable
private fun HeartButton(liked: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick) {
        Icon(
            if (liked) Icons.Filled.Favorite else Icons.Filled.FavoriteBorder,
            contentDescription = if (liked) "Unlike" else "Like",
            tint = if (liked) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

// ---- player ----

@Composable
private fun MiniPlayer(vm: AppViewModel, likedIds: Set<String>) {
    val track = vm.nowPlaying ?: return
    Surface(color = MaterialTheme.colorScheme.surfaceVariant, modifier = Modifier.fillMaxWidth().clickable { vm.showPlayer = true }) {
        Row(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Cover(track, 44)
            Spacer(Modifier.width(10.dp))
            Column(Modifier.weight(1f)) {
                Text(track.title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold)
                Text(
                    if (vm.buffering) "Loading…" else track.byline,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            HeartButton(track.id in likedIds) { vm.toggleLike(track) }
            IconButton(onClick = vm::togglePlay) {
                Icon(if (vm.playing) Icons.Filled.Pause else Icons.Filled.PlayArrow, if (vm.playing) "Pause" else "Play")
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun NowPlayingSheet(vm: AppViewModel, likedIds: Set<String>) {
    val track = vm.nowPlaying ?: return
    ModalBottomSheet(
        onDismissRequest = { vm.showPlayer = false },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.background,
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 28.dp, vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Cover(track, 280)
            Spacer(Modifier.height(20.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(track.title, style = MaterialTheme.typography.titleLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    Text(track.byline, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                HeartButton(track.id in likedIds) { vm.toggleLike(track) }
            }

            var dragging by remember { mutableStateOf<Float?>(null) }
            val fraction = if (vm.durationMs > 0) vm.positionMs.toFloat() / vm.durationMs else 0f
            Slider(
                value = dragging ?: fraction.coerceIn(0f, 1f),
                onValueChange = { dragging = it },
                onValueChangeFinished = {
                    dragging?.let(vm::seekTo)
                    dragging = null
                },
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                val shown = ((dragging ?: fraction) * vm.durationMs / 1000).toLong()
                Text(formatDuration(shown), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(formatDuration(vm.durationMs / 1000), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }

            Row(Modifier.padding(vertical = 16.dp), horizontalArrangement = Arrangement.spacedBy(20.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = vm::previous, modifier = Modifier.size(56.dp)) { Icon(Icons.Filled.SkipPrevious, "Previous", Modifier.size(36.dp)) }
                FilledIconButton(onClick = vm::togglePlay, modifier = Modifier.size(72.dp)) {
                    if (vm.buffering) CircularProgressIndicator(Modifier.size(28.dp), color = MaterialTheme.colorScheme.onPrimary, strokeWidth = 3.dp)
                    else Icon(if (vm.playing) Icons.Filled.Pause else Icons.Filled.PlayArrow, if (vm.playing) "Pause" else "Play", Modifier.size(40.dp))
                }
                IconButton(onClick = vm::next, modifier = Modifier.size(56.dp)) { Icon(Icons.Filled.SkipNext, "Next", Modifier.size(36.dp)) }
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}
