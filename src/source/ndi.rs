//! NDI® sources, through NDI's own runtime.
//!
//! Nothing of NDI's is shipped. The NDI Runtime is installed by the user
//! (NDI Tools, or NDI's runtime installer) and loaded here when the app
//! starts, as other open-source tools do. The calls used, and the
//! structures they take, are declared below from NDI's published API:
//! finding sources, and receiving one as BGRA video and float audio.
//!
//! NDI® is a registered trademark of Vizrt NDI AB. https://ndi.video

use std::ffi::{CStr, CString, c_char, c_void};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use anyhow::{Context as _, Result, bail};
use libloading::Library;

use super::{Feed, Shared};

/// Where users get the runtime, for this platform.
pub const DOWNLOAD: &str = if cfg!(target_os = "windows") {
    "https://ndi.link/NDIRedistV6"
} else if cfg!(target_os = "macos") {
    "https://ndi.link/NDIRedistV6Apple"
} else {
    "https://ndi.video/tools/"
};

/// `NDIlib_find_create_t`.
#[repr(C)]
struct FindCreate {
    show_local_sources: bool,
    groups: *const c_char,
    extra_ips: *const c_char,
}

/// `NDIlib_source_t`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Source {
    name: *const c_char,
    url: *const c_char,
}

/// `NDIlib_recv_create_v3_t`.
#[repr(C)]
struct RecvCreate {
    source: Source,
    color_format: i32,
    bandwidth: i32,
    allow_video_fields: bool,
    name: *const c_char,
}

/// `NDIlib_video_frame_v2_t`.
#[repr(C)]
struct VideoFrame {
    xres: i32,
    yres: i32,
    fourcc: u32,
    frame_rate_n: i32,
    frame_rate_d: i32,
    aspect: f32,
    frame_format: i32,
    timecode: i64,
    data: *const u8,
    line_stride: i32,
    metadata: *const c_char,
    timestamp: i64,
}

/// `NDIlib_audio_frame_v2_t`: 32-bit float planes.
#[repr(C)]
struct AudioFrame {
    sample_rate: i32,
    channels: i32,
    samples: i32,
    timecode: i64,
    data: *const f32,
    channel_stride: i32,
    metadata: *const c_char,
    timestamp: i64,
}

/// `NDIlib_recv_color_format_BGRX_BGRA`, `NDIlib_recv_bandwidth_highest`.
const BGRX_BGRA: i32 = 0;
const HIGHEST: i32 = 100;
const BGRA: u32 = u32::from_le_bytes(*b"BGRA");
const BGRX: u32 = u32::from_le_bytes(*b"BGRX");
/// What `NDIlib_recv_capture_v2` returns.
const FRAME_VIDEO: i32 = 1;
const FRAME_AUDIO: i32 = 2;

type Initialize = unsafe extern "C" fn() -> bool;
type FindCreateFn = unsafe extern "C" fn(*const FindCreate) -> *mut c_void;
type FindSources = unsafe extern "C" fn(*mut c_void, *mut u32) -> *const Source;
type DestroyFn = unsafe extern "C" fn(*mut c_void);
type RecvCreateFn = unsafe extern "C" fn(*const RecvCreate) -> *mut c_void;
type Capture = unsafe extern "C" fn(*mut c_void, *mut VideoFrame, *mut AudioFrame, *mut c_void, u32) -> i32;
type FreeVideo = unsafe extern "C" fn(*mut c_void, *const VideoFrame);
type FreeAudio = unsafe extern "C" fn(*mut c_void, *const AudioFrame);

/// The runtime's file names, newest first, and where NDI's installers put
/// it.
fn candidates() -> Vec<PathBuf> {
    let names: &[&str] = if cfg!(target_os = "windows") {
        &["Processing.NDI.Lib.x64.dll"]
    } else if cfg!(target_os = "macos") {
        &["libndi.dylib"]
    } else {
        &["libndi.so.6", "libndi.so.5"]
    };
    let mut paths = Vec::new();
    for var in ["NDI_RUNTIME_DIR_V6", "NDI_RUNTIME_DIR_V5"] {
        if let Some(dir) = std::env::var_os(var) {
            paths.extend(names.iter().map(|n| PathBuf::from(&dir).join(n)));
        }
    }
    if cfg!(target_os = "macos") {
        paths.push("/usr/local/lib/libndi.dylib".into());
        paths.push("/Library/NDI SDK for Apple/lib/macOS/libndi.dylib".into());
    }
    if cfg!(target_os = "linux") {
        for dir in ["/usr/local/lib", "/usr/lib"] {
            paths.extend(names.iter().map(|n| PathBuf::from(dir).join(n)));
        }
    }
    paths.extend(names.iter().map(PathBuf::from));
    paths
}

