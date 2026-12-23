//! Golden ML-KEM-768 and BIP39 PQ derivation vectors pinned ahead of the
//! `libcrux-ml-kem` migration (Issue #1825, Step 1; ADR 0013; Epic #1704).
//!
//! All expected constants in this file were recorded under the incumbent
//! RustCrypto `ml-kem 0.2.3` implementation in `bth-crypto-pq` and
//! cross-checked against `libcrux-ml-kem 0.0.11`. The migration PR swapping
//! `ml-kem` for `libcrux-ml-kem` must leave every vector in this file
//! unchanged so that:
//!
//! 1. `MlKem768KeyPair::from_seed` reproduces existing wallet keys (pk 1,184 B,
//!    sk 2,400 B) byte-for-byte;
//! 2. `MlKem768KeyPair::decapsulate` reproduces exact 32-byte shared secrets on
//!    both valid on-chain ciphertexts and malformed/wrong-recipient ciphertexts
//!    (FIPS 203 `J(z || c)` implicit rejection);
//! 3. `derive_pq_keys_from_seed`, `derive_scan_kem_seed`, and
//!    `derive_onetime_sig_keypair` preserve v2 address public keys and leave
//!    ML-DSA-65 derivation untouched.
#![deny(warnings, clippy::all)]

use bth_crypto_pq::{
    derive_onetime_sig_keypair, derive_pq_keys_from_seed, derive_scan_kem_seed, MlKem768Ciphertext,
    MlKem768KeyPair, MlKem768PublicKey, MlKem768SecretKey, BIP39_SEED_SIZE,
    ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SECRET_KEY_BYTES, ML_DSA_65_SIGNATURE_BYTES,
    ML_KEM_768_CIPHERTEXT_BYTES, ML_KEM_768_PUBLIC_KEY_BYTES, ML_KEM_768_SECRET_KEY_BYTES,
    ML_KEM_768_SHARED_SECRET_BYTES,
};
use sha2::{Digest, Sha256};

/// Pinned 1,088-byte ML-KEM-768 ciphertext encapsulated to
/// `MlKem768KeyPair::from_seed(&[0x42; 32])` (matches the frozen CT1 Opening
/// Format Revision 1 worked vector in `botho/tests/ct1_spec_vectors.rs`).
const PINNED_CT1_KEM_CT_HEX: &str = concat!(
    "05f4e5e11d999a69801e24e9caa912551fbb8178a8e085efec417f8ba48374c0",
    "f94371090931a95cc03fb4877ee3a4c39aeb1b08f877a88d9449581d587d65d1",
    "22cf7ec656189a3197878c3365c234aefd6c0930323257c4b2b527d68e0c4c40",
    "a4afd00ebfd2482dfc03e0eae82f7f74134e213b73e3bd4ea953c577358266a0",
    "c12d5e0e28534baed13d68ab56b818b9b10ff00278a35b3e6f8170892c5ff1f8",
    "3618c309f208b7da2c3b0df7f58a72c370eda85255b070426161771a644de86f",
    "056543d3c773df031776eb3786b4232dc669d73630f2efc01f83e657bdef186c",
    "75813a8ec6156caf239f7e1ede77cad722858174370754d8bfef0154ab96856e",
    "3e4eb8b7972b7017099da2f3f782ca6f096390cb729d5e42dd97b166d934f656",
    "6256d1fcdf4e9abd40f295e38a3e1e595ce3c7beba7b61b23f593a7ac0e351b7",
    "d1ab5a924488fde6e15fb23f803ab11298d0e8b8474bce0712a6e721461ca305",
    "c89deefbeb3052bf88688f7278c8c026249e7d5dccb7a89775b66dcda6e447eb",
    "f933522d0815cacd296e477d3d8aef79a86334688dd7f04567de0f3b4514cc32",
    "05ab243f00c623d403b408adacf9417b61946b29438774f03863a93f58802e5a",
    "17a0669971b64c1e4207e8da35426738f77414b931b19c3c33b5d4bcdb1dd164",
    "d12085aa1c241537211b82b5e23ad0eff043083e33606899fd06bacc5a19c5e1",
    "8f56050b9faa054336ea1e765a8287f861918f061f513fa3a39dcaf3c8ff71a4",
    "31c5e733caf953d6fab1bc4b04da5b1fbec62d5d043012ec458108524b69f9d7",
    "a3d5ee8e08c17165e32b2914b041b2e4bcd5a5ed108fc35aa81d9f3f0acfa6dc",
    "177b5c9a088820a2fac148581e4698bad93291793795f5fc6c458f9a70023675",
    "529769550749a81e27e6e48994b07e489e3cbc2acd37e38748bc95cb1414f233",
    "7cb9661a1026f8a01354f7079c8cbdc1403f5e7866839bd1f5be2ecf7abf772f",
    "9b0f7fa7c6bc3dce247790e0a9cdb13bc921faf90e37458ce0bafbfd1144a523",
    "b9ae51218af07d7d1c5f62b0b30038a377adb713fe75f1143773f7d8a57b7f7e",
    "3c78ab6a19c455ad9b385a194193768af02b18747c3079a289fb847cf7dbb2e6",
    "c30a5a97e9e9314e04e486d0c40a4bc129b9127a399503f841e8a84a0fe841de",
    "9fbc5d356d4f6a66127a81236636f6ceebd32955882858e32a56d5add1605a42",
    "99c25d987b7845abcd353c2876427e1c41a88f76efa5ebb0ec7b84947f266bf8",
    "e3eab6609f423806345e92a286ef7fdf7e76eb2fa4620ed308aa6b1301279286",
    "c1d3d39344673adcdd98ce873a1b96530a1fc877fc28ae876f6b80bfd1686627",
    "aea467c129ead80d2018edc6afd4c59d5a8c55fb3e886e69296a32e0f937b5a3",
    "c73390a5eec5e3830efeb986a2201c75e1145eef80898bc753c9567137f9ecd7",
    "9bcfed626cfcdd9770086a9b657217ede2580d1cb138d69cedc234a48da22d91",
    "81165995cd0c3a38927f4e85626bc7847c557158ab5cc1c515fcb6376b39bd6f",
);

