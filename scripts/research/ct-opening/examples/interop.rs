#[path = "../tests/support/mod.rs"]
mod support;

fn main() {
    let mut paths = std::env::args_os().skip(1);
    let destination = paths
        .next()
        .expect("usage: interop OUTPUT [OTHER_SENDER_OUTPUT ...]");
    support::check_fixed();
    for path in paths {
        support::check_fresh(&std::fs::read(path).unwrap());
    }
    std::fs::write(destination, support::emit()).unwrap();
    println!(
        "Three fixed records passed; recovered supplied records and created a fresh sender record."
    );
}
