package de.ble1st.silberling.ui.nav

import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Article
import androidx.compose.material.icons.filled.Album
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.LocalFireDepartment
import androidx.compose.material.icons.filled.PlayCircle
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.navigation.NavController
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import de.ble1st.silberling.player.PlayerUi
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.ui.burn.BurnScreen
import de.ble1st.silberling.ui.drive.DriveScreen
import de.ble1st.silberling.ui.files.FilesScreen
import de.ble1st.silberling.ui.logs.LogsScreen
import de.ble1st.silberling.ui.player.PlayerScreen

private enum class Destination(val route: String, val label: String, val icon: ImageVector) {
    DRIVE("drive", "Laufwerk", Icons.Filled.Album),
    PLAYER("player", "Player", Icons.Filled.PlayCircle),
    FILES("files", "Dateien", Icons.Filled.FolderOpen),
    BURN("burn", "Brennen", Icons.Filled.LocalFireDepartment),
    LOGS("logs", "Logs", Icons.AutoMirrored.Filled.Article),
}

@Composable
fun AppScaffold() {
    val navController = rememberNavController()
    DisposableEffect(navController) {
        val listener = NavController.OnDestinationChangedListener { _, destination, arguments ->
            SLog.i("nav", "Ziel: ${destination.route} (args=${arguments?.keySet()})")
        }
        navController.addOnDestinationChangedListener(listener)
        onDispose { navController.removeOnDestinationChangedListener(listener) }
    }
    val backStackEntry by navController.currentBackStackEntryAsState()
    val fullscreen by PlayerUi.fullscreen.collectAsStateWithLifecycle()
    val pip by PlayerUi.pip.collectAsStateWithLifecycle()
    val openPlayer by PlayerUi.openPlayer.collectAsStateWithLifecycle()
    val navigate = { route: String ->
        navController.navigate(route) {
            popUpTo(navController.graph.findStartDestination().id) { saveState = true }
            launchSingleTop = true
            restoreState = true
        }
    }
    // Tap on the media notification → jump to the player tab (0 = never requested).
    LaunchedEffect(openPlayer) {
        if (openPlayer > 0 && backStackEntry?.destination?.route != Destination.PLAYER.route) {
            SLog.i("nav", "Player-Tab geöffnet (Benachrichtigung #$openPlayer)")
            navigate(Destination.PLAYER.route)
        }
    }
    LaunchedEffect(fullscreen, pip) {
        SLog.d("nav", "Tab-Leiste ${if (fullscreen || pip) "ausgeblendet" else "sichtbar"} (Vollbild $fullscreen, PiP $pip)")
    }

    Scaffold(
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        bottomBar = {
            if (!fullscreen && !pip) NavigationBar {
                Destination.entries.forEach { destination ->
                    NavigationBarItem(
                        selected = backStackEntry?.destination?.route == destination.route,
                        onClick = {
                            SLog.d("nav", "Tab angetippt: ${destination.route}")
                            navigate(destination.route)
                        },
                        icon = { Icon(destination.icon, contentDescription = null) },
                        label = { Text(destination.label) },
                    )
                }
            }
        },
    ) { padding ->
        NavHost(navController, startDestination = Destination.DRIVE.route, modifier = Modifier.padding(padding)) {
            composable(Destination.DRIVE.route) { DriveScreen() }
            composable(Destination.PLAYER.route) { PlayerScreen() }
            composable(Destination.FILES.route) { FilesScreen() }
            composable(Destination.BURN.route) { BurnScreen() }
            composable(Destination.LOGS.route) { LogsScreen() }
        }
    }
}
