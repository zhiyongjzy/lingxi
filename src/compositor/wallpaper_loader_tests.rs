use super::*;

pub(crate) struct Samples(PathBuf);
impl Samples {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let path = std::env::temp_dir().join(format!(
            "lingxi-wallpaper-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    pub fn png(&self, name: &str, color: [u8; 4]) -> PathBuf {
        let path = self.path(name);
        std::fs::write(
            &path,
            lingxi_image::Image::new(2, 2, color.repeat(4))
                .unwrap()
                .png()
                .unwrap(),
        )
        .unwrap();
        path
    }
}
impl Drop for Samples {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn decodes_png_premultiplies_alpha_and_reuses_unchanged_file() {
    let files = Samples::new();
    let path = files.png("alpha.png", [200, 100, 50, 128]);
    let budget = Budget::default();
    let a = decode(&path, None, &budget).unwrap();
    assert_eq!(a.rgba[..4], [100, 50, 25, 128]);
    assert!(!a.opaque);
    let b = decode(&path, Some(&a), &budget).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    files.png("alpha.png", [20, 30, 40, 255]);
    let c = decode(&path, Some(&a), &budget).unwrap();
    assert_ne!(a.id, c.id);
    assert_eq!(c.rgba[..4], [20, 30, 40, 255]);
    assert!(c.opaque);
}

fn jpeg() -> Vec<u8> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode(
            &[50, 100, 200].repeat(4),
            2,
            2,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    bytes
}
#[test]
fn decodes_jpeg_and_rejects_oversized_dimensions_before_pixels() {
    let files = Samples::new();
    let path = files.path("test.jpg");
    let mut bytes = jpeg();
    std::fs::write(&path, &bytes).unwrap();
    let image = decode(&path, None, &Budget::default()).unwrap();
    assert_eq!((image.width, image.height), (2, 2));
    assert!(image.opaque);
    // A valid JPEG header with a 6000x6000 frame implies 144MB RGBA.
    let sof = bytes.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    bytes[sof + 5..sof + 7].copy_from_slice(&6000u16.to_be_bytes());
    bytes[sof + 7..sof + 9].copy_from_slice(&6000u16.to_be_bytes());
    std::fs::write(&path, bytes).unwrap();
    assert!(decode(&path, None, &Budget::default()).is_err());
}
#[test]
fn rejects_corrupt_large_and_nonregular_files() {
    let files = Samples::new();
    let bad = files.path("bad.png");
    std::fs::write(&bad, b"broken PNG").unwrap();
    assert!(decode(&bad, None, &Budget::default()).is_err());
    let big = files.path("big.png");
    std::fs::File::create(&big)
        .unwrap()
        .set_len((MAX_FILE + 1) as u64)
        .unwrap();
    assert!(
        decode(&big, None, &Budget::default())
            .unwrap_err_text()
            .contains("32 MiB")
    );
    assert!(decode(&files.0, None, &Budget::default()).is_err());
    let fifo = files.path("fifo");
    let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path inside a unique temporary directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(decode(&fifo, None, &Budget::default()).is_err());
}
trait ErrorText {
    fn unwrap_err_text(self) -> String;
}
impl<T> ErrorText for Result<T, String> {
    fn unwrap_err_text(self) -> String {
        match self {
            Err(e) => e,
            Ok(_) => panic!("expected rejection"),
        }
    }
}
#[test]
fn budget_counts_shared_assets_and_releases_leases() {
    let budget = Budget::default();
    let a = budget.reserve(MAX_RETAINED).unwrap();
    assert!(budget.reserve(1).is_err());
    drop(a);
    assert!(budget.reserve(MAX_RETAINED).is_ok());
}
#[test]
fn worker_coalesces_and_discards_superseded_generations() {
    let event_loop = smithay::reexports::calloop::EventLoop::<()>::try_new().unwrap();
    let worker = Worker::new(event_loop.get_signal()).unwrap();
    // Configure without jobs so the actual worker is idle. These injected ready
    // events exercise invalidation independently of OS thread scheduling.
    let path = PathBuf::from("/test/a.png");
    worker.configure(HashMap::from([(path.clone(), 1)]), vec![]);
    worker.shared.0.lock().unwrap().ready.insert(
        path.clone(),
        Ready {
            generation: 1,
            result: Err("old error".into()),
        },
    );
    worker.configure(HashMap::from([(path.clone(), 2)]), vec![]);
    assert!(worker.drain().is_empty());
    worker.shared.0.lock().unwrap().ready.insert(
        path,
        Ready {
            generation: 2,
            result: Err("new error".into()),
        },
    );
    worker.configure(HashMap::new(), vec![]);
    assert!(worker.drain().is_empty());
}
