package dev.zniff.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import dev.zniff.tun.TunJsonPayloads
import java.util.Locale

/** Builds and manages the persistent foreground capture notification for [ZniffVpnService]. */
object VpnNotificationHelper {
    private const val CHANNEL_ID = "zniff_capture_vpn"
    const val NOTIFICATION_ID = 4101
    private const val REQ_OPEN_APP = 100
    private const val REQ_STOP_VPN = 101

    fun ensureChannel(context: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
            if (nm.getNotificationChannel(CHANNEL_ID) == null) {
                val channel = NotificationChannel(
                    CHANNEL_ID,
                    context.getString(R.string.vpn_channel_name),
                    NotificationManager.IMPORTANCE_LOW,
                ).apply {
                    description = context.getString(R.string.vpn_channel_description)
                    setShowBadge(false)
                }
                nm.createNotificationChannel(channel)
            }
        }
    }

    fun update(context: Context, state: ZniffVpnService.VpnRuntimeSnapshot) {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        nm.notify(NOTIFICATION_ID, build(context, state))
    }

    fun build(context: Context, state: ZniffVpnService.VpnRuntimeSnapshot): Notification {
        val openIntent = PendingIntent.getActivity(
            context,
            REQ_OPEN_APP,
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val stopIntent = PendingIntent.getService(
            context,
            REQ_STOP_VPN,
            Intent(context, ZniffVpnService::class.java).setAction(ZniffVpnService.ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        val titleRes = if (state.mode == TunJsonPayloads.MODE_DESKTOP_BRIDGE) {
            R.string.vpn_notification_title_bridge
        } else {
            R.string.vpn_notification_title_local
        }
        val bodyRes = if (state.memoryPressure) {
            R.string.vpn_notification_stats_pressure
        } else {
            R.string.vpn_notification_stats
        }
        val contentText = context.getString(
            bodyRes,
            state.flowsCount,
            formatByteCount(state.bytesOut),
            formatByteCount(state.bytesIn),
        )

        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(context, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(context)
        }
        return builder
            .setSmallIcon(R.drawable.ic_zniff_vpn)
            .setContentTitle(context.getString(titleRes))
            .setContentText(contentText)
            .setContentIntent(openIntent)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(
                Notification.Action.Builder(
                    null as android.graphics.drawable.Icon?,
                    context.getString(R.string.vpn_action_stop),
                    stopIntent,
                ).build(),
            )
            .build()
    }

    fun formatByteCount(bytes: Long): String {
        if (bytes < 1024L) return "${bytes}B"
        val kb = bytes / 1024.0
        if (kb < 1024.0) return String.format(Locale.US, "%.1fKB", kb)
        val mb = kb / 1024.0
        if (mb < 1024.0) return String.format(Locale.US, "%.1fMB", mb)
        return String.format(Locale.US, "%.2fGB", mb / 1024.0)
    }
}
