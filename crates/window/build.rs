fn main() {
    println!("cargo:rerun-if-changed=resources");
    println!("cargo:rerun-if-changed=../../resources");
    println!("cargo:rerun-if-changed=../../arte/fiu.ico");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        // The version number comes from Cargo.toml.
        let version = env!("CARGO_PKG_VERSION");
        let macros = [
            format!("VERSION={version}"),
            format!("VERSION_NUMBER={},0", version.replace('.', ",")),
        ];
        embed_resource::compile("resources/fiu.rc", embed_resource::ParamsMacros(&macros))
            .manifest_required()
            .expect("the icon and the manifest could not be included");
    }
}