const PINNED_CT1_SHARED_SECRET_HEX: &str =
    "7f391659e21b152cf18ced057bd264aa4091c02cf592e9a41a54ab32515218ca";

/// Pinned 1,088-byte ML-KEM-768 ciphertext encapsulated deterministically with
/// `m = [0xa5; 32]` to `MlKem768KeyPair::from_seed(&(0x00..=0x1f))`.
const PINNED_ASCENDING_SEED_KEM_CT_HEX: &str = concat!(
    "7d81181e230313c1f65e6de4b4c86cc9afef8f44ea23f95265c442c8ad44623d",
    "b1d91033bbd9949444d029593536ce534ed7827fad0207253216bbfffdbcca12",
    "c99b248a1157550f7f2ffb8a038ad6e429d14dfb6c536cbfe4ca9d5e58cdf38b",
    "e5206fb7ff66c45cc6bb1e5cb485b87d4b021378f2ffe8b4773c8105199cda43",
    "3f7edc5d4d6fb96478a1775def46c59385fd1c1d86c0941f49c84608faae5310",
    "2f90b2ed165753f041514094d85e51dc52e85d5abc396f86bc75b1ee13ecd446",
    "356ff2d0a0ebfb39e080738da89b1bde9ae47abeb171c322d9a7d2f82c02cb7b",
    "a9cc040c64cad663068a3cbc1275e71f73680ed735a0f3f3a12f665275108e55",
    "4ff2e99f2ee0e30f0285f8cd8eec42ad3beba22a26569ef933039c49a5cb66ae",
    "4415ba80e9b2c732eef6cde3c945cab62ddd54280b3c03c7621216410800d03a",
    "afe6059bf17479303b11acaa53089f6e44b306776ebbed7567bc0d3d0791075e",
    "5ab2ddfd44c0979c198913b4d21120ceffbf137b552a3cc07f0ca6a5095d55a6",
    "941a68311ad798538e652bdccf8f1cc57aef8ae70c8cd16a44ab63c49e9fe285",
    "fcdee4eace7f1c090f5621b693879dd2c0b97f1967082844f94bbab549c0c532",
    "fdfb5bff805904e9ad0f1d8265e659fed47be8479ae8591c4124e8f9a8fafec9",
    "b3e8e1558b87699f0e4948dd9f8c053d6497df5534b09e49c9a2e892cbd43fd2",
    "755a25be552835825993d40c3878660f6620b692cf5330c17fcd6cb1643ed8dd",
    "bfeec274752c924d04809f9567ff790c36287a71a7d81d1af8fcca4a62412519",
    "6f84dee5d4c9fe65eb5fede8602746ac63ff9f3d54f6df91f3afe7b79ec23af8",
    "faa1af0aa6a3e7efe2620b2dd3237eaa6181d2c8c81fe39115c29fd8242a6536",
    "8f90705aff362dd588509772f895f602efac948c84fa38234d5b53516e24579c",
    "8a45381e7d00d39b85adaae973bff7d87df3548a204c0134b18aa45aaa9f1bd5",
    "66208d89cda31ab304b51cc5523c159119ddf3eaac31cccbd497b34b7b8a10eb",
    "0a1e390f2aa9e2b3ce5df2483db5925f3d63015784b5073ce070ebbd8875c59e",
    "ab9ddee53875859a64f5f8191e3a3775a0ff90b76b57c587ad128ffd0efeae99",
    "21f9e1b324b402f04a15b9c4b722376516904870b2b46cb148f7d2459e6733c6",
    "05871a737617a7518a0d354585e58a94dab3bd7634ee8948002d2de296fd11f0",
    "4f01aef94ccba8f52612ab3534c76f68c4c10bf8fb201b90284264c30b22adc8",
    "54582590007b2540f71838ee0878b4aabf2d5c10262d8b32776522cd14074b5a",
    "5b676c7a95f6ad018e812d68b3f12dac8b82b4517c07cbce641265f608964b83",
    "513304594deb9f64108a93b22d94c38df6818f21d56cbcd6263d2159c16b4390",
    "ce1319bbec40fbb26b15d40d17e8271e7373f9d979b5f2b663524b78fb59bfa7",
    "c69084ce79cdd9ed3520c8635a9fcb7f5cce2883dfe9230525700e73cbb90cd5",
    "8f6625c02359e3c18b9997248f45d7d2309132d2f42da860d2bb1f0693b222d9",
);

