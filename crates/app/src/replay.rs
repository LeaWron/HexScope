use super::*;
use league_bridge::replay::{Action, Request, State};
use std::{collections::HashMap, sync::mpsc};
type Key = (String, i64);
fn key(m: &MatchRecord) -> Key {
    (crate::platform_code(&m.platform_id), m.game_id)
}
#[derive(Default)]
pub(super) struct Panel {
    region: String,
    states: HashMap<Key, State>,
    pending: HashMap<Key, mpsc::Receiver<State>>,
}
pub(super) trait Submit {
    fn enqueue(&self, cmd: Command) -> bool;
}
impl Submit for league_bridge::CommandSender {
    fn enqueue(&self, cmd: Command) -> bool {
        self.send(cmd).is_ok()
    }
}
#[cfg(test)]
impl Submit for mpsc::Sender<Command> {
    fn enqueue(&self, cmd: Command) -> bool {
        self.send(cmd).is_ok()
    }
}
impl Panel {
    pub fn clear(&mut self) {
        self.states.clear();
        self.pending.clear()
    }
    pub fn connect(&mut self, r: &str) {
        if !core_model::same_platform(&self.region, &r) {
            self.clear();
            self.region = r.into()
        }
    }
    pub fn poll(&mut self) {
        self.pending.retain(|k, rx| {
            let state = match rx.try_recv() {
                Ok(s) => s,
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(_) => State::Failed,
            };
            self.states.insert(k.clone(), state);
            false
        })
    }
    pub fn submit(&mut self, db: &Storage, m: &MatchRecord, a: Action, tx: Option<&impl Submit>) {
        let k = key(m);
        if self.pending.contains_key(&k) {
            return;
        }
        let (reply, rx) = mpsc::channel();
        match (Request::archived(db, m, &self.region, a), tx) {
            (Ok(req), Some(tx)) => {
                if tx.enqueue(Command::Replay(req, reply)) {
                    self.pending.insert(k, rx);
                } else {
                    self.states.insert(k, State::Failed);
                }
            }
            (result, _) => {
                self.states
                    .insert(k, result.err().unwrap_or(State::Offline));
            }
        }
    }
    pub fn controls(&self, ui: &mut Ui, m: &MatchRecord) -> Option<Action> {
        use State::*;
        let k = key(m);
        let mut action = None;
        let message = if m.game_id <= 0
            || m.source != "sgp"
            || m.archived_at <= 0
            || league_bridge::sgp_base_url(&m.platform_id).is_none()
        {
            "本局无法回放"
        } else if self.region.is_empty() {
            "请连接游戏客户端"
        } else if !core_model::same_platform(&self.region, &m.platform_id) {
            "跨区对局不可回放"
        } else if self.pending.contains_key(&k) {
            "回放请求中…"
        } else {
            let state = self.states.get(&k).copied().unwrap_or(Unknown);
            if ui.button("刷新回放状态").clicked() {
                action = Some(Action::Check)
            }
            match state {
                Available => {
                    if ui.button("下载回放").clicked() {
                        action = Some(Action::Download)
                    }
                    ""
                }
                Ready => {
                    if ui.button("观看回放").clicked() {
                        action = Some(Action::Watch)
                    }
                    ""
                }
                Waiting => "客户端忙或正在检查，请稍后刷新",
                Downloading => "下载中，请稍后刷新",
                Submitted(Action::Watch) => "观看请求已提交",
                Submitted(_) => "下载请求已提交，请刷新进度",
                Failed => "回放请求失败，请刷新重试",
                Expired => "回放已过期或版本不兼容",
                Unsupported => "客户端不支持或未启用回放",
                Offline => "请连接游戏客户端",
                Region => "区服不匹配",
                Invalid => "未找到有效归档",
                Unknown => "回放状态未知，请刷新",
            }
        };
        if !message.is_empty() {
            ui.text(message).muted();
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Result<(Storage, MatchRecord)> {
        let mut db = Storage::open(":memory:")?;
        seed(&mut db)?;
        let mut m = db.get_match_detail("DEMO", 1)?.unwrap();
        assert!(Request::archived(&db, &m, "DEMO", Action::Check).is_err());
        m.platform_id = "HN1".into();
        m.source = "sgp".into();
        m.game_version = "16.2".into();
        m.archived_at = 123;
        for p in &mut m.participants {
            p.platform_id = m.platform_id.clone()
        }
        assert!(Request::archived(&db, &m, "HN1", Action::Check).is_err());
        db.upsert_match(&m, None)?;
        Ok((db, m))
    }
    #[test]
    fn archive_and_delayed_reply() -> Result<()> {
        let (db, mut m) = fixture()?;
        for r in ["", "HN2"] {
            assert!(Request::archived(&db, &m, r, Action::Check).is_err())
        }
        let mut panel = Panel::default();
        panel.connect("HN1");
        let (tx, rx) = mpsc::channel();
        for _ in 0..2 {
            panel.submit(&db, &m, Action::Check, Some(&tx))
        }
        let Command::Replay(_, reply) = rx.try_recv()? else {
            panic!()
        };
        assert!(rx.try_recv().is_err());
        let first = key(&m);
        m.game_id = 2;
        reply.send(State::Failed)?;
        panel.poll();
        assert_eq!(panel.states[&first], State::Failed);
        assert!(!panel.states.contains_key(&key(&m)));
        m.game_id = 1;
        panel.submit(&db, &m, Action::Check, Some(&tx));
        let Command::Replay(_, reply) = rx.try_recv()? else {
            panic!()
        };
        panel.connect("HN2");
        assert!(reply.send(State::Ready).is_err());
        panel.poll();
        assert!(panel.states.is_empty());
        m.game_id = -1;
        assert!(Request::archived(&db, &m, "HN1", Action::Check).is_err());
        Ok(())
    }
    struct Preview(Panel, MatchRecord);
    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui) {
            ui.column().gap(10).children(|ui| {
                for state in [
                    State::Available,
                    State::Downloading,
                    State::Ready,
                    State::Submitted(Action::Watch),
                    State::Expired,
                    State::Failed,
                ] {
                    self.0.states.insert(key(&self.1), state);
                    ui.row().items_center().gap(10).children(|ui| {
                        self.0.controls(ui, &self.1);
                    });
                }
            });
        }
    }
    #[test]
    fn offscreen() -> Result<()> {
        let (_, m) = fixture()?;
        let mut view = Preview(Panel::default(), m);
        view.0.connect("HN1");
        let mut ctx = cpui::Context::new(palette(false));
        let mut buf = cpui::Offscreen::new(640., 360., 1.)?;
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut view);
        }
        let labels = ctx
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or(n.value()))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(!labels.contains("播放未确认"));
        for label in [
            "下载回放",
            "观看回放",
            "下载中",
            "观看请求已提交",
            "已过期",
            "请求失败",
        ] {
            assert!(labels.contains(label), "{labels}")
        }
        if std::env::var_os("REPLAY_PREVIEW").is_some() {
            std::fs::write(
                "../../target/phase2-quality/replay/preview.rgb",
                buf.snapshot()
                    .pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    .collect::<Vec<_>>(),
            )?;
        }
        Ok(())
    }
}
