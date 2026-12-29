use super::*;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Default, Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Batch(String, String);

impl Batch {
    fn owns(&self, path: &str) -> bool {
        [&self.0, &self.1].iter().any(|prefix| {
            path.strip_prefix(prefix.as_str())
                .is_some_and(|s| s.starts_with('/'))
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    current: Batch,
    previous: Batch,
    paths: BTreeSet<String>,
    retry: BTreeSet<String>,
    retry_com: bool,
}

pub(crate) struct Refresh<'a> {
    cache: &'a KitCache,
    index: Index,
    file: PathBuf,
    _lock: File,
    candidate: Batch,
    last: Option<String>,
}

impl KitCache {
    pub(crate) fn begin(&self, active: Option<(&str, &str)>) -> Result<Refresh<'_>, String> {
        let path = self.root.join("refresh.lock");
        // Windows LockFileEx rejects append-only handles.
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| format!("打开同步锁 {} 失败：{e}", path.display()))?;
        lock.lock()
            .map_err(|e| format!("获取同步锁 {} 失败：{e}", path.display()))?;
        let file = self.root.join("batches-v1");
        // Without a verified index we have no evidence of ownership. Relearn
        // paths on access, leaving existing objects and partial downloads intact.
        let mut index: Index = cached(&file)?
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // The DB identity wins even if the last parsed candidate failed to commit.
        if let Some((data, resources)) = active.filter(|(d, r)| !d.is_empty() && !r.is_empty()) {
            index.current = Batch(data.into(), resources.into());
        }
        let candidate = Batch(self.data_path().into(), self.resource_path().into());
        if let Some(mirrors) = &self.mirrors && index.retry.iter().any(|p| candidate.owns(p)) {
            mirrors
                .preferred
                .store(usize::from(index.retry_com), Relaxed);
        }
        let mut refresh = Refresh {
            cache: self,
            index,
            file,
            _lock: lock,
            candidate,
            last: None,
        };
        refresh.prune()?;
        Ok(refresh)
    }
}

impl Refresh<'_> {
    fn persist(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec(&self.index).map_err(|e| e.to_string())?;
        save(&self.file, &bytes).map_err(|e| format!("写入 ARAMKit 缓存索引失败：{e}"))
    }

    fn prune(&mut self) -> Result<(), String> {
        // Never enumerate the directory. Only remove objects registered by this loader.
        let index = &mut self.index;
        let mut failure = None;
        index.paths.retain(|path| {
            if [&index.current, &index.previous, &self.candidate]
                .iter()
                .any(|b| b.owns(path))
            {
                return true;
            }
            let object = self.cache.root.join(cache_key(path));
            for file in [object.with_extension("part"), object] {
                if let Err(e) = fs::remove_file(&file)
                    && e.kind() != io::ErrorKind::NotFound
                {
                    failure = Some(format!("清理 ARAMKit 旧缓存 {} 失败：{e}", file.display()));
                    return true;
                }
            }
            false
        });
        index.retry.retain(|p| index.paths.contains(p));
        if let Some(e) = failure {
            return Err(e);
        }
        self.persist()
    }

    pub(crate) fn get(&mut self, path: &str) -> Result<Vec<u8>, String> {
        let retry = self.prepare(path)?;
        let bytes = self.cache.read_object(path, retry)?;
        self.accept(path);
        Ok(bytes)
    }

    pub(crate) fn clear_last(&mut self) {
        self.last = None;
    }

    pub(crate) fn prepare(&mut self, path: &str) -> Result<bool, String> {
        self.clear_last();
        if self.index.paths.insert(path.into()) {
            // Record ownership before the first byte, including interrupted downloads.
            self.persist()?;
        }
        Ok(self.index.retry.contains(path))
    }

    pub(crate) fn accept(&mut self, path: &str) {
        self.index.retry.remove(path);
        self.last = Some(path.into());
    }

    pub(crate) fn finish(mut self, success: bool) -> Result<(), String> {
        if success {
            if self.candidate != self.index.current {
                self.index.previous =
                    std::mem::replace(&mut self.index.current, self.candidate.clone());
            }
            return self.prune();
        }
        // A transport failure clears last. A validation failure can involve the
        // ranking, dictionary and both files for one hero. Keep unrelated hits.
        if let Some(ref last) = self.last {
            self.index.retry_com = self.cache.mirrors.as_ref().is_some_and(|m| m.preferred.load(Relaxed) == 0);
            let pair = last
                .strip_suffix("-single-augments.json")
                .map(|p| format!("{p}.json"));
            for p in &self.index.paths {
                if self.candidate.owns(p)
                    && (p == last
                        || Some(p) == pair.as_ref()
                        || p.ends_with("/champion-rankings.json")
                        || p.ends_with("/augments.json"))
                {
                    self.index.retry.insert(p.clone());
                }
            }
        }
        self.persist()
    }
}