/// A function from the runtime, by its C name and type.
///
/// # Safety
/// `T` is the function's true type.
unsafe fn sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T> {
    Ok(*unsafe { lib.get::<T>(name) }.context("not an NDI runtime")?)
}

/// NDI's runtime, loaded, and the calls used.
pub struct Ndi {
    find_sources: FindSources,
    find_destroy: DestroyFn,
    recv_create: RecvCreateFn,
    recv_destroy: DestroyFn,
    capture: Capture,
    free_video: FreeVideo,
    free_audio: FreeAudio,
    finder: *mut c_void,
    _lib: Library,
}

// The finder is used from the UI thread only; receivers use the calls,
// which NDI allows from any thread.
unsafe impl Send for Ndi {}
unsafe impl Sync for Ndi {}

impl Ndi {
    /// Load the runtime and start finding sources. The error says why it
    /// is not there, for the sources list to show.
    pub fn load() -> Result<Arc<Ndi>> {
        let mut found = None;
        let mut lib = None;
        for path in candidates() {
            // Loading runs the library's initialisers: only NDI's own
            // runtime, from the places above, is ever loaded.
            match unsafe { Library::new(&path) } {
                Ok(l) => {
                    log::info!("NDI: runtime from {}", path.display());
                    lib = Some(l);
                    break;
                }
                Err(e) if path.is_absolute() && path.exists() => found = found.or(Some(e)),
                Err(_) => {}
            }
        }
        let Some(lib) = lib else {
            match found {
                Some(e) => bail!("The NDI Runtime could not load: {e}"),
                None => bail!("NDI Runtime not installed"),
            }
        };
        unsafe {
            let initialize: Initialize = sym(&lib, b"NDIlib_initialize\0")?;
            let find_create: FindCreateFn = sym(&lib, b"NDIlib_find_create_v2\0")?;
            let mut ndi = Ndi {
                find_sources: sym(&lib, b"NDIlib_find_get_current_sources\0")?,
                find_destroy: sym(&lib, b"NDIlib_find_destroy\0")?,
                recv_create: sym(&lib, b"NDIlib_recv_create_v3\0")?,
                recv_destroy: sym(&lib, b"NDIlib_recv_destroy\0")?,
                capture: sym(&lib, b"NDIlib_recv_capture_v2\0")?,
                free_video: sym(&lib, b"NDIlib_recv_free_video_v2\0")?,
                free_audio: sym(&lib, b"NDIlib_recv_free_audio_v2\0")?,
                finder: std::ptr::null_mut(),
                _lib: lib,
            };
            if !initialize() {
                bail!("NDI does not run on this processor");
            }
            let settings = FindCreate { show_local_sources: true, groups: std::ptr::null(), extra_ips: std::ptr::null() };
            ndi.finder = find_create(&settings);
            if ndi.finder.is_null() {
                bail!("NDI could not look for sources");
            }
            Ok(Arc::new(ndi))
        }
    }

    /// The sources found so far, by name (`HOST (Source)`).
    pub fn sources(&self) -> Vec<String> {
        let mut n = 0u32;
        let list = unsafe { (self.find_sources)(self.finder, &mut n) };
        if list.is_null() {
            return Vec::new();
        }
        (0..n as usize)
            .filter_map(|i| {
                let s = unsafe { *list.add(i) };
                (!s.name.is_null()).then(|| unsafe { CStr::from_ptr(s.name) }.to_string_lossy().into_owned())
            })
            .collect()
    }
}

impl Drop for Ndi {
    fn drop(&mut self) {
        if !self.finder.is_null() {
            unsafe { (self.find_destroy)(self.finder) };
        }
    }
}

