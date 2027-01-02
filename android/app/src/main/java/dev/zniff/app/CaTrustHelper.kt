package dev.zniff.app

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.security.KeyChain
import android.system.Os
import android.util.Base64
import java.io.ByteArrayInputStream
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.Locale

/**
 * Handles Android `zniff CA` installation via [KeyChain], user/system trust probing in
 * `AndroidCAStore`, PKCS#12 (`.p12`) import/export file staging, and FileProvider exports.
 */
object CaTrustHelper {
    private const val MAX_P12_BYTES = 1024 * 1024
    private const val EXPORTS_DIR_NAME = "exports"

    data class TrustProbeResult(
        val trusted: Boolean,
        val detail: String,
        val scope: String = "none",
    )

    fun createKeyChainInstallIntent(
        caName: String,
        certDerBase64: String,
        pem: String,
    ): Intent {
        val certBytes = decodeCertBytes(certDerBase64, pem)
        return KeyChain.createInstallIntent().apply {
            putExtra(KeyChain.EXTRA_NAME, caName.ifBlank { "zniff CA" })
            putExtra(KeyChain.EXTRA_CERTIFICATE, certBytes)
        }
    }

    /**
     * Checks `AndroidCAStore` for a root CA matching [expectedSha256] (colon-separated hex)
     * or falling back to active `ca.crt` in [caDir].
     */
    fun probeAndroidCaStore(caDir: File, expectedSha256: String? = null): TrustProbeResult {
        val targetFp = expectedSha256?.takeIf { it.isNotBlank() }
            ?: readLocalCaFingerprint(caDir)
        if (targetFp.isNullOrBlank()) {
            return TrustProbeResult(
                trusted = false,
                detail = "Local zniff CA not initialized",
                scope = "none",
            )
        }

        return runCatching {
            val targetBytes = parseSha256ColonHex(targetFp)
            val digest = MessageDigest.getInstance("SHA-256")
            val store = KeyStore.getInstance("AndroidCAStore")
            store.load(null, null)
            val aliases = store.aliases()
            while (aliases.hasMoreElements()) {
                val alias = aliases.nextElement()
                val cert = store.getCertificate(alias) as? X509Certificate ?: continue
                val matched = if (targetBytes != null) {
                    digest.reset()
                    digest.digest(cert.encoded).contentEquals(targetBytes)
                } else {
                    sha256Fingerprint(cert.encoded).equals(targetFp, ignoreCase = true)
                }
                if (matched) {
                    val scope = if (alias.startsWith("system:")) "system" else "user"
                    val storeName = if (scope == "system") "system CA store" else "user CA store"
                    return TrustProbeResult(
                        trusted = true,
                        detail = "Installed in Android $storeName ($alias)",
                        scope = scope,
                    )
                }
            }
            TrustProbeResult(
                trusted = false,
                detail = "Not installed in AndroidCAStore; install via KeyChain or tap Verify HTTPS",
                scope = "none",
            )
        }.getOrElse { err ->
            TrustProbeResult(
                trusted = false,
                detail = "AndroidCAStore probe failed: ${err.message ?: err.javaClass.simpleName}",
                scope = "none",
            )
        }
    }

    /**
     * Imports a password-protected `.p12` from [uri] (or raw bytes) into [caDir]/`ca.crt` & `ca.key`
     * atomically using standard PKCS#8 + X.509 PEM formatting expected by `zniff-core::ca::Ca`.
     */
    fun importP12FromUri(
        context: Context,
        uri: Uri,
        password: String,
        caDir: File,
    ): Pair<String, TrustProbeResult> {
        require(password.isNotEmpty() && !password.contains('\u0000')) {
            "PKCS#12 password must be non-empty"
        }
        val bytes = context.contentResolver.openInputStream(uri)?.use { stream ->
            val raw = stream.readBytes()
            require(raw.isNotEmpty() && raw.size <= MAX_P12_BYTES) {
                "PKCS#12 file size invalid (${raw.size} bytes)"
            }
            raw
        } ?: throw IllegalStateException("Unable to open selected .p12 file")

        val b64 = importP12Bytes(bytes, password, caDir)
        val probe = probeAndroidCaStore(caDir)
        return b64 to probe
    }

