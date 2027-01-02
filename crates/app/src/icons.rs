use super::*;
use cpui::Bitmap;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use storage::AssetCacheDir;
const ITEM_NAMES: &[(i64, &str)] = include!("item_names.rs");

fn item_title(id: i64, current: Option<&str>) -> String {
    if let Some(name) = current
        .map(str::trim)
        .filter(|s| !s.contains('<') && !s.is_empty())
    {
        return name.to_owned();
    }
    match ITEM_NAMES.binary_search_by_key(&id, |row| row.0) {
        Ok(index) => ITEM_NAMES[index].1.to_owned(),
        Err(_) => format!("物品 #{id}"),
    }
}

impl Dashboard {
    pub(super) fn hero_label(&self, id: i64) -> String {
        self.dict
            .assets
            .iter()
            .filter(|a| {
                self.dict.source == "cdragon" && a.id == id && a.icon.starts_with("champion/")
            })
            .flat_map(|a| [a.description.trim(), a.name.trim()])
            .find(|s| !s.is_empty() && !s.contains(['<', '\n']))
            .map(str::to_owned)
            .unwrap_or_else(|| self.champion_name(id))
    }
    pub(super) fn item_name(&self, id: i64) -> String {
        let asset = self
            .dict
            .assets
            .iter()
            .find(|a| a.id == id && a.icon.starts_with("item/"));
        item_title(id, asset.map(|a| a.name.as_str()))
    }
}

const CD: &str =
    "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default";
fn url(kind: &str, id: i64, v: &str) -> Option<String> {
    let dd = format!("https://ddragon.leagueoflegends.com/cdn/{v}/img");
    Some(match kind {
        "champion" => format!("{CD}/v1/champion-icons/{id}.png"),
        "item" => format!("{dd}/item/{id}.png"),
        "spell" => format!(
            "{dd}/spell/{}.png",
            meta_data::SPELLS.iter().find(|x| x.0 == id)?.1
        ),
        "augment" => format!(
            "{CD}/{}",
            meta_data::AUGMENTS
                .iter()
                .find(|x| x.0 == id)?
                .3
                .to_lowercase()
        ),
        _ => return None,
    })
}
#[path = "icon_decode.rs"]
mod icon_decode;
use icon_decode::decode_bitmap;

const ICON_RETRY: Duration = Duration::from_secs(2);

fn avatar_path(dir: &AssetCacheDir, kind: &str, id: i64) -> std::path::PathBuf {
    if kind == "profileicon" {
        dir.0.join(kind).join(format!("{id}.img"))
    } else {
        dir.0.join("portrait").join(format!("{id}.png"))
    }
}

fn avatar(
    path: &Path,
    kind: &str,
    id: i64,
    version: impl FnOnce() -> Option<String>,
    mut get: impl FnMut(String) -> Option<Vec<u8>>,
) -> Option<Bitmap> {
    cached_image(path, || {
        let (first, fallback) = if kind == "profileicon" {
            (
                version().map(|v| format!("https://ddragon.leagueoflegends.com/cdn/{v}/img/profileicon/{id}.png")),
                format!("{CD}/v1/profile-icons/{id}.jpg"),
            )
        } else {
            let latest = url("champion", id, "")?;
            (version().map(|v| latest.replace("/latest/", &format!("/{v}/"))), latest)
        };
        first.into_iter().chain([fallback]).find_map(|link| {
            let bytes = get(link)?;
            Some((decode_bitmap(&bytes)?, bytes))
        })
    })
}

fn cached(path: &Path, fetch: impl FnOnce() -> Option<Vec<u8>>) -> Option<Bitmap> {
    cached_image(path, || {
        let bytes = fetch()?;
        Some((decode_bitmap(&bytes)?, bytes))
    })
}

fn cached_image(path: &Path, fetch: impl FnOnce() -> Option<(Bitmap, Vec<u8>)>) -> Option<Bitmap> {
    if let Some(b) = fs::read(path).ok().and_then(|b| decode_bitmap(&b)) {
        return Some(b);
    }
    let (b, bytes) = fetch()?;
    if let Some(dir) = path.parent() {
        let tmp = path.with_extension(format!(
            "{}-{:?}.tmp",
            std::process::id(),
            std::thread::current().id()
        ));
        if let Err(e) = fs::create_dir_all(dir)
            .and_then(|_| fs::write(&tmp, bytes))
            .and_then(|_| fs::rename(&tmp, path))
        {
            eprintln!("图标缓存失败 {e}")
        }
    }
    Some(b)
}
fn latest(http: &reqwest::blocking::Client) -> Option<String> {
    http.get("https://ddragon.leagueoflegends.com/api/versions.json")
        .timeout(Duration::from_secs(4))
        .send()
        .and_then(|r| r.json::<Vec<String>>())
        .ok()
        .and_then(|v| v.into_iter().next())
        .filter(|v| portrait_version(v).is_some())
}
#[derive(Default)]
struct DragonVersion {
    version: Option<String>,
    retry_after: Option<std::time::Instant>,
}
impl DragonVersion {
    fn resolve(
        &mut self,
        patch: Option<&str>,
        probe: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        if self.version.is_none()
            && self
                .retry_after
                .is_none_or(|t| t <= std::time::Instant::now())
        {
            self.version = probe();
            self.retry_after = Some(std::time::Instant::now() + Duration::from_secs(8));
        }
        self.version
            .clone()
            .or_else(|| patch.map(|v| format!("{v}.1")))
    }
}

#[test]
fn version_reprobes_after_failure() {
    let mut v = DragonVersion::default();
    assert_eq!(
        v.resolve(Some("16.24"), || None).as_deref(),
        Some("16.24.1")
    );
    assert_eq!(v.resolve(None, || panic!()), None);
    v.retry_after = None;
    assert_eq!(
        v.resolve(None, || Some("16.25.1".into())).as_deref(),
        Some("16.25.1")
    );
}
#[derive(Clone, Debug, PartialEq)]
enum IconFailure {
    Client(String),
    Transport,
    Http(u16),
    Decode,
    Source,
}
impl IconFailure {
    fn retryable(&self) -> bool {
        matches!(self, Self::Transport | Self::Source | Self::Http(408 | 425 | 429 | 500..=599))
    }
}

