package com.triangle.app

import android.Manifest
import android.annotation.SuppressLint
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import com.triangle.app.service.TriangleBackgroundService
import com.triangle.app.service.TriangleService
import com.triangle.app.service.TriangleUiState
import com.triangle.app.ui.TriangleScreen
import com.triangle.app.ui.TriangleTheme

class MainActivity : ComponentActivity() {

    private var serviceState by mutableStateOf<TriangleService?>(null)
    private var isBound = false

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
            val localBinder = binder as? TriangleService.LocalBinder
            serviceState = localBinder?.getService()
            isBound = true
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            serviceState = null
            isBound = false
        }
    }

    private val supportedPickerMimeTypes = arrayOf(
        "video/mp4",
        "video/x-matroska",
        "video/webm",
        "video/quicktime",
        "video/mp2t",
        "video/ogg",
        "application/ogg",
        "video/3gpp",
        "video/3gpp2",
    )

    private val safPickerLauncher = registerForActivityResult(
        ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris ->
        android.util.Log.i("TriangleMain", "SAF picker returned ${uris.size} uris: $uris")
        if (uris.isNotEmpty()) {
            serviceState?.shareContentUris(uris)
        }
    }

    private val folderPickerLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocumentTree(),
    ) { treeUri ->
        android.util.Log.i("TriangleMain", "Folder picker returned treeUri=$treeUri")
        if (treeUri != null) {
            serviceState?.addLibraryFolder(treeUri)
        }
    }

    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { _ ->
        requestIgnoreBatteryOptimizationsIfNeeded()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        window.statusBarColor = android.graphics.Color.BLACK
        window.navigationBarColor = android.graphics.Color.BLACK
        val insetsController = WindowCompat.getInsetsController(window, window.decorView)
        insetsController.isAppearanceLightStatusBars = false
        insetsController.isAppearanceLightNavigationBars = false

        if (savedInstanceState == null) {
            requestStartupPermissionsAndExemptions()
        }

        val serviceIntent = Intent(this, TriangleService::class.java)
        if (isRunInBackgroundEnabled()) {
            ContextCompat.startForegroundService(this, serviceIntent)
        }
        bindService(serviceIntent, connection, Context.BIND_AUTO_CREATE)

        setContent {
            TriangleTheme {
                val svc = serviceState
                val uiState = if (svc != null) {
                    val collected by svc.uiState.collectAsState()
                    collected
                } else {
                    TriangleUiState()
                }

                TriangleScreen(
                    state = uiState,
                    onToggleSharing = { svc?.setSharingEnabled(it) },
                    onUpdateDeviceName = { svc?.updateDeviceName(it) },
                    onSaveSettings = { name, ramMb, playInBg, runInBg ->
                        svc?.saveSettings(name, ramMb, playInBg, runInBg)
                    },
                    onSelectPeer = { svc?.selectPeerFilter(it) },
                    onAddFilesClick = {
                        safPickerLauncher.launch(supportedPickerMimeTypes)
                    },
                    onAddLibraryFolder = {
                        folderPickerLauncher.launch(null)
                    },
                    onRemoveLibraryFolder = { treeUri ->
                        svc?.removeLibraryFolder(treeUri)
                    },
                    onUnshareMedia = { svc?.unshareMedia(it) },
                    onOpenMedia = { svc?.openStream(it) },
                    onClosePlayer = { svc?.closeStream() },
                    onRefresh = { svc?.refreshNow() },
                    onPlayerTelemetry = { level, subsystem, message, details ->
                        svc?.recordPlayerTelemetry(level, subsystem, message, details)
                    },
                )
            }
        }
    }

    override fun onDestroy() {
        if (isBound) {
            unbindService(connection)
            isBound = false
        }
        if (isFinishing && !isChangingConfigurations && !isRunInBackgroundEnabled()) {
            runCatching { stopService(Intent(this, TriangleBackgroundService::class.java)) }
            runCatching { stopService(Intent(this, TriangleService::class.java)) }
        }
        super.onDestroy()
    }

    private fun isRunInBackgroundEnabled(): Boolean =
        getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_RUN_IN_BG, false)

    private fun requestStartupPermissionsAndExemptions() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                return
            }
        }
        requestIgnoreBatteryOptimizationsIfNeeded()
    }

    @SuppressLint("BatteryLife")
    private fun requestIgnoreBatteryOptimizationsIfNeeded() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return
        val pm = getSystemService(PowerManager::class.java) ?: return
        if (pm.isIgnoringBatteryOptimizations(packageName)) return

        val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (prefs.getBoolean(KEY_BATTERY_OPT_PROMPTED, false)) return

        val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
            data = Uri.parse("package:$packageName")
        }
        try {
            startActivity(intent)
            prefs.edit().putBoolean(KEY_BATTERY_OPT_PROMPTED, true).apply()
        } catch (err: Exception) {
            android.util.Log.w(
                "TriangleMain",
                "Unable to launch battery optimization prompt directly: ${err.message}",
            )
            runCatching {
                startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
                prefs.edit().putBoolean(KEY_BATTERY_OPT_PROMPTED, true).apply()
            }
        }
    }

    companion object {
        private const val PREFS_NAME = "triangle_prefs"
        private const val KEY_BATTERY_OPT_PROMPTED = "battery_opt_prompted"
        private const val KEY_RUN_IN_BG = "run_in_background"
    }
}
