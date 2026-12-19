fn main() {
    println!("cargo:rerun-if-changed=assets/lumen.ico");
    println!("cargo:rerun-if-changed=assets/lumen.rc");
    #[cfg(windows)]
    embed_resource::compile("assets/lumen.rc", embed_resource::NONE)
        .manifest_required()
        .expect("failed to compile Windows resources");
}