#[test]
fn icon_retry_policy() {
    assert!(IconFailure::Http(503).retryable());
    assert!(IconFailure::Http(429).retryable());
    assert!(!IconFailure::Http(404).retryable());
    assert!(!IconFailure::Decode.retryable());
}

type Job = (&'static str, i64, String, Option<String>);
#[derive(Default)]
pub(super) struct IconStore {
    lifetime: Arc<()>,
    images: HashMap<String, Bitmap>,
    in_flight: RefCell<HashSet<String>>,
    retry: RefCell<HashMap<String, std::time::Instant>>,
    pub(super) sync: super::sync::SyncState,
    tx: Option<mpsc::Sender<Job>>,
    failures: RefCell<HashMap<String, IconFailure>>,
    by_source: Arc<Mutex<HashMap<String, IconFailure>>>,
    rx: Option<mpsc::Receiver<(String, std::result::Result<Bitmap, IconFailure>)>>,
}
impl IconStore {
    fn failed(&self, key: String) {
        self.record_failure(key, IconFailure::Transport);
    }
    fn record_failure(&self, key: String, cause: IconFailure) {
        let retryable = cause.retryable();
        self.failures.borrow_mut().insert(key.clone(), cause);
        self.in_flight.borrow_mut().remove(&key);
        if !retryable { return; }
        self.retry
            .borrow_mut()
            .insert(key, std::time::Instant::now() + ICON_RETRY);
    }
    fn enqueue(&self, ui: &mut Ui, job: Job) {
        let Some(tx) = &self.tx else { return };
        if self.failures.borrow().get(&job.2).is_some_and(|e| !e.retryable()) { return; }
        if let Some(until) = self.retry.borrow().get(&job.2)
            && let Some(delay) = until.checked_duration_since(std::time::Instant::now())
        {
            ui.request_repaint_after(delay);
            return;
        }
        self.retry.borrow_mut().remove(&job.2);
        if !self.in_flight.borrow_mut().insert(job.2.clone()) {
            return;
        }
        if let Err(e) = tx.send(job) {
            self.failed(e.0.2);
            ui.request_repaint_after(ICON_RETRY);
        }
    }
    #[cfg(test)]
    pub(super) fn seed_profile_icon(&mut self, id: i64, bytes: &[u8]) {
        self.images.insert(
            format!("profileicon/{id}"),
            decode_bitmap(bytes).unwrap(),
        );
    }

    pub(super) fn profile_icon(&self, ui: &mut Ui, id: i64, size: i32) {
        if id <= 0 {
            return;
        }
        let key = format!("profileicon/{id}");
        if let Some(image) = self.images.get(&key) {
            ui.image(image).size(size, size);
        } else {
            self.enqueue(ui, ("profileicon", id, key, None));
            let t = ui.theme();
            ui.row().w(size).h(size).rounded(9).bg(t.muted).items_center().children(|ui| {
                ui.spacer();
                ui.icon(I::Users).size(20).text_color(t.muted_foreground);
                ui.spacer();
            });
        }
    }

    pub(super) fn has_item(&self, id: i64) -> bool {
        self.images.contains_key(&format!("item/{id}"))
    }
    pub fn restart(&mut self) {
        *self = Self {
            images: std::mem::take(&mut self.images),
            ..Default::default()
        };
    }

    pub fn poll(&mut self, ui: &mut Ui, patch: &str, network: Option<meta_data::DataNetwork>) {
        if let Some(rx) = &self.rx {
            loop {
                let (key, image) = match rx.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Empty) => return,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        for key in self.in_flight.take() {
                            self.failed(key);
                        }
                        break;
                    }
                };
                match image {
                    Ok(b) => {
                        self.failures.get_mut().remove(&key);
                        self.in_flight.get_mut().remove(&key);
                        self.images.insert(key, b);
                    }
                    Err(reason) => self.record_failure(key, reason),
                }
            }
        }
        let (tx, queue) = mpsc::channel::<Job>();
        let (done, rx) = mpsc::channel();
        self.tx = Some(tx);
        self.rx = Some(rx);
        let active = Arc::downgrade(&self.lifetime);
        let wake = ui.waker();
        let by_source = self.by_source.clone();
        let portrait_version = portrait_version(patch);
        let patch = patch.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        std::thread::spawn(move || {
            let Some(root) = dirs::cache_dir() else {
                return;
            };
            let client = network.ok_or_else(|| "未配置资料网络".to_owned())
                .and_then(|n| n.client(Duration::from_secs(8)));
            if let Err(reason) = &client {
                by_source.lock().unwrap().insert("client".into(), IconFailure::Client(reason.clone()));
            }
            let version = Arc::new(Mutex::new(DragonVersion::default()));
            let queue = Arc::new(Mutex::new(queue));
            for _ in 0..5 {
                let (queue, done, wake, client, version) = (
                    queue.clone(),
                    done.clone(),
                    wake.clone(),
                    client.clone(),
                    version.clone(),
                );
                let active = active.clone();
                let by_source = by_source.clone();
                let portrait_version = portrait_version.clone();
                let dir = AssetCacheDir(
                    root.join(crate::local_profile::DIRECTORY)
                        .join("icons")
                        .join(&patch),
                );
                std::thread::spawn(move || {
                    loop {
                        let job = queue.lock().unwrap().recv();
                        let Ok((kind, id, key, remote)) = job else {
                            break;
                        };
                        if active.upgrade().is_none() {
                            break;
                        }
                        let resolve = |http: &reqwest::blocking::Client| {
                            version
                                .lock()
                                .ok()?
                                .resolve(portrait_version.as_deref(), || latest(http))
                        };
                        let mut failure = client.as_ref().err().cloned()
                            .map(IconFailure::Client).unwrap_or(IconFailure::Source);
                        let client = client.as_ref().ok();
                        let mut attempted = Vec::new();
                        let mut download = |link: String| {
                            active.upgrade()?;
                            let http = client?;
                            let host = reqwest::Url::parse(&link).ok()?.host_str()?.to_owned();
                            attempted.push((host, IconFailure::Transport));
                            let reason = &mut attempted.last_mut()?.1;
                            let response = http.get(link).send().ok()?;
                            let status = response.status().as_u16();
                            if status != 200 {
                                *reason = IconFailure::Http(status);
                                return None;
                            }
                            let bytes = response.bytes().ok()?;
                            // The caller decodes immediately. A fallback or final miss
                            // means these bytes failed the bounded decoder.
                            *reason = IconFailure::Decode;
                            Some(bytes.to_vec())
                        };
                        let image = if matches!(kind, "profileicon" | "champion") {
                            avatar(&avatar_path(&dir, kind, id), kind, id, || {
                                if kind == "champion" {
                                    portrait_version.clone()
                                } else {
                                    resolve(client.as_ref()?)
                                }
                            }, &mut download)
                        } else {
                            dir.icon(kind, id).and_then(|path| {
                                cached(&path, || {
                                    let client = client.as_ref()?;
                                    let link = if let Some(link) = remote {
                                        link
                                    } else {
                                        let v = if matches!(kind, "item" | "spell") {
                                            resolve(client)?
                                        } else {
                                            String::new()
                                        };
                                        url(kind, id, &v)?
                                    };
                                    download(link)
                                })
                            })
                        };
                        if image.is_some() {
                            attempted.pop();
                        }
                        if !attempted.is_empty() {
                            let mut sources = by_source.lock().unwrap();
                            for (host, reason) in attempted {
                                if failure == IconFailure::Source || reason.retryable() {
                                    failure = reason.clone();
                                }
                                sources.insert(host, reason);
                            }
                        }
                        if done.send((key, image.ok_or(failure))).is_err() {
                            break;
                        }
                        wake.wake();
                    }
                });
            }
        });
    }
}
impl Dashboard {
    pub(super) fn icon(&self, ui: &mut Ui, kind: &'static str, id: i64, size: i32) {
        self.scoped_icon(
            self.band,
            ui,
            kind,
            id,
            size,
            self.band_rows().get(self.hero).map(|h| h.id),
        );
    }
    pub(super) fn asset_icon(
        &self,
        ui: &mut Ui,
        kind: &'static str,
        id: i64,
        size: i32,
        hero: Option<i64>,
    ) {
        self.scoped_icon(0, ui, kind, id, size, hero)
    }
    pub(super) fn augment_stat(&self, band: usize, hero: Option<i64>, id: i64) -> String {
        let label = BAND_NAMES[band];
        let Some(hero) = hero else {
            return format!("{label} · 未指定英雄");
        };
        let name = self.hero_label(hero);
        match stats_rows(&self.meta, band)
            .iter()
            .find(|h| h.id == hero)
            .and_then(|h| {
                let mut entries = h.augments.iter().filter(|a| a.id == id);
                let a = entries.next()?;
                (entries.next().is_none() && a.games > 0 && a.games <= h.games).then_some(a)
            }) {
            Some(a) => format!(
                "{name} · {label} · 样本 {} 场{}",
                a.games,
                if a.low_sample { " · 样本少" } else { "" }
            ),
            None => format!("{name} · {label} · 暂无统计"),
        }
    }
    pub(super) fn scoped_icon(
        &self,
        band: usize,
        ui: &mut Ui,
        kind: &'static str,
        id: i64,
        size: i32,
        hero: Option<i64>,
    ) {
        self.icon_with_path(band,ui,kind,id,size,hero,None)
    }
    pub(super) fn icon_with_path(&self,band:usize,ui:&mut Ui,kind:&'static str,id:i64,size:i32,hero:Option<i64>,path:Option<String>) {
        let key = format!("{kind}/{id}");
        let t = ui.theme();
        let a = self
            .dict
            .assets
            .iter()
            .find(|a| a.id == id && a.icon.starts_with(kind));
        let tip = if kind == "item" {
            let title = item_title(id, a.map(|a| a.name.as_str()));
            match a.map(|a| a.summary.trim()).filter(|s| !s.is_empty()) {
                Some(summary) => format!("{title} · {summary} · 点击查看详情"),
                None => format!("{title} · 点击查看详情"),
            }
        } else {
            a.map(|a| format!("{} · {} · 点击查看详情", a.name, a.summary))
                .unwrap_or_else(|| format!("{kind} {id} · 点击查看详情"))
        };
        let dialog = size == 48;
        let (size, pad, bg, rim) = if kind == "augment" {
            let (bg, rim) = match a.and_then(|a| a.rarity.as_deref()) {
                Some("prismatic") => (0x2a124c, 0xc084fc),
                Some("gold") => (0x3d2306, 0xf59e0b),
                _ => (0x1e293b, 0x94a3b8),
            };
            (
                if dialog { 56 } else { size },
                if dialog { 5 } else { 3 },
                Color::hex(bg),
                Some(Color::hex(rim)),
            )
        } else {
            (size, 0, t.muted, None)
        };
        let edge = i32::from(rim.is_some());
        let frame = ui
            .row()
            .w(size)
            .h(size)
            .p(pad)
            .rounded(5)
            .bg(bg)
            .border(edge, rim.unwrap_or(t.border));
        let draw = |ui: &mut Ui| {
            if id <= 0 {
                return;
            }
            if let Some(b) = self.icons.images.get(&key) {
                ui.image(b).size(size - 2 * pad, size - 2 * pad);
            } else {
                let remote = a
                    .filter(|_| self.dict.patch_version != "演示")
                    .and_then(|a| a.icon.split_once('/'))
                    .filter(|(_, p)| !p.is_empty())
                    .map(|(_, p)| format!("{CD}/{p}"));
                self.icons.enqueue(ui, (kind, id, key, remote));
            }
        };
        if matches!(kind, "item" | "augment") && !dialog && id > 0 {
            let (_, r) = frame.children_with_response(draw);
            if r.clicked() {
                self.detail_band.set(band);
                self.detail.set(Some((kind, id, hero)));
                ui.open_dialog("asset");
            }
            let tip = if kind == "augment" {
                format!("{} · {tip}", self.augment_stat(band, hero, id))
            } else {
                tip
            };
            ui.tooltip(&r, path.map_or(tip, |v|v));
        } else {
            frame.children(draw);
        }
    }
}
#[test]
fn urls_and_cache() {
    assert_eq!(portrait_version("16.24.1").as_deref(), Some("16.24"));
    assert_eq!(portrait_version("16.24").as_deref(), Some("16.24"));
    for v in ["", "16.24.", "16.24.1/..", "演示"] {
        assert!(portrait_version(v).is_none());
    }
    assert_eq!(
        url("spell", 4, "16.24.1").unwrap(),
        "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/spell/SummonerFlash.png"
    );
    assert!(
        url("augment", 48, "")
            .unwrap()
            .ends_with("/assets/ux/cherry/augments/icons/jeweledgauntlet_small.png")
    );
    let dir = AssetCacheDir(std::env::temp_dir().join(format!("lol-test-{}", std::process::id())));
    let path = dir.icon("spell", 4).unwrap();
    let png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    #[cfg(target_os = "macos")]
    {
        let webp = [82, 73, 70, 70, 28, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 76, 16, 0, 0, 0, 47, 0, 0, 0, 0, 7, 80, 192, 232, 127, 255, 3, 17, 209, 255, 0];
        assert_eq!(decode_bitmap(&webp).unwrap().size(), (1, 1));
    }
    assert_eq!(decode_bitmap(&png).unwrap().size(), (1, 1));
    let path136 = avatar_path(&dir, "champion", 136);
    let mut links = Vec::new();
    avatar(&path136, "champion", 136, || Some("16.24".into()), |link| {
        links.push(link);
        (links.len() == 2).then(|| png.clone())
    }).unwrap();
    assert_eq!(links, [
        format!("{CD}/v1/champion-icons/136.png").replace("/latest/", "/16.24/"),
        format!("{CD}/v1/champion-icons/136.png"),
    ]);
    #[cfg(any(windows, target_os = "macos"))]
    {
        // 1x1 grayscale JPEG
        let jpeg = vec![
            255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 255, 219,
            0, 67, 0, 8, 6, 6, 7, 6, 5, 8, 7, 7, 7, 9, 9, 8, 10, 12, 20, 13, 12, 11,
            11, 12, 25, 18, 19, 15, 20, 29, 26, 31, 30, 29, 26, 28, 28, 32, 36, 46, 39, 32, 34, 44,
            35, 28, 28, 40, 55, 41, 44, 48, 49, 52, 52, 52, 31, 39, 57, 61, 56, 50, 60, 46, 51, 52,
            50, 255, 192, 0, 11, 8, 0, 1, 0, 1, 1, 1, 17, 0, 255, 196, 0, 20, 0, 1, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 196, 0, 20, 16, 1, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 218, 0, 8, 1, 1, 0, 0,
            63, 0, 63, 255, 217,
        ];
        assert_eq!(decode_bitmap(&jpeg).unwrap().size(), (1, 1));
        let profile = avatar_path(&dir, "profileicon", 29);
        assert_eq!(profile, dir.0.join("profileicon/29.img"));
        links.clear();
        avatar(&profile, "profileicon", 29, || Some("16.24.1".into()), |link| {
            links.push(link);
            Some(if links.len() == 1 { b"invalid".to_vec() } else { jpeg.clone() })
        }).unwrap();
        assert_eq!(links, [
            "https://ddragon.leagueoflegends.com/cdn/16.24.1/img/profileicon/29.png".to_string(),
            format!("{CD}/v1/profile-icons/29.jpg"),
        ]);
        assert_eq!(fs::read(&profile).unwrap(), jpeg);
        assert_eq!(cached(&profile, || panic!()).unwrap().size(), (1, 1));
    }
    let portrait = dir.0.join("portrait/1.png");
    assert!(cached(&portrait, || Some(png.clone())).is_some());
    let icon = hud_pixels(cached(&portrait, || panic!()).unwrap()).unwrap();
    assert_eq!((icon.width, icon.height, icon.rgba.len()), (1, 1, 4));
    assert_eq!(
        icon,
        IconPixels {
            rgba: Arc::from([]),
            ..icon.clone()
        }
    );
    let mut store = IconStore::default();
    store
        .images
        .insert("champion/1".into(), cached(&portrait, || panic!()).unwrap());
    let (tx, rx) = mpsc::channel();
    store.tx = Some(tx);
    struct Preview(IconStore);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.profile_icon(ui, 0, 30);
            self.0.profile_icon(ui, -1, 30);
            for id in [1, 2] {
                self.0.draft_portrait(ui, id, "测试", 30);
            }
        }
    }
    let mut preview = Preview(store);
    let mut ctx = cpui::Context::new(palette(false));
    let mut buf = cpui::Offscreen::new(100., 100., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut buf, &mut preview);
    }
    let jobs: Vec<_> = rx.try_iter().collect();
    assert_eq!(jobs, vec![("champion", 2, "champion/2".into(), None)]);
    preview.0.failed("champion/2".into());
    ctx.frame(&mut buf, &mut preview);
    assert!(rx.try_recv().is_err());
    preview
        .0
        .retry
        .borrow_mut()
        .insert("champion/2".into(), std::time::Instant::now());
    ctx.frame(&mut buf, &mut preview);
    assert_eq!(rx.try_recv().unwrap().2, "champion/2");
    drop(rx);
    preview.0.in_flight.get_mut().clear();
    ctx.frame(&mut buf, &mut preview);
    assert!(preview.0.in_flight.get_mut().is_empty());
    assert!(preview.0.retry.get_mut().contains_key("champion/2"));
    let (tx, rx) = mpsc::channel();
    let hud = HudIconProvider { queue: Some(tx), ..Default::default() };
    let key = ("spell", 4);
    assert!(hud.get(key.0, key.1).is_none());
    assert_eq!(rx.try_recv().unwrap(), key);
    hud.cache.lock().unwrap().finish(key, None);
    assert!(hud.get(key.0, key.1).is_none() && rx.try_recv().is_err());
    assert!(cached(&path, || Some(png)).is_some());
    hud.cache.lock().unwrap().failed_until.insert(key, Instant::now());
    assert!(hud.get(key.0, key.1).is_none());
    assert!(hud.get(key.0, key.1).is_none());
    assert_eq!(rx.try_recv().unwrap(), key);
    assert!(rx.try_recv().is_err());
    hud.cache.lock().unwrap().finish(key, cached(&path, || panic!()).and_then(hud_pixels));
    assert_eq!(hud.get(key.0, key.1).unwrap().width, 1);
    assert_eq!(cached(&path, || panic!()).unwrap().size(), (1, 1));
    fs::remove_dir_all(dir.0).unwrap();
}

