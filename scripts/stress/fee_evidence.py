"""Fee claims require observed evidence; nominal fee tiers prove no ordering."""

from fractions import Fraction
import math
import re

from runtime import Gate

# bth_cluster_tax::RELAY_MIN_TX_FEE, also enforced by the offline signer.
RELAY_MIN_TX_FEE = 100_000_000


def signed_fee_evidence(info, requested):
    for key in ("fee", "baseline_fee", "fee_multiplier", "bytes", "input_count"):
        if type(info.get(key)) is not int or info[key] <= 0:
            raise Gate("missing/invalid signer fee evidence: " + key)
    if requested not in (1, 2, 4) or info["fee_multiplier"] != requested:
        raise Gate("signer fee tier differs from request")
    if (
        info["baseline_fee"] < RELAY_MIN_TX_FEE
        or info["fee"] < info["baseline_fee"] * requested
    ):
        raise Gate("signed fee is below multiplied production floor")
    return {
        "paid_fee": info["fee"],
        "bytes": info["bytes"],
        "raw_wire_density": info["fee"] / info["bytes"],
        "baseline_fee": info["baseline_fee"],
        "fee_multiplier": requested,
        "floor_masked": info["baseline_fee"] == RELAY_MIN_TX_FEE,
        "dust_absorbed": info["fee"] - info["baseline_fee"] * requested,
    }


# The node replays at most 512 committed transfer counts when opening a ledger.
FEE_HISTORY_BLOCKS = 512


def valid_pricing_context(context):
    return (isinstance(context, dict)
            and type(context.get("height")) is int and context["height"] > 0
            and isinstance(context.get("blockHash"), str)
            and re.fullmatch(r"[0-9a-f]{64}", context["blockHash"]) is not None
            and type(context.get("slotSeconds")) is int and context["slotSeconds"] > 0
            and ("historyBlocks" not in context
                 or (type(context["historyBlocks"]) is int
                     and 0 < context["historyBlocks"] <= min(context["height"], FEE_HISTORY_BLOCKS))))


def quote_evidence(quote, status, host, at):
    for key in ("baseRate", "baseMin", "baseMax"):
        if type(quote.get(key)) is not int or quote[key] <= 0:
            raise Gate("invalid fee quote: " + key)
    if not quote["baseMin"] <= quote["baseRate"] <= quote["baseMax"]:
        raise Gate("fee quote outside advertised bounds")
    if (
        type(quote.get("adjustmentActive")) is not bool
        or type(quote.get("congestion")) not in (int, float)
        or not 0 <= quote["congestion"] <= 1
    ):
        raise Gate("missing fee activation/fullness evidence")
    if "pricingContext" in quote:
        context = quote["pricingContext"]
        if context is not None and not valid_pricing_context(context):
            raise Gate("invalid committed fee pricing context")
        height = context["height"] if context is not None else None
        slot = context["slotSeconds"] if context is not None else None
    else:
        # Old nodes supplied timing only through the independently polled status.
        height = status["chainHeight"]
        slot = status.get("effectiveSlotDurationSecs")
    return {**quote, "at": at, "host": host, "height": height, "slot_seconds": slot}


def quote_coverage(quotes):
    # Keep historical status-based samples separate from committed-context samples.
    # Group by the floor as well, so a change to the policy minimum cannot pass
    # as recovery to the original baseline.
    timelines = {}
    activation_hosts = set()
    committed_activation = set()
    committed_recovery = set()
    committed_samples = partial_history_samples = count = 0
    for quote in quotes:
        count += 1
        bound = "pricingContext" in quote
        height, slot = quote.get("height"), quote.get("slot_seconds")
        if bound:
            context = quote["pricingContext"]
            if (not valid_pricing_context(context) or height != context["height"]
                    or slot != context["slotSeconds"]):
                continue
        host, at = quote.get("host"), quote.get("at")
        rate, floor, load = quote.get("baseRate"), quote.get("baseMin"), quote.get("congestion")
        if (not isinstance(host, str) or not host or type(at) not in (int, float)
                or not math.isfinite(at) or type(height) is not int or height < 0
                or type(rate) is not int or type(floor) is not int or not 0 < floor <= rate
                or type(load) not in (int, float) or not 0 <= load <= 1
                or type(quote.get("adjustmentActive")) is not bool):
            continue
        if bound:
            if ("historyBlocks" in context
                    and context["historyBlocks"] < min(height, FEE_HISTORY_BLOCKS)):
                partial_history_samples += 1
                continue
            committed_samples += 1
        active = quote["adjustmentActive"] and slot == 3 and load > 0.75 and rate > floor
        at_floor = not quote["adjustmentActive"] and load <= 0.75 and rate == floor
        if active:
            activation_hosts.add(host)
            if bound:
                committed_activation.add(host)
        if active or at_floor:
            timelines.setdefault((host, bound, floor), []).append((at, active, height))

    recovered = False
    for (host, bound, _), timeline in timelines.items():
        lowest = None
        # Floor samples sort first at the same timestamp, which precludes
        # recovery from an activation at that same time.
        for _, active, height in sorted(timeline):
            if active:
                lowest = height if lowest is None else min(lowest, height)
            elif lowest is not None and height > lowest:
                recovered = True
                if bound:
                    committed_recovery.add(host)
                break
    return {
        "dynamic_activation": "observed" if activation_hosts else "not_exercised",
        "quote_recovery": "observed" if recovered else "not_exercised",
        "quote_samples": count,
        "committed_quote_samples": committed_samples,
        "partial_history_samples": partial_history_samples,
        "committed_activation_hosts": sorted(committed_activation),
        "committed_recovery_hosts": sorted(committed_recovery),
    }


