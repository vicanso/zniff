package dev.zniff.app

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.activity.ComponentActivity
import com.android.billingclient.api.AcknowledgePurchaseParams
import com.android.billingclient.api.BillingClient
import com.android.billingclient.api.BillingClientStateListener
import com.android.billingclient.api.BillingFlowParams
import com.android.billingclient.api.BillingResult
import com.android.billingclient.api.PendingPurchasesParams
import com.android.billingclient.api.ProductDetails
import com.android.billingclient.api.Purchase
import com.android.billingclient.api.PurchasesUpdatedListener
import com.android.billingclient.api.QueryProductDetailsParams
import com.android.billingclient.api.QueryPurchasesParams
import java.lang.ref.WeakReference
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Google Play Billing Library v7.1.1 bridge for the `play` flavor.
 *
 * - Products: `zniff_pro_yearly` (`SUBS`) and `zniff_pro_lifetime` (`INAPP`).
 * - Grants entitlement strictly for `Purchase.PurchaseState.PURCHASED` AFTER acknowledgement.
 * - Never grants entitlement for `PENDING` transactions.
 */
object BillingBridge {
    private const val TAG = "ZniffPlayBilling"
    private const val PREFS_NAME = "zniff_play_billing"
    private const val KEY_ACTIVE = "active"
    private const val KEY_PRODUCT_ID = "product_id"
    private const val KEY_PRICE_YEARLY = "formatted_price_yearly"
    private const val KEY_PRICE_LIFETIME = "formatted_price_lifetime"

    const val PRODUCT_YEARLY = "zniff_pro_yearly"
    const val PRODUCT_LIFETIME = "zniff_pro_lifetime"