impl Dashboard {
    pub(super) fn asset_dialog(&self, ui: &mut Ui) {
        let Some((kind, id, hero)) = self.detail.get() else {
            return;
        };
        ui.dialog("asset").title("图鉴详情").children(|ui| {
            let asset = self
                .dict
                .assets
                .iter()
                .find(|a| a.id == id && a.icon.starts_with(kind));
            ui.row().items_center().gap(12).children(|ui| {
                self.icon(ui, kind, id, 48);
                ui.heading(self.names(kind, &[id]));
                if kind == "augment" {
                    ui.badge(meta_data::text::label(
                        asset.and_then(|a| a.rarity.as_deref()),
                    ));
                } else if let Some(p) = asset.and_then(|a| a.price) {
                    ui.badge(format!("{p} 金币"));
                }
            });
            let desc = asset
                .map(|a| a.description.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("暂无详细说明");
            if kind == "augment" {
                ui.text(self.augment_stat(self.detail_band.get(), hero, id));
            }
            let (stats, body) = if kind == "item" {
                meta_data::text::bonuses(desc, true)
            } else {
                (vec![], desc)
            };
            let accent = ui.theme().accent;
            if !stats.is_empty() {
                ui.text(stats.join(" · ")).w_fill().font_bold();
            }
            let body = body.lines().map(detail_line).collect::<Vec<_>>().join("\n");
            // The dialog already scrolls when its content exceeds the window.
            ui.column().w_fill().gap(6).children(|ui| {
                for line in body.lines().map(str::trim).filter(|s| !s.is_empty()) {
                    let title = kind == "item"
                        && line.chars().count() <= 12
                        && line.chars().all(char::is_alphabetic);
                    if title
                        || ["冷却", "大乱斗", "最大", "上限", "至多", "最多", "奖励："]
                            .iter()
                            .any(|k| line.contains(k))
                    {
                        ui.text(line).w_fill().font_bold().text_color(accent);
                    } else if line.contains(['%', '×', '+']) || line.contains("随等级") {
                        ui.text(line).w_fill().font_bold();
                    } else {
                        ui.text(line).w_fill();
                    }
                }
            });
            ui.text(format!("CommunityDragon · {}", self.dict.patch_version))
                .muted();
            if ui.button("关闭").clicked() {
                ui.close_dialog("asset");
            }
        });
    }
}

// Move paired mode overrides out of the middle of a sentence.
fn detail_line(line: &str) -> String {
    if let Some((before, rest)) = line.split_once("（大乱斗 ")
        && let Some((aram, rest)) = rest.split_once("）（海克斯大乱斗 ")
        && let Some((hex, after)) = rest.split_once('）')
        && !aram.contains(['（', '）'])
        && !hex.contains('（')
        && !after.contains("（大乱斗 ")
    {
        return format!("{before}{after}\n大乱斗 {aram}\n海克斯大乱斗 {hex}");
    }
    line.to_owned()
}

#[test]
fn asset_dialog_offscreen() -> Result<()> {
    check_dialog(None)
}

#[test]
#[ignore]
fn asset_dialog_live() -> Result<()> {
    check_dialog(Some(meta_data::sync_cdragon_dictionary()?))
}

#[cfg(test)]
fn check_dialog(live: Option<MetaSnapshot>) -> Result<()> {
    struct Preview(Dashboard);
    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.open_dialog("asset");
            self.0.asset_dialog(ui);
        }
    }
    let mut app = Preview(Dashboard::load(Storage::open(":memory:")?, String::new())?);
    for (kind, id, name, description, expected) in [
        (
            "augment",
            3048,
            "弹跳蜜蜂",
            "施放技能后，你的下一次普攻会弹跳至相距最近的那个敌人，造成60%原伤害。\n任务：将普攻弹跳至敌方英雄10/40/163次\n奖励：每任务等级获得+30攻击力和额外一次弹跳",
            vec!["10/40/163次", "+30攻击力", "额外一次弹跳"],
        ),
        (
            "item",
            6672,
            "海妖杀手",
            "45攻击力\n40%攻击速度\n4%移动速度\n放倒它\n每第三次攻击造成150~200 额外物理伤害（攻击特效），基于目标的已损失生命值至多提升至基础伤害的 1.75 倍（最高 +75%）。\n随等级成长：1~8级 150，9级起每级 +5，18级 200\n默认近战 × 1，远程 × 0.8（120~160）\n大乱斗：近战 × 1，远程 × 1\n海克斯大乱斗：近战 × 1，远程 × 1",
            vec!["每第三次攻击", "1.75", "海克斯大乱斗", "+45 攻击力"],
        ),
        (
            "item",
            3078,
            "三相之力",
            "36攻击力\n30%攻击速度\n333生命值\n15技能急速\n咒刃 冷却：1.5秒\n施放技能后，下一次攻击造成200%基础攻击力的额外物理伤害。\n加快\n攻击提供20移动速度，持续2秒。",
            vec!["咒刃", "基础攻击力", "加快", "移动速度", "+36 攻击力"],
        ),
        (
            "item",
            3153,
            "破败王者之刃",
            "40攻击力\n25%攻击速度\n10%生命偷取\n雾之锋\n攻击造成目标当前生命值的近战9% / 远程6%（大乱斗 近战12% / 远程10%）（海克斯大乱斗 近战9% / 远程6%）额外物理伤害。\n对小兵和野怪伤害上限为100。\n噬影 冷却：15秒\n攻击英雄3次后使其减速30%，持续1秒。",
            vec!["当前生命", "12%", "野怪", "30%", "+40 攻击力"],
        ),
    ] {
        if let Some(dict) = &live {
            app.0.dict = dict.clone();
        } else {
            app.0.dict.assets = vec![Asset {
                id,
                name: name.into(),
                icon: format!("{kind}/test"),
                description: description.into(),
                summary: String::new(),
                price: None,
                rarity: None,
            }];
        }
        app.0.detail.set(Some((kind, id, Some(157))));
        let mut renderer = cpui::Offscreen::new(1024., 768., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        for _ in 0..3 {
            ctx.frame(&mut renderer, &mut app);
        }
        let nodes = ctx.accessibility().nodes;
        let labels = nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join("\n");
        println!("{labels}");
        assert!(!labels.contains("待确认"));
        let compact = labels.replace(char::is_whitespace, "");
        if id == 3153 {
            let modes = labels.replace(' ', "");
            assert!(modes.contains("近战9%/远程6%"));
            assert!(modes.contains("\n大乱斗近战12%/远程10%"));
            assert!(modes.contains("上限") || modes.contains("最大"));
        }
        let required: &[&str] = match id {
            3078 => &["200%", "冷却", "1.5秒", "20移动速度", "2秒"],
            3153 => &[
                "近战",
                "远程",
                "9%",
                "6%",
                "大乱斗",
                "10%",
                "小兵",
                "100",
                "英雄",
                "3次",
                "减速",
                "1秒",
                "冷却",
                "15秒",
            ],
            _ => &[],
        };
        for token in required {
            assert!(compact.contains(token), "缺少 {token}");
        }
        let bounds = |token: &str| {
            nodes
                .iter()
                .find(|(_, n)| n.label().or(n.value()).is_some_and(|v| v.contains(token)))
                .and_then(|(_, n)| n.bounds())
                .unwrap()
        };
        let footer = bounds("CommunityDragon");
        if matches!(id, 3078 | 3153) {
            assert!(footer.y1 <= 720., "{footer:?}");
        }
        for token in &expected {
            let rect = bounds(token);
            assert!(
                rect.y1 <= footer.y0 && rect.y0 >= 0. && rect.x1 <= 1024.,
                "{rect:?} {footer:?}"
            );
        }
        for token in expected {
            assert_eq!(labels.matches(token).count(), 1, "{token}");
        }
    }
    Ok(())
}
#[test]
fn scoped_augment_statistics() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    let mut hero = app.meta.champions[0].clone();
    hero.id = 1;
    for (band, (games, rate)) in [
        (15121, 45.9361),
        (7086, 46.5989),
        (5199, 45.4703),
        (994, 45.8753),
    ]
    .into_iter()
    .enumerate()
    {
        hero.games = 20000;
        hero.augments = vec![AugmentMeta {
            id: 1002,
            games,
            win_rate: rate,
            low_sample: band == 3,
        }];
        if band == 0 {
            app.meta.champions = vec![hero.clone()]
        } else {
            app.meta
                .bands
                .insert(BANDS[band].into(), vec![hero.clone()]);
        }
    }
    for (band, expected) in [
        "全分段 · 样本 15121 场",
        "娱乐段 · 样本 7086 场",
        "中分段 · 样本 5199 场",
        "高分段 · 样本 994 场 · 样本少",
    ]
    .into_iter()
    .enumerate()
    {
        app.band = band;
        assert!(app.augment_stat(band, Some(1), 1002).ends_with(expected));
    }
    app.meta.bands.get_mut("high").unwrap()[0].augments.clear();
    assert!(
        app.augment_stat(3, Some(1), 1002)
            .ends_with("高分段 · 暂无统计")
    );
    app.meta.bands.remove("high");
    assert!(app.band_rows().is_empty());
    assert!(app.augment_stat(0, Some(1), 1002).contains("15121 场"));
    Ok(())
}

