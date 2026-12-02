use super::*;
use bth_cluster_tax::demurrage::spend_demurrage_charge_with_exit_rate;
use rand_core_fixture::OsRng;
use std::{fs, path::Path, sync::OnceLock};

const COIN: u64 = 1_000_000_000_000;
const YEAR: u64 = BLOCKS_PER_YEAR_5S;

struct Case {
    name: String,
    anchor: Anchor,
    span: u64,
    values: Vec<u64>,
    outputs: usize,
    recorded: Option<(u64, u64, u64)>,
}

fn case(
    name: &'static str,
    parent: u64,
    origin: u64,
    oldest: u64,
    weights: &[u32],
    outputs: usize,
    span: u64,
) -> Case {
    let start = (origin * EPOCH).max(1);
    let last = ((origin + 1) * EPOCH - 1).min(parent);
    let supply = mainnet_policy_mirror().issuance_at_checkpoints(&[start - 1, last, parent]);
    Case {
        name: name.into(),
        recorded: None,
        span,
        outputs,
        values: (0..weights.len())
            .map(|i| (10 + i as u64) * COIN + 1)
            .collect(),
        anchor: Anchor {
            height: parent,
            parent: Sha256::digest(name.as_bytes()).into(),
            total_mined: supply[2],
            origin_epoch: origin,
            origin_issued: supply[1] - supply[0],
            rings: weights
                .iter()
                .enumerate()
                .map(|(i, &max_weight)| ResolvedRing {
                    oldest: oldest + i as u64,
                    max_weight,
                })
                .collect(),
        },
    }
}

// Start with enough mature reward records for sixteen disjoint rings. Find the
// first four-height interval requiring all four checks that can keep the fee.
fn expensive_open_origin() -> Case {
    let origin = YEAR / EPOCH + 1;
    let start = origin * EPOCH;
    for height in start + 330..start + EPOCH {
        let mut c = case(
            "open-origin-sixteen",
            height,
            origin,
            start,
            &[1_000_000; 16],
            16,
            4,
        );
        c.values = vec![25 * COIN; 16];
        let p = Payment {
            body_digest: [0; 32],
            expiry: height + 4,
            fee: 0,
            amounts: vec![[0; 32]; 16],
            outputs: vec![[0; 32]; 16],
        };
        let rows = c.anchor.statements(&p).unwrap();
        if checked_rows(&rows).len() == 4
            && prices(&c, &rows)
                .windows(2)
                .all(|s| bucket(s[0], BITS) == bucket(s[1], BITS))
        {
            return c;
        }
    }
    panic!("no matching later-era window in the modeled origin")
}

fn examples() -> Vec<Case> {
    let mixed: Vec<_> = (0..16)
        .map(|i| if i % 2 == 0 { 950_000 } else { 1_000_000 })
        .collect();
    let mut changing = case(
        "active-origin-price-change",
        17352,
        1,
        EPOCH,
        &[1_000_000],
        2,
        4,
    );
    changing.values = vec![50 * COIN];
    let expensive = expensive_open_origin();
    let mut baseline = case(
        "open-origin-sixteen-control",
        expensive.anchor.height,
        expensive.anchor.origin_epoch,
        expensive.anchor.rings[0].oldest,
        &[1_000_000; 16],
        16,
        1,
    );
    baseline.values = expensive.values.clone();
    vec![
        case(
            "single-height-control",
            YEAR + 1000,
            0,
            301,
            &[950_000],
            2,
            1,
        ),
        case("holding-private-one", YEAR + 1000, 0, 301, &[950_000], 2, 4),
        case(
            "holding-private-sixteen",
            YEAR + 1000,
            0,
            301,
            &[950_000; 16],
            2,
            4,
        ),
        case("mixed-sixteen-outputs", YEAR + 1000, 0, 301, &mixed, 16, 4),
        case("one-output", YEAR + 1000, 0, 301, &[950_000], 1, 4),
        case("active-origin-private", 17352, 1, EPOCH, &[950_000], 2, 4),
        case("active-origin-native", 17380, 1, EPOCH, &[1_000_000], 2, 4),
        case(
            "origin-rollover",
            2 * EPOCH - 2,
            1,
            EPOCH,
            &[1_000_000],
            2,
            4,
        ),
        case(
            "holding-rate-turns-on",
            YEAR - 2,
            0,
            EPOCH - 1,
            &[950_000],
            2,
            4,
        ),
        changing,
        expensive,
        baseline,
    ]
}

