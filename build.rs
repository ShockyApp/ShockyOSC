//! Gives the .exe its icon and details. Antivirus programs trust files without them less.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // The release build. The GNU tools fail when the folder has a space in its path.
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc") {
        let mut exe = winresource::WindowsResource::new();
        exe.set_icon("assets/icon.ico");
        exe.set("ProductName", "Shocky OSC");
        exe.set("FileDescription", "Shocky OSC"); // the name Task Manager shows
        exe.set("CompanyName", "ssamjh");
        exe.set("LegalCopyright", "ssamjh");
        exe.set("OriginalFilename", "shocky-osc.exe");
        exe.compile().expect("couldn't add the icon and details");
    }
}