/// A receiver's thread, stopped when dropped.
struct Receiving {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Receiving {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Copy a received picture to packed BGRA, opaque where NDI sent BGRX.
fn picture(v: &VideoFrame) -> Option<(u32, u32, Vec<u8>)> {
    if v.data.is_null() || v.xres <= 0 || v.yres <= 0 || (v.fourcc != BGRA && v.fourcc != BGRX) || v.line_stride < v.xres * 4 {
        return None;
    }
    let (w, h, stride) = (v.xres as usize, v.yres as usize, v.line_stride as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = unsafe { std::slice::from_raw_parts(v.data.add(y * stride), w * 4) };
        out.extend_from_slice(row);
    }
    if v.fourcc == BGRX {
        for p in out.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
    }
    Some((w as u32, h as u32, out))
}

/// Received sound as interleaved stereo (mono on both sides; channels past
/// the second dropped).
fn stereo(a: &AudioFrame) -> Option<(u32, Vec<f32>)> {
    if a.data.is_null() || a.sample_rate <= 0 || a.channels <= 0 || a.samples <= 0 || a.channel_stride < a.samples * 4 {
        return None;
    }
    let (n, stride) = (a.samples as usize, a.channel_stride as usize / 4);
    let plane = |c: usize| unsafe { std::slice::from_raw_parts(a.data.add(c * stride), n) };
    let (l, r) = (plane(0), plane(if a.channels > 1 { 1 } else { 0 }));
    Some((a.sample_rate as u32, l.iter().zip(r).flat_map(|(l, r)| [*l, *r]).collect()))
}

/// Receive the source called `name`.
pub fn open(ndi: &Arc<Ndi>, name: &str) -> Option<Feed> {
    let shared = Arc::new(Shared::default());
    let stop = Arc::new(AtomicBool::new(false));
    let (ndi, s, halt, name) = (ndi.clone(), shared.clone(), stop.clone(), CString::new(name).ok()?);
    let thread = std::thread::Builder::new()
        .name("ndi-receive".into())
        .spawn(move || {
            let me = CString::new("AirSplice Display").unwrap();
            let settings = RecvCreate {
                source: Source { name: name.as_ptr(), url: std::ptr::null() },
                color_format: BGRX_BGRA,
                bandwidth: HIGHEST,
                allow_video_fields: false,
                name: me.as_ptr(),
            };
            let recv = unsafe { (ndi.recv_create)(&settings) };
            if recv.is_null() {
                log::warn!("NDI: could not receive {name:?}");
                return;
            }
            while !halt.load(Ordering::Relaxed) {
                let mut v: VideoFrame = unsafe { std::mem::zeroed() };
                let mut a: AudioFrame = unsafe { std::mem::zeroed() };
                match unsafe { (ndi.capture)(recv, &mut v, &mut a, std::ptr::null_mut(), 100) } {
                    FRAME_VIDEO => {
                        if let Some((w, h, bgra)) = picture(&v) {
                            s.picture(w, h, bgra);
                        }
                        unsafe { (ndi.free_video)(recv, &v) };
                    }
                    FRAME_AUDIO => {
                        if let Some((rate, st)) = stereo(&a) {
                            s.sound(rate, &st);
                        }
                        unsafe { (ndi.free_audio)(recv, &a) };
                    }
                    _ => {}
                }
            }
            unsafe { (ndi.recv_destroy)(recv) };
        })
        .ok()?;
    Some(Feed::new(shared, Box::new(Receiving { stop, thread: Some(thread) })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_are_laid_out_as_ndi_declares_them() {
        if std::mem::size_of::<usize>() == 8 {
            assert_eq!(std::mem::size_of::<FindCreate>(), 24);
            assert_eq!(std::mem::size_of::<Source>(), 16);
            assert_eq!(std::mem::size_of::<RecvCreate>(), 40);
            assert_eq!(std::mem::offset_of!(RecvCreate, name), 32);
            assert_eq!(std::mem::size_of::<VideoFrame>(), 72);
            assert_eq!(std::mem::offset_of!(VideoFrame, data), 40);
            assert_eq!(std::mem::size_of::<AudioFrame>(), 56);
            assert_eq!(std::mem::offset_of!(AudioFrame, data), 24);
        }
    }

    #[test]
    fn pictures_and_sound_are_copied_out_safely() {
        // A 2x1 BGRX picture with padding at the end of the row.
        let data = [1u8, 2, 3, 0, 4, 5, 6, 0, 9, 9];
        let v = VideoFrame { xres: 2, yres: 1, fourcc: BGRX, frame_rate_n: 30, frame_rate_d: 1, aspect: 2.0, frame_format: 1, timecode: 0, data: data.as_ptr(), line_stride: 10, metadata: std::ptr::null(), timestamp: 0 };
        assert_eq!(picture(&v), Some((2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255])));
        let bad = VideoFrame { line_stride: 4, ..v };
        assert_eq!(picture(&bad), None, "a stride shorter than a row");
        // Mono on both sides.
        let mono = [0.5f32, -0.5];
        let a = AudioFrame { sample_rate: 48000, channels: 1, samples: 2, timecode: 0, data: mono.as_ptr(), channel_stride: 8, metadata: std::ptr::null(), timestamp: 0 };
        assert_eq!(stereo(&a), Some((48000, vec![0.5, 0.5, -0.5, -0.5])));
    }

    /// Where NDI's runtime is installed (in CI and Docker, not on most
    /// machines): send with NDI's own sender, then find and receive it.
    #[test]
    fn receives_what_an_ndi_sender_sends() {
        let Ok(ndi) = Ndi::load() else {
            eprintln!("NDI Runtime not installed; skipped");
            return;
        };
        #[repr(C)]
        struct SendCreate {
            name: *const c_char,
            groups: *const c_char,
            clock_video: bool,
            clock_audio: bool,
        }
        type SendCreateFn = unsafe extern "C" fn(*const SendCreate) -> *mut c_void;
        type SendVideo = unsafe extern "C" fn(*mut c_void, *const VideoFrame);
        type SendAudio = unsafe extern "C" fn(*mut c_void, *const AudioFrame);
        let (create, video, audio): (SendCreateFn, SendVideo, SendAudio) = unsafe {
            (sym(&ndi._lib, b"NDIlib_send_create\0").unwrap(), sym(&ndi._lib, b"NDIlib_send_send_video_v2\0").unwrap(), sym(&ndi._lib, b"NDIlib_send_send_audio_v2\0").unwrap())
        };
        let name = CString::new("AirSplice Test").unwrap();
        let sender = unsafe { create(&SendCreate { name: name.as_ptr(), groups: std::ptr::null(), clock_video: false, clock_audio: false }) };
        assert!(!sender.is_null());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let found = loop {
            if let Some(n) = ndi.sources().into_iter().find(|n| n.ends_with("(AirSplice Test)")) {
                break n;
            }
            assert!(std::time::Instant::now() < deadline, "the sender was not found");
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        let feed = open(&ndi, &found).expect("receiving");
        let queue = crate::sound::tests::queue();
        feed.set_sound(Some(queue.clone()));
        // Blue-ish (BGRA 200, 100, 50) and a steady left 0.25, right -0.5.
        let bgra = [200u8, 100, 50, 255].repeat(64 * 36);
        let (left, right) = (vec![0.25f32; 480], vec![-0.5f32; 480]);
        let planes: Vec<f32> = left.iter().chain(&right).copied().collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            let v = VideoFrame { xres: 64, yres: 36, fourcc: BGRA, frame_rate_n: 30, frame_rate_d: 1, aspect: 64.0 / 36.0, frame_format: 1, timecode: i64::MAX, data: bgra.as_ptr(), line_stride: 256, metadata: std::ptr::null(), timestamp: 0 };
            let a = AudioFrame { sample_rate: 48000, channels: 2, samples: 480, timecode: i64::MAX, data: planes.as_ptr(), channel_stride: 480 * 4, metadata: std::ptr::null(), timestamp: 0 };
            unsafe {
                video(sender, &v);
                audio(sender, &a);
            }
            let heard = crate::sound::tests::queued(&queue);
            // Once sound has been arriving for a while (NDI may ease the
            // first block in).
            if let Some(f) = feed.latest()
                && heard.len() >= 48000 / 10
            {
                assert_eq!((f.width, f.height), (64, 36));
                let px = &f.bgra[..4];
                assert!(px[0].abs_diff(200) < 12 && px[1].abs_diff(100) < 12 && px[2].abs_diff(50) < 12, "colour as sent (NDI compresses): {px:?}");
                let last = &heard[heard.len() - 2..];
                assert!((last[0] - 0.25).abs() < 0.01 && (last[1] + 0.5).abs() < 0.01, "left and right as sent: {last:?}, first {:?}", &heard[..8]);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "nothing arrived");
            std::thread::sleep(std::time::Duration::from_millis(33));
        }
        drop(feed);
        type Destroy = unsafe extern "C" fn(*mut c_void);
        let destroy: Destroy = unsafe { sym(&ndi._lib, b"NDIlib_send_destroy\0").unwrap() };
        unsafe { destroy(sender) };
    }
}
