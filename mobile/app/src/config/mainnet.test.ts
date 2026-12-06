import * as SecureStore from "expo-secure-store";
import { saveNodeList, saveNodeUrl } from "../native/keychain";
import { compareNetwork, EXPECTED_NETWORK } from "./network";
import { DEFAULT_NODE, faucetNode, seedNodes } from "./nodes";

jest.mock("expo", () => ({
  requireOptionalNativeModule: () => ({ network: "botho-mainnet" }),
}));
jest.mock("expo-secure-store", () => ({ setItemAsync: jest.fn() }));
jest.mock("expo-local-authentication", () => ({}));

it("uses the native mainnet network, starts offline, and preserves testnet settings", async () => {
  expect(EXPECTED_NETWORK).toBe("botho-mainnet");
  expect(compareNetwork("botho-testnet")).toBe("mismatch");
  expect(DEFAULT_NODE).toBeUndefined();
  expect(seedNodes()).toEqual([]);
  expect(faucetNode()).toBeUndefined();
  await saveNodeUrl("https://node.example");
  await saveNodeList([]);
  expect(SecureStore.setItemAsync).toHaveBeenCalledWith("botho_mainnet_node_url", "https://node.example");
  expect(SecureStore.setItemAsync).toHaveBeenCalledWith("botho_mainnet_node_list", "[]");
});
