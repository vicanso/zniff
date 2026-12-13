package dev.zniff.app

import android.content.Context
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.os.Build
import java.io.File
import java.security.MessageDigest
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.Locale

data class CapturableAppInfo(
    val packageName: String,
    val displayName: String,
    val isSystemApp: Boolean,
)

/**
 * `github` flavor capabilities — exposes full installed-app capture filtering via
 * `QUERY_ALL_PACKAGES` and Root/Magisk/Shizuku system CA helper guidance including Android 14+
 * APEX Conscrypt (`/apex/com.android.conscrypt/cacerts`) injection instructions.
 */
object FlavorCapabilities {
    private const val PREFS_NAME = "zniff_vpn_filter_github"
    private const val KEY_ALLOWED_PACKAGES = "allowed_packages"
    private const val KEY_DISALLOWED_PACKAGES = "disallowed_packages"

    const val IS_PLAY_FLAVOR: Boolean = false
    const val SUPPORTS_FULL_APP_LIST: Boolean = true
    const val SUPPORTS_ROOT_CA_HELPER: Boolean = true

    @Suppress("DEPRECATION")
    fun listCapturableApps(context: Context): List<CapturableAppInfo> {
        val pm = context.packageManager
        val apps = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            pm.getInstalledApplications(PackageManager.ApplicationInfoFlags.of(0L))
        } else {
            pm.getInstalledApplications(0)
        }
        return apps
            .asSequence()
            .filter { it.packageName != context.packageName }
            .map { info ->
                val label = pm.getApplicationLabel(info).toString().ifBlank { info.packageName }
                val isSys = (info.flags and ApplicationInfo.FLAG_SYSTEM) != 0
                CapturableAppInfo(
                    packageName = info.packageName,
                    displayName = label,
                    isSystemApp = isSys,
                )
            }
            .sortedWith(compareBy<CapturableAppInfo> { it.isSystemApp }.thenBy(String.CASE_INSENSITIVE_ORDER) { it.displayName })
            .toList()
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

    fun systemCaHelperInfo(context: Context): String {
        val caFile = File(File(context.filesDir, "zniff"), "ca.crt")
        return buildString {
            appendLine("GitHub Releases edition: supports full app filtering + optional Root/Magisk/Shizuku system CA helper.")
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                appendLine("Android 14+ (API 34+) Conscrypt APEX store: /apex/com.android.conscrypt/cacerts")
                appendLine("Use a Magisk Conscrypt-TrustUserCerts module or Shizuku/root tmpfs overlay to bind user CAs into the APEX namespace.")
            } else {
                appendLine("Legacy system store (< Android 14): /system/etc/security/cacerts/<hash>.0")
            }
            val script = buildSystemCaInstallScript(caFile.absolutePath)
            if (script != null) {
                appendLine()
                append(script)
            }
        }
    }

    /**
     * Generates a shell snippet matching OpenSSL `-subject_hash_old` naming (`<md5_le_4bytes>.0`)
     * for rooted/Magisk/Shizuku Conscrypt APEX injection on Android 14+ or `/system/etc/security/cacerts`.
     */
    fun buildSystemCaInstallScript(certPath: String): String? {
        val certFile = File(certPath)
        val hash = computeSubjectHashOld(certFile) ?: "\$(openssl x509 -inform PEM -subject_hash_old -in '$certPath' | head -1)"
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            """
            |# Android 14+ (API 34+) APEX Conscrypt tmpfs overlay (Root / Magisk / Shizuku shell)
            |CA_CERT='$certPath'
            |HASH='$hash'
            |mkdir -p /data/local/tmp/zniff-cacerts
            |cp /apex/com.android.conscrypt/cacerts/* /data/local/tmp/zniff-cacerts/
            |cp "${'$'}CA_CERT" "/data/local/tmp/zniff-cacerts/${'$'}{HASH}.0"
            |chmod 644 "/data/local/tmp/zniff-cacerts/${'$'}{HASH}.0"
            |mount -t tmpfs tmpfs /apex/com.android.conscrypt/cacerts
            |cp /data/local/tmp/zniff-cacerts/* /apex/com.android.conscrypt/cacerts/
            """.trimMargin()
        } else {
            """
            |# Android <= 13 writable /system/etc/security/cacerts (Root / Magisk)
            |CA_CERT='$certPath'
            |HASH='$hash'
            |cp "${'$'}CA_CERT" "/system/etc/security/cacerts/${'$'}{HASH}.0"
            |chmod 644 "/system/etc/security/cacerts/${'$'}{HASH}.0"
            """.trimMargin()
        }
    }

    private fun computeSubjectHashOld(certFile: File): String? {
        if (!certFile.isFile) return null
        return runCatching {
            certFile.inputStream().use { input ->
                val cf = CertificateFactory.getInstance("X.509")
                val cert = cf.generateCertificate(input) as? X509Certificate ?: return null
                val md5 = MessageDigest.getInstance("MD5").digest(cert.subjectX500Principal.encoded)
                val valLe = (md5[0].toInt() and 0xff) or
                    ((md5[1].toInt() and 0xff) shl 8) or
                    ((md5[2].toInt() and 0xff) shl 16) or
                    ((md5[3].toInt() and 0xff) shl 24)
                String.format(Locale.US, "%08x", valLe)
            }
        }.getOrNull()
    }
}
