package de.ble1st.silberling.ui.settings

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import de.ble1st.silberling.R

private const val ASSET_EIGENE_LIZENZ = "LICENSE"
private const val ASSET_DRITTANBIETER = "THIRD-PARTY-NOTICES.md"

/**
 * Zeigt die eigene Lizenz und die Drittanbieter-Hinweise an. Beide Dateien liegen
 * im Wurzelverzeichnis des Repos und werden vom Gradle-Task kopiereLizenzen in die
 * App-Assets kopiert (kein zweiter Text im Quellcode).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LizenzScreen(onBack: () -> Unit) {
    val kontext = LocalContext.current
    var eigeneLizenz by remember { mutableStateOf("") }
    var drittanbieterHinweise by remember { mutableStateOf("") }
    LaunchedEffect(Unit) {
        eigeneLizenz = kontext.assets.open(ASSET_EIGENE_LIZENZ).bufferedReader().use { it.readText() }
        drittanbieterHinweise = kontext.assets.open(ASSET_DRITTANBIETER).bufferedReader().use { it.readText() }
    }

    Scaffold(
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.lizenzen_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(
                            Icons.AutoMirrored.Filled.ArrowBack,
                            contentDescription = stringResource(R.string.action_back),
                        )
                    }
                },
            )
        },
    ) { padding ->
        Column(
            modifier =
                Modifier
                    .padding(padding)
                    .verticalScroll(rememberScrollState())
                    .padding(16.dp),
        ) {
            Text(
                stringResource(R.string.lizenzen_eigene),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(bottom = 8.dp),
            )
            SelectionContainer {
                Text(
                    eigeneLizenz,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                )
            }
            Spacer(Modifier.height(24.dp))
            Text(
                stringResource(R.string.lizenzen_drittanbieter),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(bottom = 8.dp),
            )
            SelectionContainer {
                Text(
                    drittanbieterHinweise,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                )
            }
        }
    }
}