    fun importP12Bytes(bytes: ByteArray, password: String, caDir: File): String {
        val ks = KeyStore.getInstance("PKCS12")
        ks.load(ByteArrayInputStream(bytes), password.toCharArray())

        val aliases = ks.aliases()
        var chosenCert: X509Certificate? = null
        var chosenKeyBytes: ByteArray? = null
        while (aliases.hasMoreElements()) {
            val alias = aliases.nextElement()
            if (!ks.isKeyEntry(alias)) continue
            val key = ks.getKey(alias, password.toCharArray()) ?: continue
            val cert = ks.getCertificate(alias) as? X509Certificate ?: continue
            if (cert.basicConstraints < 0) continue
            val encodedKey = key.encoded ?: continue
            chosenCert = cert
            chosenKeyBytes = encodedKey
            break
        }

        val cert = chosenCert ?: throw IllegalArgumentException("No CA key/certificate pair found in .p12")
        val keyDer = chosenKeyBytes ?: throw IllegalArgumentException("PKCS#12 private key cannot be exported")

        val certPem = wrapPem("CERTIFICATE", cert.encoded)
        val keyPem = wrapPem("PRIVATE KEY", keyDer)
        caDir.mkdirs()

        val tmpKey = File(caDir, "ca.key.tmp")
        val tmpCert = File(caDir, "ca.crt.tmp")
        tmpKey.writeText(keyPem, Charsets.UTF_8)
        runCatching { Os.chmod(tmpKey.absolutePath, 384 /* 0600 */) }
        tmpCert.writeText(certPem, Charsets.UTF_8)

        val finalKey = File(caDir, "ca.key")
        val finalCert = File(caDir, "ca.crt")
        if (!tmpKey.renameTo(finalKey)) {
            finalKey.writeText(keyPem, Charsets.UTF_8)
            runCatching { Os.chmod(finalKey.absolutePath, 384) }
            tmpKey.delete()
        }
        if (!tmpCert.renameTo(finalCert)) {
            finalCert.writeText(certPem, Charsets.UTF_8)
            tmpCert.delete()
        }

        return Base64.encodeToString(bytes, Base64.NO_WRAP)
    }

    fun writeExportFile(context: Context, rawFilename: String, bytes: ByteArray): File {
        val cleanName = rawFilename
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .trim()
            .ifEmpty { "zniff-export.bin" }
        val exportDir = File(context.cacheDir, EXPORTS_DIR_NAME).apply { mkdirs() }
        val target = File(exportDir, cleanName)
        target.writeBytes(bytes)
        return target
    }

    private fun decodeCertBytes(certDerBase64: String, pem: String): ByteArray {
        val trimmedB64 = certDerBase64.trim()
        if (trimmedB64.isNotEmpty()) {
            return Base64.decode(trimmedB64, Base64.DEFAULT)
        }
        val strippedPem = pem
            .lineSequence()
            .map { it.trim() }
            .filter { it.isNotEmpty() && !it.startsWith("-----") }
            .joinToString("")
        require(strippedPem.isNotEmpty()) { "Missing CA certificate payload" }
        return Base64.decode(strippedPem, Base64.DEFAULT)
    }

    private fun readLocalCaFingerprint(caDir: File): String? {
        val certFile = File(caDir, "ca.crt")
        if (!certFile.isFile) return null
        return runCatching {
            certFile.inputStream().use { input ->
                val cf = CertificateFactory.getInstance("X.509")
                val cert = cf.generateCertificate(input) as? X509Certificate ?: return null
                sha256Fingerprint(cert.encoded)
            }
        }.getOrNull()
    }

    fun sha256Fingerprint(der: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(der)
        return digest.joinToString(":") { b -> String.format(Locale.US, "%02X", b) }
    }

    private fun parseSha256ColonHex(colonHex: String): ByteArray? {
        val clean = colonHex.trim()
        if (clean.length != 95) return null
        val out = ByteArray(32)
        var i = 0
        var byteIdx = 0
        while (byteIdx < 32 && i + 1 < clean.length) {
            if (byteIdx > 0) {
                if (clean[i] != ':') return null
                i++
                if (i + 1 >= clean.length) return null
            }
            val hi = Character.digit(clean[i], 16)
            val lo = Character.digit(clean[i + 1], 16)
            if (hi < 0 || lo < 0) return null
            out[byteIdx++] = ((hi shl 4) or lo).toByte()
            i += 2
        }
        return if (byteIdx == 32 && i == clean.length) out else null
    }

    private fun wrapPem(label: String, der: ByteArray): String {
        val b64 = Base64.encodeToString(der, Base64.NO_WRAP)
        val wrapped = b64.chunked(64).joinToString("\n")
        return "-----BEGIN $label-----\n$wrapped\n-----END $label-----\n"
    }
}
