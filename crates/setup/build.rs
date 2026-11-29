//! Embeds the app this installer puts in place. `WHISPERSTREAM_PAYLOAD` names the built
//! `whisperstream` binary (`cargo xtask dist` sets it); without it the installer still builds, for
//! working on its window, and says it has nothing to install. On Windows it also embeds the icon
//! and a manifest that asks for no administrator rights (everything goes in the user's folders).
use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=WHISPERSTREAM_PAYLOAD");
    let payload = std::env::var_os("WHISPERSTREAM_PAYLOAD").map(PathBuf::from);
    match &payload {
        Some(p) => {
            println!("cargo:rerun-if-changed={}", p.display());
            std::fs::copy(p, out.join("payload.bin")).unwrap_or_else(|e| panic!("WHISPERSTREAM_PAYLOAD {}: {e}", p.display()));
        }
        None => std::fs::write(out.join("payload.bin"), b"").unwrap(),
    }
    let icns = PathBuf::from("../../assets/icons/whisperstream.icns");
    println!("cargo:rerun-if-changed={}", icns.display());
    std::fs::write(out.join("icon.icns"), std::fs::read(&icns).unwrap_or_default()).unwrap();

    println!("cargo:rerun-if-changed=../../assets/windows/setup.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("../../assets/windows/setup.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("embedding the Windows icon");
    }
}
