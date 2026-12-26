fn main() {
    println!("cargo:rerun-if-changed=assets");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/bobina.ico");
    r.set_manifest_file("assets/bobina.manifest");
    r.set("ProductName", "Bobina");
    r.set("FileDescription", "Bobina");
    r.set("OriginalFilename", "bobina.exe");
    r.compile().expect("resources");
}
