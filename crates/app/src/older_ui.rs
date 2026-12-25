use league_bridge::older::{Cursor, Error as PageError, Page as Batch};

#[derive(Default)]
struct Paging {
    cursor: Option<Cursor>,
    #[cfg(test)]
    simulated: bool,
    pending: Option<OlderPage>,
    scope: Option<(String, String, String, bool)>,
    temporary: std::collections::HashSet<GameKey>,
    note: String,
    stopped: bool,
    offset: usize,
}
impl Paging {
    fn error(&mut self, e: PageError) {
        use PageError::*;
        self.stopped = matches!(e, End | Repeated);
        self.note = match e {
            End => "已到末页",
            Repeated => "批次重复，已停止",
            Forbidden => "无权查看该玩家战绩",
            CrossRegion => "仅支持当前区服",
            Busy => "正在处理其他请求，请稍后重试",
            Stale => "会话已变更",
            Unavailable => "当前不可用",
            Storage => "归档失败，请重试",
            Failed | Invalid => "加载失败，请重试",
        }
        .into();
    }
    fn available(&self) -> bool {
        #[cfg(test)]
        if self.simulated {
            return true;
        }
        self.cursor.as_ref().is_some_and(Cursor::valid)
    }
    fn invalid(&self, history: bool, archive: bool) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|s| !history || archive != s.3 || !self.available())
    }
}
fn linkable(m: &MatchRecord, p: &P) -> bool {
    (if m.platform_id == "DEMO" {
        league_bridge::public_identity(
            if p.puuid == "0" {
                "demo-zero"
            } else {
                &p.puuid
            },
            &p.riot_name,
        )
    } else {
        league_bridge::public_identity(&p.puuid, &p.riot_name)
    }) && m.participants.iter().filter(|q| q.puuid == p.puuid).count() == 1
}
impl Dashboard {
    fn detach(&mut self) -> Vec<MatchRecord> {
        let keys = &self.players.pages.temporary;
        if keys.is_empty() {
            return vec![];
        }
        let current = self.game_key(self.index);
        let origin = self.origin.and_then(|i| self.game_key(i));
        let removed = self
            .games
            .extract_if(.., |m| keys.contains(&(m.platform_id.clone(), m.game_id)))
            .collect();
        self.index = current
            .as_ref()
            .and_then(|k| self.locate_game(k))
            .or_else(|| {
                self.games.iter().position(|m| {
                    self.selected
                        .as_ref()
                        .is_some_and(|id| m.participants.iter().any(|p| p.puuid == *id))
                        && current.as_ref().is_some_and(|k| k.0 == m.platform_id)
                })
            })
            .unwrap_or(0);
        self.origin = origin.as_ref().and_then(|k| self.locate_game(k));
        self.details.take();
        self.chart = None;
        self.analyze();
        removed
    }
    pub(super) fn permanent(&mut self, m: &MatchRecord) {
        self.players
            .pages
            .temporary
            .remove(&(m.platform_id.clone(), m.game_id));
    }
    fn page_scope(&self) -> Option<(String, String, String, bool)> {
        if self.waiting_for_self() && self.page == 2 && self.sidebar_verified {
            let (region, owner) = self.login.as_ref()?;
            let card = self.connected.as_ref()?;
            return (owner == &self.account
                && platform_code(&card.region) == *region
                && league_bridge::public_identity(owner, &card.name))
            .then(|| {
                (
                    owner.clone(),
                    card.region.clone(),
                    owner.clone(),
                    self.automation.archive,
                )
            });
        }
        let m = self.games.get(self.index)?;
        let id = self.selected.as_ref()?;
        let p = m.participants.iter().find(|p| p.puuid == *id)?;
        (self.page == 2
            && linkable(m, p)
            && (p.platform_id.is_empty()
                || platform_code(&p.platform_id) == platform_code(&m.platform_id)))
        .then_some((
            self.verified_player(m)?.into(),
            m.platform_id.clone(),
            id.clone(),
            self.automation.archive,
        ))
    }
    pub(super) fn poll_pages(&mut self) {
        let cfg = &self.automation;
        for v in &mut self.players.parked {
            if v.pages.invalid(cfg.history, cfg.archive) {
                v.pages = Paging::default();
                v.extra.clear();
            }
        }
        if self.players.pages.invalid(cfg.history, cfg.archive)
            || (self.players.pages.scope.is_some() && self.players.pages.scope != self.page_scope())
        {
            let was_owner = self.selected.as_ref() == Some(&self.account)
                && self
                    .games
                    .get(self.index)
                    .is_some_and(|m| self.verified_player(m).is_some());
            self.detach();
            self.players.pages = Paging::default();
            if was_owner
                && !self
                    .games
                    .get(self.index)
                    .is_some_and(|m| m.participants.iter().any(|p| self.mine(m, p)))
            {
                self.selected = None;
                self.profile = None;
                self.players.waiting = true;
                self.resolve_landing();
            }
            return;
        }
        if let Some((id, result)) = self.players.pages.cursor.as_mut().and_then(Cursor::poll) {
            self.complete_batch(id, result);
        }
    }
    fn complete_batch(&mut self, id: u64, result: std::result::Result<Batch, PageError>) {
        let Some(req) = self.players.pages.pending.clone() else {
            return;
        };
        if req.serial != id
            || !self.players.pages.available()
            || self.players.pages.scope != self.page_scope()
            || !self.finish_older_page(&req)
        {
            return;
        }
        let page = match result {
            Ok(p) => p,
            Err(e) => {
                self.players.pages.error(e);
                return;
            }
        };
        if page.archived != self.automation.archive
            || page.records.iter().any(|m| {
                m.platform_id != req.platform
                    || !m.participants.iter().any(|p| p.puuid == req.player)
            })
        {
            self.players.pages.error(PageError::Invalid);
            return;
        }
        let restore = self.archive_navigation();
        let checked = page.next_offset.saturating_sub(self.players.pages.offset);
        self.players.pages.offset = page.next_offset;
        let mut added = 0;
        let mut seen: std::collections::HashSet<_> = self
            .games
            .iter()
            .map(|m| (m.platform_id.clone(), m.game_id))
            .collect();
        for m in page.records {
            let key = (m.platform_id.clone(), m.game_id);
            if seen.insert(key.clone()) {
                if !page.archived {
                    self.players.pages.temporary.insert(key);
                }
                self.games.push(m);
                added += 1;
            }
        }
        self.details.take();
        self.refresh_archive(restore);
        self.players.pages.stopped = page.end;
        self.players.pages.note = format!(
            "核对 {checked} 场 · 新增 {added} 场{}",
            if page.end {
                " · 已到末页"
            } else {
                " · 可继续"
            }
        );
    }
    fn older_button(&mut self, ui: &mut Ui) {
        if self.selected.is_none() && !self.waiting_for_self() {
            return;
        }
        let scope = self.page_scope();
        let pages = &mut self.players.pages;
        let mut reason = None;
        if !self.automation.history {
            reason = Some("战绩查询已关闭")
        } else if let Some((owner, region, player, _)) = &scope {
            if pages.scope.is_none() && !pages.available() {
                match self
                    .worker
                    .as_ref()
                    .ok_or(PageError::Unavailable)
                    .and_then(|w| w.older_history(owner, region, player))
                {
                    Ok(c) => {
                        pages.cursor = Some(c);
                        pages.scope = scope;
                        pages.note.clear();
                    }
                    Err(e) => pages.error(e),
                }
            }
        } else {
            reason = Some("仅限当前区服已公开玩家")
        }
        let loading = pages.pending.is_some();
        let disabled = reason.is_some() || loading || pages.stopped || !pages.available();
        let mut request = false;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            request = ui
                .button(if loading {
                    "加载中…"
                } else {
                    "加载更早战绩"
                })
                .disabled(disabled)
                .clicked()
                && !disabled;
            if !self.automation.archive {
                ui.text("仅本页签").muted();
            }
            ui.text(reason.unwrap_or(&pages.note)).muted().text_size(12);
        });
        if request && let Some(req) = self.begin_older_page() {
            let pages = &mut self.players.pages;
            pages.note.clear();
            #[cfg(test)]
            if pages.simulated {
                return;
            }
            if let Err(e) = pages.cursor.as_mut().unwrap().request(req.serial) {
                pages.pending = None;
                pages.error(e);
            }
        }
    }
}

