// Public BIP39 test profile for ordinary wallet interoperability.
pub fn phrase() -> String {
    [vec!["abandon"; 23], vec!["art"]].concat().join(" ")
}
pub const AMOUNT: u64 = (1 << 53) + 7;
pub const INDEX: u32 = 15;
pub const SUBADDRESS: u64 = 7;

pub fn memo() -> [u8; 66] {
    let mut bytes = [0; 66];
    bytes[..2].copy_from_slice(&[2, 0]);
    for (i, b) in bytes[2..].iter_mut().enumerate() {
        *b = (i * 197 + 43) as u8;
    }
    bytes
}
