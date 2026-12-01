// wasm-bindgen starts an exported main at initialization. A custom test
// entry point lets the browser invoke the wallet methods one case at a time.
#[cfg(target_arch = "wasm32")]
#[allow(dead_code, unused_imports)]
#[path = "../src/lib.rs"]
mod reference;

fn main() {}