def summarize_fees(rows, quotes):
    import json

    tiers = {}
    cohorts = {}
    floor_masked = 0
    total_fee = 0
    for row in rows:
        info = (
            json.loads(row["info"])
            if isinstance(row.get("info"), str)
            else row.get("info", {})
        )
        if row.get("state") != "reconciled" or "fee_evidence" not in info:
            continue
        evidence = signed_fee_evidence(info, info.get("fee_multiplier"))
        if evidence != info["fee_evidence"] or row["fee"] != info["fee"]:
            raise Gate("recorded fee evidence differs from paid signed fee")
        if info.get("cohort") is not None:
            key = (info["cohort"], info["input_count"], len(info.get("outputs", [])))
            cohorts.setdefault(key, set()).add(info["fee_multiplier"])
        tier = tiers.setdefault(
            str(info["fee_multiplier"]),
            {"reconciled": 0, "paid_fee": 0, "raw_wire_bytes": 0},
        )
        tier["reconciled"] += 1
        tier["paid_fee"] += row["fee"]
        tier["raw_wire_bytes"] += info["bytes"]
        floor_masked += evidence["floor_masked"]
        total_fee += row["fee"]
    matched = sum(multipliers == {1, 2, 4} for multipliers in cohorts.values())
    return {
        "tiers": tiers,
        "signed_tiers": "observed" if matched else "not_exercised",
        "matched_shape_cohorts": matched,
        **quote_coverage(quotes),
        # Different signing fees or confirmations in different blocks do not
        # establish competing admission in the same proposal opportunity.
        "priority": "not_exercised",
        "priority_reason": "No same-opportunity mempool contention/selection trace; latency alone is not priority proof.",
        "floor_masked_payments": floor_masked,
        "paid_fee_total": total_fee,
        "coverage_complete": False,
    }


def selected_value(info):
    selected = info.get("selected")
    if (not isinstance(selected, list) or not selected
            or type(info.get("input_count")) is not int or len(selected) != info["input_count"]):
        return None
    if any(not isinstance(o, dict) or type(o.get("amount")) is not int
           or o["amount"] <= 0 for o in selected):
        return None
    return sum(o["amount"] for o in selected)


def complete_percentile(samples, signed):
    result = {"signed": signed, "samples": len(samples), "p99": None}
    if samples and len(samples) == signed:
        result["p99"] = sorted(samples, key=lambda pair: pair[0])[(99 * signed + 99) // 100 - 1][1]
    return result


def resign_fee(relay_floor):
    """The wallet envelope, pinned against the Rust fee-shape golden rows."""
    return max(RELAY_MIN_TX_FEE, min(2**64 - 1, relay_floor + 2 * (relay_floor // 64)))


def floor_quote_summary(records, *, per_input_value):
    """Nearest-rank p99 of settling node quotes, once per signed transaction.

    Payment observations are ranked by the exact ratio of re-sign quote to
    selected input value (including change). Prefund uses the absolute quote.
    Partial archives retain their counts and cannot yield a qualifying p99.
    """
    samples = []
    signed = 0
    for info in records:
        signed += 1
        if not isinstance(info, dict):
            continue
        quote = info.get("fee_floor_quote")
        fee = quote.get("resignFee") if isinstance(quote, dict) else None
        if type(fee) is not int or fee <= 0:
            continue
        moved = selected_value(info) if per_input_value else 1
        if moved is None:
            continue
        observation = {"resign_fee_picocredits": fee}
        if per_input_value:
            observation["selected_input_picocredits"] = moved
        samples.append(((Fraction(fee, moved), fee, moved), observation))
    return complete_percentile(samples, signed)


def payment_consensus_summary(records):
    """Rank the fixed-base consensus floor per picocredit of outputs, including change."""
    samples = []
    signed = 0
    max_selected = 0
    for info in records:
        signed += 1
        if not isinstance(info, dict):
            continue
        moved = selected_value(info)
        fee = info.get("fee")
        quote = info.get("fee_floor_quote")
        if not isinstance(quote, dict) or moved is None or type(fee) is not int or not 0 < fee < moved < 2**64:
            continue
        floor = quote.get("relayFeeFloor")
        consensus = quote.get("consensusFeeFloor")
        if type(floor) is not int or type(consensus) is not int or not 0 < consensus <= floor < 2**64:
            continue
        minimum = max(RELAY_MIN_TX_FEE, floor)
        settle = max(RELAY_MIN_TX_FEE, min(2**64 - 1, floor + floor // 64))
        if (any(type(quote.get(k)) is not int for k in ("minimumFee", "settleFee", "resignFee"))
                or quote.get("minimumFee") != minimum or quote.get("settleFee") != settle
                or quote.get("resignFee") != resign_fee(floor) or fee < settle):
            continue
        if info["input_count"] > 4:
            continue
        output_value = moved - fee
        if "outputs" in info:
            outputs = info["outputs"]
            if (not isinstance(outputs, list) or not 1 <= len(outputs) <= 2
                    or any(not isinstance(o, dict) or type(o.get("amount")) is not int or o["amount"] <= 0
                           for o in outputs) or sum(o["amount"] for o in outputs) != output_value):
                continue
        max_selected = max(max_selected, moved)
        # A capitalized downgrade subtracts two individually floored charges.
        # Its unrounded value is less than the observed charge plus one.
        samples.append(((Fraction(consensus + 1, output_value), consensus, output_value),
                        {"consensus_floor_picocredits": consensus, "output_value_picocredits": output_value}))
    return {**complete_percentile(samples, signed), "max_selected_input_picocredits": max_selected or None}
