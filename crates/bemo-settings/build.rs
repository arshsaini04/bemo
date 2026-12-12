// Embeds assets/bemo.ico as icon resource 1 (Explorer, Start menu, taskbar, tray).
fn main() {
    println!("cargo:rerun-if-changed=../../assets/bemo.ico");
    embed_resource::compile("icon.rc", embed_resource::NONE).manifest_optional().unwrap();
}
