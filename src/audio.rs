use std::collections::VecDeque;
use std::io::Write;
use std::sync::{mpsc, Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream};

/// Open the default microphone and push 16 kHz mono f32 samples (channel-averaged,
/// linearly downsampled) into `sink`.
fn open_default_mic_stream(sink: impl Fn(&[f32]) + Send + 'static) -> Result<Stream, String> {
    let host = cpal::default_host();
    let dev = host
        .default_input_device()
        .ok_or_else(|| "No default audio input device found".to_string())?;
    let cfg = dev
        .default_input_config()
        .map_err(|e| format!("Failed to read input config: {e}"))?;
    let in_rate = cfg.sample_rate().0;
    let channels = cfg.channels() as usize;

    // Simple linear step downsampling to 16 kHz
    let downsample = move |mono: &[f32]| -> Vec<f32> {
        let step = (in_rate as f64) / 16_000.0;
        let mut pos = 0.0;
        let mut out = Vec::with_capacity(mono.len());
        while (pos as usize) < mono.len() {
            out.push(mono[pos as usize]);
            pos += step.max(1.0);
        }
        out
    };

    let err_fn = |err| eprintln!("handson-rs audio stream error: {err}");
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => dev.build_input_stream(
            &cfg.into(),
            move |data: &[f32], _| {
                let mono: Vec<f32> = data
                    .chunks(channels.max(1))
                    .map(|f| f.iter().sum::<f32>() / channels.max(1) as f32)
                    .collect();
                sink(&downsample(&mono));
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => dev.build_input_stream(
            &cfg.into(),
            move |data: &[i16], _| {
                let mono: Vec<f32> = data
                    .chunks(channels.max(1))
                    .map(|f| {
                        f.iter().map(|&s| s as f32 / 32768.0).sum::<f32>()
                            / channels.max(1) as f32
                    })
                    .collect();
                sink(&downsample(&mono));
            },
            err_fn,
            None,
        ),
        other => return Err(format!("Unsupported mic sample format: {other:?}")),
    }
    .map_err(|e| format!("Failed to open audio stream: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("Failed to start audio stream: {e}"))?;
    Ok(stream)
}

/// Lock-guarded 16 kHz mono PCM ring buffer ready for streaming VAD / speech models.
pub struct AudioRing {
    pub sample_rate: u32,
    buf: Arc<Mutex<VecDeque<f32>>>,
    max_samples: usize,
    _stream: Option<Stream>,
}

impl AudioRing {
    pub fn empty(sample_rate: u32, seconds: usize) -> Self {
        let max_samples = (sample_rate as usize) * seconds.max(1);
        Self {
            sample_rate,
            buf: Arc::new(Mutex::new(VecDeque::with_capacity(max_samples))),
            max_samples,
            _stream: None,
        }
    }

    /// Start capturing from the default system microphone and resample to 16 kHz mono f32.
    pub fn start_default_mic(seconds: usize) -> Result<Self, String> {
        let max_samples = 16_000 * seconds.max(1);
        let buf = Arc::new(Mutex::new(VecDeque::with_capacity(max_samples)));
        let buf_cb = Arc::clone(&buf);
        let stream = open_default_mic_stream(move |mono: &[f32]| {
            if let Ok(mut q) = buf_cb.lock() {
                for &s in mono {
                    if q.len() >= max_samples {
                        q.pop_front();
                    }
                    q.push_back(s);
                }
            }
        })?;
        Ok(Self {
            sample_rate: 16_000,
            buf,
            max_samples,
            _stream: Some(stream),
        })
    }

    pub fn push_samples(&self, samples: &[f32]) {
        if let Ok(mut q) = self.buf.lock() {
            for &s in samples {
                if q.len() >= self.max_samples {
                    q.pop_front();
                }
                q.push_back(s);
            }
        }
    }

    pub fn drain_recent(&self, count: usize) -> Vec<f32> {
        if let Ok(q) = self.buf.lock() {
            let skip = q.len().saturating_sub(count);
            return q.iter().skip(skip).copied().collect();
        }
        Vec::new()
    }
}

/// Stream default-mic 16 kHz mono f32 PCM as fixed-size blocks (little-endian f32)
/// to `out`. Returns cleanly when the consumer closes the pipe (broken pipe).
pub fn pipe_default_mic<W: Write>(mut out: W, block_ms: u64) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<f32>();
    let _stream = open_default_mic_stream(move |mono: &[f32]| {
        for &s in mono {
            let _ = tx.send(s);
        }
    })?;
    let block_len = (16_000u64 * block_ms.max(10) / 1000) as usize;
    let mut acc: Vec<f32> = Vec::with_capacity(block_len * 2);
    loop {
        match rx.recv() {
            Ok(s) => acc.push(s),
            Err(_) => return Ok(()),
        }
        while acc.len() >= block_len {
            let mut bytes = Vec::with_capacity(block_len * 4);
            for &v in &acc[..block_len] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            if out.write_all(&bytes).is_err() || out.flush().is_err() {
                return Ok(());
            }
            acc.drain(..block_len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AudioRing;

    #[test]
    fn ring_buffer_caps_to_max_capacity() {
        let ring = AudioRing::empty(16_000, 1);
        let data: Vec<f32> = (0..20_000).map(|i| i as f32).collect();
        ring.push_samples(&data);
        let tail = ring.drain_recent(16_000);
        assert_eq!(tail.len(), 16_000);
        assert_eq!(tail[0], 4000.0);
        assert_eq!(tail[15_999], 19_999.0);
    }
}
