//! A local, opt-in hook channel. The discovery secret stays in the user's app data; the wire
//! protocol uses mutual proofs and encrypts each JSON frame before it leaves its process.

use ring::{aead, hmac, rand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Semaphore, oneshot},
    time::timeout,
};

const ADMISSION_TIMEOUT: Duration = Duration::from_secs(2);
const STOP_TIMEOUT: Duration = Duration::from_secs(57);
const MAX_CONNECTIONS: usize = 8;
const MAX_REQUEST: usize = 1_048_576;
const MAX_RESPONSE: usize = 65_536;
const MAX_DISCOVERY: usize = 4096;
const SECRET_SIZE: usize = 32;
const TAG_SIZE: usize = aead::MAX_TAG_LEN;

pub struct Request {
    pub provider: String,
    pub payload: Value,
    pub response: oneshot::Sender<Value>,
}

pub struct Bridge {
    discovery: Option<PathBuf>,
    worker: Option<(oneshot::Sender<()>, thread::JoinHandle<()>)>,
    _lock: File,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Discovery {
    port: u16,
    secret: [u8; SECRET_SIZE],
}

impl Bridge {
    /// The callback runs on the listener thread. Queue the request and return promptly.
    pub fn start(
        discovery: &Path,
        dispatch: impl Fn(Request) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        Self::open(discovery, dispatch).map_err(|error| error.to_string())
    }

    fn open(
        discovery: &Path,
        dispatch: impl Fn(Request) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let folder = discovery_folder(discovery)?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(folder)?;
        check_folder(folder)?;

        // Keep the lock until after shutdown and discovery cleanup so an older instance cannot
        // delete the replacement endpoint. The empty lock file is reused on later starts.
        let lock_path = discovery.with_added_extension("lock");
        let mut options = private_options();
        let lock = options
            .read(true)
            .write(true)
            .create(true)
            .open(lock_path)?;
        check_private(&lock.metadata()?, false)?;
        lock.try_lock().map_err(io::Error::other)?;

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let info = Discovery {
            port: listener.local_addr()?.port(),
            secret: random_secret()?,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let listener = {
            let _guard = runtime.enter();
            tokio::net::TcpListener::from_std(listener)?
        };
        let (stop, stopped) = oneshot::channel();
        let secret = info.secret;
        let worker = thread::Builder::new()
            .name("whisperstream-hook-bridge".into())
            .spawn(move || {
                runtime.block_on(listen(listener, secret, Arc::new(dispatch), stopped))
            })?;
        let mut bridge = Self {
            discovery: None,
            worker: Some((stop, worker)),
            _lock: lock,
        };
        let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(&mut temporary, &info)?;
        temporary.persist(discovery)?;
        bridge.discovery = Some(discovery.to_owned());
        Ok(bridge)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some((stop, worker)) = self.worker.take() {
            let _ = stop.send(());
            let _ = worker.join();
        }
        if let Some(discovery) = &self.discovery {
            let _ = fs::remove_file(discovery);
        }
    }
}

async fn listen(
    listener: tokio::net::TcpListener,
    secret: [u8; SECRET_SIZE],
    dispatch: Arc<impl Fn(Request) + Send + Sync + 'static>,
    mut stopped: oneshot::Receiver<()>,
) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { break };
                if let Ok(slot) = slots.clone().try_acquire_owned() {
                    let dispatch = dispatch.clone();
                    tokio::spawn(async move {
                        let _slot = slot;
                        let _ = serve(stream, &secret, &*dispatch).await;
                    });
                }
            }
        }
    }
}

