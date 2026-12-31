//! PC のフォルダを、実機の SD カードの代わりにする。

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use umbra_hal::{Stat, Storage};

pub struct DiskStorage {
    root: PathBuf,
}

impl DiskStorage {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn full_path(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }
}

impl Storage for DiskStorage {
    type Error = io::Error;

    fn stat(&mut self, path: &str) -> io::Result<Option<Stat>> {
        let metadata = match fs::metadata(self.full_path(path)) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let modified = metadata.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default();
        Ok(Some(Stat { len: metadata.len(), modified: modified.as_nanos() as u64 }))
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> io::Result<()> {
        for entry in fs::read_dir(self.full_path(dir))? {
            let entry = entry?;
            // リンク先のないリンクと、UTF-8 でない名前は出さない
            if let (Ok(metadata), Some(name)) =
                (fs::metadata(entry.path()), entry.file_name().to_str())
            {
                each(name, metadata.is_dir());
            }
        }
        Ok(())
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut file = File::open(self.full_path(path))?;
        file.seek(SeekFrom::Start(offset))?;
        file.read(buf)
    }

    fn create(&mut self, path: &str) -> io::Result<bool> {
        match File::create_new(self.full_path(path)) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn append(&mut self, path: &str, data: &[u8]) -> io::Result<()> {
        let mut file = File::options().append(true).create(true).open(self.full_path(path))?;
        file.write_all(data)?;
        file.sync_all()
    }

    fn replace(&mut self, path: &str, data: &[&[u8]]) -> io::Result<()> {
        let path = self.full_path(path);
        // リンクそのものではなく、リンク先を書き換える
        let path = fs::canonicalize(&path).unwrap_or(path);
        let dir = path.parent().unwrap_or(Path::new("/"));
        fs::create_dir_all(dir)?;
        let temporary = dir.join(".umbra-tmp");
        let mut file = File::create(&temporary)?;
        if let Ok(metadata) = fs::metadata(&path) {
            file.set_permissions(metadata.permissions())?;
        }
        for part in data {
            file.write_all(part)?;
        }
        file.sync_all()?;
        fs::rename(&temporary, &path)?;
        File::open(dir)?.sync_all()
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<bool> {
        let (from, to) = (self.full_path(from), self.full_path(to));
        // リンク先のないリンクも、上書きしない
        if fs::symlink_metadata(&to).is_ok() {
            return Ok(false);
        }
        let folder = |path: &Path| path.parent().unwrap_or(Path::new("/")).to_owned();
        fs::create_dir_all(folder(&to))?;
        fs::rename(&from, &to)?;
        File::open(folder(&to))?.sync_all()?;
        File::open(folder(&from))?.sync_all()?;
        Ok(true)
    }

    fn replace_with(&mut self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (self.full_path(from), self.full_path(to));
        // リンクそのものではなく、リンク先を書き換える
        let to = fs::canonicalize(&to).unwrap_or(to);
        if let Ok(metadata) = fs::metadata(&to) {
            fs::set_permissions(&from, metadata.permissions())?;
        }
        let dir = to.parent().unwrap_or(Path::new("/"));
        fs::create_dir_all(dir)?;
        fs::rename(&from, &to)?;
        File::open(dir)?.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    #[test]
    fn replaces_files_in_place() {
        let root = std::env::temp_dir().join(format!("umbra-disk-{}", std::process::id()));
        let mut disk = DiskStorage::new(root.clone());
        disk.replace("日記/a.md", &["あ".as_bytes(), b"b"]).unwrap();
        assert_eq!(fs::read(root.join("日記/a.md")).unwrap(), "あb".as_bytes());
        fs::set_permissions(root.join("日記/a.md"), PermissionsExt::from_mode(0o600)).unwrap();
        symlink("日記/a.md", root.join("link.md")).unwrap();
        let before = disk.stat("日記/a.md").unwrap();
        disk.replace("link.md", &[b"new!"]).unwrap();
        assert_ne!(disk.stat("日記/a.md").unwrap(), before);
        assert!(fs::symlink_metadata(root.join("link.md")).unwrap().is_symlink());
        let mode = fs::metadata(root.join("日記/a.md")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        assert!(!disk.create("日記/a.md").unwrap());

        let before = disk.stat("日記/a.md").unwrap();
        assert!(disk.rename("日記/a.md", ".trash/日記/a.md").unwrap());
        assert_eq!(disk.stat(".trash/日記/a.md").unwrap(), before);
        assert_eq!(disk.stat("日記/a.md").unwrap(), None);
        assert!(!disk.rename(".trash/日記/a.md", "link.md").unwrap());
        assert!(disk.rename("none", "other").is_err());
        assert!(disk.rename(".trash/日記/a.md", "日記/a.md").unwrap());
        fs::remove_dir_all(root.join(".trash")).unwrap();
        assert_eq!(disk.stat("none").unwrap(), None);
        let mut names = Vec::new();
        disk.list("", &mut |name, folder| names.push((name.to_owned(), folder))).unwrap();
        names.sort();
        assert_eq!(names, [("link.md".into(), false), ("日記".into(), true)]);
        fs::remove_dir_all(root).unwrap();
    }
}