fn exact(s: &PublicStatement, value: u64) -> u64 {
    let (holding, exit) = s.schedule.rates();
    spend_demurrage_charge_with_exit_rate(
        value,
        s.input_factor,
        s.output_factor,
        s.elapsed,
        holding,
        exit,
        s.year,
    )
}

fn prices(c: &Case, rows: &[Statement]) -> Vec<u128> {
    rows.iter()
        .map(|row| {
            row.inputs
                .iter()
                .zip(&c.values)
                .map(|(s, v)| u128::from(exact(s, *v)))
                .sum()
        })
        .collect()
}

fn gens() -> &'static BulletproofGens {
    static BP: OnceLock<BulletproofGens> = OnceLock::new();
    BP.get_or_init(|| BulletproofGens::new(131072, 1))
}

#[derive(Serialize, Deserialize)]
struct PublicCase {
    #[serde(default)]
    method: Method,
    anchor: Anchor,
    payment: Payment,
}

fn build_case(c: &Case) -> (Payment, Vec<u128>, Option<Vec<CombinedWitness>>) {
    let count = c.values.len();
    let mut p = Payment {
        body_digest: Sha256::digest([b"public test body ".as_slice(), c.name.as_bytes()].concat())
            .into(),
        expiry: c.anchor.height + c.span,
        fee: 0,
        amounts: vec![[0; 32]; count],
        outputs: vec![[0; 32]; c.outputs],
    };
    let initial = c.anchor.statements(&p).unwrap();
    let sums = prices(c, &initial);
    let base = u128::from(BASE) * count.max(c.outputs) as u128;
    let fee = base + bucket(sums[0], BITS);
    p.fee = fee.try_into().unwrap();
    if sums.iter().any(|s| base + bucket(*s, BITS) != fee) {
        return (p, sums, None);
    }
    let available = c.values.iter().map(|x| u128::from(*x)).sum::<u128>() - fee;
    let mut rng = OsRng;
    let blinds: Vec<_> = c.values.iter().map(|_| Scalar::random(&mut rng)).collect();
    p.amounts = c
        .values
        .iter()
        .zip(&blinds)
        .map(|(v, b)| project_commit(*v, *b, 0))
        .collect();
    let mut remaining: Scalar = blinds.iter().sum();
    let outputs: Vec<_> = (0..c.outputs)
        .map(|i| {
            let value = if let Some((recipient, change, recorded_fee)) = c.recorded {
                assert_eq!(p.fee, recorded_fee);
                assert_eq!(available, u128::from(recipient) + u128::from(change));
                if i == 0 {
                    recipient
                } else {
                    change
                }
            } else {
                (available / c.outputs as u128
                    + u128::from((i as u128) < available % c.outputs as u128))
                .try_into()
                .unwrap()
            };
            let blind = if i + 1 == c.outputs {
                remaining
            } else {
                Scalar::random(&mut rng)
            };
            remaining -= blind;
            OutputWitness {
                value,
                bits_value: n(value),
                blind,
            }
        })
        .collect();
    p.outputs = outputs
        .iter()
        .map(|o| project_commit(o.value, o.blind, 0))
        .collect();
    let rows = c.anchor.statements(&p).unwrap();
    let (lo, hi) = rows[0].endpoints().unwrap();
    let witnesses = rows
        .iter()
        .zip(&sums)
        .map(|(row, sum)| {
            let inputs = row
                .inputs
                .iter()
                .zip(&c.values)
                .zip(&blinds)
                .map(|((s, &amount), &amount_blind)| {
                    let witness = Candidate::construct(
                        amount,
                        s.input_factor,
                        s.output_factor,
                        s.elapsed,
                        s.schedule,
                        s.year,
                        s.horizon,
                    );
                    witness.check(amount).unwrap();
                    let charge = witness.result("settled");
                    assert_eq!(charge, exact(s, amount));
                    Witness {
                        values: witness.wires.into_iter().map(|w| w.value).collect(),
                        amount,
                        charge,
                        amount_blind,
                        charge_blind: Scalar::ZERO,
                    }
                })
                .collect();
            CombinedWitness {
                inputs,
                outputs: outputs.clone(),
                lo_gap: (sum - lo).into(),
                hi_gap: (hi - sum).into(),
            }
        })
        .collect();
    (p, sums, Some(witnesses))
}

