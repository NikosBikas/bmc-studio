//! Records the remote console to a QuickTime movie (Motion-JPEG in a .mov),
//! which QuickTime Player, VLC and every browser-free player open without
//! extra software. The board's HTML5 viewer records only in Chrome (WebM);
//! this works the same on every board the console can show.
//!
//! The UI hands over a copy of the picture whenever it changed (at most
//! `FPS` times a second); a worker thread encodes it as JPEG and appends it
//! to the file. Each frame lasts until the next one arrives, so a still
//! screen costs nothing. The movie index (`moov`) is written when recording
//! stops.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Frames a second at most.
pub const FPS: u32 = 10;
/// A recording stops by itself at this size (32-bit chunk offsets) …
const MAX_BYTES: u64 = 2 << 30;
/// … or after this long.
pub const MAX_LENGTH: Duration = Duration::from_secs(2 * 60 * 60);
const TIMESCALE: u32 = 1000;

/// One picture for the recorder.
struct Frame {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    at: Instant,
}

enum Job {
    Frame(Frame),
    Stop(Instant),
}

/// What the toolbar shows while recording, and the result when it ends.
#[derive(Default, Clone)]
pub struct Progress {
    pub frames: u32,
    pub bytes: u64,
    pub finished: Option<Result<String, String>>,
}

pub struct Recorder {
    tx: SyncSender<Job>,
    pub started: Instant,
    pub path: PathBuf,
    pub progress: Arc<Mutex<Progress>>,
    last_generation: u64,
    last_sent: Option<Instant>,
    stopping: bool,
}

