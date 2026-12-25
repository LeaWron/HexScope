use super::*;
use std::io::{self, ErrorKind};
const ORIGINAL: &str = "da7dd8371807636e45974b8f741b14208ca3033f7ca87b2f06191bcc6fbfd365";
pub fn external(me: &Path, desktop: &Path, launcher: &Path) -> bool {
    me != desktop && me != launcher
}
pub fn lock(root: &Path) -> io::Result<Option<fs::File>> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("launcher.lock"))?;
    Ok(lock.try_lock().is_ok().then_some(lock))
}
fn plain(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !m.is_symlink()
}
pub fn safe(path: &Path) -> bool {
    path.ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .all(|p| match fs::symlink_metadata(p) {
            Ok(m) => plain(&m),
            Err(e) => e.kind() == ErrorKind::NotFound,
        })
}
fn hash(data: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, data).as_ref())
}
fn inspect(p: &Path) -> io::Result<Option<String>> {
    if !safe(p) {
        return Err(io::Error::other("link"));
    }
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Ok(m) if m.is_file() && m.len() <= MAX + 32 * 1024 * 1024 => Ok(Some(hash(&fs::read(p)?))),
        _ => Err(io::Error::other("conflict")),
    }
}
pub fn run(
    paths: [&Path; 2],
    me: &Path,
    confirm: impl FnOnce() -> bool,
    finish: impl FnOnce() -> bool,
) -> io::Result<bool> {
    let data = fs::read(me)?;
    switch(paths, &data, ORIGINAL, confirm, finish)
}
fn switch(
    paths: [&Path; 2],
    data: &[u8],
    old: &str,
    confirm: impl FnOnce() -> bool,
    finish: impl FnOnce() -> bool,
) -> io::Result<bool> {
    let new = hash(data);
    let mut plan = vec![];
    for p in paths {
        let before = inspect(p)?;
        match before.as_deref() {
            Some(h) if h == new => continue,
            Some(h) if h != old => return Err(io::Error::other("unknown")),
            _ => {}
        }
        let suffix = format!(
            "{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let backup = p.with_extension(format!("{suffix}.bak"));
        let stage = p.with_extension(format!("{suffix}.tmp"));
        plan.push((p, before, backup, stage));
    }
    if !confirm() {
        return Ok(false);
    }
    let mut staged = 0;
    let mut done = 0;
    let result = (|| {
        for (p, before, backup, stage) in &plan {
            let mut f = fs::File::create_new(stage)?;
            staged += 1;
            f.write_all(data)?;
            f.sync_all()?;
            drop(f);
            if before.is_some() {
                fs::hard_link(p, backup)?;
                if inspect(backup)? != *before {
                    return Err(io::Error::other("backup"));
                }
            }
        }
        for (p, before, _, stage) in &plan {
            if inspect(p)? != *before || inspect(stage)?.as_ref() != Some(&new) {
                return Err(io::Error::other("changed"));
            }
            if before.is_some() {
                fs::rename(stage, p)?
            } else {
                fs::hard_link(stage, p)?
            }
            done += 1;
        }
        if !finish() {
            return Err(io::Error::other("install"));
        }
        Ok(true)
    })();
    for (_, _, _, stage) in &plan[..staged] {
        let _ = fs::remove_file(stage);
    }
    if result.is_err() {
        let mut failed = false;
        for (p, before, backup, _) in plan[..done].iter().rev() {
            if inspect(p).ok().flatten().as_ref() != Some(&new) {
                failed = true;
                continue;
            }
            failed |= if before.is_some() {
                inspect(backup).ok().as_ref() != Some(before) || fs::rename(backup, p).is_err()
            } else {
                fs::remove_file(p).is_err()
            };
        }
        if failed {
            return Err(io::Error::other("rollback"));
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copies_and_links() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("repair-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let a = root.join("a");
        let b = root.join("b");
        assert!(external(&root.join("LolHelper Tailscale (1).exe"), &a, &b));
        assert!(!external(&a, &a, &b));
        assert!(!external(&b, &a, &b));
        let guard = lock(&root).unwrap().unwrap();
        assert!(lock(&root).unwrap().is_none());
        drop(guard);
        assert!(lock(&root).unwrap().is_some());
        let call = |yes, ok| switch([&a, &b], b"new", &hash(b"old"), || yes, || ok);
        fs::write(&a, b"old").unwrap();
        fs::write(&b, b"unknown").unwrap();
        assert!(call(true, true).is_err());
        assert_eq!(fs::read(&a).unwrap(), b"old");
        fs::remove_file(&b).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&a, &b).unwrap();
            assert!(call(true, true).is_err());
            fs::remove_file(&b).unwrap();
        }
        fs::hard_link(&a, &b).unwrap();
        assert!(!call(false, true).unwrap());
        assert_eq!(fs::read(&a).unwrap(), b"old");
        assert_eq!(fs::read(&b).unwrap(), b"old");
        assert!(call(true, false).is_err());
        for p in [&a, &b] {
            assert_eq!(fs::read(p).unwrap(), b"old")
        }
        assert!(call(true, true).unwrap());
        for p in [&a, &b] {
            assert_eq!(fs::read(p).unwrap(), b"new");
            fs::write(p, b"old").unwrap()
        }
        assert!(call(true, true).unwrap());
        fs::write(&b, b"old").unwrap();
        assert!(call(true, true).unwrap());
        assert_eq!(fs::read(&b).unwrap(), b"new");
        assert!(call(true, true).unwrap());
        fs::write(&a, b"old").unwrap();
        fs::write(&b, b"old").unwrap();
        assert!(switch(
            [&a, &b],
            b"new",
            &hash(b"old"),
            || {
                fs::write(&b, b"changed").unwrap();
                true
            },
            || true
        )
        .is_err());
        assert_eq!(fs::read(&a).unwrap(), b"old");
        assert_eq!(fs::read(&b).unwrap(), b"changed");
        fs::remove_dir_all(root).unwrap();
    }
}
