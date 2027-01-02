package dev.zniff.app

import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.system.Os
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.core.content.IntentCompat
import androidx.core.view.WindowCompat
import com.longbridge.nsh.NshView
import java.io.File

/**
 * Android host activity embedding NSH [NshView] running `zniff-mobile` (`MobileApp`) and
 * wiring [HostBridgeDispatcher] to [ZniffVpnService], Android KeyChain, NsdManager, and FileProvider.
 */
class MainActivity : ComponentActivity() {

    private var nshView: NshView? = null
    private var dispatcher: HostBridgeDispatcher? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        configureEdgeToEdge()

        val zniffDataDir = File(filesDir, "zniff").apply { mkdirs() }
        val ringDir = File(zniffDataDir, "ring").apply { mkdirs() }
        // Inject sandbox path before NshView starts `zniff-mobile` (`MobileLaunchConfig::default`).
        runCatching {
            Os.setenv("ZNIFF_DATA_DIR", zniffDataDir.absolutePath, true)
            Os.setenv("ZNIFF_DISTRIBUTION_CHANNEL", BuildConfig.DISTRIBUTION_CHANNEL, true)
        }.onFailure { err ->
            Log.w(TAG, "Failed to export startup env vars: ${err.message}")
        }

        val view = NshView(this).apply {
            setErrorListener { message ->
                Log.e(TAG, "NSH runtime error: $message")
            }
            setParams(
                linkedMapOf(
                    "ring_dir" to ringDir.absolutePath,
                    "ca_dir" to zniffDataDir.absolutePath,
                    "flavor" to BuildConfig.DISTRIBUTION_CHANNEL,
                    "allow_full_package_query" to BuildConfig.ALLOW_FULL_PACKAGE_QUERY,
                    "allow_root_ca_helper" to BuildConfig.ALLOW_ROOT_CA_HELPER,
                    "commercial_enabled" to BuildConfig.COMMERCIAL_ENABLED,
                ),
            )
        }
        nshView = view
        setContentView(view)

        val bridge = HostBridgeDispatcher(this, view, zniffDataDir, ringDir).also {
            it.register()
        }
        dispatcher = bridge

        launchEmbeddedMobileApp(view)
        handleIncomingIntent(intent, firstDelivery = savedInstanceState == null)
    }

    override fun onResume() {
        super.onResume()
        dispatcher?.refreshCaTrustOnResume()
        if (BuildConfig.COMMERCIAL_ENABLED) {
            dispatcher?.refreshBillingOnResume()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingIntent(intent, firstDelivery = true)
    }

    @Deprecated("Required for API < 33 hardware/gesture back delegation into NshView")
    @Suppress("DEPRECATION")
    override fun onBackPressed() {
        val view = nshView
        if (view == null || !view.handleBack()) {
            super.onBackPressed()
        }
    }

    override fun onDestroy() {
        dispatcher?.release()
        dispatcher = null
        nshView?.destroy()
        nshView = null
        super.onDestroy()
    }

    private fun launchEmbeddedMobileApp(view: NshView) {
        val hasAssetBundle = runCatching {
            assets.open("nsh/bundle.nshc").use { true }
        }.getOrDefault(false)
        if (hasAssetBundle) {
            view.loadAssetBundle("nsh")
        } else {
            view.runRustApp("nsh")
        }
    }

    private fun handleIncomingIntent(intent: Intent?, firstDelivery: Boolean) {
        val view = nshView ?: return
        if (intent == null) return
        view.handleNotificationIntent(intent)
        if (!firstDelivery) return

        val data = intent.data
        if (data != null && data.scheme == "zniff" && data.host == "pair") {
            dispatcher?.emitQrUri(data.toString())
            return
        }
        val harUri = extractIncomingHarUri(intent)
        if (harUri != null) {
            dispatcher?.handleIncomingHarUri(harUri)
            return
        }
        if (data == null || !"file".equals(data.scheme, ignoreCase = true)) {
            view.handleUrlSchemeIntent(intent)
        }
    }

    private fun extractIncomingHarUri(intent: Intent): Uri? {
        return when (intent.action) {
            Intent.ACTION_VIEW -> intent.data?.takeIf { uri ->
                "content".equals(uri.scheme, ignoreCase = true) ||
                    "file".equals(uri.scheme, ignoreCase = true)
            }
            Intent.ACTION_SEND -> {
                val stream = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
                stream ?: intent.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.uri
            }
            else -> null
        }
    }

    @Suppress("DEPRECATION")
    private fun configureEdgeToEdge() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.statusBarColor = Color.TRANSPARENT
        window.navigationBarColor = Color.TRANSPARENT
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isNavigationBarContrastEnforced = false
        }
    }

    companion object {
        private const val TAG = "ZniffMainActivity"
    }
}
