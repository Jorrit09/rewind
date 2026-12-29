use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::thread;

use image::ImageFormat;
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

/// Decoded pictures kept for scrolling back; a poster takes about 700 KB, a hover strip 1.7 MB.
const KEEP: usize = 96;
const DECODER_THREAD: &str = "pictures";

pub type Decoded = Option<SharedPixelBuffer<Rgb8Pixel>>;
pub type Arrival = Box<dyn Fn(PathBuf, Decoded) + Send>;

/// Pictures decoded on their own thread, asked for only when they come into view.
pub struct Pictures {
    kept: RefCell<HashMap<PathBuf, (Image, u64)>>,
    uses: Cell<u64>,
    waiting: RefCell<HashSet<PathBuf>>,
    missing: RefCell<HashSet<PathBuf>>,
    requests: Option<Sender<PathBuf>>,
}

impl Pictures {
    pub fn start(arrived: Arrival) -> Self {
        let (requests, wanted) = mpsc::channel::<PathBuf>();
        let spawned = thread::Builder::new()
            .name(DECODER_THREAD.to_owned())
            .spawn(move || {
                for path in wanted {
                    let decoded = decode(&path);
                    arrived(path, decoded);
                }
            });
        let requests = match spawned {
            Ok(_) => Some(requests),
            Err(error) => {
                tracing::error!("cannot start the picture thread: {error}");
                None
            }
        };
        Self {
            kept: RefCell::default(),
            uses: Cell::new(0),
            waiting: RefCell::default(),
            missing: RefCell::default(),
            requests,
        }
    }

    /// The picture if it is decoded; otherwise asks for it and gives an empty image for now.
    pub fn get(&self, path: &Path) -> Image {
        let use_count = self.next_use();
        if let Some((image, used)) = self.kept.borrow_mut().get_mut(path) {
            *used = use_count;
            return image.clone();
        }
        if !self.missing.borrow().contains(path)
            && self.waiting.borrow_mut().insert(path.to_owned())
            && let Some(requests) = &self.requests
        {
            let _ = requests.send(path.to_owned());
        }
        Image::default()
    }

    pub fn arrived(&self, path: PathBuf, decoded: Decoded) {
        self.waiting.borrow_mut().remove(&path);
        let Some(buffer) = decoded else {
            self.missing.borrow_mut().insert(path);
            return;
        };
        let mut kept = self.kept.borrow_mut();
        if kept.len() >= KEEP
            && let Some(oldest) = kept
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(path, _)| path.clone())
        {
            kept.remove(&oldest);
        }
        kept.insert(path, (Image::from_rgb8(buffer), self.next_use()));
    }

    fn next_use(&self) -> u64 {
        let use_count = self.uses.get() + 1;
        self.uses.set(use_count);
        use_count
    }

    /// Forgets which pictures were missing, so they are asked for again; gives their files.
    pub fn retry(&self) -> Vec<PathBuf> {
        self.missing.borrow_mut().drain().collect()
    }
}

pub fn decode(path: &Path) -> Decoded {
    let data = std::fs::read(path).ok()?;
    let picture = image::load_from_memory_with_format(&data, ImageFormat::Jpeg)
        .ok()?
        .into_rgb8();
    Some(SharedPixelBuffer::clone_from_slice(
        picture.as_raw(),
        picture.width(),
        picture.height(),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;

    type Arrived = Arc<Mutex<Vec<(PathBuf, bool)>>>;

    fn pictures() -> (Pictures, Arrived) {
        let arrived = Arrived::default();
        let sink = arrived.clone();
        let posters = Pictures::start(Box::new(move |path, decoded| {
            sink.lock().unwrap().push((path, decoded.is_some()));
        }));
        (posters, arrived)
    }

    fn wait_for(arrived: &Arrived, count: usize) -> Vec<(PathBuf, bool)> {
        let start = Instant::now();
        while arrived.lock().unwrap().len() < count && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(5));
        }
        arrived.lock().unwrap().clone()
    }

    fn jpeg(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        image::RgbImage::from_pixel(16, 9, image::Rgb([200, 10, 10]))
            .save_with_format(&path, ImageFormat::Jpeg)
            .unwrap();
        path
    }

    #[test]
    fn a_picture_is_asked_for_once_and_then_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = jpeg(dir.path(), "a.jpg");
        let (pictures, arrived) = pictures();
        assert_eq!(pictures.get(&path).size().width, 0);
        assert_eq!(pictures.get(&path).size().width, 0);
        let decoded = wait_for(&arrived, 1);
        assert_eq!(decoded, vec![(path.clone(), true)]);
        let (path, _) = decoded.into_iter().next().unwrap();
        let buffer = decode(&path);
        pictures.arrived(path.clone(), buffer);
        assert_eq!(pictures.get(&path).size().width, 16);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(arrived.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_missing_picture_is_asked_for_again_only_after_a_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("later.jpg");
        let (pictures, arrived) = pictures();
        pictures.get(&path);
        assert_eq!(wait_for(&arrived, 1), vec![(path.clone(), false)]);
        pictures.arrived(path.clone(), None);
        pictures.get(&path);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(arrived.lock().unwrap().len(), 1);
        jpeg(dir.path(), "later.jpg");
        assert_eq!(pictures.retry(), vec![path.clone()]);
        assert!(pictures.retry().is_empty());
        pictures.get(&path);
        assert_eq!(wait_for(&arrived, 2)[1], (path, true));
    }

    #[test]
    fn only_the_most_recently_used_pictures_are_kept() {
        let (pictures, _) = pictures();
        let pixel = || Some(SharedPixelBuffer::<Rgb8Pixel>::new(1, 1));
        let first = PathBuf::from("first.jpg");
        pictures.arrived(first.clone(), pixel());
        for index in 1..KEEP {
            pictures.arrived(PathBuf::from(format!("{index}.jpg")), pixel());
        }
        pictures.get(&first);
        pictures.arrived(PathBuf::from("new.jpg"), pixel());
        let kept = pictures.kept.borrow();
        assert_eq!(kept.len(), KEEP);
        assert!(kept.contains_key(&first));
        assert!(!kept.contains_key(Path::new("1.jpg")));
    }

    #[test]
    fn a_file_that_is_not_a_jpeg_decodes_to_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.jpg");
        std::fs::write(&path, b"not a picture").unwrap();
        assert!(decode(&path).is_none());
        assert!(decode(&dir.path().join("gone.jpg")).is_none());
    }
}
