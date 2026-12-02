// Embeds assets/icon.ico into keybpm.exe (Explorer / taskbar / Alt-Tab icon).
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").map_or(false, |o| o == "windows") {
        let _ = embed_resource::compile("icon.rc", embed_resource::NONE);
    }
    println!("cargo:rerun-if-changed=icon.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
}
