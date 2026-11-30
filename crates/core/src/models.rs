//! On-device speech-recognition models: the catalog, where they live, and downloading them.
//!
//! The catalog is the original Whisperstream's: the same four sherpa-onnx models, pinned to the
//! same Hugging Face revisions, with every file's size and SHA-256 checked after download. A
//! download goes to `<id>.part/` and is renamed into place only when every file checks out, so
//! a model folder is either complete or absent. An interrupted download resumes where it stopped.

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    /// NeMo Parakeet TDT transducer (encoder, decoder, joiner, tokens).
    Parakeet,
    /// Qwen3 ASR (conv frontend, encoder, decoder, tokenizer folder).
    Qwen3,
    /// Cohere Transcribe (encoder with external data, decoder, tokens).
    Cohere,
}

pub struct ModelFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub struct Model {
    /// Folder name and the value saved in settings.
    pub id: &'static str,
    pub name: &'static str,
    pub family: Family,
    pub repo: &'static str,
    pub revision: &'static str,
    pub files: &'static [ModelFile],
    /// ISO 639-1 codes (plus `yue`, `fil`) the model recognises.
    pub languages: &'static [&'static str],
    /// Offered only when chosen by hand, never by automatic selection.
    pub manual_only: bool,
}

impl Model {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn supports(&self, language: &str) -> bool {
        let l = normalize(language);
        l.is_empty() || self.languages.contains(&l.as_str())
    }
}

pub const PARAKEET_V2: &str = "nemo-parakeet-tdt-0.6b-v2";
pub const PARAKEET_V3: &str = "nemo-parakeet-tdt-0.6b-v3";
pub const QWEN3: &str = "qwen3-asr-0.6b-int8";
pub const COHERE: &str = "cohere-transcribe-03-2026-int8";

const PARAKEET_V3_LANGS: &[&str] = &[
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt", "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];
const QWEN3_LANGS: &[&str] = &[
    "zh", "en", "yue", "ar", "de", "fr", "es", "pt", "id", "it", "ko", "ru", "th", "vi", "ja", "tr", "hi", "ms", "nl", "sv", "da", "fi", "pl", "cs", "fil",
    "fa", "el", "hu", "mk", "ro",
];
const COHERE_LANGS: &[&str] = &["ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh"];

macro_rules! f {
    ($name:expr, $size:expr, $sha:expr) => {
        ModelFile { name: $name, size: $size, sha256: $sha }
    };
}

