//! One lazy decoder worker. GL objects never cross the thread boundary.
use image::{ImageDecoder, ImageFormat, ImageReader};
use smithay::reexports::calloop::LoopSignal;
use std::{
    collections::HashMap,
    fs::{Metadata, OpenOptions},
    io::{Cursor, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

pub(super) const MAX_PATHS: usize = 8;
const MAX_FILE: usize = 32 * 1024 * 1024;
const MAX_ASSET: usize = 128 * 1024 * 1024;
const MAX_RETAINED: usize = 256 * 1024 * 1024;
static NEXT_ASSET: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    device: u64,
    inode: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}
impl From<&Metadata> for Signature {
    fn from(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            size: m.len(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
        }
    }
}

#[derive(Default)]
pub(super) struct Budget(Arc<AtomicUsize>);
struct Lease {
    used: Arc<AtomicUsize>,
    bytes: usize,
}
impl Budget {
    fn reserve(&self, bytes: usize) -> Result<Lease, String> {
        let mut used = self.0.load(Ordering::Relaxed);
        loop {
            let next = used
                .checked_add(bytes)
                .filter(|n| *n <= MAX_RETAINED)
                .ok_or("Wallpaper decoded cache exceeds 256 MiB; use smaller images")?;
            match self
                .0
                .compare_exchange_weak(used, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => {
                    return Ok(Lease {
                        used: self.0.clone(),
                        bytes,
                    });
                }
                Err(current) => used = current,
            }
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}
pub(crate) struct DecodedWallpaper {
    pub id: u64,
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// Top-left origin, premultiplied RGBA8, suitable for Fourcc::Abgr8888.
    pub rgba: Vec<u8>,
    pub opaque: bool,
    signature: Signature,
    _lease: Lease,
}

pub(super) struct Job {
    pub path: PathBuf,
    pub generation: u64,
    pub previous: Option<Arc<DecodedWallpaper>>,
}
pub(super) struct Ready {
    pub generation: u64,
    pub result: Result<Arc<DecodedWallpaper>, String>,
}
#[derive(Default)]
struct Queue {
    desired: HashMap<PathBuf, u64>,
    jobs: HashMap<PathBuf, Job>,
    ready: HashMap<PathBuf, Ready>,
    stop: bool,
}
pub(super) struct Worker {
    shared: Arc<(Mutex<Queue>, Condvar)>,
}
impl Worker {
    pub fn new(wake: LoopSignal) -> Result<Self, String> {
        let shared = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name("lingxi-wallpaper".into())
            .spawn(move || {
                let budget = Budget::default();
                loop {
                    let job = {
                        let (lock, changed) = &*thread_shared;
                        let mut queue = lock.lock().unwrap();
                        while queue.jobs.is_empty() && !queue.stop {
                            queue = changed.wait(queue).unwrap();
                        }
                        if queue.stop {
                            return;
                        }
                        let path = queue.jobs.keys().min().unwrap().clone();
                        queue.jobs.remove(&path).unwrap()
                    };
                    let result = decode(&job.path, job.previous.as_ref(), &budget);
                    let mut queue = thread_shared.0.lock().unwrap();
                    if queue.stop {
                        return;
                    }
                    if queue.desired.get(&job.path) == Some(&job.generation) {
                        queue.ready.insert(
                            job.path,
                            Ready {
                                generation: job.generation,
                                result,
                            },
                        );
                        // Wake while holding the mutex: a draining main thread then
                        // observes either this result or a subsequent wake.
                        wake.wakeup();
                    }
                }
            })
            .map_err(|error| format!("Cannot start wallpaper loader: {error}"))?;
        Ok(Self { shared })
    }
    pub fn configure(&self, desired: HashMap<PathBuf, u64>, jobs: Vec<Job>) {
        assert!(desired.len() <= MAX_PATHS);
        let mut queue = self.shared.0.lock().unwrap();
        queue
            .jobs
            .retain(|path, job| desired.get(path) == Some(&job.generation));
        queue
            .ready
            .retain(|path, ready| desired.get(path) == Some(&ready.generation));
        queue.desired = desired;
        for job in jobs {
            queue.jobs.insert(job.path.clone(), job);
        }
        self.shared.1.notify_one();
    }
    pub fn drain(&self) -> HashMap<PathBuf, Ready> {
        std::mem::take(&mut self.shared.0.lock().unwrap().ready)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let mut queue = self.shared.0.lock().unwrap();
        queue.stop = true;
        queue.jobs.clear();
        queue.ready.clear();
        self.shared.1.notify_one();
        // Do not wait for storage (e.g. an unresponsive network mount) at shutdown.
        // The detached worker exits after its bounded in-flight decode returns.
    }
}

fn decode(
    path: &Path,
    previous: Option<&Arc<DecodedWallpaper>>,
    budget: &Budget,
) -> Result<Arc<DecodedWallpaper>, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("Wallpaper must be a regular file".into());
    }
    if metadata.len() > MAX_FILE as u64 {
        return Err("Wallpaper file exceeds 32 MiB".into());
    }
    let signature = Signature::from(&metadata);
    if let Some(previous) = previous.filter(|p| p.signature == signature) {
        return Ok(previous.clone());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.by_ref()
        .take((MAX_FILE + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_FILE {
        return Err("Wallpaper file exceeds 32 MiB".into());
    }
    let after = file.metadata().map_err(|error| error.to_string())?;
    let current = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if Signature::from(&after) != signature || Signature::from(&current) != signature {
        return Err("Wallpaper changed while reading; reload to retry".into());
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return Err("Wallpaper must be PNG or JPEG".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(MAX_ASSET as u64);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|error| error.to_string())?;
    let (width, height) = decoder.dimensions();
    let count = lingxi_image::image_bytes(width, height).map_err(|error| error.to_string())?;
    if decoder.total_bytes() > MAX_ASSET as u64 {
        return Err("Wallpaper decoded image exceeds 128 MiB".into());
    }
    let lease = budget.reserve(count)?;
    let orientation = decoder.orientation().map_err(|error| error.to_string())?;
    let mut decoded =
        image::DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    decoded.apply_orientation(orientation);
    let pixels = decoded.into_rgba8();
    let (width, height) = pixels.dimensions();
    let mut rgba = pixels.into_raw();
    let mut opaque = true;
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        opaque &= alpha == 255;
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    Ok(Arc::new(DecodedWallpaper {
        id: NEXT_ASSET.fetch_add(1, Ordering::Relaxed),
        path: path.to_owned(),
        width,
        height,
        rgba,
        opaque,
        signature,
        _lease: lease,
    }))
}

#[cfg(test)]
#[path = "wallpaper_loader_tests.rs"]
pub(super) mod tests;
