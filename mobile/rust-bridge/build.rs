use std::{env, fs, path::PathBuf};

fn main() {
    // A release profile contains the public committee and RPC endpoint.
    println!("cargo:rerun-if-env-changed=BOTHO_CT_MOBILE_PROFILE");
    let profile = match env::var_os("BOTHO_CT_MOBILE_PROFILE") {
        Some(file) => {
            let path = fs::canonicalize(file).expect("confidential mobile profile");
            println!("cargo:rerun-if-changed={}", path.display());
            fs::read_to_string(path).expect("read confidential mobile profile")
        }
        None => "null".into(),
    };
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("ct-profile.json"),
        profile,
    )
    .expect("write public wallet profile");
}
