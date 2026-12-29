use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

/// Gives a file another name on the same drive without ever replacing a file that is there.
/// Fails with [`io::ErrorKind::CrossesDevices`] when `to` is on another drive.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => return remove_original(from, to),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {}
    }
    // Other drives and drives without hard links, such as most USB sticks.
    if to.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Writes a file so that after a crash or a power cut it is either the old or the new one.
pub fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(name);
    let result = write_synced(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Finishes a move. When the original cannot go, the new file goes, so there is still one.
pub fn remove_original(from: &Path, to: &Path) -> io::Result<()> {
    fs::remove_file(from).inspect_err(|_| {
        if from.exists() {
            let _ = fs::remove_file(to);
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::thread;

    use super::*;

    #[test]
    fn two_files_never_take_the_same_name() {
        let dir = tempfile::tempdir().unwrap();
        for round in 0..200 {
            let target = dir.path().join(format!("{round}.mp4"));
            let start = Barrier::new(2);
            let won = thread::scope(|scope| {
                let files = ["a", "b"].map(|name| {
                    let file = dir.path().join(format!("{round}.{name}"));
                    fs::write(&file, name).unwrap();
                    file
                });
                files
                    .map(|file| {
                        let (start, target) = (&start, &target);
                        scope.spawn(move || {
                            start.wait();
                            (rename_new(&file, target).is_ok(), file)
                        })
                    })
                    .map(|thread| thread.join().unwrap())
            });
            assert_eq!(won.iter().filter(|(won, _)| *won).count(), 1);
            assert!(won.iter().all(|(won, file)| *won != file.exists()));
        }
    }
}
