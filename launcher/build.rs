// The exe's icon and version info (SixM: the split 6), for Windows builds only.
fn main() {
    println!("cargo:rerun-if-changed=assets/sixm.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/sixm.ico") // SixM: icon and name
            .set("ProductName", "SixM Launcher")
            .set("FileDescription", "SixM Launcher")
            .set("LegalCopyright", "GPL-3.0-or-later");
        if let Err(e) = res.compile() {
            println!("cargo:warning=exe built without its icon: {e}");
        }
    }
}
