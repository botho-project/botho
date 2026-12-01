#[path = "../tests/support/portable_wallet.rs"]
mod wallet;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let out = args
        .next()
        .expect("usage: wallet_interop OUTPUT [RECEIVED_RECORD ...]");
    for file in args {
        wallet::receive(&std::fs::read(file).unwrap());
    }
    let sent = wallet::emit();
    wallet::receive(&sent);
    std::fs::write(out, sent).unwrap();
}
