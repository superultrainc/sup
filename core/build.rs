use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use flate2::Compression;
use flate2::write::DeflateEncoder;

fn main() {
    println!("cargo:rerun-if-changed=testdata/demo.json");
    let raw = fs::read("testdata/demo.json").expect("read testdata/demo.json");
    let mut enc = DeflateEncoder::new(Vec::with_capacity(raw.len() / 4), Compression::best());
    enc.write_all(&raw).expect("deflate demo.json");
    let compressed = enc.finish().expect("finish deflate demo.json");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("demo.json.deflate"), compressed).expect("write demo.json.deflate");
}
