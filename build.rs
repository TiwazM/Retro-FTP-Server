// Gives the Windows program its icon.
fn main() {
    println!("cargo:rerun-if-changed=packaging/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("packaging/icon.ico")
            .set("ProductName", "Retro FTP Server")
            .set("FileDescription", "Retro FTP Server")
            .compile()
            .expect("could not add the Windows icon");
    }
}