const PINNED_ASCENDING_SEED_SHARED_SECRET_HEX: &str =
    "0482f14f7133e2c686d3f75b7133beb91ee27e1527b8214bc3b00f0c8c6e0c80";

/// Standard 64-byte BIP39 seed for mnemonic
/// `"abandon abandon abandon abandon abandon abandon abandon abandon abandon
/// abandon abandon about"` with passphrase `"TREZOR"`.
const PRIMARY_BIP39_SEED_HEX: &str = concat!(
    "c55257c360c07c72029aebc1b53c05ed0362ada38ead3e3e9efa3708e5349553",
    "1f09a6987599d18264c1e1c92f2cf141630c7a3c4ab7c81b2f001698e7463b04",
);

/// Full 1,184-byte ML-KEM-768 public key derived by `derive_pq_keys_from_seed`
/// for [`PRIMARY_BIP39_SEED_HEX`]. This exact byte string is embedded in v2
/// quantum-safe addresses derived from that seed.
const PRIMARY_BIP39_KEM_PK_HEX: &str = concat!(
    "5ab31f9858b4a8390449d80b51847dca091919f57f2e5741840c333320280d17",
    "8563513ad267992d8812b249a860db1c4dea135e92ae3302ad782635fc824d13",
    "9cc343b33733917a769114c5c739de9cca742abf7ea1a6adb63f6ad608e2548c",
    "286398eef25f2a27676c5068b343a55cf6cb1195a0db15a94fb67d0f5077b4b7",
    "a4da26c2ba244461d228afd7383b035818903460cbcb8308542d256a93e39b45",
    "cacf1513a7b8bcb77903a7f65530b61a403223ad58679ed429983af822c061ba",
    "e6859a52acc44d26c706007e511b8b8f86b5432a63c66c7a0163ab115489a428",
    "a4561062ea31ae53b1cadc529c1234af7a83c41bc3aa5f48ba3090c607104fd7",
    "379e714117632b7ab6b582e683025bf35c17fb4308ba13209916a2883585f7b1",
    "6bfc755e9a53ada8c5ae8216a4034bbb3143b5fc8cbb254e76d14aeec480de11",
    "9f1feab787aab2bf492630d0178f5307557365937a24954b579136499d417923",
    "bcaa2e06b774c57efe447101dc1b510191cfbaa59722b853378fe54c00a0d17a",
    "b18966378b931ff5218d4ac1dc903f03d8132a755d0edc24299c5eabb6457868",
    "a43e9932f0bb40a3ca0bc1d850a2c657491b44b5469348e68dfda4824b93b951",
    "38660d325f92e5bb8a510d9f6b989c80a42e92c1dc8c6355890e222692415597",
    "e8b9bcc0eb9044f7ce18476652567d2a0787ed8b37d53384ef5b2501bc10c701",
    "12a688b4ad1807e9773f3b98b216f0b145671ac997a897f0affc36bcfc23aae0",
    "11a5351555c58b844ea51f634b3dc28a3f0a032dbdb9bc8055c1f2d788413357",
    "af197f15483f4deb32a30c5d2fc97636514cb3aa120264745c005d68817674ba",
    "94652156879c908a31ce03ac7693fa8d9ff31e29b4ad1c3abdc064bc1c583b26",
    "f02ff978283aacaa82833abf1b158fb64e3fec1a07a80b9ba45042f6aa15292d",
    "daabb8df8312585c83cad09b54db89879b725bd3680913875905309c2772d325",
    "ca326c62c4aa2ce7d312bba120e3f45647f79ef5014e9b38aba1142a3213840b",
    "1a1de9bcad6e924aa67373c7e05289706257b310ef530152010e27272439b03f",
    "46571817226ef8b9c236bc388662c0f4f31ca430856bc86cf7b8cf4c08a8e4fc",
    "2248e8a02e512793d152534196ab6ac5fe3947f874ae0ff7a84ec765fbe94212",
    "7126d7c13f1c114096f9b491a014641cac24a84d51f121dd3560c293b8fa5c7c",
    "6e7715bf05261b94b62a9b14602b7a53faafb7f62dacd895ec1a3a9ff6457cd1",
    "4b524bae7fab2c8bc3b82e34a615506b94057ced46690570cea7523ce869c3d1",
    "312db6626454b406a0eab72079324f96c397e661aeb7c79471056579177f6293",
    "45c87cb6142188789de80c0d2b402320e9ac9544b504204b91890653fcb54c01",
    "2d5c330af5f4b1e9811c74b0ad22fa4d26a032c114865b337d6de17a05401fd2",
    "4c7b61a57fc34328e0d8299acb27dbc86197b20eebf4ac369162d8f38c2f1932",
    "177162668144daa7530c37948b7aa72a692f10f1538a776c9cb1c11d1a1fbdb4",
    "34c9ca76e3a815d7d1355bd75691d1b9adc71e7a561d1f511e26e95395ac3b94",
    "893eb47bbcacb7aae9d82e165672d8b41b1525556834b3e7cb0ff4d0ca8b732a",
    "a0070cbf8847c0a8cb687a798a74dfb7d300736b08c9bb9ef0490d15ed8bc399",
);

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[test]
fn mlkem768_from_seed_golden_digests() {
    let domain_seed_7: [u8; 32] = Sha256::digest(b"botho-mlkem768-golden-seed-7").into();

    let cases: [(&str, [u8; 32], &str, &str, &str); 8] = [
        (
            "all-zero",
            [0x00; 32],
            "0000000000000000000000000000000000000000000000000000000000000000",
            "972dc1d8ae203086fcee792e17892c9bf27c608b97ec40e8b3570bad6f7839a5",
            "8644752f3978a82588aac5872a75aadb453225a5e122a0bd97b1181df83b4be1",
        ),
        (
            "all-0x01",
            [0x01; 32],
            "0101010101010101010101010101010101010101010101010101010101010101",
            "a5c21d293fa5d5ccafe693bce65b5ef67abe0f19e688153738a9b4c03f1fefa6",
            "0d7ece096d65077474a5dcb34868aa5992c630da44f3e8a1b4987515737659b1",
        ),
        (
            "all-0x42",
            [0x42; 32],
            "4242424242424242424242424242424242424242424242424242424242424242",
            "c26fd76b17dd6308177ad6836daebe1abcff186ac4b8fe8c1443432bf4ad9b34",
            "e44bf0c56dfed73c9af16ed160172637e3efb07d88b4f31d51ed4a12c4c19630",
        ),
        (
            "all-0xff",
            [0xff; 32],
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "6d6cca761f067ccb709ed77293e3d90146b417e0b96fde1fa09bc5b1976ec949",
            "e08ce36b4d2cf74befd17e53074e11a068fe1104e59fd4f3f75af3bd36ad35e9",
        ),
        (
            "ascending-0..32",
            core::array::from_fn(|i| i as u8),
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            "a2097403eba38aafb341553b524c3f64484f46dcd88fc62615bb3f6719ded11d",
            "a82a9f4db8968867916fb7f66a0c5acffe21ccd1fe98b9fda2b5c47dd6cd56ad",
        ),
        (
            "descending-255..=224",
            core::array::from_fn(|i| 0xff - i as u8),
            "fffefdfcfbfaf9f8f7f6f5f4f3f2f1f0efeeedecebeae9e8e7e6e5e4e3e2e1e0",
            "11d7b57132a46340e2258ffce69e89a751ea4c52d64a2b86a0d1e636c342e5e3",
            "69bff2d01ca97661f15b6a79e34846f817c8f567e8ba56a95a21d4d9ed0655d4",
        ),
        (
            "sha256-domain-seed-7",
            domain_seed_7,
            "ee18334541824a52ec7e462c155aae2c1d4dc8d71912ba67b326d1f492561197",
            "02dc498a29e6cfa8150bdaf86595259eafcb06b857813fa906d8a673072e0556",
            "ecb254bb8dffb5e6d065160046908be94189fa43d881bf933e7d68fde9483ca5",
        ),
        (
            "alternating-0x55-0xaa",
            core::array::from_fn(|i| if i % 2 == 0 { 0x55 } else { 0xaa }),
            "55aa55aa55aa55aa55aa55aa55aa55aa55aa55aa55aa55aa55aa55aa55aa55aa",
            "507e9446d3a6c00b1bfd78231c0b1d9251ed7537a027de63d4c6cc0dad5ba620",
            "32fc736bb503abf16d57f2743a06c1e7f097d3b69d01d2e2529f137cabb68b5f",
        ),
    ];

    for (label, seed, expected_seed_hex, expected_pk_sha256, expected_sk_sha256) in cases {
        assert_eq!(hex::encode(seed), expected_seed_hex, "{label} seed hex");

        let kp = MlKem768KeyPair::from_seed(&seed);
        let pk_bytes = kp.public_key().as_bytes();
        let sk_bytes = kp.secret_key().as_bytes();

        assert_eq!(pk_bytes.len(), ML_KEM_768_PUBLIC_KEY_BYTES);
        assert_eq!(sk_bytes.len(), ML_KEM_768_SECRET_KEY_BYTES);
        assert_eq!(
            sha256_hex(pk_bytes),
            expected_pk_sha256,
            "{label} public key SHA-256"
        );
        assert_eq!(
            sha256_hex(sk_bytes),
            expected_sk_sha256,
            "{label} secret key SHA-256"
        );

        // FIPS 203 §7.3 decapsulation key encoding: dk = dk_PKE (1152 B) || ek (1184 B)
        // || H(ek) (32 B) || z (32 B).
        assert_eq!(
            &sk_bytes[1152..2336],
            &pk_bytes[..],
            "{label} FIPS 203 dk embedded ek slice"
        );

        // Canonical keys produced by from_seed must round-trip through from_bytes
        // (including after FIPS 203 §7.2/§7.3 validation is added).
        let pk_restored =
            MlKem768PublicKey::from_bytes(pk_bytes).expect("canonical public key must parse");
        assert_eq!(pk_restored.as_bytes(), pk_bytes);

        let sk_restored =
            MlKem768SecretKey::from_bytes(sk_bytes).expect("canonical secret key must parse");
        assert_eq!(sk_restored.as_bytes(), sk_bytes);
    }
}