pub static CATALOG: &[Model] = &[
    Model {
        id: PARAKEET_V2,
        name: "NVIDIA Parakeet v2",
        family: Family::Parakeet,
        repo: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8",
        revision: "1ab9323565ddb038682214b292f588070a538ce2",
        files: &[
            f!("encoder.int8.onnx", 652184296, "a32b12d17bbbc309d0686fbbcc2987b5e9b8333a7da83fa6b089f0a2acd651ab"),
            f!("decoder.int8.onnx", 7257753, "b6bb64963457237b900e496ee9994b59294526439fbcc1fecf705b31a15c6b4e"),
            f!("joiner.int8.onnx", 1739080, "7946164367946e7f9f29a122407c3252b680dbae9a51343eb2488d057c3c43d2"),
            f!("tokens.txt", 9384, "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d"),
        ],
        languages: &["en"],
        manual_only: false,
    },
    Model {
        id: PARAKEET_V3,
        name: "NVIDIA Parakeet v3",
        family: Family::Parakeet,
        repo: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
        revision: "2bda32ec70b097a55adaa07d9a7173915b43cc78",
        files: &[
            f!("encoder.int8.onnx", 652184281, "acfc2b4456377e15d04f0243af540b7fe7c992f8d898d751cf134c3a55fd2247"),
            f!("decoder.int8.onnx", 11845275, "179e50c43d1a9de79c8a24149a2f9bac6eb5981823f2a2ed88d655b24248db4e"),
            f!("joiner.int8.onnx", 6355277, "3164c13fc2821009440d20fcb5fdc78bff28b4db2f8d0f0b329101719c0948b3"),
            f!("tokens.txt", 93939, "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d"),
        ],
        languages: PARAKEET_V3_LANGS,
        manual_only: false,
    },
    Model {
        id: QWEN3,
        name: "Qwen3 ASR",
        family: Family::Qwen3,
        repo: "csukuangfj2/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25",
        revision: "68818b2313fe77bd06f6a7c5068ff3ef59d02b8a",
        files: &[
            f!("conv_frontend.onnx", 44148281, "d22dc4423e0940e49884e903d2ea2f7e5567c14fc1aed97e4e26d6b8f208ef9e"),
            f!("encoder.int8.onnx", 182491662, "60748d3e6744a57c9c91e1b17424a6c2990567e8adceb0783940c03ed98fa9d9"),
            f!("decoder.int8.onnx", 755914231, "4f6885be5959ae26af3089d38ee7972c5fafbeeb1cf8d5e76eab6d8b61ca5771"),
            f!("tokenizer/vocab.json", 2776833, "ca10d7e9fb3ed18575dd1e277a2579c16d108e32f27439684afa0e10b1440910"),
            f!("tokenizer/merges.txt", 1671853, "8831e4f1a044471340f7c0a83d7bd71306a5b867e95fd870f74d0c5308a904d5"),
            f!("tokenizer/tokenizer_config.json", 12487, "4942d005604266809309cabc9f4e9cb89ce855d59b14681fdc0e1cc62ea26c4c"),
        ],
        languages: QWEN3_LANGS,
        manual_only: false,
    },
    Model {
        id: COHERE,
        name: "Cohere Transcribe",
        family: Family::Cohere,
        repo: "csukuangfj2/sherpa-onnx-cohere-transcribe-14-lang-int8-2026-04-01",
        revision: "156a470cf08eefe706a0004f3c52d9ee567ca7a0",
        files: &[
            f!("encoder.int8.onnx", 3090822, "cf704f8cfa90e3f0a76f9ffc05998bdf00ba9ae983192c14a85a3a5eb008b367"),
            f!("encoder.int8.onnx.data", 2731503072, "bcf1b7148c8518ae52df1ad2d2fc2b4e89261ea23e6c874eef1d9f55bcbaa4a3"),
            f!("decoder.int8.onnx", 153250705, "8372ca6c8ff4db8b916ca3592f5c757a715e691b9edec751ba19b29fc854baf9"),
            f!("tokens.txt", 207437, "013ede043ae2480e3a9205cc34550d9686100cc682bacc90f702facdfbb93035"),
        ],
        languages: COHERE_LANGS,
        manual_only: true,
    },
];

pub fn get(id: &str) -> Option<&'static Model> {
    CATALOG.iter().find(|m| m.id == id)
}

/// "en-US", "EN" → "en". Empty stays empty.
pub fn normalize(language: &str) -> String {
    language.trim().split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase()
}

/// The original app's automatic choice: Parakeet v2 for English (and when no language is
/// set), Parakeet v3 for its other languages, Qwen3 ASR for the rest.
pub fn recommended(language: &str) -> &'static Model {
    let l = normalize(language);
    let id = if l.is_empty() || l == "en" {
        PARAKEET_V2
    } else if PARAKEET_V3_LANGS.contains(&l.as_str()) {
        PARAKEET_V3
    } else {
        QWEN3
    };
    get(id).expect("catalog has the recommended models")
}

/// The model to use: `choice` when it names a catalog model, else the recommendation.
pub fn resolve(choice: &str, language: &str) -> &'static Model {
    match choice {
        "" | "auto" => recommended(language),
        id => get(id).unwrap_or_else(|| recommended(language)),
    }
}

const MARKER: &str = ".complete";

pub fn model_dir(root: &Path, m: &Model) -> PathBuf {
    root.join(m.id)
}

