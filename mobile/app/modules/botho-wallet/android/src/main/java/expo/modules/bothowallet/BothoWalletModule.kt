package expo.modules.bothowallet

import expo.modules.kotlin.functions.Coroutine
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import uniffi.botho_mobile.probeNodeStatus
import uniffi.botho_mobile.NodeStatusInfo
import uniffi.botho_mobile.walletNetworkId
import uniffi.botho_mobile.MobileWallet
import uniffi.botho_mobile.MobileWalletException
import uniffi.botho_mobile.WalletAddress

private fun String.picocredits(field: String): ULong {
  require(isNotEmpty() && all { it in '0'..'9' }) { "$field must be an unsigned decimal integer." }
  return toULongOrNull() ?: throw IllegalArgumentException("$field exceeds the unsigned 64-bit range.")
}

private fun Double.pageArgument(field: String): UInt {
  require(this in 0.0..UInt.MAX_VALUE.toDouble() && this == kotlin.math.floor(this)) {
    "$field must be an unsigned 32-bit integer."
  }
  return toLong().toUInt()
}

private fun WalletAddress.fields() = mapOf(
  "display" to display, "spendPublicKey" to spendPublicKey, "viewPublicKey" to viewPublicKey
)

private fun NodeStatusInfo.fields() = mapOf(
  "version" to version, "network" to network, "chainHeight" to chainHeight.toString(),
  "syncStatus" to syncStatus, "peerCount" to peerCount.toLong()
)

class BothoWalletModule : Module() {
  private val session = lazy {
    val directory = requireNotNull(appContext.reactContext).noBackupFilesDir
    MobileWallet.forApp(directory.absolutePath)
  }
  private val wallet by session

  override fun definition() = ModuleDefinition {
    Name("BothoWallet")
    Constant("network") { walletNetworkId() }
    OnDestroy { if (session.isInitialized()) wallet.close() }

    AsyncFunction("setNodeUrl") Coroutine { url: String -> wallet.setNodeUrl(url) }
    AsyncFunction("generateWallet") Coroutine { -> wallet.generateWallet() }
    AsyncFunction("unlockWithMnemonic") Coroutine { mnemonic: String -> wallet.unlockWithMnemonic(mnemonic).fields() }
    AsyncFunction("lock") Coroutine { -> wallet.lock() }
    AsyncFunction("getSessionStatus") Coroutine { ->
      val status = wallet.getSessionStatus()
      buildMap<String, Any> {
        put("isUnlocked", status.isUnlocked)
        status.address?.let { put("address", it.fields()) }
        status.expiresInSeconds?.let { put("expiresInSeconds", it.toString()) }
      }
    }
    Constant("confidentialCheckout") { wallet.confidentialCheckout() }
    Constant("confidentialReceiptEndpoint") { wallet.confidentialReceiptEndpoint() }
    AsyncFunction("reviewConfidentialCheckout") Coroutine { recipient: String, amount: String ->
      wallet.reviewConfidentialCheckout(recipient, amount.picocredits("Amount"))
    }
    AsyncFunction("submitConfidentialCheckout") Coroutine { id: String -> wallet.submitConfidentialCheckout(id) }
    AsyncFunction("cancelConfidentialCheckout") Coroutine { id: String -> wallet.cancelCt1Payment(id) }
    AsyncFunction("latestCt1Payment") Coroutine { -> wallet.latestCt1Payment() }
    AsyncFunction("refreshCt1Payment") Coroutine { hash: String, url: String ->
      wallet.refreshCt1Payment(hash, url)
    }

    AsyncFunction("getAddress") Coroutine { -> wallet.getAddress().fields() }
    AsyncFunction("getBalance") Coroutine { ->
      val balance = wallet.getBalance()
      mapOf("picocredits" to balance.picocredits.toString(), "formatted" to balance.formatted,
        "utxoCount" to balance.utxoCount.toLong(), "syncHeight" to balance.syncHeight.toString())
    }
    AsyncFunction("getTransactionHistory") Coroutine { limit: Double, offset: Double ->
      wallet.getTransactionHistory(limit.pageArgument("Limit"), offset.pageArgument("Offset")).map { entry ->
        buildMap {
          put("txHash", entry.txHash)
          put("amount", entry.amount.toString())
          put("blockHeight", entry.blockHeight.toString())
          put("timestamp", entry.timestamp.toString())
          put("direction", entry.direction)
          entry.counterparty?.let { put("counterparty", it) }
        }
      }
    }
    AsyncFunction("sendTransaction") Coroutine { address: String, amount: String ->
      wallet.sendTransaction(address, amount.picocredits("Amount"))
    }
    AsyncFunction("sendWithFeeApproval") Coroutine { address: String, amount: String, fee: String ->
      try {
        val hash = wallet.sendTransactionWithMaxFee(address, amount.picocredits("Amount"), fee.picocredits("Maximum fee"))
        mapOf("status" to "sent", "txHash" to hash)
      } catch (e: MobileWalletException.FeeAboveApproved) {
        mapOf("status" to "feeAboveApproved", "requiredFee" to e.requiredFee.toString(), "approvedFee" to e.approvedFee.toString())
      }
    }
    AsyncFunction("requestFaucet") Coroutine { ->
      val grant = wallet.requestFaucet()
      mapOf("success" to grant.success, "txHash" to grant.txHash, "amount" to grant.amount.toString(),
        "amountFormatted" to grant.amountFormatted, "message" to grant.message)
    }
    AsyncFunction("getNodeStatus") Coroutine { ->
      wallet.getNodeStatus().fields()
    }
    AsyncFunction("probeNodeStatus") Coroutine { url: String ->
      probeNodeStatus(url).fields()
    }
  }
}