#[test]
fn mlkem768_decapsulate_valid_ciphertexts_golden_vectors() {
    // Vector 1: CT1 Revision 1 worked vector ciphertext under seed [0x42; 32].
    let kp_42 = MlKem768KeyPair::from_seed(&[0x42; 32]);
    let ct_42_bytes = hex::decode(PINNED_CT1_KEM_CT_HEX).expect("valid hex");
    assert_eq!(ct_42_bytes.len(), ML_KEM_768_CIPHERTEXT_BYTES);

    let ct_42 = MlKem768Ciphertext::from_bytes(&ct_42_bytes).expect("valid ciphertext length");
    let ss_42 = kp_42
        .decapsulate(&ct_42)
        .expect("decapsulation must succeed");
    assert_eq!(ss_42.as_bytes().len(), ML_KEM_768_SHARED_SECRET_BYTES);
    assert_eq!(hex::encode(ss_42.as_bytes()), PINNED_CT1_SHARED_SECRET_HEX);

    // Vector 2: Deterministic encapsulation (m = [0xa5; 32]) under ascending seed
    // 0x00..=0x1f.
    let seed_asc: [u8; 32] = core::array::from_fn(|i| i as u8);
    let kp_asc = MlKem768KeyPair::from_seed(&seed_asc);
    let ct_asc_bytes = hex::decode(PINNED_ASCENDING_SEED_KEM_CT_HEX).expect("valid hex");
    assert_eq!(ct_asc_bytes.len(), ML_KEM_768_CIPHERTEXT_BYTES);

    let ct_asc = MlKem768Ciphertext::from_bytes(&ct_asc_bytes).expect("valid ciphertext length");
    let ss_asc = kp_asc
        .decapsulate(&ct_asc)
        .expect("decapsulation must succeed");
    assert_eq!(
        hex::encode(ss_asc.as_bytes()),
        PINNED_ASCENDING_SEED_SHARED_SECRET_HEX
    );
}

