//! `cargo xtask icons`: draws the app icon (a dark tile with five waveform bars) and writes
//! `assets/icons/whisperstream.{png,ico,icns}`.
//!
//! `cargo xtask dist mac|windows`: release builds of the app, then the installer with the app
//! embedded, into `dist/`. macOS: a universal (Apple silicon + Intel) `Whisperstream Setup.app` in a
//! DMG and a zip, plus the bare `whisperstream` binary for the command line. Windows (cross-built
//! with mingw from macOS or Linux, or natively): `Whisperstream-Setup-<v>-windows-x64.exe` and a
//! portable zip. Uses `lipo`, `codesign`, `hdiutil`, `ditto` and `zip` from the system.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

fn run(cmd: &mut Command) -> Result<()> {
    eprintln!("+ {cmd:?}");
    let status = cmd.status().with_context(|| format!("running {cmd:?}"))?;
    if !status.success() {
        bail!("{cmd:?} failed: {status}");
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["icons"] => icons(),
        ["dist", "mac"] => dist_mac(),
        ["dist", "windows"] => dist_windows(),
        _ => bail!("usage: cargo xtask icons | dist mac | dist windows"),
    }
}

// ---------------------------------------------------------------- icons

/// Coverage of a rounded rectangle at (x, y), 4×4 supersampled.
fn rounded(x: f32, y: f32, (l, t, r, b): (f32, f32, f32, f32), radius: f32) -> f32 {
    let mut hits = 0;
    for sy in 0..4 {
        for sx in 0..4 {
            let px = x + (sx as f32 + 0.5) / 4.0;
            let py = y + (sy as f32 + 0.5) / 4.0;
            let cx = px.max(l + radius).min((r - radius).max(l + radius));
            let cy = py.max(t + radius).min((b - radius).max(t + radius));
            let inside = px >= l && px <= r && py >= t && py <= b && (px - cx).powi(2) + (py - cy).powi(2) <= radius * radius;
            hits += inside as u32;
        }
    }
    hits as f32 / 16.0
}

/// The icon at `size` pixels, RGBA. macOS icons leave a margin round the tile (Apple's grid puts
/// an 824-unit tile in 1024); Windows icons fill the square.
fn draw(size: u32, margin: f32) -> Vec<u8> {
    let s = size as f32;
    let inset = s * margin;
    let tile = (inset, inset, s - inset, s - inset);
    let tw = s - 2.0 * inset;
    let radius = tw * 0.225;
    let heights = [0.28, 0.56, 0.74, 0.46, 0.32];
    let bar_w = tw * 0.075;
    let gap = tw * 0.055;
    let total = 5.0 * bar_w + 4.0 * gap;
    let x0 = inset + (tw - total) / 2.0;
    let bars: Vec<(f32, f32, f32, f32)> = heights
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let l = x0 + i as f32 * (bar_w + gap);
            let bh = tw * h;
            let t = s / 2.0 - bh / 2.0;
            (l, t, l + bar_w, t + bh)
        })
        .collect();
    let mut px = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32, y as f32);
            let a = rounded(fx, fy, tile, radius);
            if a == 0.0 {
                continue;
            }
            // A dark tile, lighter at the top.
            let shade = 0.14 - 0.06 * (fy - inset) / tw;
            let mut rgb = [shade, shade, shade + 0.01];
            let bar = bars.iter().map(|b| rounded(fx, fy, *b, bar_w / 2.0)).fold(0.0f32, f32::max);
            for c in &mut rgb {
                *c = *c * (1.0 - bar) + 0.97 * bar;
            }
            let i = ((y * size + x) * 4) as usize;
            px[i] = (rgb[0] * 255.0).round() as u8;
            px[i + 1] = (rgb[1] * 255.0).round() as u8;
            px[i + 2] = (rgb[2] * 255.0).round() as u8;
            px[i + 3] = (a * 255.0).round() as u8;
        }
    }
    px
}