#[test]
fn match_build_dictionary_refresh() -> Result<()> {
    assert!(ITEM_NAMES.windows(2).all(|w| w[0].0 < w[1].0));
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.dict.assets.clear();
    assert_eq!(app.names("item", &[1042, 991042]), "短剑 · 物品 #991042");
    let mut updated = app.dict.clone();
    updated.assets.push(Asset {
        id: 1042,
        name: "同步后的短剑".into(),
        icon: "item/test".into(),
        description: String::new(),
        summary: String::new(),
        price: None,
        rarity: None,
    });
    app.dict = updated;
    assert_eq!(app.item_name(1042), "同步后的短剑");
    app.dict.assets[0].name = "Item 1042".into();
    assert_eq!(app.item_name(1042), "Item 1042");
    app.dict.source = "cdragon".into();
    let hero = &mut app.dict.assets[0];
    hero.id = 1;
    hero.icon = "champion/1.png".into();
    hero.description = "Updated Title".into();
    assert_eq!(app.hero_label(1), "Updated Title");
    Ok(())
}

fn portrait_version(patch: &str) -> Option<String> {
    let mut parts = patch.split('.');
    let [a, b, c] = [parts.next()?, parts.next()?, parts.next().unwrap_or("1")];
    (parts.next().is_none()
        && [a, b, c]
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|v| v.is_ascii_digit())))
    .then(|| format!("{a}.{b}"))
}
#[cfg(test)]
fn portrait_from(
    root: &Path,
    patch: &str,
    hero: u32,
    network: Option<meta_data::DataNetwork>,
    active: impl Fn() -> bool,
) -> Option<Bitmap> {
    let client = std::cell::OnceCell::new();
    portrait_at(root, patch, hero, active, |url| {
        use std::io::Read;
        let http = client
            .get_or_init(|| network.as_ref()?.client(Duration::from_secs(5)).ok())
            .as_ref()?;
        let response = http.get(url).send().ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return None;
        }
        let mut bytes = Vec::new();
        response.take(1048577).read_to_end(&mut bytes).ok()?;
        (bytes.len() <= 1048576).then_some(bytes)
    })
}