async fn serve(
    mut stream: tokio::net::TcpStream,
    secret: &[u8; SECRET_SIZE],
    dispatch: &impl Fn(Request),
) -> io::Result<()> {
    let (exchange, provider, payload) = timeout(ADMISSION_TIMEOUT, async {
        stream.set_nodelay(true)?;
        let mut client_nonce = [0; SECRET_SIZE];
        stream.read_exact(&mut client_nonce).await?;
        let server_nonce = random_secret()?;
        stream.write_all(&server_nonce).await?;
        let exchange = Exchange::new(secret, client_nonce, server_nonce);

        let mut proof = [0; SECRET_SIZE];
        stream.read_exact(&mut proof).await?;
        exchange.verify(b"client proof", &proof)?;
        stream
            .write_all(exchange.derive(b"server proof").as_ref())
            .await?;

        let size = encrypted_size(stream.read_u32().await?, MAX_REQUEST + 1)?;
        let mut frame = vec![0; size];
        stream.read_exact(&mut frame).await?;
        let plaintext = exchange.open(b"request", &mut frame)?;
        let (provider, body) = plaintext.split_first().ok_or_else(invalid)?;
        let provider = match *provider {
            1 => "claude",
            2 => "codex",
            _ => return Err(invalid()),
        };
        Ok::<_, io::Error>((exchange, provider, object(body)?))
    })
    .await
    .map_err(io::Error::other)??;

    let wait = response_timeout(&payload);
    let (response, mut result) = oneshot::channel();
    dispatch(Request {
        provider: provider.into(),
        payload,
        response,
    });

    let response = tokio::select! {
        _ = stream.read_u8() => return Ok(()),
        result = timeout(wait, &mut result) => {
            result.ok().and_then(Result::ok).unwrap_or_else(empty)
        }
    };
    drop(result);

    let mut frame = encode_response(&response);
    exchange.seal(b"response", &mut frame)?;
    timeout(ADMISSION_TIMEOUT, async {
        stream.write_u32(frame.len() as u32).await?;
        stream.write_all(&frame).await
    })
    .await
    .map_err(io::Error::other)?
}

/// Reads a hook object and returns the provider's reply or an empty object on failure.
pub fn forward(discovery: &Path, provider: &str, input: impl Read) -> Value {
    forward_request(discovery, provider, input).unwrap_or_else(|_| empty())
}

fn forward_request(discovery: &Path, provider: &str, input: impl Read) -> io::Result<Value> {
    let provider = match provider {
        "claude" => 1,
        "codex" => 2,
        _ => return Err(invalid()),
    };
    // Read the payload before returning when the observer is off, so the provider can finish
    // writing its JSON without a broken pipe.
    let mut frame = vec![provider];
    input.take(MAX_REQUEST as u64 + 1).read_to_end(&mut frame)?;
    if frame.len() > MAX_REQUEST + 1 {
        return Err(invalid());
    }
    let wait = response_timeout(&object(&frame[1..])?);
    let info = read_discovery(discovery)?;

    let deadline = Instant::now() + ADMISSION_TIMEOUT;
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, info.port);
    let stream = TcpStream::connect_timeout(&address.into(), ADMISSION_TIMEOUT)?;
    stream.set_nodelay(true)?;
    let mut stream = DeadlineStream { stream, deadline };

    let client_nonce = random_secret()?;
    stream.write_all(&client_nonce)?;
    let mut server_nonce = [0; SECRET_SIZE];
    stream.read_exact(&mut server_nonce)?;
    let exchange = Exchange::new(&info.secret, client_nonce, server_nonce);
    stream.write_all(exchange.derive(b"client proof").as_ref())?;
    let mut proof = [0; SECRET_SIZE];
    stream.read_exact(&mut proof)?;
    exchange.verify(b"server proof", &proof)?;

    exchange.seal(b"request", &mut frame)?;
    stream.write_all(&(frame.len() as u32).to_be_bytes())?;
    stream.write_all(&frame)?;

    stream.deadline = Instant::now() + wait + ADMISSION_TIMEOUT;
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let size = encrypted_size(u32::from_be_bytes(size), MAX_RESPONSE)?;
    frame.resize(size, 0);
    stream.read_exact(&mut frame)?;
    object(exchange.open(b"response", &mut frame)?)
}

fn response_timeout(payload: &Value) -> Duration {
    if payload.get("hook_event_name").and_then(Value::as_str) == Some("Stop") {
        STOP_TIMEOUT
    } else {
        ADMISSION_TIMEOUT
    }
}

