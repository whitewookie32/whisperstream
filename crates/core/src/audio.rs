//! Microphone capture, WAV encode/decode and PCM playback.

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;

/// Mono 16-bit PCM audio.
#[derive(Debug, Clone)]
pub struct Pcm {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
}

impl Pcm {
    pub fn duration_secs(&self) -> f32 {
        self.samples.len() as f32 / self.sample_rate as f32
    }

    pub fn to_wav(&self) -> Result<Vec<u8>> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut buf = Cursor::new(Vec::new());
        {
            let mut w = hound::WavWriter::new(&mut buf, spec)?;
            for s in &self.samples {
                w.write_sample(*s)?;
            }
            w.finalize()?;
        }
        Ok(buf.into_inner())
    }

    /// Decode a WAV file, mixing all channels to mono 16-bit.
    pub fn from_wav_bytes(bytes: &[u8]) -> Result<Self> {
        let mut r = hound::WavReader::new(Cursor::new(bytes)).context("Not a WAV file")?;
        let spec = r.spec();
        let ch = spec.channels.max(1) as usize;
        let raw: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
            hound::SampleFormat::Int => {
                let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
                r.samples::<i32>()
                    .map(|s| s.map(|v| v as f32 / scale))
                    .collect::<Result<_, _>>()?
            }
        };
        let samples = raw
            .chunks(ch)
            .map(|frame| f32_to_i16(frame.iter().sum::<f32>() / frame.len() as f32))
            .collect();
        Ok(Self {
            samples,
            sample_rate: spec.sample_rate,
        })
    }

    pub fn from_wav_file(path: &std::path::Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
        Self::from_wav_bytes(&bytes)
    }
}

pub fn f32_to_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
}

pub fn i16_to_le_bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// Live microphone capture. Audio arrives as mono i16 chunks on the receiver
/// returned by [`Recorder::start`]; dropping or stopping the recorder ends it.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub sample_rate: u32,
}

impl Recorder {
    pub fn start() -> Result<(Self, mpsc::UnboundedReceiver<Vec<i16>>)> {
        let (tx, rx) = mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u32>>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        // cpal streams are not Send on every platform, so the stream lives
        // and dies on its own thread.
        let thread = std::thread::spawn(move || {
            let built = build_input_stream(tx);
            match built {
                Ok((stream, rate)) => {
                    if let Err(e) = stream.play() {
                        let _ = ready_tx.send(Err(anyhow!("Microphone did not start: {e}")));
                        return;
                    }
                    let _ = ready_tx.send(Ok(rate));
                    while !stop_t.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        });
        let sample_rate = ready_rx
            .recv()
            .map_err(|_| anyhow!("Microphone thread ended"))??;
        Ok((
            Self {
                stop,
                thread: Some(thread),
                sample_rate,
            },
            rx,
        ))
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn build_input_stream(tx: mpsc::UnboundedSender<Vec<i16>>) -> Result<(cpal::Stream, u32)> {
    let host = cpal::default_host();
    let device = host.default_input_device().context("No microphone found")?;
    let cfg = device.default_input_config().context("No usable microphone (check that one is connected and that this app has microphone permission)")?;
    let rate = cfg.sample_rate().0;
    let ch = cfg.channels().max(1) as usize;
    let err_fn = |e| eprintln!("microphone error: {e}");
    let stream_cfg: cpal::StreamConfig = cfg.clone().into();
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => {
            let tx = tx.clone();
            device.build_input_stream(
                &stream_cfg,
                move |d: &[f32], _| {
                    let _ = tx.send(downmix(d, ch, |v| v));
                },
                err_fn,
                None,
            )?
        }
        cpal::SampleFormat::I16 => {
            let tx = tx.clone();
            device.build_input_stream(
                &stream_cfg,
                move |d: &[i16], _| {
                    let _ = tx.send(downmix(d, ch, |v| v as f32 / i16::MAX as f32));
                },
                err_fn,
                None,
            )?
        }
        cpal::SampleFormat::U16 => {
            let tx = tx.clone();
            device.build_input_stream(
                &stream_cfg,
                move |d: &[u16], _| {
                    let _ = tx.send(downmix(d, ch, |v| (v as f32 - 32768.0) / 32768.0));
                },
                err_fn,
                None,
            )?
        }
        f => return Err(anyhow!("Unsupported microphone sample format {f:?}")),
    };
    Ok((stream, rate))
}

fn downmix<T: Copy>(data: &[T], ch: usize, to_f32: impl Fn(T) -> f32) -> Vec<i16> {
    data.chunks(ch)
        .map(|f| f32_to_i16(f.iter().map(|v| to_f32(*v)).sum::<f32>() / f.len() as f32))
        .collect()
}

/// Plays mono 16-bit PCM as it arrives.
pub struct Player {
    _stream: rodio::OutputStream,
    sink: rodio::Sink,
    sample_rate: u32,
}

impl Player {
    pub fn new(sample_rate: u32) -> Result<Self> {
        let (stream, handle) =
            rodio::OutputStream::try_default().context("No audio output device")?;
        let sink = rodio::Sink::try_new(&handle)?;
        Ok(Self {
            _stream: stream,
            sink,
            sample_rate,
        })
    }

    pub fn push(&self, samples: Vec<i16>) {
        if !samples.is_empty() {
            self.sink.append(rodio::buffer::SamplesBuffer::new(
                1,
                self.sample_rate,
                samples,
            ));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.sink.empty()
    }

    pub fn wait(&self) {
        self.sink.sleep_until_end();
    }

    pub fn stop(&self) {
        self.sink.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_round_trip_and_downmix() {
        let pcm = Pcm {
            samples: vec![0, 1000, -1000, i16::MAX],
            sample_rate: 16_000,
        };
        let back = Pcm::from_wav_bytes(&pcm.to_wav().unwrap()).unwrap();
        assert_eq!(back.sample_rate, 16_000);
        assert_eq!(back.samples.len(), 4);
        assert!((back.samples[1] - 1000).abs() <= 1);

        let stereo = downmix(&[1.0f32, -1.0, 0.5, 0.5], 2, |v| v);
        assert_eq!(stereo, vec![0, f32_to_i16(0.5)]);
    }
}

/// Linear-interpolation resampler for mono audio. Adequate for speech sent
/// to a recogniser; not intended for music playback.
pub fn resample(samples: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let out_len = ((samples.len() as u64 * to as u64) / from as u64) as usize;
    let step = from as f64 / to as f64;
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * step;
            let idx = pos as usize;
            let frac = pos - idx as f64;
            let a = samples[idx.min(samples.len() - 1)] as f64;
            let b = samples[(idx + 1).min(samples.len() - 1)] as f64;
            (a + (b - a) * frac).round() as i16
        })
        .collect()
}

#[cfg(test)]
mod resample_tests {
    use super::resample;

    #[test]
    fn halves_length() {
        let v: Vec<i16> = (0..9600).map(|i| (i % 100) as i16).collect();
        assert_eq!(resample(&v, 96_000, 48_000).len(), 4800);
        assert_eq!(resample(&v, 48_000, 48_000), v);
    }
}