#[test]
fn mlkem768_decapsulate_implicit_rejection_golden_vectors() {
    let kp_42 = MlKem768KeyPair::from_seed(&[0x42; 32]);
    let base_ct: [u8; ML_KEM_768_CIPHERTEXT_BYTES] = hex::decode(PINNED_CT1_KEM_CT_HEX)
        .expect("valid hex")
        .try_into()
        .expect("1088-byte ciphertext");

    let mut ct_flip_first_bit = base_ct;
    ct_flip_first_bit[0] ^= 0x01;

    let mut ct_flip_last_bit = base_ct;
    ct_flip_last_bit[ML_KEM_768_CIPHERTEXT_BYTES - 1] ^= 0x80;

    let mut ct_invert_mid_byte = base_ct;
    ct_invert_mid_byte[ML_KEM_768_CIPHERTEXT_BYTES / 2] ^= 0xff;

    let ct_all_zeros = [0x00u8; ML_KEM_768_CIPHERTEXT_BYTES];
    let ct_all_ones = [0xffu8; ML_KEM_768_CIPHERTEXT_BYTES];

    // FIPS 203 ML-KEM.Decaps_internal returns deterministic J(z || c) on
    // re-encryption mismatch rather than failing.
    let rejection_cases: [(&str, &[u8; ML_KEM_768_CIPHERTEXT_BYTES], &str); 5] = [
        (
            "flip-byte0-bit0",
            &ct_flip_first_bit,
            "852b5c2b80fafc3b9c3da0f6da8ff7178cdce7b75b5eea5e8406a9116752d818",
        ),
        (
            "flip-byte1087-bit7",
            &ct_flip_last_bit,
            "1306b8792cddee46c749583d445e54d75ea1370bfc7d60ead6e107469ba80713",
        ),
        (
            "invert-byte544",
            &ct_invert_mid_byte,
            "a865853168a96e7c9b310f9a39f128a0c3a1fdbf965e7007bd20c1cce8720f2e",
        ),
        (
            "all-zero-ciphertext",
            &ct_all_zeros,
            "b0a7f67b76510c615b6634a756f92b5b44c5011d1f46f20e031f68e645fb7eaf",
        ),
        (
            "all-0xff-ciphertext",
            &ct_all_ones,
            "c41a0532add779e48a43e32b17afadc394e9b130c5e8bd55cdc7e83daeb4d201",
        ),
    ];

    for (label, bad_ct_bytes, expected_rejection_hex) in rejection_cases {
        let bad_ct = MlKem768Ciphertext::from_bytes(bad_ct_bytes).expect("1088-byte ciphertext");
        let rejected_ss = kp_42
            .decapsulate(&bad_ct)
            .expect("FIPS 203 implicit rejection returns Ok(J(z || c))");
        let got_hex = hex::encode(rejected_ss.as_bytes());
        assert_ne!(got_hex, PINNED_CT1_SHARED_SECRET_HEX);
        assert_eq!(
            got_hex, expected_rejection_hex,
            "{label} implicit rejection"
        );
    }

    // Wallet scanning hot path: decapsulating an output addressed to another
    // recipient (seed [0x42; 32] ciphertext scanned with seed [0x00; 32] secret
    // key) exercises implicit rejection under a distinct keypair's `z`.
    let kp_other = MlKem768KeyPair::from_seed(&[0x00; 32]);
    let valid_ct_for_42 = MlKem768Ciphertext::from_bytes(&base_ct).expect("1088-byte ciphertext");
    let wrong_recipient_ss = kp_other
        .decapsulate(&valid_ct_for_42)
        .expect("wrong-recipient decapsulation returns implicit-rejection secret");
    assert_eq!(
        hex::encode(wrong_recipient_ss.as_bytes()),
        "37280b2384426907ddb66949058c3b534fc59d793bc42817f060520f7ed08a8b"
    );
}