fn empty() -> Value {
    json!({})
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid hook bridge data")
}

fn object(bytes: &[u8]) -> io::Result<Value> {
    let value: Value = serde_json::from_slice(bytes)?;
    if value.is_object() {
        return Ok(value);
    }
    Err(invalid())
}

fn encrypted_size(size: u32, max: usize) -> io::Result<usize> {
    let size = size as usize;
    if (TAG_SIZE..=max + TAG_SIZE).contains(&size) {
        return Ok(size);
    }
    Err(invalid())
}

fn encode_response(response: &Value) -> Vec<u8> {
    struct Bounded(Vec<u8>);
    impl Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > MAX_RESPONSE - self.0.len() {
                return Err(invalid());
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut buffer = Bounded(Vec::new());
    if response.is_object() && serde_json::to_writer(&mut buffer, response).is_ok() {
        return buffer.0;
    }
    b"{}".to_vec()
}

struct DeadlineStream {
    stream: TcpStream,
    deadline: Instant,
}

impl DeadlineStream {
    fn remaining(&self) -> io::Result<Option<Duration>> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(self.deadline - now))
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(self.remaining()?)?;
        self.stream.read(buffer)
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(self.remaining()?)?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn random_secret() -> io::Result<[u8; SECRET_SIZE]> {
    let mut secret = [0; SECRET_SIZE];
    rand::SecureRandom::fill(&rand::SystemRandom::new(), &mut secret)
        .map_err(|_| io::Error::other("Could not generate a hook bridge secret"))?;
    Ok(secret)
}

struct Exchange(hmac::Key);

impl Exchange {
    fn new(
        secret: &[u8; SECRET_SIZE],
        client_nonce: [u8; SECRET_SIZE],
        server_nonce: [u8; SECRET_SIZE],
    ) -> Self {
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
        let mut context = hmac::Context::with_key(&key);
        context.update(b"whisperstream hook bridge v1:");
        context.update(&client_nonce);
        context.update(&server_nonce);
        Self(hmac::Key::new(hmac::HMAC_SHA256, context.sign().as_ref()))
    }

    fn verify(&self, purpose: &[u8], proof: &[u8; SECRET_SIZE]) -> io::Result<()> {
        hmac::verify(&self.0, purpose, proof).map_err(|_| invalid())
    }

    fn derive(&self, purpose: &[u8]) -> hmac::Tag {
        hmac::sign(&self.0, purpose)
    }

    fn frame_key(&self, purpose: &[u8]) -> io::Result<aead::LessSafeKey> {
        // Each direction uses a separate key derived from both random challenges and sends
        // exactly one frame, so the fixed nonce is used at most once with any given key.
        let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, self.derive(purpose).as_ref())
            .map_err(|_| invalid())?;
        Ok(aead::LessSafeKey::new(key))
    }

    fn seal(&self, purpose: &[u8], frame: &mut Vec<u8>) -> io::Result<()> {
        self.frame_key(purpose)?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key([0; aead::NONCE_LEN]),
                aead::Aad::empty(),
                frame,
            )
            .map_err(|_| invalid())
    }

    fn open<'a>(&self, purpose: &[u8], frame: &'a mut [u8]) -> io::Result<&'a [u8]> {
        self.frame_key(purpose)?
            .open_in_place(
                aead::Nonce::assume_unique_for_key([0; aead::NONCE_LEN]),
                aead::Aad::empty(),
                frame,
            )
            .map(|body| &*body)
            .map_err(|_| invalid())
    }
}

fn discovery_folder(path: &Path) -> io::Result<&Path> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(invalid());
    }
    path.parent().ok_or_else(invalid)
}

fn check_folder(path: &Path) -> io::Result<()> {
    check_private(&fs::symlink_metadata(path)?, true)
}

fn private_options() -> OpenOptions {
    let options = OpenOptions::new();
    #[cfg(unix)]
    let options = {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = options;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        options
    };
    options
}

