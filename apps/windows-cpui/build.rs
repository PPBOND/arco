use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=ARCO_SSH_PAYLOAD");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("ssh_payload.rs");
    let source = match env::var_os("ARCO_SSH_PAYLOAD") {
        None => "None".to_owned(),
        Some(file) => {
            let file = fs::canonicalize(file).expect("Linux helper archive");
            let digest = file.with_extension("sha256");
            for p in [&file, &digest] {
                println!("cargo:rerun-if-changed={}", p.display());
            }
            let hash = fs::read_to_string(digest).expect("Linux helper digest");
            let hash = hash.trim();
            assert!(hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()));
            format!("Some((include_bytes!({file:?}) as &[u8], {hash:?}))")
        }
    };
    fs::write(output, source).unwrap();
}
