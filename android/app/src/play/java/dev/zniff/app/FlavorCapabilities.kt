package dev.zniff.app

import android.content.Context

data class CapturableAppInfo(
    val packageName: String,
    val displayName: String,
    val isSystemApp: Boolean,
)

/**
 * `play` flavor capabilities — strictly compliant with Google Play `VpnService` &
 * package-visibility policies: NO `QUERY_ALL_PACKAGES`, no root/system-CA commands.
 */
object FlavorCapabilities {
    private const val PREFS_NAME = "zniff_vpn_filter_play"
    private const val KEY_ALLOWED_PACKAGES = "allowed_packages"
    private const val KEY_DISALLOWED_PACKAGES = "disallowed_packages"

    const val IS_PLAY_FLAVOR: Boolean = true
    const val SUPPORTS_FULL_APP_LIST: Boolean = false
    const val SUPPORTS_ROOT_CA_HELPER: Boolean = false

    fun listCapturableApps(context: Context): List<CapturableAppInfo> {
        // Google Play builds do not request QUERY_ALL_PACKAGES. Users enter target package IDs
        // explicitly or capture all non-zniff traffic.
        return selectedAllowedPackages(context).map { pkg ->
            CapturableAppInfo(
                packageName = pkg,
                displayName = pkg,
                isSystemApp = false,
            )
        }
    }

    fun selectedAllowedPackages(context: Context): List<String> {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return prefs.getStringSet(KEY_ALLOWED_PACKAGES, emptySet())
            ?.filter { it.isNotBlank() && it != context.packageName }
            ?.sorted()
            ?: emptyList()
    }

    fun setSelectedAllowedPackages(context: Context, packages: Collection<String>) {
        val sanitized = packages
            .map { it.trim() }
            .filter { it.isNotEmpty() && it != context.packageName }
            .toSet()
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putStringSet(KEY_ALLOWED_PACKAGES, sanitized)
            .apply()
    }

    fun selectedDisallowedPackages(context: Context): List<String> {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return prefs.getStringSet(KEY_DISALLOWED_PACKAGES, emptySet())
            ?.filter { it.isNotBlank() && it != context.packageName }
            ?.sorted()
            ?: emptyList()
    }

    fun systemCaHelperInfo(context: Context): String = buildString {
        appendLine("Google Play edition uses standard non-root Android KeyChain user certificates.")
        appendLine("For your own debuggable apps (Android 7+), include network_security_config.xml with <debug-overrides>.")
        append("Package: ").append(context.packageName)
    }

    fun buildSystemCaInstallScript(certPath: String): String? = null
}
