//! Sound out: one source's sound on an audio device.
//!
//! Sound arrives in blocks from the network at the sender's rate. It is
//! queued, resampled to the device's rate (linear interpolation, enough
//! for monitoring a feed), and played on the device's first two channels.
//! The queue is kept short: when it grows past [`MAX_QUEUE`] (the sender's
//! clock running fast, or a stall catching up) the oldest sound is dropped,
//! so it stays in step with the picture. Until [`START`] is queued the
//! device plays silence, which rides out the network's jitter.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

/// Queued before playing starts, and the most kept.
const START: Duration = Duration::from_millis(60);
const MAX_QUEUE: Duration = Duration::from_millis(250);

/// The queue between the network and the device.
pub struct Queue {
    /// Interleaved stereo at `rate`.
    buf: VecDeque<f32>,
    rate: u32,
    /// The device's rate.
    out_rate: u32,
    /// Where between the first two queued frames the next output frame is.
    pos: f64,
    playing: bool,
}

impl Queue {
    fn new(out_rate: u32) -> Queue {
        Queue { buf: VecDeque::new(), rate: out_rate, out_rate, pos: 0.0, playing: false }
    }

    fn frames(&self) -> usize {
        self.buf.len() / 2
    }

    /// Add interleaved stereo at `rate`.
    pub fn push(&mut self, rate: u32, stereo: &[f32]) {
        if rate == 0 {
            return;
        }
        if rate != self.rate {
            // Another rate: start again at it.
            self.buf.clear();
            self.rate = rate;
            self.pos = 0.0;
            self.playing = false;
        }
        self.buf.extend(stereo.iter().copied());
        let max = (rate as f64 * MAX_QUEUE.as_secs_f64()) as usize;
        if self.frames() > max {
            let drop = (self.frames() - max) * 2;
            self.buf.drain(..drop);
        }
    }

    /// The next `frames` output frames, stereo.
    pub fn pull(&mut self, frames: usize, out: &mut Vec<f32>) {
        out.clear();
        if !self.playing && self.frames() as f64 >= self.rate as f64 * START.as_secs_f64() {
            self.playing = true;
        }
        let step = self.rate as f64 / self.out_rate as f64;
        for _ in 0..frames {
            if !self.playing || self.frames() < 2 {
                self.playing = false;
                out.extend([0.0, 0.0]);
                continue;
            }
            let t = self.pos as f32;
            for c in 0..2 {
                out.push(self.buf[c] * (1.0 - t) + self.buf[2 + c] * t);
            }
            self.pos += step;
            while self.pos >= 1.0 && self.frames() >= 2 {
                self.pos -= 1.0;
                self.buf.drain(..2);
            }
        }
    }
}

/// Where a source's sound goes.
#[derive(Clone)]
pub struct Input(Arc<Mutex<Queue>>);

impl Input {
    pub fn push(&self, rate: u32, stereo: &[f32]) {
        self.0.lock().unwrap().push(rate, stereo);
    }
}

/// A playing audio device.
pub struct Sound {
    _stream: Stream,
    queue: Arc<Mutex<Queue>>,
}

/// An output device: its stable id and name.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// The output devices connected now.
pub fn devices() -> Vec<Device> {
    let Ok(list) = cpal::default_host().output_devices() else { return Vec::new() };
    let mut out: Vec<Device> = Vec::new();
    for d in list {
        let Ok(id) = d.id() else { continue };
        let name = d.description().map(|d| d.name().to_string()).unwrap_or_else(|_| id.id().to_string());
        let id = id.to_string();
        if !out.iter().any(|o| o.id == id) {
            out.push(Device { id, name });
        }
    }
    out
}

impl Sound {
    /// Open the device with stable id `device` (the system default when
    /// `None` or not connected).
    pub fn open(device: Option<&str>) -> Result<Sound> {
        let host = cpal::default_host();
        let chosen = device.and_then(|want| host.output_devices().ok()?.find(|d| d.id().is_ok_and(|id| id.to_string() == want)));
        let device = match chosen {
            Some(d) => d,
            None => host.default_output_device().context("no audio output")?,
        };
        let supported = device.default_output_config().context("querying the audio output")?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let queue = Arc::new(Mutex::new(Queue::new(config.sample_rate)));
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, queue.clone()),
            SampleFormat::I16 => build::<i16>(&device, &config, queue.clone()),
            SampleFormat::I32 => build::<i32>(&device, &config, queue.clone()),
            SampleFormat::U16 => build::<u16>(&device, &config, queue.clone()),
            other => Err(anyhow!("unsupported audio format {other:?}")),
        }?;
        stream.play().context("starting audio output")?;
        Ok(Sound { _stream: stream, queue })
    }

    pub fn input(&self) -> Input {
        Input(self.queue.clone())
    }
}

fn build<T: SizedSample + FromSample<f32>>(device: &cpal::Device, config: &StreamConfig, queue: Arc<Mutex<Queue>>) -> Result<Stream> {
    let channels = config.channels as usize;
    let mut stereo = Vec::new();
    Ok(device.build_output_stream(
        *config,
        move |out: &mut [T], _| {
            let frames = out.len() / channels.max(1);
            queue.lock().unwrap().pull(frames, &mut stereo);
            for (i, frame) in out.chunks_mut(channels.max(1)).enumerate() {
                for (c, slot) in frame.iter_mut().enumerate() {
                    // Left and right on the first two channels; silence on the
                    // rest; mono devices get the left.
                    let s = if c < 2 { stereo[i * 2 + c] } else { 0.0 };
                    *slot = T::from_sample(s);
                }
            }
        },
        |e| log::error!("audio stream error: {e}"),
        None,
    )?)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An input with no device behind it, for other tests.
    pub fn queue() -> Input {
        Input(Arc::new(Mutex::new(Queue::new(48000))))
    }

    /// What has been queued on it so far.
    pub fn queued(input: &Input) -> Vec<f32> {
        input.0.lock().unwrap().buf.iter().copied().collect()
    }

    #[test]
    fn sound_waits_for_a_little_then_plays_in_step() {
        let mut q = Queue::new(1000);
        let mut out = Vec::new();
        q.push(1000, &[0.5; 40]); // 20 ms
        q.pull(10, &mut out);
        assert!(out.iter().all(|&s| s == 0.0), "silence until 60 ms is queued");
        q.push(1000, &[0.5; 120]);
        q.pull(10, &mut out);
        assert!(out.iter().all(|&s| (s - 0.5).abs() < 1e-6), "then it plays");
    }

    #[test]
    fn another_rate_is_resampled_and_a_long_queue_is_trimmed() {
        let mut q = Queue::new(2000);
        let mut out = Vec::new();
        // A ramp at 1 kHz played at 2 kHz: twice the frames, in between.
        let ramp: Vec<f32> = (0..200).flat_map(|i| [i as f32, -(i as f32)]).collect();
        q.push(1000, &ramp);
        q.pull(4, &mut out);
        assert_eq!(out, vec![0.0, 0.0, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5]);
        // A second of sound keeps only the last quarter.
        q.push(1000, &[0.1; 2000]);
        assert!(q.frames() <= 250);
    }
}