#[test]
fn member_page_navigation() -> Result<()> {
    let mut app = Dashboard::load(Storage::open(":memory:")?, String::new())?;
    app.games.truncate(1);
    let g = &mut app.games[0];
    g.platform_id = "HN1".into();
    for (i, p) in g.participants.iter_mut().enumerate() {
        p.platform_id = "HN1".into();
        p.puuid = format!("test-{i}");
    }
    app.apply_events([
        BridgeEvent::Account("test-0".into()),
        BridgeEvent::Connected("HN1".into(), "测试".into()),
    ]);
    app.automation.history = true;
    app.automation.archive = true;
    app.page = 1;
    app.inspect(0, "test-1".into());
    app.players.pages.scope = app.page_scope();
    app.players.pages.simulated = true;
    let req = app.begin_older_page().unwrap();
    let mut newer = app.games[0].clone();
    newer.game_creation += 1;
    newer.game_id = 100;
    app.park();
    app.complete_batch(req.serial, Err(PageError::Repeated));
    assert!(!app.players.pages.stopped);
    app.activate(0);
    app.complete_batch(
        req.serial,
        Ok(Batch {
            records: vec![newer],
            next_offset: 1,
            end: true,
            archived: true,
        }),
    );
    assert_eq!(app.index, 1);
    assert_eq!(app.origin, Some(1));
    assert_eq!(app.games[0].game_id, 100);
    assert!(app.players.pages.temporary.is_empty());
    let mut buf = cpui::Offscreen::new(1080., 800., 1.)?;
    let mut ctx = cpui::Context::new(Theme::light());
    for _ in 0..3 {
        ctx.frame(&mut buf, &mut app);
    }
    let tree = ctx.accessibility();
    for text in [
        "加载更早战绩",
        "已到末页",
        "返回对局",
        "下页",
        "＋ 查询玩家",
    ] {
        let rect = tree
            .nodes
            .iter()
            .find_map(|(_, n)| {
                n.label()
                    .or(n.value())
                    .filter(|v| v.contains(text))
                    .and_then(|_| n.bounds())
            })
            .expect(text);
        assert!(
            rect.x0 >= 0.
                && rect.x1 <= 1080.
                && rect.y0 >= 0.
                && rect.y1 <= 800.
                && rect.x1 > rect.x0
                && rect.y1 > rect.y0,
            "{text}"
        );
    }
    if let Some(dir) = std::env::var_os("TABS_QA") {
        let mut bytes = b"P6\n1080 800\n255\n".to_vec();
        bytes.extend(
            buf.snapshot()
                .pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
        std::fs::write(std::path::Path::new(&dir).join("member.ppm"), bytes)?;
    }
    app.back();
    assert_eq!((app.page, app.index, app.games.len()), (1, 1, 2));
    Ok(())
}
