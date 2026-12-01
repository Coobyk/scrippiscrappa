//! Packs a stub executable + payload directory + JSON manifest into a single self-extracting `.exe`.

use scrippiscrappa_installer::bundle::{pack_bundle, read_attached_bundle, BundleManifest};
use std::fs;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut stub = None;
    let mut source = None;
    let mut out = None;
    let mut manifest_path = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--stub" => {
                i += 1;
                stub = args.get(i).map(PathBuf::from);
            }
            "--source" => {
                i += 1;
                source = args.get(i).map(PathBuf::from);
            }
            "--out" => {
                i += 1;
                out = args.get(i).map(PathBuf::from);
            }
            "--manifest" => {
                i += 1;
                manifest_path = args.get(i).map(PathBuf::from);
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    let (Some(stub), Some(source), Some(out), Some(manifest_path)) =
        (stub, source, out, manifest_path)
    else {
        eprintln!("usage: scrippiscrappa-packer --stub <exe> --source <dir> --out <exe> --manifest <json>");
        std::process::exit(2);
    };

    let raw = fs::read_to_string(&manifest_path).expect("read manifest json");
    let manifest: BundleManifest = serde_json::from_str(&raw).expect("parse manifest json");
    let packed = pack_bundle(&stub, &source, &out, manifest).expect("pack bundle");
    let verified = read_attached_bundle(&out)
        .expect("verify bundle")
        .expect("bundle trailer missing");
    assert_eq!(verified.payload_len, packed.payload_len);
    println!(
        "packed {} ({} files, {:.1} MiB)",
        out.display(),
        verified.manifest.total_files,
        fs::metadata(&out).map(|m| m.len()).unwrap_or(0) as f64 / (1024.0 * 1024.0)
    );
}