    private val lock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())

    @Volatile
    private var released = false

    private var appContext: Context? = null
    private var activityRef: WeakReference<ComponentActivity>? = null
    private var billingClient: BillingClient? = null
    private var onUpdatedCallback: ((Map<String, Any?>) -> Unit)? = null
    private var connecting = false
    private val cachedProducts = mutableMapOf<String, ProductDetails>()
    private val readyWaiters = mutableListOf<(BillingClient?) -> Unit>()
    private var pendingPurchaseCallback: ((Result<Map<String, Any?>>) -> Unit)? = null

    private val purchasesUpdatedListener = PurchasesUpdatedListener { billingResult, purchases ->
        val ctx = appContext ?: return@PurchasesUpdatedListener
        when (billingResult.responseCode) {
            BillingClient.BillingResponseCode.OK -> {
                val list = purchases.orEmpty()
                if (list.isEmpty()) {
                    deliverPurchaseResult(Result.success(statusSnapshot(ctx)))
                    return@PurchasesUpdatedListener
                }
                val hasPending = list.any {
                    it.purchaseState == Purchase.PurchaseState.PENDING &&
                        it.products.any(::isProProduct)
                }
                processVerifiedPurchases(ctx, list, fullInventorySync = false) { snap ->
                    val updatedCallback = synchronized(lock) { onUpdatedCallback }
                    deliverOnUiThread {
                        if (!released) {
                            updatedCallback?.invoke(snap)
                        }
                    }
                    if (hasPending && snap["active"] != true) {
                        deliverPurchaseResult(
                            Result.failure(IllegalStateException("Purchase is pending in Google Play")),
                        )
                    } else {
                        deliverPurchaseResult(Result.success(snap))
                    }
                }
            }
            BillingClient.BillingResponseCode.USER_CANCELED -> {
                deliverPurchaseResult(Result.failure(IllegalStateException("Purchase cancelled")))
            }
            BillingClient.BillingResponseCode.ITEM_ALREADY_OWNED -> {
                restorePurchases(ctx) { res -> deliverPurchaseResult(res) }
            }
            else -> {
                val msg = billingResult.debugMessage.ifBlank {
                    "Google Play Billing error (${billingResult.responseCode})"
                }
                deliverPurchaseResult(Result.failure(IllegalStateException(msg)))
            }
        }
    }

    fun statusSnapshot(context: Context): Map<String, Any?> {
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return linkedMapOf(
            "channel" to "play",
            "billing_supported" to true,
            "active" to prefs.getBoolean(KEY_ACTIVE, false),
            "product_id" to (prefs.getString(KEY_PRODUCT_ID, "") ?: ""),
            "formatted_price_yearly" to (prefs.getString(KEY_PRICE_YEARLY, "") ?: ""),
            "formatted_price_lifetime" to (prefs.getString(KEY_PRICE_LIFETIME, "") ?: ""),
        )
    }

    fun initialize(activity: ComponentActivity, onUpdated: (Map<String, Any?>) -> Unit) {
        val app = activity.applicationContext
        synchronized(lock) {
            released = false
            appContext = app
            activityRef = WeakReference(activity)
            onUpdatedCallback = onUpdated
        }
        ensureClientReady(app) { client ->
            if (client == null || released) return@ensureClientReady
            queryProductCatalog(client, app) {
                syncOwnedPurchases(client, app) { snap ->
                    val cb = synchronized(lock) { onUpdatedCallback }
                    deliverOnUiThread {
                        if (!released) {
                            cb?.invoke(snap)
                        }
                    }
                }
            }
        }
    }

    fun launchPurchase(
        activity: ComponentActivity,
        productId: String,
        callback: (Result<Map<String, Any?>>) -> Unit,
    ) {
        val app = activity.applicationContext
        if (!isProProduct(productId)) {
            deliverOnUiThread {
                callback(Result.failure(IllegalArgumentException("Unsupported product: $productId")))
            }
            return
        }
        synchronized(lock) {
            released = false
            appContext = app
            activityRef = WeakReference(activity)
            if (pendingPurchaseCallback != null) {
                deliverOnUiThread {
                    callback(Result.failure(IllegalStateException("Another purchase is in progress")))
                }
                return
            }
            pendingPurchaseCallback = callback
        }

        ensureClientReady(app) { client ->
            if (client == null || released) {
                deliverPurchaseResult(Result.failure(IllegalStateException("Google Play Billing unavailable")))
                return@ensureClientReady
            }
            resolveProductDetails(client, app, productId) { details ->
                if (details == null) {
                    deliverPurchaseResult(
                        Result.failure(IllegalStateException("Product not found in Google Play: $productId")),
                    )
                    return@resolveProductDetails
                }
                val productParams = BillingFlowParams.ProductDetailsParams.newBuilder()
                    .setProductDetails(details)
                if (productId == PRODUCT_YEARLY) {
                    val offerToken = details.subscriptionOfferDetails?.firstOrNull()?.offerToken
                    if (offerToken.isNullOrBlank()) {
                        deliverPurchaseResult(
                            Result.failure(IllegalStateException("No eligible subscription offer found")),
                        )
                        return@resolveProductDetails
                    }
                    productParams.setOfferToken(offerToken)
                }
                val flowParams = BillingFlowParams.newBuilder()
                    .setProductDetailsParamsList(listOf(productParams.build()))
                    .build()

                mainHandler.post {
                    val hostActivity = synchronized(lock) { activityRef?.get() }
                    if (released || hostActivity == null || hostActivity.isFinishing || hostActivity.isDestroyed) {
                        deliverPurchaseResult(Result.failure(IllegalStateException("Activity unavailable")))
                        return@post
                    }
                    val launchRes = client.launchBillingFlow(hostActivity, flowParams)
                    if (launchRes.responseCode != BillingClient.BillingResponseCode.OK) {
                        val msg = launchRes.debugMessage.ifBlank {
                            "Unable to start Google Play purchase (${launchRes.responseCode})"
                        }
                        deliverPurchaseResult(Result.failure(IllegalStateException(msg)))
                    }
                }
            }
        }
    }

    fun restorePurchases(context: Context, callback: (Result<Map<String, Any?>>) -> Unit) {
        val app = context.applicationContext
        synchronized(lock) {
            appContext = app
        }
        ensureClientReady(app) { client ->
            if (client == null || released) {
                mainHandler.post {
                    if (!isHostDestroyed(context)) {
                        callback(Result.failure(IllegalStateException("Google Play Billing unavailable")))
                    }
                }
                return@ensureClientReady
            }
            queryProductCatalog(client, app) {
                syncOwnedPurchases(client, app) { snap ->
                    val updatedCb = synchronized(lock) { onUpdatedCallback }
                    deliverOnUiThread {
                        if (!released) {
                            updatedCb?.invoke(snap)
                        }
                    }
                    mainHandler.post {
                        if (!isHostDestroyed(context)) {
                            callback(Result.success(snap))
                        }
                    }
                }
            }
        }
    }

    fun release() {
        val clientToEnd: BillingClient?
        val waiters: List<(BillingClient?) -> Unit>
        synchronized(lock) {
            released = true
            onUpdatedCallback = null
            pendingPurchaseCallback = null
            waiters = readyWaiters.toList()
            readyWaiters.clear()
            connecting = false
            clientToEnd = billingClient
            billingClient = null
            activityRef = null
            cachedProducts.clear()
        }
        waiters.forEach { it(null) }
        runCatching { clientToEnd?.endConnection() }
    }

    private fun ensureClientReady(app: Context, onReady: (BillingClient?) -> Unit) {
        val existing: BillingClient?
        val shouldConnect: Boolean
        synchronized(lock) {
            if (released) {
                onReady(null)
                return
            }
            val current = billingClient ?: BillingClient.newBuilder(app)
                .setListener(purchasesUpdatedListener)
                .enablePendingPurchases(
                    PendingPurchasesParams.newBuilder()
                        .enableOneTimeProducts()
                        .build(),
                )
                .build()
                .also { billingClient = it }
            if (current.isReady) {
                existing = current
                shouldConnect = false
            } else {
                existing = null
                readyWaiters.add(onReady)
                shouldConnect = !connecting
                if (shouldConnect) {
                    connecting = true
                }
            }
        }
        if (existing != null) {
            onReady(existing)
            return
        }
        if (!shouldConnect) return

        val client = synchronized(lock) { billingClient } ?: return
        client.startConnection(object : BillingClientStateListener {
            override fun onBillingSetupFinished(result: BillingResult) {
                val waiters: List<(BillingClient?) -> Unit>
                val readyClient: BillingClient?
                synchronized(lock) {
                    connecting = false
                    waiters = readyWaiters.toList()
                    readyWaiters.clear()
                    readyClient = if (!released && result.responseCode == BillingClient.BillingResponseCode.OK) {
                        billingClient
                    } else {
                        null
                    }
                }
                if (result.responseCode != BillingClient.BillingResponseCode.OK) {
                    Log.w(TAG, "Billing setup failed (${result.responseCode}): ${result.debugMessage}")
                }
                waiters.forEach { it(readyClient) }
            }

            override fun onBillingServiceDisconnected() {
                synchronized(lock) {
                    connecting = false
                }
            }
        })
    }

    private fun queryProductCatalog(client: BillingClient, app: Context, onDone: () -> Unit) {
        val remaining = AtomicInteger(2)
        val finishOne = {
            if (remaining.decrementAndGet() == 0) {
                onDone()
            }
        }
        querySingleTypeProducts(client, app, PRODUCT_YEARLY, BillingClient.ProductType.SUBS) {
            finishOne()
        }
        querySingleTypeProducts(client, app, PRODUCT_LIFETIME, BillingClient.ProductType.INAPP) {
            finishOne()
        }
    }

    private fun querySingleTypeProducts(
        client: BillingClient,
        app: Context,
        productId: String,
        productType: String,
        onDone: () -> Unit,
    ) {
        val params = QueryProductDetailsParams.newBuilder()
            .setProductList(
                listOf(
                    QueryProductDetailsParams.Product.newBuilder()
                        .setProductId(productId)
                        .setProductType(productType)
                        .build(),
                ),
            )
            .build()
        client.queryProductDetailsAsync(params) { result, detailsList ->
            if (result.responseCode == BillingClient.BillingResponseCode.OK) {
                val found = detailsList.firstOrNull { it.productId == productId }
                if (found != null) {
                    synchronized(lock) { cachedProducts[productId] = found }
                    cacheProductPrice(app, found)
                }
            }
            onDone()
        }
    }

    private fun resolveProductDetails(
        client: BillingClient,
        app: Context,
        productId: String,
        onDone: (ProductDetails?) -> Unit,
    ) {
        val cached = synchronized(lock) { cachedProducts[productId] }
        if (cached != null) {
            onDone(cached)
            return
        }
        val productType = if (productId == PRODUCT_YEARLY) {
            BillingClient.ProductType.SUBS
        } else {
            BillingClient.ProductType.INAPP
        }
        querySingleTypeProducts(client, app, productId, productType) {
            onDone(synchronized(lock) { cachedProducts[productId] })
        }
    }

    private fun syncOwnedPurchases(
        client: BillingClient,
        app: Context,
        onDone: (Map<String, Any?>) -> Unit,
    ) {
        val collected = mutableListOf<Purchase>()
        val subsOk = AtomicBoolean(false)
        val inappOk = AtomicBoolean(false)
        val remaining = AtomicInteger(2)

        val finishQuery = {
            if (remaining.decrementAndGet() == 0) {
                val allQueriesOk = subsOk.get() && inappOk.get()
                processVerifiedPurchases(app, collected, fullInventorySync = allQueriesOk, onDone)
            }
        }

        val subsParams = QueryPurchasesParams.newBuilder()
            .setProductType(BillingClient.ProductType.SUBS)
            .build()
        client.queryPurchasesAsync(subsParams) { result, list ->
            if (result.responseCode == BillingClient.BillingResponseCode.OK) {
                subsOk.set(true)
                synchronized(collected) { collected.addAll(list) }
            }
            finishQuery()
        }

        val inappParams = QueryPurchasesParams.newBuilder()
            .setProductType(BillingClient.ProductType.INAPP)
            .build()
        client.queryPurchasesAsync(inappParams) { result, list ->
            if (result.responseCode == BillingClient.BillingResponseCode.OK) {
                inappOk.set(true)
                synchronized(collected) { collected.addAll(list) }
            }
            finishQuery()
        }
    }

    private fun processVerifiedPurchases(
        app: Context,
        purchases: List<Purchase>,
        fullInventorySync: Boolean,
        onDone: (Map<String, Any?>) -> Unit,
    ) {
        val eligible = purchases.filter {
            it.purchaseState == Purchase.PurchaseState.PURCHASED && it.products.any(::isProProduct)
        }
        val unacknowledged = eligible.filter { !it.isAcknowledged }
        if (unacknowledged.isEmpty()) {
            persistEntitlement(app, eligible, clearIfEmpty = fullInventorySync)
            onDone(statusSnapshot(app))
            return
        }

        val client = synchronized(lock) { billingClient }
        if (client == null || !client.isReady) {
            val alreadyVerified = eligible.filter { it.isAcknowledged }
            persistEntitlement(app, alreadyVerified, clearIfEmpty = false)
            onDone(statusSnapshot(app))
            return
        }

        val verified = eligible.filter { it.isAcknowledged }.toMutableList()
        val remaining = AtomicInteger(unacknowledged.size)
        for (purchase in unacknowledged) {
            val ackParams = AcknowledgePurchaseParams.newBuilder()
                .setPurchaseToken(purchase.purchaseToken)
                .build()
            client.acknowledgePurchase(ackParams) { ackResult ->
                if (ackResult.responseCode == BillingClient.BillingResponseCode.OK) {
                    synchronized(verified) { verified.add(purchase) }
                } else {
                    Log.w(TAG, "Acknowledge failed (${ackResult.responseCode}): ${ackResult.debugMessage}")
                }
                if (remaining.decrementAndGet() == 0) {
                    persistEntitlement(app, verified, clearIfEmpty = fullInventorySync)
                    onDone(statusSnapshot(app))
                }
            }
        }
    }

    private fun cacheProductPrice(app: Context, details: ProductDetails) {
        val prefs = app.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE).edit()
        when (details.productId) {
            PRODUCT_YEARLY -> {
                val price = details.subscriptionOfferDetails
                    ?.firstOrNull()
                    ?.pricingPhases
                    ?.pricingPhaseList
                    ?.firstOrNull()
                    ?.formattedPrice
                    .orEmpty()
                if (price.isNotBlank()) prefs.putString(KEY_PRICE_YEARLY, price)
            }
            PRODUCT_LIFETIME -> {
                val price = details.oneTimePurchaseOfferDetails?.formattedPrice.orEmpty()
                if (price.isNotBlank()) prefs.putString(KEY_PRICE_LIFETIME, price)
            }
        }
        prefs.apply()
    }

    private fun persistEntitlement(
        app: Context,
        verifiedPurchases: List<Purchase>,
        clearIfEmpty: Boolean,
    ) {
        val activeProduct = verifiedPurchases
            .flatMap { it.products }
            .firstOrNull { it == PRODUCT_LIFETIME }
            ?: verifiedPurchases.flatMap { it.products }.firstOrNull { it == PRODUCT_YEARLY }
        val prefs = app.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE).edit()
        if (activeProduct != null) {
            prefs.putBoolean(KEY_ACTIVE, true)
            prefs.putString(KEY_PRODUCT_ID, activeProduct)
            prefs.apply()
        } else if (clearIfEmpty) {
            prefs.putBoolean(KEY_ACTIVE, false)
            prefs.putString(KEY_PRODUCT_ID, "")
            prefs.apply()
        }
    }

    private fun isProProduct(productId: String): Boolean =
        productId == PRODUCT_YEARLY || productId == PRODUCT_LIFETIME

    private fun isHostDestroyed(context: Context): Boolean =
        released || (context is ComponentActivity && (context.isFinishing || context.isDestroyed))

    private fun deliverPurchaseResult(result: Result<Map<String, Any?>>) {
        val cb = synchronized(lock) {
            val current = pendingPurchaseCallback
            pendingPurchaseCallback = null
            current
        } ?: return
        deliverOnUiThread {
            if (!released) {
                cb(result)
            }
        }
    }

    private fun deliverOnUiThread(block: () -> Unit) {
        mainHandler.post {
            val act = synchronized(lock) { activityRef?.get() }
            if (released) return@post
            if (act != null && (act.isFinishing || act.isDestroyed)) return@post
            block()
        }
    }
}
