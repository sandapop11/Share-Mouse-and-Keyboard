//! Fetching copied files into a folder, for systems where the clipboard can't hold files
//! that are still on another computer.

use crate::transfer::{Fail, List, Remote, CHUNK};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Copies up to this size are fetched right away; bigger ones wait for the user.
pub const AUTOMATIC_MAX: u64 = 100 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    /// Too big to fetch without asking.
    Waiting,
    Running,
    /// On the clipboard.
    Done,
}

/// The latest files announced by another computer.
#[derive(Clone)]
pub struct Fetch {
    pub remote: Arc<Remote>,
    pub list: Arc<List>,
    pub stage: Stage,
    pub received: Arc<AtomicU64>,
    pub cancel: Arc<AtomicBool>,
}

impl Fetch {
    pub fn new(remote: Arc<Remote>, list: Arc<List>) -> Self {
        Self {
            remote,
            list,
            stage: Stage::Waiting,
            received: Arc::new(AtomicU64::new(0)),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Write everything below `dir`; returns the copied files and folders themselves,
    /// without what is inside them.
    pub fn run(&self, dir: &Path) -> Result<Vec<PathBuf>, String> {
        let mut top = Vec::new();
        let mut folders = Vec::new();
        for (i, e) in self.list.entries.iter().enumerate() {
            let path = e.rel.split('\\').fold(dir.to_path_buf(), |p, part| p.join(part));
            if !e.rel.contains('\\') {
                top.push(path.clone());
            }
            let fail = |x: std::io::Error| format!("can't write {}: {x}", path.display());
            if e.dir {
                fs::create_dir_all(&path).map_err(fail)?;
                folders.push((path, e.modified()));
                continue;
            }
            // `create_new`: two copied files with the same name must not overwrite each other.
            let mut f = File::create_new(&path).map_err(fail)?;
            let mut at = 0;
            while at < e.size {
                if self.cancel.load(Ordering::SeqCst) {
                    return Err("cancelled".into());
                }
                let data = self.remote.read(&self.list, i as u32, at, CHUNK).map_err(|x: Fail| x.to_string())?;
                if data.is_empty() {
                    return Err(format!("{} ended early", e.rel));
                }
                f.write_all(&data).map_err(fail)?;
                at += data.len() as u64;
                self.received.fetch_add(data.len() as u64, Ordering::SeqCst);
            }
            let _ = f.set_modified(e.modified());
        }
        // Last, because adding files changes a folder's date.
        for (path, t) in folders.into_iter().rev() {
            let _ = File::open(path).and_then(|f| f.set_modified(t));
        }
        Ok(top)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::{tests as t, Share};

    #[test]
    fn fetched_files_match() {
        let (src, dst) = (t::TempDir::new(), t::TempDir::new());
        let roots = t::sample(&src.0);
        let share = Arc::new(Share::default());
        let id = share.offer(roots.clone());
        let addr = t::serve(share, Arc::new(AtomicBool::new(true)));
        let remote = Arc::new(Remote::new("PC".into(), addr, t::KEY, id));
        let list = remote.list().unwrap().0;
        let f = Fetch::new(remote, list.clone());
        let top = f.run(&dst.0).unwrap();
        assert_eq!(top.len(), roots.len());
        assert_eq!(f.received.load(Ordering::SeqCst), list.bytes());
        for e in &list.entries {
            let at = |d: &Path| e.rel.split('\\').fold(d.to_path_buf(), |p, part| p.join(part));
            let (a, b) = (at(&src.0), at(&dst.0));
            assert_eq!(b.is_dir(), e.dir);
            if !e.dir {
                assert!(fs::read(&a).unwrap() == fs::read(&b).unwrap(), "{}", e.rel);
                let date = |p: &Path| {
                    let t = fs::metadata(p).unwrap().modified().unwrap();
                    t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
                };
                assert_eq!(date(&a), date(&b), "{}", e.rel);
            }
        }
        f.cancel.store(true, Ordering::SeqCst);
        let again = t::TempDir::new();
        assert_eq!(f.run(&again.0).unwrap_err(), "cancelled");
    }
}