impl Recorder {
    /// Starts a recording into the Movies folder (else Pictures, Desktop,
    /// home): `kvm_<host>_<date>.mov`.
    pub fn start(host: &str) -> Result<Recorder, String> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = ["Movies", "Videos", "Pictures", "Desktop"]
            .iter()
            .map(|d| home.join(d))
            .find(|d| d.is_dir())
            .unwrap_or(home);
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = dir.join(format!("kvm_{}_{}.mov", host.replace(['.', ':', '/'], "-"), stamp));
        Recorder::start_at(path)
    }

    pub fn start_at(path: PathBuf) -> Result<Recorder, String> {
        let file = File::create(&path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        let (tx, rx) = sync_channel::<Job>(3);
        let progress = Arc::new(Mutex::new(Progress::default()));
        let p = progress.clone();
        let shown = path.display().to_string();
        std::thread::Builder::new()
            .name("kvm-recorder".into())
            .spawn(move || {
                let result = encode(file, rx, &p).map(|_| shown);
                if let Ok(mut g) = p.lock() {
                    g.finished = Some(result);
                }
            })
            .map_err(|e| format!("cannot start the recorder: {e}"))?;
        Ok(Recorder { tx, started: Instant::now(), path, progress, last_generation: u64::MAX, last_sent: None, stopping: false })
    }

    /// Hands over the picture when it changed and the last frame is at
    /// least 1/FPS old. `picture` is only called when a frame is taken.
    pub fn offer(&mut self, generation: u64, picture: impl FnOnce() -> Option<(usize, usize, Vec<u8>)>) {
        if self.stopping || generation == self.last_generation {
            return;
        }
        let now = Instant::now();
        if self.last_sent.is_some_and(|t| now.duration_since(t) < Duration::from_millis(1000 / FPS as u64)) {
            return;
        }
        let Some((width, height, rgba)) = picture() else { return };
        if width == 0 || height == 0 || rgba.len() < width * height * 4 {
            return;
        }
        match self.tx.try_send(Job::Frame(Frame { width, height, rgba, at: now })) {
            // A busy encoder skips this picture; the next change is taken.
            Ok(()) | Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => self.stopping = true,
        }
        self.last_generation = generation;
        self.last_sent = Some(now);
    }

    /// Ends the recording; the file is complete once `progress.finished`
    /// is set (a moment later).
    pub fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            let _ = self.tx.send(Job::Stop(Instant::now()));
        }
    }

    pub fn stopping(&self) -> bool {
        self.stopping
    }

    /// True when it should stop by itself (too long or too big).
    pub fn over_limit(&self) -> bool {
        self.started.elapsed() >= MAX_LENGTH || self.progress.lock().map(|p| p.bytes >= MAX_BYTES).unwrap_or(false)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The worker: JPEG-encodes frames into `mdat`, then writes the index.
fn encode(file: File, rx: Receiver<Job>, progress: &Mutex<Progress>) -> Result<(), String> {
    let mut out = BufWriter::new(file);
    let io = |e: std::io::Error| format!("recording failed: {e}");
    // ftyp + mdat header (size patched at the end).
    out.write_all(&atom(b"ftyp", &[b"qt  ".as_slice(), &0x0200u32.to_be_bytes(), b"qt  "].concat())).map_err(io)?;
    let mdat_at = out.stream_position().map_err(io)?;
    out.write_all(&[0, 0, 0, 0]).map_err(io)?;
    out.write_all(b"mdat").map_err(io)?;
    let mut pos = mdat_at + 8;

    let mut size: Option<(usize, usize)> = None;
    let mut offsets: Vec<u32> = Vec::new();
    let mut sizes: Vec<u32> = Vec::new();
    let mut times: Vec<Instant> = Vec::new();
    let mut end: Option<Instant> = None;
    while let Ok(job) = rx.recv() {
        let frame = match job {
            Job::Frame(f) => f,
            Job::Stop(t) => {
                end = Some(t);
                break;
            }
        };
        let (w, h) = *size.get_or_insert((frame.width, frame.height));
        let jpeg = jpeg_of(&frame, w, h)?;
        if pos + jpeg.len() as u64 >= MAX_BYTES {
            end = Some(frame.at);
            break;
        }
        out.write_all(&jpeg).map_err(io)?;
        offsets.push(pos as u32);
        sizes.push(jpeg.len() as u32);
        times.push(frame.at);
        pos += jpeg.len() as u64;
        if let Ok(mut p) = progress.lock() {
            p.frames = sizes.len() as u32;
            p.bytes = pos;
        }
    }
    let Some((w, h)) = size else {
        // Nothing was recorded: leave no empty movie behind.
        drop(out);
        return Err("nothing was recorded (the picture did not change)".into());
    };
    let end = end.unwrap_or_else(Instant::now);
    let durations = frame_durations(&times, end);
    let moov = moov(w as u32, h as u32, &durations, &sizes, &offsets);
    out.write_all(&moov).map_err(io)?;
    // Patch the mdat size.
    let mdat_len = pos - mdat_at;
    out.seek(SeekFrom::Start(mdat_at)).map_err(io)?;
    out.write_all(&(mdat_len as u32).to_be_bytes()).map_err(io)?;
    out.flush().map_err(io)?;
    Ok(())
}

/// Each frame lasts until the next one (the last until `end`), in ms; never 0.
fn frame_durations(times: &[Instant], end: Instant) -> Vec<u32> {
    times
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let next = times.get(i + 1).copied().unwrap_or(end.max(*t));
            (next.duration_since(*t).as_millis() as u32).max(1)
        })
        .collect()
}

