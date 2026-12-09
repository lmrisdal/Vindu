// Embeds the icon and version info into vindu.exe.
fn main() {
    println!("cargo:rerun-if-changed=assets/vindu.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/vindu.ico")
        .set("ProductName", "Vindu")
        .set("FileDescription", "Vindu");
    res.compile().expect("could not embed Windows resources");
}