struct Bip39GoldenCase {
    label: &'static str,
    seed: [u8; BIP39_SEED_SIZE],
    expected_scan_kem_seed_hex: &'static str,
    expected_kem_pk_sha256: &'static str,
    expected_kem_sk_sha256: &'static str,
    expected_sig_pk_sha256: &'static str,
    expected_sig_sk_sha256: &'static str,
    expected_sig_sha256: &'static str,
}

#[test]
fn derive_pq_keys_from_seed_and_mldsa_preservation_golden_vectors() {
    let primary_seed: [u8; BIP39_SEED_SIZE] = hex::decode(PRIMARY_BIP39_SEED_HEX)
        .expect("valid BIP39 seed hex")
        .try_into()
        .expect("64-byte BIP39 seed");

    let cases = [
        Bip39GoldenCase {
            label: "bip39-abandon-trezor",
            seed: primary_seed,
            expected_scan_kem_seed_hex:
                "8d70bbdba8d9dda5a6b5f51eb8227937f3957c3d4a3aa62ba242556f6afef38f",
            expected_kem_pk_sha256:
                "ae357ff5fdeffa9bacd2698aff008bd62c3e43d2813d95c832ee7cd3fc505a58",
            expected_kem_sk_sha256:
                "7f34ea7e5273888a0ab6a3bd9a7293d63971babe6502d5c093221f0fadfa3856",
            expected_sig_pk_sha256:
                "2e37653ab162540147b8d1ed5cd14141223bcdf8e520e9955405514a89ef08e7",
            expected_sig_sk_sha256:
                "afc03ba056130c6f1dbb5e21b36ab2da1deeb00092ee4a64fe52be86ec9b1496",
            expected_sig_sha256: "5873cb1dcc2aec443248e7ec7c786eb001d8bdfb1f5ae8e3272a1b31e0346737",
        },
        Bip39GoldenCase {
            label: "bip39-all-0x42",
            seed: [0x42u8; BIP39_SEED_SIZE],
            expected_scan_kem_seed_hex:
                "bb5cc280299de365c557b249078e85f61abe92b7b1cbdafa0cee3c0bf54564e8",
            expected_kem_pk_sha256:
                "3847648a262cea1dde83ae46251e531a6ffff31787f78bcd7e51493355fd5cdd",
            expected_kem_sk_sha256:
                "3c5e1332b69f4794bcc2ad04ca0b42423df16f873b492abd113954106b946a89",
            expected_sig_pk_sha256:
                "694daec0d8f33c6d483fb4c0712f818428f3a329e8fc18b90d82a93fe64c382b",
            expected_sig_sk_sha256:
                "fcf2b44e95cbe0a96fde564640cee3d7b3f7a6e6bd9a0dff278e1febb48ed6c3",
            expected_sig_sha256: "169d0b8bdea919c8db9e6f7d042f4aaf365eeeb00f090dd764571925c47056b3",
        },
        Bip39GoldenCase {
            label: "bip39-ascending-0..64",
            seed: core::array::from_fn(|i| i as u8),
            expected_scan_kem_seed_hex:
                "0ad8efc5a76341a816c6243f0e18950d71c351378ad40264a5936d85712ddd09",
            expected_kem_pk_sha256:
                "c96b6f5425093cf1025d775d706d7ef72bdc7a601ad2e95e9b74f68fe9da2242",
            expected_kem_sk_sha256:
                "ed7592e2b023657e37b4dad866a86a7a1dc107f01848e7c078eabfe67b0dea22",
            expected_sig_pk_sha256:
                "f36d188b278388e7d9b2baf9f8210e2fbebbfc00eb9ce665b5441aa21713fe83",
            expected_sig_sk_sha256:
                "35140b586132bb25266de22732c8a5bbca28b3242cd8a7a9074326b8c51584c8",
            expected_sig_sha256: "7ab5ac065970a0f3addcba58d8f134bd5ce8db50ad4a32fe3fafd810ce4e58a6",
        },
    ];

    for (idx, case) in cases.iter().enumerate() {
        let keys = derive_pq_keys_from_seed(&case.seed);
        let scan_seed = derive_scan_kem_seed(&case.seed);

        assert_eq!(
            hex::encode(*scan_seed),
            case.expected_scan_kem_seed_hex,
            "{} delegated scan KEM seed",
            case.label
        );

        let scan_kp = MlKem768KeyPair::from_seed(&scan_seed);
        assert_eq!(scan_kp.public_key().as_bytes(), keys.kem_public_key_bytes());
        assert_eq!(
            scan_kp.secret_key().as_bytes(),
            keys.kem_keypair.secret_key().as_bytes()
        );

        assert_eq!(
            keys.kem_public_key_bytes().len(),
            ML_KEM_768_PUBLIC_KEY_BYTES
        );
        assert_eq!(
            keys.sig_public_key_bytes().len(),
            ML_DSA_65_PUBLIC_KEY_BYTES
        );
        assert_eq!(
            keys.sig_keypair.secret_key().as_bytes().len(),
            ML_DSA_65_SECRET_KEY_BYTES
        );

        if idx == 0 {
            assert_eq!(
                hex::encode(keys.kem_public_key_bytes()),
                PRIMARY_BIP39_KEM_PK_HEX,
                "primary BIP39 full 1,184-byte KEM public key"
            );
        }

        assert_eq!(
            sha256_hex(keys.kem_public_key_bytes()),
            case.expected_kem_pk_sha256,
            "{} KEM pk SHA-256",
            case.label
        );
        assert_eq!(
            sha256_hex(keys.kem_keypair.secret_key().as_bytes()),
            case.expected_kem_sk_sha256,
            "{} KEM sk SHA-256",
            case.label
        );
        assert_eq!(
            sha256_hex(keys.sig_public_key_bytes()),
            case.expected_sig_pk_sha256,
            "{} ML-DSA-65 pk SHA-256",
            case.label
        );
        assert_eq!(
            sha256_hex(keys.sig_keypair.secret_key().as_bytes()),
            case.expected_sig_sk_sha256,
            "{} ML-DSA-65 sk SHA-256",
            case.label
        );

        let msg = b"botho-golden-mldsa65-check";
        let sig = keys.sig_keypair.sign(msg);
        assert_eq!(sig.as_bytes().len(), ML_DSA_65_SIGNATURE_BYTES);
        assert!(keys.sig_keypair.public_key().verify(msg, &sig).is_ok());
        assert_eq!(
            sha256_hex(sig.as_bytes()),
            case.expected_sig_sha256,
            "{} ML-DSA-65 deterministic signature SHA-256",
            case.label
        );
    }

    // End-to-end check: decapsulated shared secret from PINNED_CT1_KEM_CT_HEX
    // feeds derive_onetime_sig_keypair cleanly and deterministically.
    let shared_secret: [u8; ML_KEM_768_SHARED_SECRET_BYTES] =
        hex::decode(PINNED_CT1_SHARED_SECRET_HEX)
            .expect("valid hex")
            .try_into()
            .expect("32-byte shared secret");

    for (output_index, expected_pk_sha256, expected_sk_sha256) in [
        (
            0u32,
            "be5e56bd99fff5ec1481c87f3fd9df0ff11962ec99bca97a03d2e5ef005d9ebb",
            "d198cde798c55372a0ac1f7d0f9fa2275d919b9592a72d57579720fdf70eb1a9",
        ),
        (
            1u32,
            "ee09cdfa812e55130b4b285767bf69e4ce862a86aed19fa8f00b877d12986e59",
            "65f7f26c2e2d4b0603674c6b478851abaa5038d65cf0a62eab12e9a87905438d",
        ),
    ] {
        let onetime = derive_onetime_sig_keypair(&shared_secret, output_index);
        assert_eq!(
            sha256_hex(onetime.public_key().as_bytes()),
            expected_pk_sha256,
            "onetime[{output_index}] pk SHA-256"
        );
        assert_eq!(
            sha256_hex(onetime.secret_key().as_bytes()),
            expected_sk_sha256,
            "onetime[{output_index}] sk SHA-256"
        );
        let sig = onetime.sign(b"botho-onetime-golden-spend");
        assert!(onetime
            .public_key()
            .verify(b"botho-onetime-golden-spend", &sig)
            .is_ok());
    }
}
