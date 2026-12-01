use bth_ct_opening_reference::Context;

pub const GENESIS: [u8; 32] = [0x35; 32];

pub fn ctx(index: u32) -> Context<'static> {
    Context {
        network: 90,
        genesis: GENESIS,
        index,
        bridge_domains: &[],
    }
}