/// Downloaded and verified (the marker is written only after every hash matched), with every
/// file still the right size.
pub fn is_installed(root: &Path, m: &Model) -> bool {
    let dir = model_dir(root, m);
    dir.join(MARKER).is_file()
        && m.files.iter().all(|f| std::fs::metadata(dir.join(f.name)).is_ok_and(|md| md.len() == f.size))
}

/// Remove a downloaded model and any half-finished download of it.
pub fn delete(root: &Path, m: &Model) -> Result<()> {
    for dir in [model_dir(root, m), staging_dir(root, m)] {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("Cannot delete {}", dir.display())),
        }
    }
    Ok(())
}

fn staging_dir(root: &Path, m: &Model) -> PathBuf {
    root.join(format!("{}.part", m.id))
}

pub fn file_url(m: &Model, f: &ModelFile) -> String {
    format!("https://huggingface.co/{}/resolve/{}/{}", m.repo, m.revision, f.name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

impl Progress {
    pub fn percent(&self) -> u32 {
        if self.total == 0 { 0 } else { ((self.done as f64 / self.total as f64) * 100.0).floor() as u32 }
    }
}

/// Download `m` into `root`, reporting progress. Returns early with an error when `cancel` is
/// set; what was downloaded so far is kept for the next attempt.
pub async fn download(
    http: &reqwest::Client,
    root: &Path,
    m: &Model,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<()> {
    download_from(http, root, m, cancel, &mut progress, |f| file_url(m, f)).await
}

async fn download_from(
    http: &reqwest::Client,
    root: &Path,
    m: &Model,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(Progress),
    url: impl Fn(&ModelFile) -> String,
) -> Result<()> {
    if is_installed(root, m) {
        return Ok(());
    }
    let stage = staging_dir(root, m);
    std::fs::create_dir_all(&stage).with_context(|| format!("Cannot create {}", stage.display()))?;
    let total = m.size();
    let mut before = 0u64;
    for f in m.files {
        let dest = stage.join(f.name);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if !std::fs::metadata(&dest).is_ok_and(|md| md.len() == f.size) {
            fetch_file(http, &url(f), &dest, f, cancel, |n| progress(Progress { done: before + n, total })).await?;
        }
        before += f.size;
        progress(Progress { done: before, total });
    }
    std::fs::write(stage.join(MARKER), m.revision)?;
    let dir = model_dir(root, m);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&stage, &dir).with_context(|| format!("Cannot move the model into {}", dir.display()))?;
    Ok(())
}

/// One file, into `<dest>.part` (resuming it when present), then hash-checked and renamed.
async fn fetch_file(
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    f: &ModelFile,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let part = dest.with_file_name(format!("{}.part", dest.file_name().and_then(|n| n.to_str()).unwrap_or("file")));
    let mut hasher = Sha256::new();
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > f.size {
        std::fs::remove_file(&part)?;
        have = 0;
    }
    if have > 0 {
        let mut r = std::fs::File::open(&part)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
    }
    if have < f.size {
        let mut req = http.get(url);
        if have > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let resp = req.send().await.with_context(|| format!("Could not reach {url}"))?;
        let status = resp.status();
        if have > 0 && status == reqwest::StatusCode::OK {
            // The server ignored the range: start over.
            have = 0;
            hasher = Sha256::new();
        } else if !status.is_success() {
            bail!("Download of {} failed: {status}", f.name);
        }
        let mut out = std::fs::OpenOptions::new().create(true).write(true).append(have > 0).truncate(have == 0).open(&part)?;
        let mut stream = resp.bytes_stream();
        progress(have);
        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::Relaxed) {
                bail!("Download cancelled");
            }
            let chunk = chunk.with_context(|| format!("Download of {} was interrupted", f.name))?;
            out.write_all(&chunk)?;
            hasher.update(&chunk);
            have += chunk.len() as u64;
            if have > f.size {
                break;
            }
            progress(have);
        }
        out.flush()?;
    }
    if have != f.size {
        let _ = std::fs::remove_file(&part);
        bail!("{} has the wrong size ({have} bytes, expected {}). Try again.", f.name, f.size);
    }
    let digest = format!("{:x}", hasher.finalize());
    if digest != f.sha256 {
        let _ = std::fs::remove_file(&part);
        bail!("{} failed its checksum. Try again.", f.name);
    }
    std::fs::rename(&part, dest)?;
    Ok(())
}