fn prove(
    a: &Anchor,
    p: &Payment,
    w: &[CombinedWitness],
    bp: &BulletproofGens,
    method: Method,
) -> (Vec<u8>, Metrics) {
    let rows = a.statements(p).unwrap();
    let generators = rows[0].inputs[0].gens();
    let mut t = a.transcript(p, &rows);
    if method == Method::Bounded {
        t.append_message(b"fee-relation", b"interval-coefficient-envelope-v1");
    }
    let mut prover = Prover::new(&generators, &mut t);
    let amounts = w[0]
        .inputs
        .iter()
        .zip(&p.amounts)
        .map(|(i, expected)| {
            let (point, v) = prover.commit(Scalar::from(i.amount), i.amount_blind);
            assert_eq!(&point.to_bytes(), expected);
            v.into()
        })
        .collect::<Vec<_>>();
    let outputs = w[0]
        .outputs
        .iter()
        .zip(&p.outputs)
        .map(|(o, expected)| {
            let (point, v) = prover.commit(Scalar::from(o.value), o.blind);
            assert_eq!(&point.to_bytes(), expected);
            v.into()
        })
        .collect::<Vec<_>>();
    constrain(&mut prover, &rows, &amounts, &outputs, Some(w), method).unwrap();
    let metrics = prover.metrics();
    (prover.prove(bp).unwrap().to_bytes(), metrics)
}

