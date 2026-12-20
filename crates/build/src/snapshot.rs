//! Before and after images of every file each patch touches.
//!
//! `patch` records them as it goes, and `rebase` uses them as the base and
//! "theirs" of its three-way merge. They live at
//! `<root>/<NNNN>/{pre,post}/<path>`, with `<NNNN>/patch` holding the stamp
//! line so images from another series are never used.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::apply::{Planned, stamp_line};

/// Which side of a patch an image is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Pre,
    Post,
}

impl Stage {
    fn dir(self) -> &'static str {
        match self {
            Self::Pre => "pre",
            Self::Post => "post",
        }
    }
}

/// A snapshot store for one series on one Chromium version.
#[derive(Debug, Clone)]
pub struct Snapshots {
    root: PathBuf,
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> std::io::Error + '_ {
    move |e| std::io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// Rejects paths that could leave the store or the source tree.
fn check_rel(file: &str) -> std::io::Result<()> {
    let p = Path::new(file);
    let ok = !file.is_empty()
        && p.components().all(|c| matches!(c, std::path::Component::Normal(_)))
        && !file.contains('\0');
    if ok { Ok(()) } else { Err(std::io::Error::new(ErrorKind::InvalidInput, format!("unsafe path {file:?}"))) }
}

/// Reads a file, mapping "not found" to `None`.
///
/// # Errors
/// Any other I/O error.
pub fn read_opt(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(path)(e)),
    }
}

/// Writes `content` to `path` (creating directories), or removes `path` for `None`.
///
/// # Errors
/// I/O errors.
pub fn write_opt(path: &Path, content: Option<&[u8]>) -> std::io::Result<()> {
    match content {
        Some(bytes) => {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).map_err(io(dir))?;
            }
            fs::write(path, bytes).map_err(io(path))
        }
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io(path)(e)),
        },
    }
}

impl Snapshots {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn dir(&self, index: usize) -> PathBuf {
        self.root.join(format!("{index:04}"))
    }

    fn belongs(&self, index: usize, p: &Planned) -> std::io::Result<bool> {
        let path = self.dir(index).join("patch");
        Ok(read_opt(&path)?.is_some_and(|b| b == stamp_line(p).as_bytes()))
    }

    /// Whether `stage` of patch `index` is fully recorded for this patch.
    ///
    /// # Errors
    /// I/O errors.
    pub fn has(&self, index: usize, p: &Planned, stage: Stage) -> std::io::Result<bool> {
        Ok(self.belongs(index, p)? && self.dir(index).join(format!("{}.done", stage.dir())).is_file())
    }

    /// Records the current content of every file `p` touches in `src`.
    /// A complete `Pre` image is kept, since after an interrupted run the
    /// first recording is the true one. A `Pre` image of a file the patch
    /// creates is leftover from such a run and is dropped.
    ///
    /// # Errors
    /// I/O errors, or a path in the patch that could escape the tree.
    pub fn record(&self, index: usize, p: &Planned, src: &Path, stage: Stage) -> std::io::Result<()> {
        if stage == Stage::Pre {
            if self.has(index, p, Stage::Pre)? {
                if !self.pre_holds_a_created_file(index, p)? {
                    return Ok(());
                }
                write_opt(&self.dir(index).join(format!("{}.done", Stage::Pre.dir())), None)?;
            }
            for file in &p.creates {
                check_rel(file)?;
                if fs::symlink_metadata(src.join(file)).is_ok() {
                    return Ok(());
                }
            }
        }
        let dir = self.dir(index);
        if !self.belongs(index, p)? {
            match fs::remove_dir_all(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(io(&dir)(e)),
            }
            write_opt(&dir.join("patch"), Some(stamp_line(p).as_bytes()))?;
        }
        let done = dir.join(format!("{}.done", stage.dir()));
        write_opt(&done, None)?;
        for file in &p.touches {
            check_rel(file)?;
            let content = read_opt(&src.join(file))?;
            write_opt(&dir.join(stage.dir()).join(file), content.as_deref())?;
        }
        write_opt(&done, Some(b""))
    }