#[cfg(test)]
fn portrait_at(
    root: &Path,
    patch: &str,
    hero: u32,
    active: impl Fn() -> bool,
    mut get: impl FnMut(String) -> Option<Vec<u8>>,
) -> Option<Bitmap> {
    let parts = patch.split('.').collect::<Vec<_>>();
    if hero == 0
        || parts.len() != 3
        || parts
            .iter()
            .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()))
        || !active()
    {
        return None;
    }
    let version = format!("{}.{}", parts[0], parts[1]);
    let path = root
        .join(crate::local_profile::DIRECTORY)
        .join("icons")
        .join(patch.replace('.', "_"))
        .join("portrait_verified")
        .join(format!("{hero}.png"));
    let decode = |bytes: &[u8]| {
        if bytes.get(0..8)? != b"\x89PNG\r\n\x1a\n"
            || bytes.get(16..24)? != [0, 0, 0, 128, 0, 0, 0, 128]
        {
            return None;
        }
        let bitmap = Bitmap::from_png(bytes).ok()?;
        (bitmap.size() == (128, 128)).then_some(bitmap)
    };
    if let Ok(bytes) = fs::read(&path) {
        return decode(&bytes).filter(|_| active());
    }
    let matches = |data: Option<Vec<u8>>| {
        data.and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|m| {
                m["version"]
                    .as_str()
                    .map(|s| s.split('+').next() == Some(patch))
            })
            .unwrap_or(false)
    };
    // Select once. Never retry the image across builds.
    let source = [version.as_str(), "latest"].into_iter().find(|v| {
        active()
            && matches(get(format!(
                "https://raw.communitydragon.org/{v}/content-metadata.json"
            )))
    })?;
    if !active() {
        return None;
    }
    let cd = CD.replace("/latest/", &format!("/{source}/"));
    let bytes = get(format!("{cd}/v1/champion-icons/{hero}.png"))?;
    let bitmap = decode(&bytes)?;
    if !active()
        || !matches(get(format!(
            "https://raw.communitydragon.org/{source}/content-metadata.json"
        )))
        || !active()
    {
        return None;
    }
    // Publish without replacing a concurrent writer.
    fs::create_dir_all(path.parent()?).ok()?;
    let tmp = path.with_extension(format!(
        "{}-{:?}.tmp",
        std::process::id(),
        std::thread::current().id()
    ));
    let mut file = fs::File::create_new(&tmp).ok()?;
    let written = std::io::Write::write_all(&mut file, &bytes).is_ok();
    drop(file);
    let published = written
        && active()
        && (fs::hard_link(&tmp, &path).is_ok() || fs::read(&path).ok().as_ref() == Some(&bytes));
    let _ = fs::remove_file(tmp);
    (published && active()).then_some(bitmap)
}