fn exercise(c: &Case, destination: Option<&Path>) -> bool {
    let prep = Instant::now();
    let (p, sums, w) = build_case(c);
    let rows = c.anchor.statements(&p).unwrap();
    let selected = checked_rows(&rows);
    let terms: Vec<_> = rows
        .iter()
        .map(|row| {
            row.inputs
                .iter()
                .map(|s| {
                    let (holding, exit) = s.schedule.rates();
                    [
                        s.input_factor,
                        s.output_factor,
                        s.elapsed,
                        holding.into(),
                        exit.into(),
                    ]
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let mut result = serde_json::json!({"name":c.name,"parentHeight":c.anchor.height,"span":c.span,
        "values":c.values,"outputs":c.outputs,"terms":terms,"sums":sums,"fee":p.fee,
        "checkedOffsets":selected,"eligible":w.is_some()});
    if let Some(witnesses) = w {
        let bp = gens();
        let method = if std::env::var_os("CT_WINDOW_BOUND").is_some()
            && envelope::Bounds::new(&rows).is_ok_and(|b| b.admits(&witnesses[0]))
        {
            Method::Bounded
        } else {
            Method::Exact
        };
        result["bounded"] = serde_json::Value::Bool(method == Method::Bounded);
        result["setupAndWitnessMs"] = u64::try_from(prep.elapsed().as_millis()).unwrap().into();
        let start = Instant::now();
        let (bytes, metrics) = prove(&c.anchor, &p, &witnesses, bp, method);
        result["proveMs"] = u64::try_from(start.elapsed().as_millis()).unwrap().into();
        let start = Instant::now();
        let verified = verify(&c.anchor, &p, &bytes, bp, method).unwrap();
        assert_eq!(
            (metrics.multipliers, metrics.constraints),
            (verified.multipliers, verified.constraints)
        );
        result["verifyMs"] = u64::try_from(start.elapsed().as_millis()).unwrap().into();
        result["multipliers"] = metrics.multipliers.into();
        result["constraints"] = metrics.constraints.into();
        result["proofBytes"] = bytes.len().into();
        if let Some(directory) = destination {
            fs::write(directory.join(format!("{}.proof", c.name)), bytes).unwrap();
            fs::write(
                directory.join(format!("{}.json", c.name)),
                serde_json::to_vec(&PublicCase {
                    method,
                    anchor: c.anchor.clone(),
                    payment: p,
                })
                .unwrap(),
            )
            .unwrap();
        }
    }
    println!("WINDOW_FEE {result}");
    result["eligible"] == true
}

#[test]
fn endpoint_fee_relation_preserves_later_era_quote() {
    let c = case("smoke", YEAR + 1000, 0, 301, &[950_000], 2, 4);
    let (p, sums, w) = build_case(&c);
    assert!(sums.windows(2).all(|v| v[0] < v[1]));
    let rows = c.anchor.statements(&p).unwrap();
    assert_eq!(checked_rows(&rows), [0, 3]);
    let bp = BulletproofGens::new(2048, 1);
    let (bytes, _) = prove(&c.anchor, &p, &w.unwrap(), &bp, Method::Exact);
    verify(&c.anchor, &p, &bytes, &bp, Method::Exact).unwrap();
}

#[test]
#[ignore = "extended fee-window measurements and cross-host proof exchange"]
fn measure_interval_fee_proofs() {
    if let Some(source) = std::env::var_os("CT_WINDOW_VERIFY") {
        let path = Path::new(&source);
        let mut checked = 0;
        for entry in fs::read_dir(path).unwrap() {
            let file = entry.unwrap().path();
            if file.extension().and_then(|s| s.to_str()) != Some("proof") {
                continue;
            }
            let public: PublicCase =
                serde_json::from_slice(&fs::read(file.with_extension("json")).unwrap()).unwrap();
            let metrics = verify(
                &public.anchor,
                &public.payment,
                &fs::read(&file).unwrap(),
                gens(),
                public.method,
            )
            .unwrap();
            println!(
                "VERIFIED_WINDOW {} {}",
                file.file_stem().unwrap().to_string_lossy(),
                metrics.multipliers
            );
            checked += 1;
        }
        assert!(checked > 0);
        return;
    }
    let directory = std::env::var_os("CT_WINDOW_EXPORT");
    let dest = directory.as_deref().map(Path::new);
    if let Some(path) = dest {
        fs::create_dir_all(path).unwrap();
    }
    let _ = gens();
    for c in examples() {
        let eligible = exercise(&c, dest);
        if matches!(
            c.name.as_str(),
            "active-origin-price-change" | "holding-rate-turns-on"
        ) {
            assert!(!eligible);
        } else {
            assert!(eligible, "{}", c.name);
        }
    }
    if let Some(source) = std::env::var_os("CT_WINDOW_QUOTES") {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Archived {
            name: String,
            anchor: Anchor,
            expiry: u64,
            values: Vec<u64>,
            expected_fee: u64,
            recipient: u64,
            change: u64,
        }
        let archive: Vec<Archived> = serde_json::from_slice(&fs::read(source).unwrap()).unwrap();
        for (index, record) in archive.into_iter().enumerate() {
            assert_eq!(record.name, format!("observed-{index:03}"));
            let c = Case {
                name: record.name,
                span: record.expiry - record.anchor.height,
                anchor: record.anchor,
                values: record.values,
                outputs: if record.change == 0 { 1 } else { 2 },
                recorded: Some((record.recipient, record.change, record.expected_fee)),
            };
            assert!(exercise(&c, dest));
        }
    }
}

#[test]
fn selected_heights_cover_independent_integer_extrema() {
    let mut coverage = [false; 3];
    let firsts = [
        EPOCH + 329,
        2 * EPOCH - 6,
        YEAR - 6,
        YEAR + 331,
        YEAR + EPOCH + 330,
    ];
    for start in firsts {
        for delta in 0..96 {
            let height = start + delta;
            for origin in [0, height / EPOCH] {
                let oldest = (origin * EPOCH).max(1);
                if height - oldest < 30 {
                    continue;
                }
                let c = case(
                    "public-range",
                    height,
                    origin,
                    oldest,
                    &[950_000, 1_000_000],
                    2,
                    4,
                );
                let p = Payment {
                    body_digest: [0; 32],
                    expiry: height + 4,
                    fee: 0,
                    amounts: vec![[0; 32]; 2],
                    outputs: vec![[0; 32]; 2],
                };
                let rows = c.anchor.statements(&p).unwrap();
                let checked = checked_rows(&rows);
                coverage[checked.len() - 2] = true;
                for values in [
                    [0, 1],
                    [1, 0],
                    [COIN - 1, COIN + 1],
                    [u64::MAX, 1],
                    [1, u64::MAX],
                    [u64::MAX, u64::MAX],
                ] {
                    let totals: Vec<u128> = rows
                        .iter()
                        .map(|r| {
                            r.inputs
                                .iter()
                                .zip(values)
                                .map(|(s, v)| u128::from(exact(s, v)))
                                .sum()
                        })
                        .collect();
                    assert_eq!(
                        totals.iter().min(),
                        checked.iter().map(|&i| &totals[i]).min()
                    );
                    assert_eq!(
                        totals.iter().max(),
                        checked.iter().map(|&i| &totals[i]).max()
                    );
                }
            }
        }
    }
    assert_eq!(coverage, [true; 3]);
}

#[test]
fn dominant_exit_matches_integer_charge_across_value_and_cap_boundaries() {
    let c = case("public-capitals", YEAR + 500, 0, 301, &[1_000_000], 2, 1);
    let p = Payment {
        body_digest: [0; 32],
        expiry: c.anchor.height + 1,
        fee: 0,
        amounts: vec![[0; 32]],
        outputs: vec![[0; 32]; 2],
    };
    let mut s = c.anchor.statements(&p).unwrap().remove(0).inputs.remove(0);
    let mut hits = 0;
    for factor in [1000, 1001, 1500, 3000, 6000] {
        for output in [1000, 1001, 1475, 3000, 6000] {
            for age in [
                11,
                YEAR / 100,
                YEAR / 4,
                YEAR,
                SETTLEMENT_HORIZON_BLOCKS,
                u64::MAX,
            ] {
                s.input_factor = factor;
                s.output_factor = output;
                s.elapsed = age;
                if exit_covers_holding(&s) {
                    hits += 1;
                    let mut reduced = s.clone();
                    reduced.elapsed = 0;
                    for v in [0, 1, 201, 9999, COIN - 1, 50 * COIN, u64::MAX - 1, u64::MAX] {
                        assert_eq!(exact(&s, v), exact(&reduced, v));
                    }
                }
            }
        }
    }
    assert!(hits > 0);
    s.input_factor = 6000;
    s.output_factor = 1000;
    s.elapsed = 11;
    s.horizon = u64::MAX;
    assert!(!exit_covers_holding(&s));
}

#[test]
fn bucket_margin_chooses_between_bounded_and_exact_proofs() {
    let mut c = case("fee-margin", YEAR + 1000, 0, 301, &[950_000], 2, 4);
    let (p, _, w) = build_case(&c);
    let rows = c.anchor.statements(&p).unwrap();
    let w = w.unwrap();
    assert!(envelope::Bounds::new(&rows).unwrap().admits(&w[0]));
    let bp = BulletproofGens::new(2048, 1);
    let (bytes, _) = prove(&c.anchor, &p, &w, &bp, Method::Bounded);
    verify(&c.anchor, &p, &bytes, &bp, Method::Bounded).unwrap();

    // The exact final floor reaches the upper bucket edge; its ceiling is one
    // pico larger. All four actual fees agree and the full proof still works.
    let final_input = &rows.last().unwrap().inputs[0];
    let coefficient = u128::from(final_input.schedule.rates().0)
        * u128::from(final_input.input_factor - 1000)
        * u128::from(final_input.elapsed);
    let d = u128::from(K) * u128::from(final_input.year);
    c.values = vec![((1_u128 << 36) * d)
        .div_ceil(coefficient)
        .try_into()
        .unwrap()];
    let (p, sums, w) = build_case(&c);
    assert_eq!(sums[3], 1 << 36);
    let w = w.unwrap();
    assert!(!envelope::Bounds::new(&c.anchor.statements(&p).unwrap())
        .unwrap()
        .admits(&w[0]));
    let (bytes, _) = prove(&c.anchor, &p, &w, &bp, Method::Exact);
    verify(&c.anchor, &p, &bytes, &bp, Method::Exact).unwrap();
}
