package dev.zniff.app

import android.content.Context
import androidx.activity.ComponentActivity

/**
 * FOSS / GitHub Releases billing bridge stub with ZERO Google Play Billing or GMS dependencies.
 * The `github` flavor authenticates Pro features exclusively via offline Ed25519 `ZNIFF1.` keys.
 */
object BillingBridge {
    @Suppress("UNUSED_PARAMETER")
    fun statusSnapshot(context: Context): Map<String, Any?> = linkedMapOf(
        "channel" to "github",
        "billing_supported" to false,
        "active" to false,
        "product_id" to "",
        "formatted_price_yearly" to "",
        "formatted_price_lifetime" to "",
    )

    @Suppress("UNUSED_PARAMETER")
    fun initialize(activity: ComponentActivity, onUpdated: (Map<String, Any?>) -> Unit) = Unit

    @Suppress("UNUSED_PARAMETER")
    fun launchPurchase(
        activity: ComponentActivity,
        productId: String,
        callback: (Result<Map<String, Any?>>) -> Unit,
    ) {
        callback(
            Result.failure(
                UnsupportedOperationException("Google Play Billing is not included in github builds"),
            ),
        )
    }

    @Suppress("UNUSED_PARAMETER")
    fun restorePurchases(context: Context, callback: (Result<Map<String, Any?>>) -> Unit) {
        callback(
            Result.failure(
                UnsupportedOperationException("Google Play Billing is not included in github builds"),
            ),
        )
    }

    fun release() = Unit
}
