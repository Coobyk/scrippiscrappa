fn main() {
    println!("cargo:rerun-if-changed=installer.rc");
    println!("cargo:rerun-if-changed=installer.manifest");
    println!("cargo:rerun-if-changed=../scrippiscrappa.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|target| target == "windows") {
        embed_resource::compile("installer.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}
