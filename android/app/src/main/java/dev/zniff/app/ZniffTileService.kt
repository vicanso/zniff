package dev.zniff.app

import android.app.PendingIntent
import android.content.Intent
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.util.Log
import dev.zniff.tun.TunJsonPayloads

/**
 * Android Quick Settings tile exposing live zniff VPN capture state (`STATE_ACTIVE` / `STATE_INACTIVE`).
 *
 * Tapping while active stops the foreground [ZniffVpnService] cleanly. Tapping while inactive
 * opens [MainActivity] so prominent disclosure (`vpn_disclosure_sheet`) and OS `VpnService.prepare`
 * consent are always presented before starting capture.
 */
class ZniffTileService : TileService(), ZniffVpnService.VpnEventListener {

    private val mainHandler = Handler(Looper.getMainLooper())

    @Volatile
    private var listening = false

    override fun onStartListening() {
        super.onStartListening()
        listening = true
        ZniffVpnService.addListener(this)
        syncTile(ZniffVpnService.currentSnapshot())
    }

    override fun onStopListening() {
        listening = false
        ZniffVpnService.removeListener(this)
        mainHandler.removeCallbacksAndMessages(null)
        super.onStopListening()
    }

    override fun onDestroy() {
        listening = false
        ZniffVpnService.removeListener(this)
        mainHandler.removeCallbacksAndMessages(null)
        super.onDestroy()
    }

    override fun onClick() {
        super.onClick()
        val snap = ZniffVpnService.currentSnapshot()
        if (snap.active) {
            runCatching {
                startService(
                    Intent(this, ZniffVpnService::class.java).setAction(ZniffVpnService.ACTION_STOP),
                )
            }.onFailure { err ->
                Log.w(TAG, "Failed to stop ZniffVpnService from tile", err)
                syncTile(ZniffVpnService.currentSnapshot())
            }
            return
        }

        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or
                Intent.FLAG_ACTIVITY_SINGLE_TOP or
                Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val pending = PendingIntent.getActivity(
                this,
                0,
                openIntent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            startActivityAndCollapse(pending)
        } else {
            @Suppress("DEPRECATION")
            startActivityAndCollapse(openIntent)
        }
    }

    override fun onVpnStateChanged(state: ZniffVpnService.VpnRuntimeSnapshot) {
        if (!listening) return
        if (Looper.myLooper() == Looper.getMainLooper()) {
            syncTile(state)
        } else {
            mainHandler.post {
                if (listening) {
                    syncTile(state)
                }
            }
        }
    }

    override fun onRingUpdated(epoch: Long, rev: Long) = Unit

    override fun onBridgeDisconnected(reason: String) = Unit

    private fun syncTile(snap: ZniffVpnService.VpnRuntimeSnapshot) {
        val tile = qsTile ?: return
        tile.label = getString(R.string.qs_tile_label)
        tile.state = if (snap.active) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            tile.subtitle = when {
                !snap.active -> getString(R.string.qs_tile_subtitle_off)
                snap.mode == TunJsonPayloads.MODE_DESKTOP_BRIDGE -> getString(R.string.qs_tile_subtitle_bridge)
                else -> getString(R.string.qs_tile_subtitle_on)
            }
        }
        tile.updateTile()
    }

    companion object {
        private const val TAG = "ZniffTileService"
    }
}