/// JPEG at the recording's size (a picture of another size, e.g. after the
/// server switched resolution, is scaled to fit).
fn jpeg_of(f: &Frame, w: usize, h: usize) -> Result<Vec<u8>, String> {
    let mut rgb: Vec<u8> = Vec::with_capacity(f.width * f.height * 3);
    for px in f.rgba[..f.width * f.height * 4].chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut img = image::RgbImage::from_raw(f.width as u32, f.height as u32, rgb).ok_or("bad picture size")?;
    if (f.width, f.height) != (w, h) {
        img = image::imageops::resize(&img, w as u32, h as u32, image::imageops::FilterType::Triangle);
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode_image(&img)
        .map_err(|e| format!("JPEG: {e}"))?;
    Ok(jpeg)
}

fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

fn be32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

fn matrix() -> Vec<u8> {
    MATRIX.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// The movie index for one Motion-JPEG video track.
fn moov(w: u32, h: u32, durations: &[u32], sizes: &[u32], offsets: &[u32]) -> Vec<u8> {
    let total: u32 = durations.iter().sum();
    let mut mvhd = vec![0u8; 4]; // version, flags
    mvhd.extend(be32(0)); // created
    mvhd.extend(be32(0)); // modified
    mvhd.extend(be32(TIMESCALE));
    mvhd.extend(be32(total));
    mvhd.extend(be32(0x10000)); // rate 1.0
    mvhd.extend([0x01, 0x00]); // volume 1.0
    mvhd.extend([0u8; 10]);
    mvhd.extend(matrix());
    mvhd.extend([0u8; 24]); // preview, poster, selection, current time
    mvhd.extend(be32(2)); // next track id

    let mut tkhd = vec![0, 0, 0, 0x0F]; // enabled, in movie, preview, poster
    tkhd.extend(be32(0));
    tkhd.extend(be32(0));
    tkhd.extend(be32(1)); // track id
    tkhd.extend(be32(0));
    tkhd.extend(be32(total));
    tkhd.extend([0u8; 8]);
    tkhd.extend([0u8; 2]); // layer
    tkhd.extend([0u8; 2]); // alternate group
    tkhd.extend([0u8; 2]); // volume (video: 0)
    tkhd.extend([0u8; 2]);
    tkhd.extend(matrix());
    tkhd.extend(be32(w << 16));
    tkhd.extend(be32(h << 16));

    let mut mdhd = vec![0u8; 4];
    mdhd.extend(be32(0));
    mdhd.extend(be32(0));
    mdhd.extend(be32(TIMESCALE));
    mdhd.extend(be32(total));
    mdhd.extend([0u8; 2]); // language
    mdhd.extend([0u8; 2]); // quality

    let hdlr = |kind: &[u8; 4], sub: &[u8; 4], name: &str| {
        let mut b = vec![0u8; 4];
        b.extend_from_slice(kind);
        b.extend_from_slice(sub);
        b.extend([0u8; 12]); // manufacturer, flags, mask
        b.push(name.len() as u8);
        b.extend_from_slice(name.as_bytes());
        atom(b"hdlr", &b)
    };

    let vmhd = atom(b"vmhd", &[0, 0, 0, 1, 0, 0x40, 0, 0x80, 0, 0x80, 0, 0x80]);
    let dref = atom(b"dref", &[[0u8; 4].as_slice(), &be32(1), &atom(b"alis", &[0, 0, 0, 1])].concat());
    let dinf = atom(b"dinf", &dref);

    let mut entry = vec![0u8; 6]; // reserved
    entry.extend([0, 1]); // data reference index
    entry.extend([0u8; 4]); // version, revision
    entry.extend([0u8; 4]); // vendor
    entry.extend(be32(0)); // temporal quality
    entry.extend(be32(512)); // spatial quality (normal)
    entry.extend((w as u16).to_be_bytes());
    entry.extend((h as u16).to_be_bytes());
    entry.extend(be32(72 << 16));
    entry.extend(be32(72 << 16));
    entry.extend(be32(0)); // data size
    entry.extend([0, 1]); // frames per sample
    let name = b"Photo - JPEG";
    let mut compressor = [0u8; 32];
    compressor[0] = name.len() as u8;
    compressor[1..=name.len()].copy_from_slice(name);
    entry.extend(compressor);
    entry.extend([0, 24]); // depth
    entry.extend([0xFF, 0xFF]); // no color table
    let stsd = atom(b"stsd", &[[0u8; 4].as_slice(), &be32(1), &atom(b"jpeg", &entry)].concat());

    // Durations, run-length coded.
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for d in durations {
        match runs.last_mut() {
            Some((n, v)) if v == d => *n += 1,
            _ => runs.push((1, *d)),
        }
    }
    let mut stts = vec![0u8; 4];
    stts.extend(be32(runs.len() as u32));
    for (n, d) in &runs {
        stts.extend(be32(*n));
        stts.extend(be32(*d));
    }
    let stsc = [[0u8; 4].as_slice(), &be32(1), &be32(1), &be32(1), &be32(1)].concat();
    let mut stsz = vec![0u8; 4];
    stsz.extend(be32(0));
    stsz.extend(be32(sizes.len() as u32));
    sizes.iter().for_each(|s| stsz.extend(be32(*s)));
    let mut stco = vec![0u8; 4];
    stco.extend(be32(offsets.len() as u32));
    offsets.iter().for_each(|o| stco.extend(be32(*o)));
    let stbl = atom(
        b"stbl",
        &[stsd, atom(b"stts", &stts), atom(b"stsc", &stsc), atom(b"stsz", &stsz), atom(b"stco", &stco)].concat(),
    );
    let minf = atom(b"minf", &[vmhd, hdlr(b"dhlr", b"alis", "Data Handler"), dinf, stbl].concat());
    let mdia = atom(b"mdia", &[atom(b"mdhd", &mdhd), hdlr(b"mhlr", b"vide", "Video Handler"), minf].concat());
    let trak = atom(b"trak", &[atom(b"tkhd", &tkhd), mdia].concat());
    atom(b"moov", &[atom(b"mvhd", &mvhd), trak].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, shade: u8) -> (usize, usize, Vec<u8>) {
        let mut v = vec![0u8; w * h * 4];
        for (i, px) in v.chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[shade, (i % 251) as u8, 255 - shade, 255]);
        }
        (w, h, v)
    }

    /// Records three frames (one of another size) and checks the file's
    /// layout: ftyp, mdat holding the JPEGs, moov with three samples.
    #[test]
    fn records_a_playable_movie() {
        let path = std::env::var_os("KVM_TEST_MOV")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join(format!("kvm-record-test-{}.mov", std::process::id())));
        let mut r = Recorder::start_at(path.clone()).unwrap();
        for (g, (w, h, shade)) in [(64, 48, 10u8), (64, 48, 200), (80, 60, 90)].into_iter().enumerate() {
            r.offer(g as u64, || Some(picture(w, h, shade)));
            std::thread::sleep(Duration::from_millis(120));
            r.last_sent = None; // the next picture is taken right away
        }
        r.stop();
        let t = Instant::now();
        let result = loop {
            if let Some(f) = r.progress.lock().unwrap().finished.clone() {
                break f;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "recorder did not finish");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(result.is_ok(), "{result:?}");
        let b = std::fs::read(&path).unwrap();
        assert_eq!(&b[4..8], b"ftyp");
        let mdat = u32::from_be_bytes(b[20..24].try_into().unwrap()) as usize;
        assert_eq!(&b[24..28], b"mdat");
        assert_eq!(&b[28..30], &[0xFF, 0xD8], "first sample is a JPEG");
        assert_eq!(&b[20 + mdat + 4..20 + mdat + 8], b"moov");
        assert_eq!(20 + mdat + u32::from_be_bytes(b[20 + mdat..20 + mdat + 4].try_into().unwrap()) as usize, b.len());
        let stsz = b.windows(4).position(|w| w == b"stsz").unwrap();
        assert_eq!(u32::from_be_bytes(b[stsz + 12..stsz + 16].try_into().unwrap()), 3);
        if std::env::var_os("KVM_TEST_MOV").is_none() {
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn durations_run_until_the_next_frame() {
        let t = Instant::now();
        let times = [t, t + Duration::from_millis(100), t + Duration::from_millis(350)];
        assert_eq!(frame_durations(&times, t + Duration::from_millis(1350)), vec![100, 250, 1000]);
        assert_eq!(frame_durations(&[t], t), vec![1]);
    }
}
