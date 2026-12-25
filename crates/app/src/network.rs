use super::*;
use meta_data::DataNetwork;
use std::sync::mpsc;

const KEY: &str = "data_network";
const INVALID: &str = "代理地址无效，请填写主机和端口，勿包含账号、密码或路径";

#[derive(Default)]
pub(super) struct Settings {
    pub saved: Option<DataNetwork>,
    mode: u8,
    address: String,
    message: String,
    probe: Option<mpsc::Receiver<String>>,
    report: String,
}

impl Settings {
    pub fn load(db: &Storage) -> Self {
        let mut state = Self::default();
        match db.setting(KEY).as_ref().map(|v| v.as_deref()) {
            Ok(None | Some("system")) => (),
            Ok(Some("direct")) => state.mode = 1,
            Ok(Some(value)) if value.starts_with("http:") => {
                state.mode = 2;
                state.address = value[5..].into();
            }
            _ => state.mode = 3,
        }
        let network = state.draft();
        if state.mode > 2 || network.validate().is_err() {
            return Self {
                message: "无法读取有效配置，已暂停资料联网，请重新保存".into(),
                ..Default::default()
            };
        }
        state.saved = Some(network);
        state
    }

    fn draft(&self) -> DataNetwork {
        match self.mode {
            1 => DataNetwork::Direct,
            2 => DataNetwork::Http(self.address.trim().into()),
            _ => DataNetwork::System,
        }
    }

    pub fn pending(&self) -> bool {
        self.saved.as_ref() != Some(&self.draft())
    }

    fn save(&mut self, db: &Storage) -> std::result::Result<(), &'static str> {
        let network = self.draft();
        network.validate().map_err(|_| INVALID)?;
        let value = match &network {
            DataNetwork::System => "system".into(),
            DataNetwork::Direct => "direct".into(),
            DataNetwork::Http(addr) => format!("http:{addr}"),
        };
        db.save_setting(KEY, &value)
            .map_err(|_| "保存失败，原配置未更改")?;
        self.saved = Some(network);
        self.report.clear();
        Ok(())
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.probe {
            self.report = match rx.try_recv() {
                Ok(report) => report,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => "测试中断，请重试".into(),
            };
            self.probe = None;
        }
    }
}

impl Dashboard {
    pub(super) fn network_settings(&mut self, ui: &mut Ui) {
        let state = &mut self.network;
        state.poll();
        ui.heading("资料网络");
        ui.text("仅用于公开资料和图标。测试仅检查 GitHub / AramHex 和 CDragon 入口，不同步数据")
            .muted();
        let changed = ui
            .tabs(
                &mut state.mode,
                &[(0, "系统代理"), (1, "直连"), (2, "指定 HTTP 代理")],
            )
            .changed();
        let edited = state.mode == 2
            && ui
                .text_input(&mut state.address)
                .placeholder("127.0.0.1:端口（不支持账号密码）")
                .w(360)
                .changed();
        if changed || edited {
            state.message.clear();
            state.report.clear();
        }
        if state.pending() {
            ui.text("资料网络待保存，请保存后再测试或同步");
            if self.sync_rx.is_some() || state.probe.is_some() {
                ui.text("请等待当前任务结束后保存").muted();
            } else if ui.button("保存资料网络").clicked() {
                match state.save(&self.db) {
                    Ok(()) => {
                        self.icons.restart();
                        state.message = "资料网络已保存".into();
                    }
                    Err(e) => state.message = e.into(),
                }
            }
        } else if state.probe.is_none()
            && self.sync_rx.is_none()
            && ui.button("测试连接").clicked()
            && let Some(network) = state.saved.clone()
        {
            let (tx, rx) = mpsc::channel();
            state.probe = Some(rx);
            state.report.clear();
            let wake = ui.waker();
            std::thread::spawn(move || {
                let _ = tx.send(network.probe());
                wake.wake();
            });
        }
        if !state.message.is_empty() {
            ui.text(&state.message);
        }
        if state.probe.is_some() {
            ui.text("正在测试已保存的资料网络…");
        } else if !state.pending() && !state.report.is_empty() {
            for line in state.report.split(['；', '\n']) {
                ui.text(line);
            }
        }
    }
}

#[test]
fn network_roundtrip() -> Result<()> {
    let db = Storage::open(":memory:")?;
    let mut state = Settings::load(&db);
    assert_eq!(state.saved, Some(DataNetwork::System));
    state.mode = 1;
    state.save(&db)?;
    assert_eq!(Settings::load(&db).saved, Some(DataNetwork::Direct));
    state.mode = 2;
    state.address = "http://localhost:8080".into();
    state.save(&db)?;
    assert_eq!(Settings::load(&db).saved, Some(state.draft()));
    let original = db.setting(KEY)?;
    for bad in ["", "http://user:pass@localhost:8080", "localhost:8080/path"] {
        state.address = bad.into();
        assert!(state.pending());
        assert!(state.save(&db).is_err());
        assert_eq!(db.setting(KEY)?, original);
    }
    db.save_setting(KEY, "http:bad")?;
    let mut broken = Settings::load(&db);
    assert!(broken.pending() && broken.saved.is_none() && broken.address.is_empty());
    broken.save(&db)?;
    assert_eq!(Settings::load(&db).saved, Some(DataNetwork::System));
    Ok(())
}

#[test]
fn network_offscreen() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.page = 4;
    let mut ctx = cpui::Context::new(palette(false));
    let mut buf = cpui::Offscreen::new(1080., 640., 1.)?;
    let mut labels = |app: &mut Dashboard| {
        for _ in 0..3 {
            ctx.frame(&mut buf, app);
        }
        ctx.accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let initial = labels(&mut app);
    for label in [
        "游戏客户端",
        "重新检测",
        "恢复自动识别",
        "SGP 会话缓存",
        "资料网络",
        "系统代理",
        "直连",
        "指定 HTTP 代理",
        "测试连接",
        "同步最新数据",
    ] {
        assert!(initial.contains(label), "{initial}");
    }
    app.network.mode = 2;
    let pending = labels(&mut app);
    assert!(
        pending.contains("保存资料网络") && !pending.contains("同步最新数据"),
        "{pending}"
    );
    app.network.mode = 0;
    let (tx, rx) = mpsc::channel();
    app.network.probe = Some(rx);
    tx.send("AramHex latest.json 正常；CDragon content-metadata.json 下载失败".into())?;
    let report = labels(&mut app);
    assert!(
        report.contains("latest.json 正常") && report.contains("content-metadata.json 下载失败"),
        "{report}"
    );
    assert!(app.sync_status.is_empty());
    Ok(())
}