#[test]
fn portrait_sources() {
    // Synthetic 128 x 128 grayscale PNG.
    let png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 128, 0, 0, 0, 128,
        8, 0, 0, 0, 0, 230, 85, 62, 23, 0, 0, 0, 38, 73, 68, 65, 84, 120, 156, 237, 193, 1, 1, 0,
        0, 0, 130, 32, 255, 175, 110, 72, 64, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 239,
        6, 64, 128, 0, 1, 249, 199, 173, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let good = Some(br#"{"version":"16.24.3+test"}"#.to_vec());
    let bad = Some(br#"{"version":"16.24.2"}"#.to_vec());
    let base = std::env::temp_dir().join(format!("portrait-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    for (name, expected, success) in [
        ("fixed", "FIF", true),
        ("fallback", "FLIL", true),
        ("offline_fixed", "FLIL", true),
        ("wrong", "FL", false),
        ("race", "FLIL", false),
        ("offline", "FL", false),
        ("conflict", "FIF", false),
        ("invalid", "FI", false),
        ("cancel", "F", false),
        ("inactive", "", false),
        ("image_error", "FI", false),
    ] {
        let root = base.join(name);
        let path = root
            .join(crate::local_profile::DIRECTORY)
            .join("icons/16_24_3/portrait_verified/1.png");
        let mut calls = String::new();
        let valid = std::cell::Cell::new(name != "inactive");
        let b = portrait_at(
            &root,
            "16.24.3",
            1,
            || valid.get(),
            |url| {
                let fixed = url.starts_with("https://raw.communitydragon.org/16.24/");
                assert!(fixed || url.starts_with("https://raw.communitydragon.org/latest/"));
                if url.ends_with("/v1/champion-icons/1.png") {
                    assert_eq!(fixed, expected.starts_with("FI"));
                    calls.push('I');
                    return match name {
                        "invalid" => Some(vec![0]),
                        "image_error" => None,
                        _ => Some(png.clone()),
                    };
                }
                assert!(url.ends_with("/content-metadata.json"));
                calls.push(if fixed { 'F' } else { 'L' });
                match name {
                    "cancel" => {
                        valid.set(false);
                        good.clone()
                    }
                    "offline" => None,
                    "offline_fixed" if fixed => None,
                    "wrong" => bad.clone(),
                    "race" if calls.ends_with("IL") => bad.clone(),
                    "conflict" if calls.ends_with("IF") => {
                        fs::create_dir_all(path.parent().unwrap()).unwrap();
                        fs::write(&path, b"other").unwrap();
                        good.clone()
                    }
                    _ if fixed && expected.starts_with("FL") => bad.clone(),
                    _ => good.clone(),
                }
            },
        );
        assert_eq!(calls, expected, "{name}");
        assert_eq!(b.is_some(), success, "{name}");
        if name == "conflict" {
            assert_eq!(fs::read(path).unwrap(), b"other");
        } else {
            assert_eq!(path.exists(), success);
        }
    }
    let root = base.join("fixed");
    let legacy = root
        .join(crate::local_profile::DIRECTORY)
        .join("icons/16_24_4/portrait");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("1.png"), &png).unwrap();
    assert!(portrait_from(&root, "16.24.4", 1, None, || true).is_none());
    assert!(portrait_at(&root, "16.24.3", 1, || true, |_| panic!()).is_some());
    assert!(portrait_from(&base, "16.24.3", 1, None, || true).is_none());
    assert!(portrait_at(&base, "16.24.3", 0, || true, |_| panic!()).is_none());
    fs::remove_dir_all(base).unwrap();
}

impl IconStore {
    pub(super) fn cached_draft_item(&self, id: i64) -> Option<&Bitmap> {
        self.images.get(&format!("item/{id}"))
    }
    pub(super) fn draft_portrait(&self, ui: &mut Ui, id: i64, name: &str, size: i32) {
        let key = format!("champion/{id}");
        if let Some(image) = self.images.get(&key) {
            ui.image(image).size(size, size);
            return;
        }
        if id > 0 {
            self.enqueue(ui, ("champion", id, key, None));
        }
        let t = ui.theme();
        ui.row()
            .w(size)
            .h(size)
            .rounded(7)
            .items_center()
            .bg(t.muted)
            .children(|ui| {
                ui.spacer();
                ui.text(name.trim().chars().next().unwrap_or('·').to_string())
                    .text_size((size * 3 / 5).clamp(10, 14) as f32)
                    .font_bold()
                    .text_color(t.accent);
                ui.spacer();
            });
    }
}

use overlay_ocr::companion::IconPixels;
type HudKey = (&'static str, i64);
#[derive(Default)]
struct HudCache {
    ready: HashMap<HudKey, IconPixels>,
    in_flight: HashSet<HudKey>,
    failed_until: HashMap<HudKey, Instant>,
}
impl HudCache {
    fn finish(&mut self, key: HudKey, icon: Option<IconPixels>) {
        self.in_flight.remove(&key);
        if let Some(icon) = icon {
            self.ready.insert(key, icon);
            self.failed_until.remove(&key);
        } else {
            self.failed_until.insert(key, Instant::now() + ICON_RETRY);
        }
    }
}
#[derive(Default)]
pub(crate) struct HudIconProvider {
    cache: Arc<Mutex<HudCache>>,
    queue: Option<mpsc::Sender<HudKey>>,
}
fn hud_pixels(bitmap: Bitmap) -> Option<IconPixels> {
    use std::hash::{DefaultHasher, Hasher};
    let (w, h) = bitmap.size();
    let mut hash = DefaultHasher::new();
    hash.write(bitmap.rgba());
    Some(IconPixels {
        width: w.try_into().ok()?,
        height: h.try_into().ok()?,
        hash: hash.finish(),
        rgba: Arc::from(bitmap.rgba()),
    })
}
impl HudIconProvider {
    pub(crate) fn new(dict: &MetaSnapshot, network: Option<meta_data::DataNetwork>) -> Self {
        let mut provider = Self::default();
        let Some(root) = dirs::cache_dir() else {
            return provider;
        };
        let pinned = portrait_version(&dict.patch_version);
        let patch = dict
            .patch_version
            .replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        let dir = AssetCacheDir(
            root.join(crate::local_profile::DIRECTORY)
                .join("icons")
                .join(patch),
        );
        let links: HashMap<_, _> = dict
            .assets
            .iter()
            .filter_map(|a| {
                let (kind, path) = a.icon.split_once('/')?;
                let kind = match kind {
                    "item" => "item",
                    "augment" => "augment",
                    _ => return None,
                };
                (!path.is_empty()).then(|| ((kind, a.id), format!("{CD}/{path}")))
            })
            .collect();
        let (tx, rx) = mpsc::channel::<HudKey>();
        let (missing, downloads) = mpsc::channel::<(HudKey, std::path::PathBuf)>();
        provider.queue = Some(tx);
        let cache = Arc::downgrade(&provider.cache);
        let local = cache.clone();
        std::thread::spawn(move || {
            for key in rx {
                let Some(cache) = local.upgrade() else { break };
                let path = if key.0 == "champion" {
                    avatar_path(&dir, key.0, key.1)
                } else if let Some(path) = dir.icon(key.0, key.1) {
                    path
                } else {
                    cache.lock().unwrap().finish(key, None);
                    continue;
                };
                if let Some(icon) = cached(&path, || None).and_then(hud_pixels) {
                    cache.lock().unwrap().finish(key, Some(icon));
                } else if missing.send((key, path)).is_err() {
                    cache.lock().unwrap().finish(key, None);
                }
            }
        });
        std::thread::spawn(move || {
            let mut client = None;
            let mut version = DragonVersion::default();
            for (key, path) in downloads {
                if cache.strong_count() == 0 {
                    break;
                }
                if client.is_none() {
                    client = network.as_ref().and_then(|n| n.client(Duration::from_secs(8)).ok());
                }
                let get = |link| {
                    Some(client.as_ref()?.get(link).send().ok()?.error_for_status().ok()?.bytes().ok()?.to_vec())
                };
                let image = if key.0 == "champion" {
                    avatar(&path, key.0, key.1, || pinned.clone(), get)
                } else {
                    cached(&path, || {
                        let http = client.as_ref()?;
                        let link = links.get(&key).cloned().or_else(|| {
                            let v = if key.0 == "item" {
                                version.resolve(None, || latest(http))?
                            } else {
                                String::new()
                            };
                            url(key.0, key.1, &v)
                        })?;
                        get(link)
                    })
                }
                .and_then(hud_pixels);
                if let Some(cache) = cache.upgrade() {
                    cache.lock().unwrap().finish(key, image);
                }
            }
        });
        provider
    }
    pub(crate) fn get(&self, kind: &'static str, id: i64) -> Option<IconPixels> {
        let key = (kind, id);
        let tx = self.queue.as_ref()?;
        let mut cache = self.cache.lock().unwrap();
        if let Some(icon) = cache.ready.get(&key) {
            return Some(icon.clone());
        }
        if cache.failed_until.get(&key).is_some_and(|until| *until > Instant::now()) {
            return None;
        }
        cache.failed_until.remove(&key);
        if cache.in_flight.insert(key) && tx.send(key).is_err() {
            cache.finish(key, None);
        }
        None
    }
}