fn encode(size: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, size, size);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(rgba)?;
    }
    Ok(out)
}

fn icons() -> Result<()> {
    let dir = root().join("assets/icons");
    std::fs::create_dir_all(&dir)?;
    const MAC_MARGIN: f32 = 100.0 / 1024.0;

    std::fs::write(dir.join("whisperstream.png"), encode(1024, &draw(1024, MAC_MARGIN))?)?;

    // ICO: PNG entries (Windows Vista and later read them).
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| encode(s, &draw(s, 0.0))).collect::<Result<_>>()?;
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0]);
    ico.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, img) in sizes.iter().zip(&images) {
        let d = if *s >= 256 { 0 } else { *s as u8 };
        ico.extend_from_slice(&[d, d, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(img.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in &images {
        ico.extend_from_slice(img);
    }
    std::fs::write(dir.join("whisperstream.ico"), ico)?;

    // ICNS: PNG entries.
    let entries: [(&[u8; 4], u32); 10] =
        [(b"icp4", 16), (b"icp5", 32), (b"ic11", 32), (b"icp6", 64), (b"ic12", 64), (b"ic07", 128), (b"ic08", 256), (b"ic13", 256), (b"ic09", 512), (b"ic14", 512)];
    let mut body = Vec::new();
    for (kind, points) in entries {
        let px = if [b"ic11", b"ic12", b"ic13", b"ic14"].contains(&kind) { points * 2 } else { points };
        let img = encode(px, &draw(px, MAC_MARGIN))?;
        body.extend_from_slice(kind);
        body.extend_from_slice(&(img.len() as u32 + 8).to_be_bytes());
        body.extend_from_slice(&img);
    }
    let big = encode(1024, &draw(1024, MAC_MARGIN))?;
    body.extend_from_slice(b"ic10");
    body.extend_from_slice(&(big.len() as u32 + 8).to_be_bytes());
    body.extend_from_slice(&big);
    let mut icns = b"icns".to_vec();
    icns.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    icns.extend_from_slice(&body);
    std::fs::write(dir.join("whisperstream.icns"), icns)?;
    eprintln!("wrote {}", dir.display());
    Ok(())
}

// ---------------------------------------------------------------- dist

fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| root().join("target"))
}

fn cargo() -> Command {
    let mut c = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    c.current_dir(root());
    c
}

/// Release build of `package` for `target`, without Rune's developer tooling. `payload` is the
/// app the installer embeds.
fn build(package: &str, target: &str, payload: Option<&Path>) -> Result<PathBuf> {
    let mut c = cargo();
    c.args(["build", "--release", "--locked", "--no-default-features", "-p", package, "--target", target]);
    match payload {
        Some(p) => c.env("WHISPERSTREAM_PAYLOAD", p),
        None => c.env_remove("WHISPERSTREAM_PAYLOAD"),
    };
    if target.contains("apple") {
        c.env("MACOSX_DEPLOYMENT_TARGET", "11.0");
    }
    run(&mut c)?;
    let exe = if target.contains("windows") { format!("{package}.exe") } else { package.to_string() };
    Ok(target_dir().join(target).join("release").join(exe))
}

fn dist_dir() -> Result<PathBuf> {
    let d = root().join("dist");
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

fn lipo(parts: &[PathBuf], out: &Path) -> Result<()> {
    run(Command::new("lipo").arg("-create").args(parts).arg("-output").arg(out))
}

fn dist_mac() -> Result<()> {
    let dist = dist_dir()?;
    let v = version();
    let targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
    let stage = target_dir().join("dist-mac");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage)?;

    let apps: Vec<PathBuf> = targets.iter().map(|t| build("whisperstream", t, None)).collect::<Result<_>>()?;
    let app = stage.join("whisperstream");
    lipo(&apps, &app)?;
    run(Command::new("codesign").args(["--force", "--sign", "-"]).arg(&app))?;

    let setups: Vec<PathBuf> = targets.iter().map(|t| build("whisperstream-setup", t, Some(&app))).collect::<Result<_>>()?;
    let bundle = stage.join("Whisperstream Setup.app");
    std::fs::create_dir_all(bundle.join("Contents/MacOS"))?;
    std::fs::create_dir_all(bundle.join("Contents/Resources"))?;
    lipo(&setups, &bundle.join("Contents/MacOS/whisperstream-setup"))?;
    std::fs::copy(root().join("assets/icons/whisperstream.icns"), bundle.join("Contents/Resources/whisperstream.icns"))?;
    std::fs::write(bundle.join("Contents/PkgInfo"), b"APPL????")?;
    std::fs::write(
        bundle.join("Contents/Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key><string>Whisperstream Setup</string>
	<key>CFBundleIdentifier</key><string>io.github.whisperstream.setup</string>
	<key>CFBundleExecutable</key><string>whisperstream-setup</string>
	<key>CFBundleIconFile</key><string>whisperstream</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>{v}</string>
	<key>CFBundleVersion</key><string>{v}</string>
	<key>LSMinimumSystemVersion</key><string>11.0</string>
	<key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#
        ),
    )?;
    run(Command::new("codesign").args(["--force", "--deep", "--sign", "-"]).arg(&bundle))?;

    let zip = dist.join(format!("Whisperstream-Setup-{v}-macOS.zip"));
    let _ = std::fs::remove_file(&zip);
    run(Command::new("ditto").args(["-c", "-k", "--keepParent"]).arg(&bundle).arg(&zip))?;

    let dmg_src = stage.join("dmg");
    std::fs::create_dir_all(&dmg_src)?;
    run(Command::new("ditto").arg(&bundle).arg(dmg_src.join("Whisperstream Setup.app")))?;
    let dmg = dist.join(format!("Whisperstream-{v}-macOS.dmg"));
    let _ = std::fs::remove_file(&dmg);
    run(Command::new("hdiutil").args(["create", "-quiet", "-fs", "HFS+", "-format", "UDZO", "-volname", "Whisperstream"]).arg("-srcfolder").arg(&dmg_src).arg(&dmg))?;

    let cli_dir = stage.join(format!("whisperstream-{v}-macos-universal"));
    std::fs::create_dir_all(&cli_dir)?;
    std::fs::copy(&app, cli_dir.join("whisperstream"))?;
    let cli_zip = dist.join(format!("whisperstream-{v}-macos-universal.zip"));
    let _ = std::fs::remove_file(&cli_zip);
    run(Command::new("ditto").args(["-c", "-k", "--keepParent"]).arg(&cli_dir).arg(&cli_zip))?;
    eprintln!("macOS packages in {}", dist.display());
    Ok(())
}

fn dist_windows() -> Result<()> {
    let dist = dist_dir()?;
    let v = version();
    let target = std::env::var("WHISPERSTREAM_WINDOWS_TARGET").unwrap_or_else(|_| {
        if cfg!(windows) { "x86_64-pc-windows-msvc" } else { "x86_64-pc-windows-gnu" }.to_string()
    });
    let app = build("whisperstream", &target, None)?;
    let setup = build("whisperstream-setup", &target, Some(&app))?;
    std::fs::copy(&setup, dist.join(format!("Whisperstream-Setup-{v}-windows-x64.exe")))?;

    let stage = target_dir().join("dist-windows").join(format!("whisperstream-{v}-windows-x64"));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage)?;
    std::fs::copy(&app, stage.join("whisperstream.exe"))?;
    let zip = dist.join(format!("whisperstream-{v}-windows-x64.zip"));
    let _ = std::fs::remove_file(&zip);
    run(Command::new("zip").args(["-q", "-r", "-X"]).arg(&zip).arg(stage.file_name().unwrap()).current_dir(stage.parent().unwrap()))?;
    eprintln!("Windows packages in {}", dist.display());
    Ok(())
}
