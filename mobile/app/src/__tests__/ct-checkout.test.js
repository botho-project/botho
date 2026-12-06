/* global afterEach, beforeEach, expect, it, jest */
import React, { act } from "react";
import { create } from "react-test-renderer";
import { Text, TextInput, TouchableOpacity } from "react-native";
import SendScreen from "../../app/send";
import { useWalletStore } from "../store/walletStore";

const mockReview = jest.fn();
const mockSubmit = jest.fn();
const mockCancel = jest.fn();
const mockNativeTransfer = jest.fn();
jest.mock("../native/keychain", () => ({}));
jest.mock("expo-router", () => ({
  useRouter: () => ({ back: jest.fn() }),
  useFocusEffect: callback => require("react").useEffect(callback, [callback]),
}));
jest.mock("expo", () => ({ requireOptionalNativeModule: () => ({
  confidentialCheckout: true,
  latestCt1Payment: async () => null,
  reviewConfidentialCheckout: (...args) => mockReview(...args),
  submitConfidentialCheckout: (...args) => mockSubmit(...args),
  cancelConfidentialCheckout: (...args) => mockCancel(...args),
  sendWithFeeApproval: (...args) => mockNativeTransfer(...args),
}) }));

const id = "12".repeat(32);
const recipient = "botho://2/recipient";
const amount = "3000000000000";
let screen;

const button = label => screen.root.findAllByType(TouchableOpacity).find(node =>
  node.findAllByType(Text).some(text => text.props.children === label));
const text = () => screen.root.findAllByType(Text)
  .map(node => React.Children.toArray(node.props.children).join("")).join("\n");
async function press(label) { await act(async () => { await button(label).props.onPress(); }); }

beforeEach(async () => {
  jest.clearAllMocks();
  // The native balance view does not include confidential receipts.
  useWalletStore.setState({ isUnlocked: true, address: { display: "sender" }, balance: { picocredits: 0n } });
  mockReview.mockResolvedValue(JSON.stringify({ approvalId: id, terms: { recipient,
    amountPicocredits: amount, feePicocredits: "250000000001", changePicocredits: "1250000000000" } }));
  await act(async () => { screen = create(<SendScreen />); });
  const [to, field] = screen.root.findAllByType(TextInput);
  await act(async () => { to.props.onChangeText(recipient); field.props.onChangeText("3"); });
});
afterEach(async () => { await act(async () => screen.unmount()); });

it("shows exact terms before the sole approval and displays the certified result", async () => {
  mockSubmit.mockResolvedValue(JSON.stringify({ status: "confirmed", txHash: "af".repeat(32) }));
  await press("Review payment");
  expect(mockReview).toHaveBeenCalledWith(recipient, amount);
  expect(text()).toContain("Network fee: 0.250000000001 BTH");
  expect(text()).toContain("Total: 3.250000000001 BTH");
  expect(mockSubmit).not.toHaveBeenCalled();
  await press("Approve and send");
  expect(mockSubmit).toHaveBeenCalledTimes(1);
  expect(mockSubmit).toHaveBeenCalledWith(id);
  expect(text()).toContain("Payment confirmed");
  expect(mockNativeTransfer).not.toHaveBeenCalled();
});

it("cancels the reviewed session handle before returning to the invoice", async () => {
  await press("Review payment");
  await press("Cancel");
  expect(mockCancel).toHaveBeenCalledWith(id);
  expect(mockSubmit).not.toHaveBeenCalled();
  expect(button("Review payment")).toBeDefined();
});

it("keeps an unresolved receipt visibly pending", async () => {
  mockSubmit.mockResolvedValue(JSON.stringify({ status: "pending", txHash: "af".repeat(32) }));
  await press("Review payment");
  await press("Approve and send");
  expect(text()).toContain("Payment pending");
  expect(text()).not.toContain("Payment confirmed");
});

it("shows a projected price step while keeping approval at the displayed fee", async () => {
  mockReview.mockResolvedValue(JSON.stringify({ approvalId: id, terms: { recipient,
    amountPicocredits: amount, feePicocredits: "551539607552", changePicocredits: "46448460392448",
    height: "230", lastSpendHeight: "238" }, feeWindow: {
    sameFeeThroughSpendHeight: "231", projectedThroughSpendHeight: "238", nextFeePicocredits: "568719476736"
  } }));
  await press("Review payment");
  expect(text()).toContain("Network fee: 0.551539607552 BTH");
  expect(text()).toContain("Fee projected to change to 0.568719476736 BTH at block 232.");
  expect(mockSubmit).not.toHaveBeenCalled();
});

it("refuses a fee projection beyond the approved spend heights", async () => {
  mockReview.mockResolvedValue(JSON.stringify({ approvalId: id, terms: { recipient,
    amountPicocredits: amount, feePicocredits: "551539607552", changePicocredits: "46448460392448",
    height: "230", lastSpendHeight: "238" }, feeWindow: {
    sameFeeThroughSpendHeight: "239", projectedThroughSpendHeight: "239", nextFeePicocredits: null
  } }));
  await press("Review payment");
  expect(text()).toContain("Invalid confidential fee projection.");
  expect(button("Approve and send")).toBeUndefined();
});
