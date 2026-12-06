import ExpoModulesCore
import Foundation

private struct InvalidWalletInteger: LocalizedError {
  let field: String
  var errorDescription: String? { "\(field) must be an unsigned decimal integer." }
}

private func picocredits(_ value: String, field: String) throws -> UInt64 {
  guard !value.isEmpty, value.utf8.allSatisfy({ (48...57).contains($0) }),
        let parsed = UInt64(value) else {
    throw InvalidWalletInteger(field: field)
  }
  return parsed
}

private func addressFields(_ address: WalletAddress) -> [String: String] {
  ["display": address.display, "spendPublicKey": address.spendPublicKey,
   "viewPublicKey": address.viewPublicKey]
}

private func statusFields(_ status: NodeStatusInfo) -> [String: Any] {
  ["version": status.version, "network": status.network, "chainHeight": String(status.chainHeight),
   "syncStatus": status.syncStatus, "peerCount": Int(status.peerCount)]
}

public final class BothoWalletModule: Module {
  private let session = Result {
    let directory = try FileManager.default.url(for: .applicationSupportDirectory,
                                                in: .userDomainMask, appropriateFor: nil, create: true)
    return try MobileWallet.forApp(directory: directory.path)
  }
  private var wallet: MobileWallet { get throws { try session.get() } }

  public func definition() -> ModuleDefinition {
    Name("BothoWallet")
    Constant("network") { walletNetworkId() }

    AsyncFunction("setNodeUrl") { (url: String) async throws in
      try await self.wallet.setNodeUrl(url: url)
    }

    AsyncFunction("generateWallet") { () async throws -> String in
      try await self.wallet.generateWallet()
    }

    AsyncFunction("unlockWithMnemonic") { (phrase: String) async throws -> [String: String] in
      addressFields(try await self.wallet.unlockWithMnemonic(mnemonic: phrase))
    }

    AsyncFunction("lock") { () async throws -> Bool in try await self.wallet.lock() }

    AsyncFunction("getSessionStatus") { () async throws -> [String: Any] in
      let status = try await self.wallet.getSessionStatus()
      var result: [String: Any] = ["isUnlocked": status.isUnlocked]
      if let address = status.address { result["address"] = addressFields(address) }
      if let remaining = status.expiresInSeconds { result["expiresInSeconds"] = String(remaining) }
      return result
    }

    Constant("confidentialCheckout") { (try? self.wallet.confidentialCheckout()) ?? false }
    Constant("confidentialReceiptEndpoint") { try? self.wallet.confidentialReceiptEndpoint() }
    AsyncFunction("reviewConfidentialCheckout") { (recipient: String, amount: String) async throws -> String in
      try await self.wallet.reviewConfidentialCheckout(recipient: recipient, amount: picocredits(amount, field: "Amount"))
    }
    AsyncFunction("submitConfidentialCheckout") { (id: String) async throws -> String in
      try await self.wallet.submitConfidentialCheckout(approvalId: id)
    }
    AsyncFunction("cancelConfidentialCheckout") { (id: String) async throws in
      try await self.wallet.cancelCt1Payment(approvalId: id)
    }
    AsyncFunction("latestCt1Payment") { () async throws -> String? in
      try await self.wallet.latestCt1Payment()
    }
    AsyncFunction("refreshCt1Payment") { (hash: String, url: String) async throws -> String in
      try await self.wallet.refreshCt1Payment(txHash: hash, walletRpcUrl: url)
    }

    AsyncFunction("getAddress") { () async throws -> [String: String] in
      addressFields(try await self.wallet.getAddress())
    }

    AsyncFunction("getBalance") { () async throws -> [String: Any] in
      let balance = try await self.wallet.getBalance()
      return ["picocredits": String(balance.picocredits), "formatted": balance.formatted,
              "utxoCount": Int(balance.utxoCount), "syncHeight": String(balance.syncHeight)]
    }

    AsyncFunction("getTransactionHistory") { (limit: UInt32, offset: UInt32) async throws -> [[String: String]] in
      try await self.wallet.getTransactionHistory(limit: limit, offset: offset).map { entry in
        var result = ["txHash": entry.txHash, "amount": String(entry.amount),
                      "blockHeight": String(entry.blockHeight), "timestamp": String(entry.timestamp),
                      "direction": entry.direction]
        if let other = entry.counterparty { result["counterparty"] = other }
        return result
      }
    }

    AsyncFunction("sendTransaction") { (to: String, amount: String) async throws -> String in
      try await self.wallet.sendTransaction(toAddress: to, amountPicocredits: picocredits(amount, field: "Amount"))
    }

    AsyncFunction("sendWithFeeApproval") { (to: String, amount: String, fee: String) async throws -> [String: String] in
      do {
        let hash = try await self.wallet.sendTransactionWithMaxFee(
          toAddress: to, amountPicocredits: picocredits(amount, field: "Amount"),
          maxFeePicocredits: picocredits(fee, field: "Maximum fee"))
        return ["status": "sent", "txHash": hash]
      } catch MobileWalletError.FeeAboveApproved(let required, let approved) {
        return ["status": "feeAboveApproved", "requiredFee": String(required), "approvedFee": String(approved)]
      }
    }

    AsyncFunction("requestFaucet") { () async throws -> [String: Any] in
      let result = try await self.wallet.requestFaucet()
      return ["success": result.success, "txHash": result.txHash, "amount": String(result.amount),
              "amountFormatted": result.amountFormatted, "message": result.message]
    }

    AsyncFunction("getNodeStatus") { () async throws -> [String: Any] in
      statusFields(try await self.wallet.getNodeStatus())
    }

    AsyncFunction("probeNodeStatus") { (url: String) async throws -> [String: Any] in
      statusFields(try await probeNodeStatus(url: url))
    }
  }
}