    fn pre_holds_a_created_file(&self, index: usize, p: &Planned) -> std::io::Result<bool> {
        for file in &p.creates {
            if self.image(index, Stage::Pre, file)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Every file the patch recorded at `index` touched, if that record is
    /// complete and belongs to the patch whose stamp line is `stamp_line`:
    /// the files present before it or after it. A file it created exists
    /// only after, one it deleted only before. Lets a patch that was edited
    /// after it was applied still be undone.
    ///
    /// # Errors
    /// I/O errors.
    pub fn recorded_touches(&self, index: usize, stamp_line: &str) -> std::io::Result<Option<Vec<String>>> {
        let dir = self.dir(index);
        let ours = read_opt(&dir.join("patch"))?.is_some_and(|b| b == stamp_line.as_bytes());
        let complete = [Stage::Pre, Stage::Post].iter().all(|s| dir.join(format!("{}.done", s.dir())).is_file());
        if !ours || !complete {
            return Ok(None);
        }
        let mut files = std::collections::BTreeSet::new();
        for stage in [Stage::Pre, Stage::Post] {
            let root = dir.join(stage.dir());
            let mut stack = vec![root.clone()];
            while let Some(d) = stack.pop() {
                let entries = match fs::read_dir(&d) {
                    Ok(rd) => rd,
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    Err(e) => return Err(io(&d)(e)),
                };
                for entry in entries {
                    let path = entry.map_err(io(&d))?.path();
                    if fs::symlink_metadata(&path).map_err(io(&path))?.is_dir() {
                        stack.push(path);
                    } else if let Ok(rel) = path.strip_prefix(&root) {
                        files.insert(rel.to_string_lossy().into_owned());
                    }
                }
            }
        }
        Ok(Some(files.into_iter().collect()))
    }

    /// The image of `file` at `stage` of patch `index` (`None`: absent then).
    ///
    /// # Errors
    /// I/O errors or an unsafe path.
    pub fn image(&self, index: usize, stage: Stage, file: &str) -> std::io::Result<Option<Vec<u8>>> {
        check_rel(file)?;
        read_opt(&self.dir(index).join(stage.dir()).join(file))
    }

    /// How many leading patches of `series` have both images recorded.
    ///
    /// # Errors
    /// I/O errors.
    pub fn complete_prefix(&self, series: &[Planned]) -> std::io::Result<usize> {
        for (i, p) in series.iter().enumerate() {
            if !(self.has(i, p, Stage::Pre)? && self.has(i, p, Stage::Post)?) {
                return Ok(i);
            }
        }
        Ok(series.len())
    }

    /// The unpatched content of every file the series touches: the `Pre`
    /// image from the first patch that touches it, or absent if that patch
    /// creates it, whatever an image taken from a left-over tree says.
    ///
    /// # Errors
    /// I/O errors.
    pub fn pristine(&self, series: &[Planned]) -> std::io::Result<Vec<(String, Option<Vec<u8>>)>> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for (i, p) in series.iter().enumerate() {
            for f in &p.touches {
                if seen.insert(f.clone()) {
                    let before = if p.creates.contains(f) { None } else { self.image(i, Stage::Pre, f)? };
                    out.push((f.clone(), before));
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned(path: &str, touches: &[&str]) -> Planned {
        Planned {
            path: path.into(),
            diff: path.into(),
            modifies: vec![],
            creates: vec![],
            touches: touches.iter().map(|s| (*s).to_owned()).collect(),
            sha256: format!("{:064}", path.len()),
        }
    }

    #[test]
    fn images_round_trip_including_absence() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        write_opt(&src.join("a/x.cc"), Some(b"one\n")).unwrap();
        let s = Snapshots::new(dir.path().join("snap"));
        let p = planned("p.patch", &["a/x.cc", "a/new.cc"]);
        s.record(0, &p, &src, Stage::Pre).unwrap();
        write_opt(&src.join("a/x.cc"), Some(b"two\n")).unwrap();
        write_opt(&src.join("a/new.cc"), Some(b"new\n")).unwrap();
        s.record(0, &p, &src, Stage::Post).unwrap();

        assert_eq!(s.image(0, Stage::Pre, "a/x.cc").unwrap().unwrap(), b"one\n");
        assert_eq!(s.image(0, Stage::Pre, "a/new.cc").unwrap(), None);
        assert_eq!(s.image(0, Stage::Post, "a/new.cc").unwrap().unwrap(), b"new\n");
        assert_eq!(s.complete_prefix(std::slice::from_ref(&p)).unwrap(), 1);
        let pristine = s.pristine(std::slice::from_ref(&p)).unwrap();
        assert_eq!(pristine, vec![("a/x.cc".into(), Some(b"one\n".to_vec())), ("a/new.cc".into(), None)]);
    }

    #[test]
    fn a_recorded_pre_image_survives_an_interrupted_apply() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        write_opt(&src.join("f"), Some(b"pristine")).unwrap();
        let s = Snapshots::new(dir.path().join("snap"));
        let p = planned("p.patch", &["f"]);
        s.record(0, &p, &src, Stage::Pre).unwrap();
        write_opt(&src.join("f"), Some(b"half-patched")).unwrap();
        s.record(0, &p, &src, Stage::Pre).unwrap();
        assert_eq!(s.image(0, Stage::Pre, "f").unwrap().unwrap(), b"pristine");
        assert_eq!(s.complete_prefix(std::slice::from_ref(&p)).unwrap(), 0, "post not recorded yet");
    }

    #[test]
    fn images_of_another_patch_are_not_reused() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        write_opt(&src.join("f"), Some(b"x")).unwrap();
        let s = Snapshots::new(dir.path().join("snap"));
        s.record(0, &planned("old.patch", &["f"]), &src, Stage::Pre).unwrap();
        let new = planned("new.patch!", &["f"]);
        assert!(!s.has(0, &new, Stage::Pre).unwrap());
        s.record(0, &new, &src, Stage::Pre).unwrap();
        assert!(s.has(0, &new, Stage::Pre).unwrap());
    }

    #[test]
    fn a_pre_image_from_a_left_over_tree_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        // An interrupted run left the file this patch creates in the tree,
        // and an older build recorded it in the patch's Pre image.
        write_opt(&src.join("new.ts"), Some(b"left over")).unwrap();
        let s = Snapshots::new(dir.path().join("snap"));
        let mut p = planned("p.patch", &["new.ts"]);
        s.record(0, &p, &src, Stage::Pre).unwrap();
        assert_eq!(s.image(0, Stage::Pre, "new.ts").unwrap().unwrap(), b"left over");
        p.creates = vec!["new.ts".into()];

        // Undoing the series removes the file all the same.
        assert_eq!(s.pristine(std::slice::from_ref(&p)).unwrap(), vec![("new.ts".into(), None)]);
        // While the file is still there no Pre image is taken.
        s.record(0, &p, &src, Stage::Pre).unwrap();
        assert!(!s.has(0, &p, Stage::Pre).unwrap());
        // Once it is gone, the image is taken again, without it.
        write_opt(&src.join("new.ts"), None).unwrap();
        s.record(0, &p, &src, Stage::Pre).unwrap();
        assert!(s.has(0, &p, Stage::Pre).unwrap());
        assert_eq!(s.image(0, Stage::Pre, "new.ts").unwrap(), None);
    }

    #[test]
    fn paths_cannot_escape() {
        let dir = tempfile::tempdir().unwrap();
        let s = Snapshots::new(dir.path().join("snap"));
        for bad in ["../x", "/etc/passwd", "a/../../x", ""] {
            assert!(s.record(0, &planned("p", &[bad]), dir.path(), Stage::Pre).is_err(), "{bad}");
        }
    }
}