pub fn human_size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 1000.0 { format!("{:.1} GB", mb / 1000.0) } else { format!("{mb:.0} MB") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn automatic_selection_matches_the_original() {
        assert_eq!(recommended("").id, PARAKEET_V2);
        assert_eq!(recommended("en-US").id, PARAKEET_V2);
        assert_eq!(recommended("de").id, PARAKEET_V3);
        assert_eq!(recommended("uk").id, PARAKEET_V3);
        assert_eq!(recommended("ja").id, QWEN3);
        assert_eq!(recommended("xx").id, QWEN3);
        assert!(!CATALOG.iter().filter(|m| !m.manual_only).any(|m| m.id == COHERE));
        assert_eq!(resolve("auto", "fr").id, PARAKEET_V3);
        assert_eq!(resolve(COHERE, "fr").id, COHERE);
        assert_eq!(resolve("gone", "en").id, PARAKEET_V2);
    }

    #[test]
    fn sizes_match_the_documented_downloads() {
        assert_eq!(human_size(get(PARAKEET_V2).unwrap().size()), "661 MB");
        assert_eq!(human_size(get(PARAKEET_V3).unwrap().size()), "670 MB");
        assert_eq!(human_size(get(QWEN3).unwrap().size()), "987 MB");
        assert_eq!(human_size(get(COHERE).unwrap().size()), "2.9 GB");
    }

    static TINY_FILES: &[ModelFile] = &[
        // sha256("hello world") and sha256("abc")
        f!("a.txt", 11, "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"),
        f!("sub/b.txt", 3, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
    ];
    static TINY: Model = Model {
        id: "tiny",
        name: "Tiny",
        family: Family::Parakeet,
        repo: "r",
        revision: "rev",
        files: TINY_FILES,
        languages: &["en"],
        manual_only: false,
    };

    fn temp_root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ws-models-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[tokio::test]
    async fn downloads_verifies_resumes_and_deletes() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/a.txt")).and(header("range", "bytes=5-")).respond_with(ResponseTemplate::new(206).set_body_string(" world")).mount(&server).await;
        Mock::given(method("GET")).and(path("/sub/b.txt")).respond_with(ResponseTemplate::new(200).set_body_string("abc")).mount(&server).await;
        let root = temp_root("ok");
        // A half-finished earlier attempt.
        std::fs::create_dir_all(root.join("tiny.part")).unwrap();
        std::fs::write(root.join("tiny.part/a.txt.part"), "hello").unwrap();
        let base = server.uri();
        let mut seen = vec![];
        let never = AtomicBool::new(false);
        download_from(&reqwest::Client::new(), &root, &TINY, &never, &mut |p| seen.push(p), |f| format!("{base}/{}", f.name)).await.unwrap();
        assert!(is_installed(&root, &TINY));
        assert_eq!(std::fs::read_to_string(root.join("tiny/sub/b.txt")).unwrap(), "abc");
        assert!(!root.join("tiny.part").exists());
        assert_eq!(seen.last(), Some(&Progress { done: 14, total: 14 }));
        delete(&root, &TINY).unwrap();
        assert!(!is_installed(&root, &TINY));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_bad_checksum_is_refused() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("HELLO WORLD")).mount(&server).await;
        let root = temp_root("bad");
        let base = server.uri();
        let never = AtomicBool::new(false);
        let err = download_from(&reqwest::Client::new(), &root, &TINY, &never, &mut |_| {}, |f| format!("{base}/{}", f.name)).await.unwrap_err();
        assert!(format!("{err}").contains("checksum"), "{err}");
        assert!(!is_installed(&root, &TINY));
        assert!(!root.join("tiny.part/a.txt.part").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
