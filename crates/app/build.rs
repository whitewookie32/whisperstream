//! On Windows, embed the program icon and version details; macOS takes them from the app bundle.
fn main() {
    println!("cargo:rerun-if-changed=../../assets/windows/app.rc");
    println!("cargo:rerun-if-changed=../../assets/icons/whisperstream.ico");
    println!("cargo:rerun-if-changed=../../assets/windows/whisperstream.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("../../assets/windows/app.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("embedding the Windows icon");
    }
}
