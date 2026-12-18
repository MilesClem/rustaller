//! OpenRC feeds the Live worker's combined stdout/stderr to this process.
//! Keep two bounded segments in RAM. Never block installation on a full log volume.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const SEGMENT: usize = 1024 * 1024;

pub fn run() -> io::Result<()> {
    if crate::fsutil::effective_uid() != 0
        || !fs::read_to_string("/proc/cmdline")?
            .split_whitespace()
            .any(|arg| arg == "rustaller_live=1")
    {
        return Err(io::Error::other("Live log requires the private RAM boot"));
    }
    let mut input = io::stdin().lock();
    if let Err(error) = record(&mut input, Path::new("/var/log")) {
        // Closing the reader early would deliver SIGPIPE to the installer.
        eprintln!("Live log unavailable: {error}");
        io::copy(&mut input, &mut io::sink())?;
    }
    Ok(())
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

fn record(input: &mut impl Read, dir: &Path) -> io::Result<()> {
    let path = dir.join("rustaller.log");
    let previous = dir.join("rustaller.log.1");
    let mut file = open(&path)?;
    let mut remaining = SEGMENT;
    let mut buffer = [0u8; 8192];
    loop {
        let n = match input.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n > remaining {
            fs::rename(&path, &previous)?;
            file = open(&path)?;
            remaining = SEGMENT;
        }
        file.write_all(&buffer[..n])?;
        remaining -= n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Scratch;
    use std::os::unix::fs::{MetadataExt, symlink};

    #[test]
    fn private_log_keeps_two_bounded_segments_and_the_final_error() {
        let root = Scratch::new("log-rotation");
        let mut bytes = vec![b'x'; 3 * SEGMENT];
        let last = b"rustaller-worker: failed\n";
        bytes.extend_from_slice(last);
        record(&mut bytes.as_slice(), &root.0).unwrap();
        assert_eq!(fs::read(root.0.join("rustaller.log")).unwrap(), last);
        for name in ["rustaller.log", "rustaller.log.1"] {
            let metadata = fs::metadata(root.0.join(name)).unwrap();
            assert_eq!(metadata.mode() & 0o777, 0o600);
            assert!(metadata.len() <= SEGMENT as u64);
        }
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 2);
    }

    #[test]
    fn refuses_existing_paths_including_symlinks() {
        let root = Scratch::new("log-symlink");
        symlink("other", root.0.join("rustaller.log")).unwrap();
        assert!(record(&mut &b"data"[..], &root.0).is_err());
        assert!(!root.0.join("other").exists());
    }
}
