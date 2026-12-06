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
  private let wallet = MobileWallet()

  public func definition() -> ModuleDefinition {
    Name("BothoWallet")
    Constant("network") { walletNetworkId() }

    AsyncFunction("setNodeUrl") { (url: String) in
      await self.wallet.setNodeUrl(url: url)
    }

    AsyncFunction("generateWallet") { () async throws -> String in
      try await self.wallet.generateWallet()
    }

    AsyncFunction("unlockWithMnemonic") { (phrase: String) async throws -> [String: String] in
      addressFields(try await self.wallet.unlockWithMnemonic(mnemonic: phrase))
    }

    AsyncFunction("lock") { () async -> Bool in await self.wallet.lock() }

    AsyncFunction("getSessionStatus") { () async -> [String: Any] in
      let status = await self.wallet.getSessionStatus()
      var result: [String: Any] = ["isUnlocked": status.isUnlocked]
      if let address = status.address { result["address"] = addressFields(address) }
      if let remaining = status.expiresInSeconds { result["expiresInSeconds"] = String(remaining) }
      return result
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