#[cfg(test)]
fn test_cache(name: &str) -> KitCache {
    let root = std::env::temp_dir().join(format!("kit-{name}-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    KitCache {
        root,
        release: Release {
            version: "1".into(),
            data_path: "data".into(),
            resource_path: "resources".into(),
            data_date: String::new(),
        },
        mirrors: Some(Mirrors {
            client: Client::new(),
            origins: Default::default(),
            preferred: AtomicUsize::new(0),
        }),
        locks: Mutex::default(),
    }
}

#[test]
fn recover_index_and_keep_untracked_objects() {
    let mut cache = test_cache("recover");
    let file = cache.root.join("batches-v1");
    let unknown = cache.root.join(cache_key("old/unknown.json"));
    let part = cache
        .root
        .join(cache_key("data/b.json"))
        .with_extension("part");
    let good = "data/a.json";
    let object = cache.root.join(cache_key(good));
    for path in [&unknown, &part, &object] {
        save(path, b"{}").unwrap();
    }
    let stale = file.with_extension(format!("{}.3.tmp", std::process::id()));
    fs::write(&stale, b"unfinished").unwrap();
    for malformed_json in [false, true] {
        if malformed_json {
            save(&file, b"{").unwrap();
        } else {
            fs::write(&file, b"truncated").unwrap();
        }
        for active in [("old", "res"), ("data", "resources")] {
            let mut tx = cache.begin(Some(active)).unwrap();
            assert_eq!(tx.get(good).unwrap(), b"{}");
            tx.finish(true).unwrap();
            let index: Index = serde_json::from_slice(&cached(&file).unwrap().unwrap()).unwrap();
            assert_eq!(index.previous.0, "old");
            assert!(index.paths.contains(good));
        }
    }
    for batch in ["next", "latest"] {
        cache.release.data_path = batch.into();
        cache.begin(None).unwrap().finish(true).unwrap();
    }
    assert!(!object.exists());
    for path in [&unknown, &part] {
        assert_eq!(cached(path).unwrap().unwrap(), b"{}");
    }
    assert_eq!(fs::read(stale).unwrap(), b"unfinished");
    let tx = cache.begin(None).unwrap();
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(tx.finish(true).unwrap_err().contains("替换"));
    assert!(cache.begin(None).is_err());
    fs::remove_dir_all(cache.root).unwrap();
}

#[test]
fn transport_failure_keeps_accepted_object() {
    let cache = test_cache("split");
    let root = cache.root.clone();
    let good = "data/a.json";
    let failed = "data/b.json";
    let mut tx = cache.begin(None).unwrap();
    assert!(!tx.prepare(good).unwrap());
    tx.accept(good);
    tx.finish(false).unwrap();

    let mut tx = cache.begin(None).unwrap();
    assert!(tx.prepare(good).unwrap());
    assert!(!tx.prepare(failed).unwrap());
    tx.accept(good);
    tx.clear_last();
    tx.finish(false).unwrap();

    let mut tx = cache.begin(None).unwrap();
    assert!(!tx.prepare(good).unwrap());
    assert!(!tx.prepare(failed).unwrap());
    drop(tx);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn refresh_lock_exclusive_and_reusable() {
    let cache = test_cache("refresh-lock");
    let path = cache.root.join("refresh.lock");
    fs::write(&path, b"existing").unwrap();
    #[cfg(windows)]
    {
        // RC.7 opened this exact file for append only.
        let old = File::options().append(true).open(&path).unwrap();
        assert_eq!(old.lock().unwrap_err().raw_os_error(), Some(5));
    }
    let other = File::options().read(true).write(true).open(&path).unwrap();
    let refresh = cache.begin(None).unwrap();
    assert!(matches!(
        other.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    refresh.finish(true).unwrap();
    other.try_lock().unwrap();
    drop(other);
    cache.begin(None).unwrap().finish(true).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"existing");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let error = cache.begin(None).err().unwrap();
    assert!(error.contains("打开同步锁") && error.contains(&path.display().to_string()));
    fs::remove_dir_all(cache.root).unwrap();
}
