use std::{env, fs, path::Path};

fn main() {
    // The extraction prompt is stored XOR-encoded with a per-build key.
    println!("cargo:rerun-if-changed=src/prompt.txt");
    let out = env::var("OUT_DIR").unwrap();
    let prompt = fs::read("src/prompt.txt").expect("src/prompt.txt");
    let key: u64 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64 | 1;
    let mut x = key;
    let enc: Vec<u8> = prompt
        .iter()
        .map(|b| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            b ^ (x as u8)
        })
        .collect();
    fs::write(Path::new(&out).join("prompt.bin"), enc).unwrap();
    fs::write(Path::new(&out).join("prompt_key.rs"), format!("const PROMPT_KEY: u64 = {key};\n")).unwrap();

    if env::var_os("CARGO_FEATURE_NODE").is_some() {
        napi_build::setup();
    }
}