fn check_private(metadata: &fs::Metadata, dir: bool) -> io::Result<()> {
    if (dir && !metadata.is_dir()) || (!dir && !metadata.is_file()) {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid reads the effective user ID of this process without dereferencing data.
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Hook bridge discovery directory and files must be owner-only",
            ));
        }
    }
    Ok(())
}

fn read_discovery(path: &Path) -> io::Result<Discovery> {
    check_folder(discovery_folder(path)?)?;
    check_private(&fs::symlink_metadata(path)?, false)?;
    let file = private_options().read(true).open(path)?;
    check_private(&file.metadata()?, false)?;
    let mut bytes = Vec::new();
    file.take(MAX_DISCOVERY as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_DISCOVERY {
        return Err(invalid());
    }
    let info: Discovery = serde_json::from_slice(&bytes)?;
    if info.port == 0 {
        return Err(invalid());
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn private_tempdir() -> tempfile::TempDir {
        let mut builder = tempfile::Builder::new();
        builder.prefix("hook-bridge-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        builder.tempdir().unwrap()
    }

    #[test]
    fn round_trip_dispatches_objects_and_preserves_provider_replies() {
        let dir = private_tempdir();
        let path = dir.path().join("bridge.json");
        let (sent, received) = mpsc::channel();
        let _bridge = Bridge::start(&path, move |request| {
            sent.send((request.provider, request.payload)).unwrap();
            let _ = request
                .response
                .send(json!({"decision": "block", "reason": "a\nβ"}));
        })
        .unwrap();

        let payload = br#"{"hook_event_name":"Stop","session_id":"abc"}"#;
        for provider in ["claude", "codex"] {
            assert_eq!(
                forward(&path, provider, &payload[..]),
                json!({"decision": "block", "reason": "a\nβ"})
            );
            assert_eq!(
                received.recv_timeout(Duration::from_secs(1)).unwrap(),
                (provider.into(), object(payload).unwrap())
            );
        }
    }

    #[test]
    fn inactive_hook_consumes_the_payload_before_returning() {
        let dir = private_tempdir();
        let path = dir.path().join("bridge.json");
        let payload = br#"{"hook_event_name":"Stop","session_id":"abc"}"#;

        for provider in ["claude", "codex"] {
            let mut input = io::Cursor::new(payload);
            assert_eq!(forward(&path, provider, &mut input), empty());
            assert_eq!(input.position(), payload.len() as u64);
        }
    }

    #[test]
    fn rejects_bad_inputs_and_oversized_replies() {
        let dir = private_tempdir();
        let path = dir.path().join("bridge.json");
        let (sent, received) = mpsc::channel();
        let _bridge = Bridge::start(&path, move |request| {
            sent.send(request.payload).unwrap();
            let _ = request
                .response
                .send(json!({"big": "x".repeat(MAX_RESPONSE)}));
        })
        .unwrap();

        for input in [&b""[..], &b"[]"[..], &b"{}{}"[..]] {
            assert_eq!(forward(&path, "claude", input), empty());
        }
        assert_eq!(forward(&path, "other", &b"{}"[..]), empty());
        let oversized = vec![b' '; MAX_REQUEST + 1];
        assert_eq!(forward(&path, "claude", oversized.as_slice()), empty());
        assert!(received.try_recv().is_err());

        assert_eq!(forward(&path, "codex", &b"{\"valid\":true}"[..]), empty());
        assert_eq!(
            received.recv_timeout(Duration::from_secs(1)).unwrap(),
            json!({"valid":true})
        );
    }

    #[test]
    fn stale_endpoint_receives_no_hook_body() {
        let dir = private_tempdir();
        let path = dir.path().join("bridge.json");
        let stranger = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = stranger.local_addr().unwrap().port();
        let mut file = private_options()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        serde_json::to_writer(
            &mut file,
            &Discovery {
                port,
                secret: [1; SECRET_SIZE],
            },
        )
        .unwrap();
        drop(file);

        let observer = thread::spawn(move || {
            stranger.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let (mut socket, _) = loop {
                match stranger.accept() {
                    Ok(accepted) => break accepted,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("Expected a loopback connection: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut nonce = [0; SECRET_SIZE];
            socket.read_exact(&mut nonce).unwrap();
            socket.write_all(&[2; SECRET_SIZE]).unwrap();
            let mut proof = [0; SECRET_SIZE];
            socket.read_exact(&mut proof).unwrap();
            // Reflect the client proof as if it proved the server's identity, too.
            socket.write_all(&proof).unwrap();
            let mut extra = Vec::new();
            socket.read_to_end(&mut extra).unwrap();
            assert!(extra.is_empty());
        });

        assert_eq!(
            forward(&path, "claude", &br#"{"prompt":"a secret"}"#[..]),
            empty()
        );
        observer.join().unwrap();
    }

    #[test]
    fn unauthenticated_client_never_dispatches() {
        let dir = private_tempdir();
        let path = dir.path().join("bridge.json");
        let (sent, received) = mpsc::channel();
        let _bridge =
            Bridge::start(&path, move |request| sent.send(request.payload).unwrap()).unwrap();
        let info = read_discovery(&path).unwrap();

        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, info.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream.write_all(&[0; SECRET_SIZE]).unwrap();
        let mut nonce = [0; SECRET_SIZE];
        stream.read_exact(&mut nonce).unwrap();
        stream.write_all(&[0; SECRET_SIZE]).unwrap();
        assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0);
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn bounded_admission_and_shutdown_release_pending_stop_requests() {
        let dir = private_tempdir();
        let path = dir.path().join("bridge.json");
        let (sent, received) = mpsc::channel();
        let bridge =
            Bridge::start(&path, move |request| sent.send(request.response).unwrap()).unwrap();
        assert!(Bridge::start(&path, |_| {}).is_err());

        let stop = br#"{"hook_event_name":"Stop"}"#;
        let mut requests = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            let path = path.clone();
            requests.push(thread::spawn(move || forward(&path, "codex", &stop[..])));
        }
        let held: Vec<_> = (0..MAX_CONNECTIONS)
            .map(|_| received.recv_timeout(Duration::from_secs(3)).unwrap())
            .collect();
        let start = Instant::now();
        assert_eq!(forward(&path, "codex", &stop[..]), empty());
        assert!(start.elapsed() < ADMISSION_TIMEOUT);

        let start = Instant::now();
        drop(bridge);
        for request in requests {
            assert_eq!(request.join().unwrap(), empty());
        }
        assert!(start.elapsed() < ADMISSION_TIMEOUT);
        assert!(held.iter().all(oneshot::Sender::is_closed));
        assert!(!path.exists());
        let _replacement = Bridge::start(&path, |_| {}).unwrap();
    }

    #[test]
    fn non_stop_requests_expire_and_close_the_response_channel() {
        let dir = private_tempdir();
        let path = dir.path().join("bridge.json");
        let (sent, received) = mpsc::channel();
        let _bridge =
            Bridge::start(&path, move |request| sent.send(request.response).unwrap()).unwrap();

        let start = Instant::now();
        assert_eq!(
            forward(
                &path,
                "codex",
                &br#"{"hook_event_name":"UserPromptSubmit"}"#[..]
            ),
            empty()
        );
        assert!(start.elapsed() < ADMISSION_TIMEOUT + Duration::from_secs(1));
        assert!(
            received
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
                .is_closed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn discovery_is_private_and_rejects_symlinks_and_shared_directories() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = private_tempdir();
        let private = dir.path().join("agent-speak");
        let path = private.join("bridge.json");
        let _bridge = Bridge::start(&path, |_| {}).unwrap();
        assert_eq!(
            fs::metadata(&private).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let link = private.join("link.json");
        symlink(&path, &link).unwrap();
        assert!(read_discovery(&link).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_discovery(&path).is_err());

        let shared = dir.path().join("shared");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Bridge::start(&shared.join("bridge.json"), |_| {}).is_err());
    }
}
