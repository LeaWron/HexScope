include!("history_cards.rs");
#[derive(Default)]
struct HistoryHome {
    review_source: Option<u64>,
    header: Option<lookup::HeaderRequest>,
    cards: HistoryCards,
    remote: RemoteHistory,
    revision: Option<usize>,
    detail: bool,
    editing: bool,
    restore: bool,
    offset: f32,
    page: usize,
    filters: HistoryFilters,
    filters_open: bool,
    advance: bool,
    fill_size: bool,
    query: String,
    roster: bool,
    data: Option<HistoryData>,
    applied: Option<HistoryFilters>,
    matching: Vec<usize>,
    wins: usize,
    losses: usize,
    remakes: usize,
    searched: Option<String>,
    people: Vec<usize>,
}
#[derive(Default, Clone, PartialEq)]
struct HistoryFilters {
    stars: bool,
    day: String,
    hero: String,
    mode: String,
    result: usize,
    peer: String,
    ally: Option<bool>,
}
impl HistoryFilters {
    fn accepts_day(&self, date: &str) -> bool {
        if let Some((from, to)) = self.day.split_once("..") {
            return date.get(..10).is_some_and(|day| from <= day && day <= to);
        }
        date.starts_with(&self.day)
    }

    fn accepts_result(&self, outcome: Option<bool>, remake: bool, abort: bool) -> bool {
        match self.result {
            0 => true,
            1 => outcome == Some(true),
            2 => outcome == Some(false),
            3 => outcome.is_none() && !remake && !abort,
            5 => abort,
            4 => remake,
            _ => false,
        }
    }
}
struct HistoryRow {
    starred: bool,
    i: usize,
    j: usize,
    date: String,
    hero: String,
    mode: String,
    outcome: Option<bool>,
    remake: bool,
    abort: bool,
    peers: Vec<(String, bool)>,
}
impl HistoryRow {
    fn relation(&self, id: &str) -> Option<bool> {
        self.peers.iter().find(|r| r.0 == id).map(|r| r.1)
    }
    fn matches(&self, f: &HistoryFilters) -> bool {
        (!f.stars || self.starred)
            && f.accepts_day(&self.date)
            && (f.hero.is_empty() || self.hero == f.hero)
            && (f.mode.is_empty() || self.mode == f.mode)
            && f.accepts_result(self.outcome, self.remake, self.abort)
            && (f.peer.is_empty()
                || self
                    .relation(&f.peer)
                    .is_some_and(|ally| f.ally.is_none_or(|v| v == ally)))
    }
}
struct Encounter {
    id: String,
    label: String,
    latest: (usize, usize),
    context: String,
    ally: usize,
    enemy: usize,
}
#[derive(Default)]
struct HistoryData {
    scope: (String, String, String, usize),
    rows: Vec<HistoryRow>,
    people: Vec<Encounter>,
    days: Vec<(String, String)>,
    heroes: Vec<(String, String)>,
    modes: Vec<(String, String)>,
}
fn visible_identity(m: &MatchRecord, q: &P) -> bool {
    let (base, _) = core_model::riot_id_parts(&q.riot_name, &q.riot_tag);
    linkable(m, q)
        && (base == q.riot_name
            || league_bridge::public_identity(
                if m.platform_id == "DEMO" && q.puuid == "0" {
                    "demo-zero"
                } else {
                    &q.puuid
                },
                base,
            ))
}

fn history_visible(m: &MatchRecord, q: &P) -> bool {
    m.game_id > 0
        && q.game_id == m.game_id
        && visible_identity(m, q)
        && (q.platform_id.is_empty()
            || platform_code(&q.platform_id) == platform_code(&m.platform_id))
}

fn history_modes() -> std::collections::BTreeSet<String> {
    [
        400, 420, 440, 430, 450, 480, 490, 900, 1900, 1700, 1710, 1750, 2300, 2400, 0,
    ]
    .into_iter()
    .map(|queue_id| {
        match_mode(&MatchRecord {
            queue_id,
            ..Default::default()
        })
    })
    .collect()
}

fn history_date_input(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let format = match raw.len() {
        8 => "%Y%m%d",
        10 => "%Y-%m-%d",
        _ => return None,
    };
    chrono::NaiveDate::parse_from_str(raw, format)
        .ok()
        .filter(|d| d.format(format).to_string() == raw)
        .map(|d| d.to_string())
}

fn history_date_select(ui: &mut Ui, day: &mut String, days: &[(String, String)]) {
    let today = chrono::Local::now().date_naive();
    let ranges = [7, 30].map(|n| {
        (
            format!("{}..{today}", today - chrono::Days::new(n - 1)),
            format!("近 {n} 天"),
        )
    });
    let label = if day.is_empty() {
        "全部日期"
    } else {
        ranges
            .iter()
            .find(|(key, _)| key == day)
            .map_or(day.as_str(), |(_, label)| label)
    };
    let trigger = ui
        .button(label)
        .outline()
        .icon_end(cpui::IconName::ChevronDown)
        .w_fill()
        .response();
    ui.popover(&trigger).w(224).children(|ui| {
        let mut draft = ui.local("history-date", String::new);
        if trigger.clicked() {
            draft.clear();
        }
        let input = ui
            .text_input(&mut draft)
            .placeholder("YYYY-MM-DD")
            .clearable()
            .w_fill()
            .response();
        if trigger.clicked() {
            ui.focus(&input);
        }
        if !draft.is_empty() {
            if let Some(date) = history_date_input(&draft) {
                if ui.menu_item(format!("选择 {date}")).clicked() {
                    *day = date;
                    ui.close_popover();
                }
            } else {
                ui.text("请输入有效日期 YYYY-MM-DD").muted();
            }
        }
        ui.local_mut("history-date", String::new, |s| *s = draft);
        ui.scroll()
            .w_fill()
            .h(32 * (days.len() + ranges.len()).min(7) as i32)
            .children(|ui| {
                for (key, label) in days
                    .iter()
                    .take(1)
                    .chain(&ranges)
                    .chain(days.iter().skip(1))
                {
                    if ui.menu_item(label).clicked() {
                        day.clone_from(key);
                        ui.close_popover();
                    }
                }
            });
    });
}

impl Dashboard {
    fn history_filter_controls(
        &self,
        ui: &mut Ui,
        f: &mut HistoryFilters,
        expanded: &mut bool,
        data: &HistoryData,
        allowed: bool,
    ) {
        let t = ui.theme();
        let count = [
            !f.day.is_empty(),
            !f.hero.is_empty(),
            !f.mode.is_empty(),
            f.result != 0,
            f.stars,
            !f.peer.is_empty(),
        ]
        .into_iter()
        .filter(|v| *v)
        .count();
        ui.row().items_center().gap(6).children(|ui| {
            if ui
                .button(if *expanded { "收起筛选" } else { "筛选" })
                .clicked()
            {
                *expanded = !*expanded;
            }
            if count > 0 {
                ui.text(format!("{count} 项")).text_color(t.accent);
                if ui.button("清除筛选").clicked() {
                    *f = Default::default();
                }
            }
        });
        if !*expanded {
            return;
        }
        ui.column()
            .w_fill()
            .p(8)
            .gap(5)
            .bg(t.surface)
            .rounded(6)
            .children(|ui| {
                history_date_select(ui, &mut f.day, &data.days);
                self.history_hero_select(ui, &mut f.hero, &data.heroes);
                ui.select(&mut f.mode, &data.modes).w_fill();
                ui.select(
                    &mut f.result,
                    &[
                        (0, "全部结果"),
                        (1, "胜利"),
                        (2, "失败"),
                        (4, "重开"),
                        (5, "中止"),
                        (3, "未知"),
                    ],
                )
                .w_fill();
                ui.row().gap(4).children(|ui| {
                    if allowed {
                        let mut r = self.players.reviews.borrow_mut();
                        if r.failed {
                            r.retry(ui);
                        } else if ui
                            .button(if f.stars {
                                "全部战绩"
                            } else {
                                "只看收藏"
                            })
                            .clicked()
                        {
                            f.stars = !f.stars;
                        }
                    }
                });
            });
        if !f.peer.is_empty() {
            ui.row().items_center().gap(8).children(|ui| {
                for (value, label) in [(None, "全部"), (Some(true), "同队"), (Some(false), "对手")]
                {
                    let button = ui.button(label);
                    if (if f.ally == value {
                        button.primary()
                    } else {
                        button
                    })
                    .clicked()
                    {
                        f.ally = value;
                    }
                }
            });
        }
    }
    fn history_data(
        &self,
        scope: (String, String, String, usize),
        records: &Records,
    ) -> HistoryData {
        let mut data = HistoryData {
            scope,
            ..Default::default()
        };
        let mut seen = std::collections::HashSet::new();
        let mut index = std::collections::HashMap::<String, usize>::new();
        let mut heroes = std::collections::BTreeSet::new();
        let mut days = std::collections::BTreeSet::new();
        let mut modes = history_modes();
        for (i, m) in self.games.iter().enumerate() {
            if m.platform_id != data.scope.0 {
                continue;
            }
            let Some(j) = self.focus(m) else { continue };
            let p = &m.participants[j];
            if p.puuid != data.scope.1 || !history_visible(m, p) || !seen.insert(m.game_id) {
                continue;
            }
            let date = start_label(records.start(m), false);
            let hero = self.champion_name(p.champion_id);
            let mode = match_mode(m);
            if let Some(day) = date.get(..10) {
                days.insert(day.to_owned());
            }
            heroes.insert(hero.clone());
            modes.insert(mode.clone());
            let mut peers = Vec::new();
            for (k, q) in m.participants.iter().enumerate() {
                if p.puuid == q.puuid || p.team_id <= 0 || q.team_id <= 0 || !history_visible(m, q)
                {
                    continue;
                }
                let n = *index.entry(q.puuid.clone()).or_insert_with(|| {
                    data.people.push(Encounter {
                        id: q.puuid.clone(),
                        label: name(q),
                        latest: (data.rows.len(), k),
                        context: String::new(),
                        ally: 0,
                        enemy: 0,
                    });
                    data.people.len() - 1
                });
                let peer = &mut data.people[n];
                let ally = p.team_id == q.team_id;
                if ally {
                    peer.ally += 1
                } else {
                    peer.enemy += 1
                }
                peers.push((q.puuid.clone(), ally));
            }
            let (outcome, remake) = history_result(records, m, p);
            data.rows.push(HistoryRow {
                starred: false,
                i,
                j,
                date,
                hero,
                mode,
                outcome,
                remake,
                abort: records.result_of(p) == core_model::ParticipantResult::Abort,
                peers,
            });
        }
        let mut counts = std::collections::HashMap::new();
        for person in &data.people {
            *counts.entry(person.label.clone()).or_insert(0usize) += 1;
        }
        let mut ordinals = std::collections::HashMap::new();
        for person in &mut data.people {
            if counts[&person.label] > 1 {
                let n = ordinals.entry(person.label.clone()).or_insert(0usize);
                *n += 1;
                let (row, k) = person.latest;
                let row = &data.rows[row];
                let q = &self.games[row.i].participants[k];
                person.context = format!("{} · {}", row.date, self.champion_name(q.champion_id));
                person.label.push_str(&format!(" · {n}"));
            }
        }
        let options = |title: &str, values: Vec<String>| {
            std::iter::once((String::new(), title.to_owned()))
                .chain(values.into_iter().map(|v| (v.clone(), v)))
                .collect()
        };
        data.days = options("全部日期", days.into_iter().rev().collect());
        data.heroes = options("全部英雄", heroes.into_iter().collect());
        data.modes = options("全部模式", modes.into_iter().collect());
        data
    }
    fn history_home(&mut self, ui: &mut Ui) {
        let Some((idx, j)) = self.games.iter().enumerate().find_map(|(i, g)| {
            self.focus(g)
                .filter(|&j| history_visible(g, &g.participants[j]))
                .map(|j| (i, j))
        }) else {
            ui.heading("暂无匹配战绩");
            return;
        };
        let g = &self.games[idx];
        let p = &g.participants[j];
        let scope = (
            g.platform_id.clone(),
            p.puuid.clone(),
            self.account.clone(),
            self.games.len(),
        );
        if self.profile.as_ref().is_none_or(|v| v.puuid != p.puuid) {
            self.load_profile(p.clone());
        }
        let mut h = std::mem::take(&mut self.players.home);
        let cold = self.details.borrow().is_none();
        let records =
            Self::records(&self.db, &self.games, &self.details).with_pages(&self.players.pages);
        if cold || h.data.as_ref().is_none_or(|v| v.scope != scope) {
            if h.data.as_ref().is_some_and(|d| {
                d.scope.0 != scope.0 || d.scope.1 != scope.1 || d.scope.2 != scope.2
            }) {
                h = HistoryHome::default();
            }
            h.data = Some(self.history_data(scope, &records));
            if !h.filters.peer.is_empty()
                && !h
                    .data
                    .as_ref()
                    .unwrap()
                    .people
                    .iter()
                    .any(|a| a.id == h.filters.peer)
            {
                h.filters.peer.clear();
                h.filters.ally = None;
            }
            h.applied = None;
            h.searched = None;
        }
        let allowed =
            self.review_region().as_deref() == Some(&platform_code(&self.games[idx].platform_id));
        {
            let mut r = self.players.reviews.borrow_mut();
            if allowed {
                r.read(self, &self.games[idx].platform_id);
            }
            let revision = allowed.then_some(r.revision);
            if h.revision != revision || h.applied.is_none() {
                for row in &mut h.data.as_mut().unwrap().rows {
                    let m = &self.games[row.i];
                    row.starred = allowed
                        && r.saved.get(&m.game_id).is_some_and(|v| v.starred)
                        && m.participants
                            .iter()
                            .any(|p| p.puuid == self.account && history_visible(m, p));
                }
                h.revision = revision;
                h.applied = None;
            }
            if !allowed || r.failed {
                h.filters.stars = false;
            }
        }
        let data = h.data.as_ref().unwrap();
        let g = &self.games[idx];
        let p = &g.participants[j];
        let t = ui.theme();
        let width = ui.available_width();
        let wide = width >= 890.;

        if h.header.is_none()
            && let Some(worker) = &self.worker
        {
            let wake = ui.waker();
            worker.on_history_ready(move || wake.wake());
            h.header = worker.archived_header(&self.account, g, &p.puuid).ok();
        }
        let refresh = |f: &HistoryFilters,
                       applied: &mut Option<HistoryFilters>,
                       matching: &mut Vec<usize>,
                       wins: &mut usize,
                       losses: &mut usize,
                       remakes: &mut usize| {
            if applied.as_ref() == Some(f) {
                return;
            }
            matching.clear();
            *wins = 0;
            *losses = 0;
            *remakes = 0;
            for (i, r) in data.rows.iter().enumerate().filter(|(_, r)| r.matches(f)) {
                matching.push(i);
                match r.outcome {
                    Some(true) => *wins += 1,
                    Some(false) => *losses += 1,
                    None if r.remake => *remakes += 1,
                    None => {}
                }
            }
            *applied = Some(f.clone());
        };
        refresh(
            &h.filters,
            &mut h.applied,
            &mut h.matching,
            &mut h.wins,
            &mut h.losses,
            &mut h.remakes,
        );
        let header = h.header.as_mut().and_then(lookup::HeaderRequest::current);
        ui.row().w_fill().items_center().gap(12).children(|ui| {
            if let Some(icon) = header.and_then(|r| r.icon) {
                self.icons.profile_icon(ui, icon, 52);
            }
            ui.column().gap(2).children(|ui| {
                ui.text(short_name(p))
                    .tooltip(name(p))
                    .font_bold()
                    .text_size(22);
                let region = crate::region_label(&g.platform_id);
                ui.text(if h.matching.is_empty() {
                    region.to_string()
                } else {
                    format!("{region} · 已加载 {} 场", h.matching.len())
                })
                .muted()
                .text_size(12);
            });
            self.privacy_badges(g, BadgeView::Profile(p)).draw(ui, p);
            if allowed && p.puuid == self.account {
                ui.text("我").text_color(t.accent);
            }
            if let Some(latest) = h.matching.first().map(|&i| &data.rows[i]) {
                ui.column().gap(2).children(|ui| {
                    ui.text(if self.players.nav.cutoff.is_some() {
                        "截至本局"
                    } else {
                        "最近比赛"
                    })
                    .muted()
                    .text_size(12);
                    ui.text(if latest.date.is_empty() {
                        format!("#{}", self.games[latest.i].game_id)
                    } else {
                        latest.date.clone()
                    })
                    .font_bold();
                });
            }
            if wide
                && h.matching
                    .iter()
                    .take(10)
                    .map(|&i| &data.rows[i])
                    .any(|row| row.outcome.is_some())
            {
                ui.row().gap(4).children(|ui| {
                    for row in h.matching.iter().take(10).map(|&i| &data.rows[i]) {
                        let color = match row.outcome {
                            Some(true) => t.success,
                            Some(false) => t.danger,
                            None => t.border,
                        };
                        ui.column()
                            .w(10)
                            .h(22)
                            .rounded(2)
                            .bg(color)
                            .children(|_| {});
                    }
                });
            }
            ui.spacer();
            Self::note_toggle(ui, &self.profile, self.players.dirty, &mut h.editing);
            let solo = header
                .and_then(|r| rank_text(r.solo.clone()))
                .or_else(|| self.history_rank(&g.platform_id, &p.puuid));
            let flex = header.and_then(|r| rank_text(r.flex.clone()));
            for (label, rank) in [("单 / 双排", solo), ("灵活组排", flex)] {
                let Some(rank) = rank else { continue };
                ui.column()
                    .p(8)
                    .gap(2)
                    .rounded(6)
                    .bg(t.muted)
                    .children(|ui| {
                        ui.text(label).muted().text_size(12);
                        ui.text(rank).font_semibold();
                    });
            }
            if ui
                .button(if h.roster {
                    "收起同局"
                } else {
                    "最近同局"
                })
                .clicked()
            {
                h.roster = !h.roster;
            }
        });
        let back = Self::profile_editor(
            ui,
            &mut self.players.dirty,
            &mut self.profile,
            &mut self.status,
            &self.db,
            g,
            self.previous_player.is_some(),
            h.editing,
        );
        let old = h.filters.clone();
        let f = &mut h.filters;

        let mut open = None;
        let mut player_target = None;
        let mut profile = None;
        if self.players.size == 0 {
            self.players.size = 20;
        }
        let size = self.players.size;
        let mut new_size = size;
        let pages = &self.players.pages;
        let more = pages.available() && !pages.stopped;
        let ready = more
            && pages.note.is_empty()
            && pages.pending.is_none()
            && pages.retry_after.is_none()
            && self
                .worker
                .as_ref()
                .is_none_or(|w| w.history_cooldown_secs() == 0);
        let rail = 254;
        let content = width - rail as f32 - 24.;
        ui.row().fill().gap(10).children(|ui| {
            ui.column().w(rail).h_fill().gap(6).children(|ui| {
                if h.roster {
                    ui.text("最近同局").font_bold().text_size(16);
                    ui.text_input(&mut h.query)
                        .placeholder("搜索同局玩家")
                        .clearable()
                        .w_fill();
                    let needle = h.query.trim().to_lowercase();
                    if h.searched.as_ref() != Some(&needle) {
                        h.people = data
                            .people
                            .iter()
                            .enumerate()
                            .filter(|(_, a)| {
                                needle.is_empty() || a.label.to_lowercase().contains(&needle)
                            })
                            .map(|(i, _)| i)
                            .collect();
                        h.searched = Some(needle.clone());
                    }
                    if h.people.is_empty() {
                        ui.text(if needle.is_empty() {
                            "暂无同局玩家"
                        } else {
                            "未找到同局玩家"
                        })
                        .muted();
                    }
                    ui.list(h.people.len())
                        .estimated_row_height(60)
                        .fill()
                        .show(|ui, i| {
                            let a = &data.people[h.people[i]];
                            if ui
                                .column()
                                .w_fill()
                                .gap(4)
                                .p(8)
                                .rounded(6)
                                .bg(if f.peer == a.id {
                                    t.muted
                                } else {
                                    t.background
                                })
                                .hover(|s| s.bg(t.muted))
                                .children_with_response(|ui| {
                                    let (_, person) = ui.row().children_with_response(|ui| {
                                        ui.text(format!("{} · {} 场", a.label, a.ally + a.enemy))
                                            .font_bold();
                                    });
                                    if person.clicked() {
                                        profile = Some(a.id.clone());
                                    }
                                    if !a.context.is_empty() {
                                        ui.text(&a.context).muted().text_size(12);
                                    }
                                    let mut tags = vec![];
                                    if a.ally > 0 {
                                        tags.push(format!("同队 {}", a.ally));
                                    }
                                    if a.enemy > 0 {
                                        tags.push(format!("对手 {}", a.enemy));
                                    }
                                    ui.text(tags.join("  ·  ")).muted().text_size(12);
                                })
                                .1
                                .clicked()
                                && profile.is_none()
                            {
                                f.ally = None;
                                f.peer = if f.peer == a.id {
                                    String::new()
                                } else {
                                    a.id.clone()
                                };
                                h.page = 0;
                                h.offset = 0.;
                                h.restore = true;
                                h.roster = false;
                            }
                        });

                    refresh(
                        f,
                        &mut h.applied,
                        &mut h.matching,
                        &mut h.wins,
                        &mut h.losses,
                        &mut h.remakes,
                    );
                    h.page = h.page.min(h.matching.len().saturating_sub(1) / size);
                    return;
                }
                ui.scroll().fill().gap(6).children(|ui| {
                    self.history_filter_controls(ui, f, &mut h.filters_open, data, allowed);
                    refresh(
                        f,
                        &mut h.applied,
                        &mut h.matching,
                        &mut h.wins,
                        &mut h.losses,
                        &mut h.remakes,
                    );
                    let rows = &h.matching;
                    let (wins, losses) = (h.wins, h.losses);
                    let remakes = h.remakes;
                    let aborts = rows.iter().filter(|&&i| data.rows[i].abort).count();
                    let unknown = rows.len() - wins - losses - remakes - aborts;
                    if old != *f {
                        h.page = 0;
                        h.offset = 0.;
                        h.restore = true;
                        h.advance = false;
                    }
                    if h.advance && rows.len() > (h.page + 1) * size {
                        h.page += 1;
                        h.advance = false;
                        h.offset = 0.;
                        h.restore = true;
                    }
                    if !more {
                        h.advance = false;
                    }
                    h.page = h.page.min(rows.len().saturating_sub(1) / size);

                    if !rows.is_empty() {
                        ui.row().items_center().gap(3).children(|ui| {
                            ui.select(
                                &mut new_size,
                                &[(10, "10 项"), (20, "20 项"), (50, "50 项")],
                            )
                            .w(96);
                            let prev = h.page;
                            if ui.button("上页").disabled(h.page == 0).clicked() {
                                h.advance = false;
                                h.page = h.page.saturating_sub(1);
                            }
                            ui.text(if more {
                                format!("第{}页", h.page + 1)
                            } else {
                                format!("{}/{}", h.page + 1, rows.len().div_ceil(size))
                            })
                            .text_size(12);
                            if ui
                                .button("下页")
                                .disabled((h.page + 1) * size >= rows.len() && !ready)
                                .clicked()
                            {
                                if (h.page + 1) * size < rows.len() {
                                    h.page += 1;
                                } else {
                                    h.advance = true;
                                }
                            }
                            if new_size != size {
                                h.page = 0;
                            }
                            if h.page != prev || new_size != size {
                                h.offset = 0.;
                                h.restore = true;
                            }
                        });

                        ui.flow().w_fill().gap(5).children(|ui| {
                            if wins > 0 {
                                ui.text(format!("{wins} 胜")).text_color(t.success);
                            }
                            if losses > 0 {
                                ui.text(format!("{losses} 负")).text_color(t.danger);
                            }
                            if wins + losses > 0 {
                                ui.text(format!(
                                    "胜率 {:.0}%",
                                    100. * wins as f64 / (wins + losses) as f64
                                ))
                                .font_semibold();
                            }
                            if remakes > 0 {
                                ui.text(format!("{remakes} 重开")).muted();
                            }
                            if aborts > 0 {
                                ui.text(format!("{aborts} 中止")).muted();
                            }
                            if unknown > 0 {
                                ui.text(format!("{unknown} 未知")).muted();
                            }
                        });
                        let page: Vec<_> = rows
                            .iter()
                            .skip(h.page * size)
                            .take(size)
                            .map(|&i| {
                                let r = &data.rows[i];
                                (&self.games[r.i].participants[r.j], r.outcome)
                            })
                            .collect();
                        if let Some(hero) = self.history_summary(ui, &records, &page) {
                            f.hero = if f.hero == hero { String::new() } else { hero };
                            h.page = 0;
                            h.offset = 0.;
                            h.restore = true;
                        }
                    }
                });
            });
            ui.column().fill().gap(5).children(|ui| {
                if let Some(person) = data.people.iter().find(|a| a.id == f.peer) {
                    ui.row().items_center().gap(8).children(|ui| {
                        ui.text(format!("与 {} 同局", person.label)).font_bold();
                        if ui.button("查看档案").clicked() {
                            profile = Some(person.id.clone());
                        }
                    });
                }
                if h.matching.is_empty() {
                    ui.heading(if !more {
                        "没有符合筛选的战绩"
                    } else if pages.note.is_empty()
                        || pages.pending.is_some()
                        || pages.retry_after.is_some()
                    {
                        "正在筛选…"
                    } else {
                        "已加载的战绩中暂无匹配"
                    });
                    return;
                }
                let (_, area) = ui
                    .scroll()
                    .both_axes()
                    .fill()
                    .gap(5)
                    .children_with_response(|ui| {
                        ui.column()
                            .w(content.max(392.) as i32)
                            .gap(5)
                            .children(|ui| {
                                for &key in h.matching.iter().skip(h.page * size).take(size) {
                                    let r = &data.rows[key];
                                    let m = &self.games[r.i];
                                    let q = &m.participants[r.j];
                                    let marker = if r.starred {
                                        "★"
                                    } else {
                                        match r.relation(&f.peer) {
                                            Some(true) => "同队",
                                            Some(false) => "对手",
                                            None => "",
                                        }
                                    };
                                    let expanded = h.cards.expanded == Some(m.game_id);
                                    if self.history_card(
                                        ui,
                                        &records,
                                        m,
                                        q,
                                        content,
                                        marker,
                                        expanded,
                                        &mut player_target,
                                    ) {
                                        h.cards.expanded = (!expanded).then_some(m.game_id);
                                        h.cards.compare = None;
                                    }
                                    if h.cards.expanded == Some(m.game_id)
                                        && self.history_breakdown(
                                            ui,
                                            &records,
                                            m,
                                            r.j,
                                            &mut h.cards.compare,
                                            content,
                                            true,
                                            &mut player_target,
                                        )
                                    {
                                        open = Some(r.i);
                                    }
                                }
                            });
                    });
                if std::mem::take(&mut h.restore) {
                    ui.set_scroll_offset(&area, h.offset);
                } else {
                    h.offset = ui.scroll_offset(&area);
                }
            });
        });
        drop(records);
        self.players.size = new_size;
        if old != h.filters || size != new_size {
            self.players.pages.cancel_forward();
            h.advance = false;
        }
        if old != h.filters {
            h.fill_size = false;
        }
        if new_size != size {
            h.fill_size = true;
        }
        let short = h.matching.len() < (h.page + 1) * new_size;
        h.fill_size &= short && more;
        let fill = h.advance
            || h.fill_size
            || short && (h.filters != HistoryFilters::default() || h.page > 0);
        if fill
            && ready
            && h.applied.as_ref() == Some(&h.filters)
            && open.is_none()
            && profile.is_none()
            && !back
        {
            self.request_history_page(ui);
        }
        self.players.home = h;
        if back && let Some((i, id)) = self.previous_player.take() {
            self.inspect(i, id);
            return;
        }
        if let Some(i) = open {
            if let Some(j) = self.focus(&self.games[i]) {
                self.show_game(
                    self.game_key(i).unwrap(),
                    self.games[i].participants[j].puuid.clone(),
                    false,
                );
            }
            return;
        }
        if let Some(id) = profile {
            let region = platform_code(&self.games[idx].platform_id);
            player_target = self
                .games
                .iter()
                .filter(|m| platform_code(&m.platform_id) == region)
                .find_map(|m| {
                    m.participants
                        .iter()
                        .find(|q| q.puuid == id && history_visible(m, q))
                        .and_then(|q| participant_hit(m, q))
                });
        }
        if let Some(hit) = player_target {
            self.open_hit(hit);
        }
    }
}

#[test]
fn history_remakes_are_distinct_from_missing_results() {
    let player = P {
        puuid: "local".into(),
        ..Default::default()
    };
    let stats = std::cell::RefCell::new(Details::new());
    for archived_at in [0, 1] {
        let game = MatchRecord {
            archived_at,
            ..Default::default()
        };
        for remake in [false, true] {
            stats.borrow_mut().clear();
            if remake {
                let mut details = stats.borrow_mut();
                let row = details.entry(participant_key(&player)).or_default();
                row.insert("gameEndedInEarlySurrender".into(), 1.);
                row.insert("win".into(), 0.);
            }
            let (outcome, marked) = history_result(&Records::new(stats.borrow()), &game, &player);
            assert_eq!((outcome, marked), (None, remake));
            for result in 0..=4 {
                let filter = HistoryFilters {
                    result,
                    ..Default::default()
                };
                assert_eq!(
                    filter.accepts_result(outcome, marked, false),
                    result == 0 || result == if remake { 4 } else { 3 }
                );
            }
        }
    }
}

#[test]
fn history_home_flow() -> Result<()> {
    struct Review(Dashboard);
    impl App for Review {
        fn ui(&mut self, ui: &mut Ui) {
            self.0.icons.poll(ui, "演示", None);
            if self.0.page == 5 {
                self.0.full_review(ui);
            } else {
                self.0.review(ui);
            }
        }
    }
    for (w, height, dark) in [
        (1080, 640, true),
        (1500, 920, false),
        (1080, 640, false),
        (1500, 920, true),
    ] {
        let mut view = Review(Dashboard::load(Storage::open(":memory:")?, String::new())?);
        view.0.page = 2;
        let mut ctx = cpui::Context::new(crate::palette(dark));
        let mut buf = cpui::Offscreen::new(w as f32, height as f32, 1.)?;
        macro_rules! draw {
            ($stage:expr) => {{
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut view);
                }
                if let Some(dir) = std::env::var_os("HISTORY_QA") {
                    let mut bytes = format!("P6\n{w} {height}\n255\n").into_bytes();
                    bytes.extend(
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                    );
                    std::fs::write(
                        std::path::Path::new(&dir).join(format!("{}-{w}-{dark}.ppm", $stage)),
                        bytes,
                    )?;
                }
            }};
        }
        draw!("empty");
        let mut a = Dashboard::demo_fixture()?;
        a.page = 2;
        a.games = (0..12)
            .map(|i| {
                let mut m = a.games[i % 8].clone();
                m.game_id = 20 - i as i64;
                m.game_creation = 1770000000000 - i as i64 * 1800000;
                if i == 3 {
                    m.winning_team_id = 0;
                }
                for (j, q) in m.participants.iter_mut().enumerate() {
                    q.game_id = m.game_id;
                    if i == 0 {
                        // Screenshot case: team CC and gold, plus a single double kill.
                        q.time_ccing_others = if j == 0 {
                            35
                        } else if j == 5 {
                            40
                        } else {
                            10
                        };
                        q.gold_earned = if j == 0 {
                            13960
                        } else if j == 5 {
                            16000
                        } else {
                            11000
                        };
                        if j == 0 {
                            q.kills = 6;
                            q.solo_kills = 0;
                            q.double_kills = 1;
                            q.triple_kills = 0;
                            q.quadra_kills = 0;
                            q.penta_kills = 0;
                            q.total_damage_dealt_to_champions = 12000;
                            q.total_damage_taken = 11000;
                            q.total_heal = 0;
                            q.total_damage_shielded_on_teammates = 0;
                            q.damage_dealt_to_turrets = 0;
                        } else if j == 1 {
                            q.kills = 12;
                        }
                    }
                    // Keep the synthetic assists independent of the demo seed's random KDA.
                    q.assists = 6 + j as i64;
                    q.puuid = format!("player-{j}");
                    q.riot_name = format!("玩家{j}");
                    if j == 1 && i >= 3 {
                        q.puuid = "other".into();
                        q.riot_name = "归舟".into();
                    }
                    if j == 1 && i == 2 {
                        q.team_id = 200;
                    }
                }
                m
            })
            .collect();
        let mut invalid = a.games[0].clone();
        invalid.participants[1].riot_name = "匿名#CN1".into();
        assert!(!history_visible(&invalid, &invalid.participants[1]));
        invalid.participants[0].game_id += 1;
        assert!(!history_visible(&invalid, &invalid.participants[0]));
        invalid.game_id = 0;
        invalid.participants[0].game_id = 0;
        assert!(!history_visible(&invalid, &invalid.participants[0]));
        for g in &mut a.games {
            g.participants[4].riot_name = "同名".into();
            g.participants[5].riot_name = "同名".into();
        }
        a.games.push(a.games[0].clone());
        let mut other = a.games[0].clone();
        other.platform_id = "HN1".into();
        other.game_id = 999;
        a.games.push(other);
        a.games[5].participants[2].riot_name.clear();
        a.games[6].participants[2].puuid = "player-3".into();
        a.selected = Some("player-0".into());
        view.0 = a;
        if std::env::var_os("HISTORY_QA").is_some() {
            for _ in 0..6 {
                ctx.frame(&mut buf, &mut view);
            }
            view.0.mode = if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            let mut full = cpui::Context::new(crate::palette(dark));
            full.set_themes(crate::palette(false), crate::palette(true));
            full.set_appearance(view.0.mode);
            view.0.park();
            view.0.inspect(0, "player-1".into());
            view.0.players.home.detail = false;
            view.0.park();
            view.0.activate(0);
            for (stage, expanded) in [("app", None), ("app-expanded", Some(20))] {
                view.0.players.home.cards.expanded = expanded;
                for _ in 0..3 {
                    full.frame(&mut buf, &mut view.0);
                }
                let mut bytes = format!("P6\n{w} {height}\n255\n").into_bytes();
                bytes.extend(
                    buf.snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(
                    std::path::Path::new(&std::env::var_os("HISTORY_QA").unwrap())
                        .join(format!("{stage}-{w}-{dark}.ppm")),
                    bytes,
                )?;
            }
            view.0.players.home.cards = Default::default();
            view.0.players.parked.clear();
        }
        draw!("home");
        if height > 640 {
            view.0.players.home.cards.expanded = Some(20);
            draw!("expanded");
            view.0.players.home.cards.expanded = None;
            draw!("collapsed");
        }
        let h = &mut view.0.players.home;
        let data = h.data.as_ref().unwrap();
        assert_eq!(data.rows.len(), 12);
        assert_eq!(
            data.people
                .iter()
                .find(|a| a.id == "player-2")
                .unwrap()
                .ally,
            10
        );
        let twins: Vec<_> = data
            .people
            .iter()
            .filter(|p| p.label.starts_with("同名"))
            .collect();
        assert_eq!(twins.len(), 2);
        assert_ne!(twins[0].label, twins[1].label);
        assert_ne!(twins[0].id, twins[1].id);
        let peer = &data.people[0];
        assert_eq!((peer.ally, peer.enemy), (2, 1));
        let r = &data.rows[0];
        h.filters = HistoryFilters {
            stars: false,
            day: r.date[..10].into(),
            hero: r.hero.clone(),
            mode: r.mode.clone(),
            result: if r.outcome == Some(true) { 1 } else { 2 },
            peer: peer.id.clone(),
            ally: Some(true),
        };
        assert!(r.matches(&h.filters));
        h.filters.result = 3;
        assert!(!r.matches(&h.filters));
        assert_eq!(data.rows[3].outcome, None);
        draw!("none");
        view.0.players.home.filters = HistoryFilters {
            peer: "player-1".into(),
            ..Default::default()
        };
        view.0.players.home.filters_open = true;
        draw!("shared");
        for (label, count) in [("同队", 2), ("对手", 1), ("全部", 3)] {
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, n)| n.label().filter(|v| *v == label).and_then(|_| n.bounds()))
                .unwrap();
            ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
            ctx.frame(&mut buf, &mut view);
            ctx.input.down = true;
            ctx.input.pressed = true;
            ctx.frame(&mut buf, &mut view);
            ctx.input.down = false;
            ctx.input.released = true;
            draw!(label);
            assert_eq!(view.0.players.home.matching.len(), count);
        }
        view.0.players.home.filters = Default::default();
        draw!("reset");
        for label in ["控制", "金币", "双杀"] {
            assert!(
                ctx.accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()) == Some(label)),
                "{label}"
            );
        }
        if w == 1080 && !dark {
            let mut now = std::time::Instant::now();
            for (label, stage) in [("控制", "tag-tip"), ("+", "tag-more")] {
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        n.label()
                            .or(n.value())
                            .filter(|v| *v == label || (label == "+" && v.starts_with('+')))
                            .and_then(|_| n.bounds())
                            .filter(|r| r.y0 > 0. && r.y1 < height as f64)
                    })
                    .unwrap();
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                for _ in 0..10 {
                    now += std::time::Duration::from_millis(100);
                    ctx.input.time = Some(now);
                    ctx.frame(&mut buf, &mut view);
                }
                draw!(stage);
                if label == "控制" {
                    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| {
                        n.label()
                            .or(n.value())
                            .is_some_and(|s| s.contains("队伍最久控制"))
                    }));
                }
            }
            ctx.input.time = None;
        }
        ctx.input.pointer = Some((360., 530.));
        ctx.input.scroll = 230.;
        draw!("scroll");
        let pos = view.0.players.home.offset;
        if height == 640 {
            assert!(pos > 0., "{pos}");
        }
        if height == 640 {
            macro_rules! click {
                ($x:expr,$y:expr) => {{
                    ctx.input.pointer = Some(($x, $y));
                    ctx.frame(&mut buf, &mut view);
                    ctx.input.down = true;
                    ctx.input.pressed = true;
                    ctx.frame(&mut buf, &mut view);
                    ctx.input.down = false;
                    ctx.input.released = true;
                    ctx.frame(&mut buf, &mut view);
                }};
            }
            click!(360., 190.);
            draw!("expanded");
            let expanded = view.0.players.home.cards.expanded;
            assert!(expanded.is_some());
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    n.label()
                        .or(n.value())
                        .filter(|v| *v == "玩家2#CN1")
                        .and_then(|_| n.bounds())
                })
                .expect("阵容队友");
            let y = ((r.y0 + r.y1) / 2.) as f32;
            for x in [r.x0 + 5., r.x0 - 12.] {
                click!(x as f32, y);
                assert_eq!(view.0.selected.as_deref(), Some("player-2"));
                assert!(!view.0.players.home.detail);
                assert!(view.0.navigate_back());
                draw!("back-from-player");
                assert_eq!(view.0.players.home.cards.expanded, expanded);
                assert_eq!(view.0.players.home.cards.compare, None);
            }
            click!((r.x0 + 115.) as f32, y);
            assert_eq!(view.0.players.home.cards.compare, Some(2));
            draw!("compare");
            for (label, stage) in [("队均对比", "radar"), ("关闭", "radar-closed")] {
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| n.label().filter(|s| *s == label).and_then(|_| n.bounds()))
                    .expect("对比浮层按钮");
                click!(((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32);
                draw!(stage);
            }
            view.0.park();
            view.0.activate(0);
            draw!("expanded-restored");
            assert_eq!(view.0.players.home.cards.expanded, expanded);
            assert_eq!(view.0.players.home.cards.compare, Some(2));
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    n.label()
                        .filter(|s| *s == "完整复盘")
                        .and_then(|_| n.bounds())
                })
                .expect("完整复盘");
            click!(((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32);
            assert!(view.0.players.home.detail);
            draw!("detail");
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    n.label()
                        .or(n.value())
                        .filter(|v| v.contains("返回战绩"))
                        .and_then(|_| n.bounds())
                })
                .unwrap();
            click!(((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32);
            draw!("closed");
            assert!(!view.0.players.home.detail);
            assert_eq!(view.0.players.home.offset, pos);
        }
        view.0.park();
        view.0.activate(0);
        draw!("restored");
        assert_eq!(view.0.players.home.offset, pos);
        if height == 640 {
            for label in ["最近同局", "玩家1#CN1 · 3 场"] {
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        n.label()
                            .or(n.value())
                            .filter(|v| v.contains(label))
                            .and_then(|_| n.bounds())
                    })
                    .expect(label);
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = false;
                ctx.input.released = true;
                ctx.frame(&mut buf, &mut view);
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut view);
                }
            }
            assert_eq!(view.0.selected.as_deref(), Some("player-1"));
            assert_eq!(view.0.players.home.data.as_ref().unwrap().rows.len(), 3);
        }
        if height > 640 {
            for dx in [4., -10.] {
                draw!("before-roster");
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        n.label()
                            .or(n.value())
                            .filter(|v| *v == "玩家3")
                            .and_then(|_| n.bounds())
                            .filter(|r| r.x0 > 900. && r.y0 > 100. && r.y1 < 900.)
                    })
                    .expect("卡片右侧名单");
                ctx.input.pointer = Some(((r.x0 + dx) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = false;
                ctx.input.released = true;
                ctx.frame(&mut buf, &mut view);
                assert_eq!(view.0.selected.as_deref(), Some("player-3"));
                assert_eq!(view.0.players.parked.len(), 1);
                assert!(view.0.navigate_back());
                assert!(view.0.players.home.cards.expanded.is_none());
            }
        }
        view.0.reset_players();
        assert!(view.0.players.home.data.is_none());
    }
    Ok(())
}

#[test]
fn unseen_history_dates() {
    assert_eq!(
        history_date_input("20240229").as_deref(),
        Some("2024-02-29")
    );
    assert!(history_date_input("2025-02-29").is_none());
    assert!(history_date_input("2025-02-").is_none());
    let f = HistoryFilters {
        day: "2025-12-26..2026-01-01".into(),
        ..Default::default()
    };
    assert!(f.accepts_day("2025-12-26 00:00"));
    assert!(f.accepts_day("2026-01-01 23:59"));
    assert!(!f.accepts_day("2026-01-02 00:00"));
    assert!(!f.accepts_day(""));
}

#[test]
fn sparse_filtered_pages() -> Result<()> {
    struct View(Dashboard, Option<Hit>);
    impl App for View {
        fn ui(&mut self, ui: &mut Ui) {
            if let Some(hit) = &self.1 {
                self.0.remote_history_panel(ui, hit, None);
            } else {
                self.0.history_home(ui);
            }
        }
    }
    for player in [0, 1] {
        let mut app = manual_selection_fixture()?;
        app.selected = Some(format!("test-{player}"));
        app.players.pages.scope = app.page_scope();
        app.players.home.detail = false;
        app.players.size = 20;
        let seed = app.games[0].clone();
        let game = |n: i64| {
            let mut m = seed.clone();
            m.game_id = 10000 - n;
            m.game_creation = 1770000000000 - n * 1000 - if n >= 60 { 86400000 } else { 0 };
            m.queue_id = if n >= 60 { 450 } else { 420 };
            for p in &mut m.participants {
                p.game_id = m.game_id;
            }
            m.participants[player].champion_id = if n >= 60 && n % 5 == 4 { 1 } else { 2 };
            m
        };
        app.players.home.filters.hero = app.champion_name(1);
        let mut view = View(app, None);
        let mut theme = crate::palette(true);
        theme.motion = 0.;
        let mut ctx = cpui::Context::new(theme);
        let mut buf = cpui::Offscreen::new(1280., 800., 1.)?;
        macro_rules! draw {
            () => {
                for _ in 0..3 {
                    ctx.frame(&mut buf, &mut view);
                }
            };
        }
        macro_rules! click {
            ($label:expr) => {{
                draw!();
                let r = ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| {
                        (n.label().or(n.value()) == Some($label))
                            .then(|| n.bounds())
                            .flatten()
                    })
                    .unwrap_or_else(|| panic!("missing {}", $label));
                ctx.input.pointer =
                    Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = true;
                ctx.input.pressed = true;
                ctx.frame(&mut buf, &mut view);
                ctx.input.down = false;
                ctx.input.released = true;
                draw!();
            }};
        }
        macro_rules! shot {
            ($name:literal) => {
                if let Some(dir) = std::env::var_os("FILTER_QA") {
                    let mut bytes = b"P6\n1280 800\n255\n".to_vec();
                    bytes.extend(
                        buf.snapshot()
                            .pixels
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                    );
                    let panel = if view.1.is_some() { 2 } else { player };
                    std::fs::write(
                        std::path::Path::new(&dir).join(format!("{}-{panel}.ppm", $name)),
                        bytes,
                    )?;
                }
            };
        }
        let date = start_label(game(60).game_creation, false)[..10].to_owned();
        macro_rules! select_unseen {
            () => {{
                click!("全部英雄");
                shot!("roster");
                ctx.input.text = "huo nv".into();
                draw!();
                shot!("search");
                click!("黑暗之女");
                click!("全部日期");
                ctx.input.text = date.clone();
                draw!();
                shot!("date");
                click!(&format!("选择 {date}"));
                click!("全部模式");
                shot!("mode");
                click!("极地大乱斗");
            }};
        }
        // Clear while a sparse query is still in flight. Reuse its unfiltered
        // batch, but never let the old target advance the replacement view.
        view.0.games = (0..21).map(game).collect();
        for _ in 0..3 {
            ctx.frame(&mut buf, &mut view);
        }
        let serial = view.0.players.pages.pending.as_ref().unwrap().serial;
        click!("清除筛选");
        assert_eq!(view.0.players.home.matching.len(), 21);
        view.0.complete_batch(
            serial,
            Ok(Batch {
                details: Default::default(),
                records: (21..41).map(game).collect(),
                next_offset: 41,
                end: false,
                archived: player == 0,
            }),
        );
        ctx.frame(&mut buf, &mut view);
        assert_eq!(view.0.players.home.matching.len(), 41);
        assert_eq!(view.0.players.home.page, 0);
        assert!(view.0.players.pages.pending.is_none());
        // Select three values absent from all 41 cached games, before returning any batch.
        view.0.players.home.filters_open = true;
        select_unseen!();
        let filters = view.0.players.home.filters.clone();
        assert_eq!(filters.hero, "黑暗之女");
        assert_eq!(filters.day, date);
        assert_eq!(filters.mode, "极地大乱斗");
        assert!(view.0.players.home.matching.is_empty());
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some("正在筛选…"))
        );
        shot!("pending");
        let mut start = 41;
        for (page, hits) in [20, 40, 43].into_iter().enumerate() {
            if page > 0 {
                click!("下页");
            }
            loop {
                ctx.frame(&mut buf, &mut view);
                let Some(req) = view.0.players.pages.pending.clone() else {
                    break;
                };
                assert!(start < 275);
                let end = (start + 20).min(275);
                let records = (start..end).map(game).collect();
                view.0.complete_batch(
                    req.serial,
                    Ok(Batch {
                        details: Default::default(),
                        records,
                        next_offset: end as usize,
                        end: end == 275,
                        archived: player == 0,
                    }),
                );
                start = end;
            }
            assert_eq!(view.0.players.home.matching.len(), hits);
            assert_eq!(view.0.players.home.page, page);
            assert_eq!(view.0.players.pages.stopped, page == 2);
            eprintln!(
                "player={player} page={} scanned={start} hits={hits}",
                page + 1
            );
            for _ in 0..3 {
                ctx.frame(&mut buf, &mut view);
            }
            if page == 1 {
                view.0.park();
                view.0.activate(0);
                ctx.frame(&mut buf, &mut view);
                assert_eq!(view.0.players.home.page, 1);
                assert_eq!(view.0.players.home.matching.len(), 40);
                assert!(view.0.players.home.filters == filters);
                assert!(view.0.players.pages.pending.is_none());
            }
            if page == 0 {
                shot!("loaded");
            }
            if player == 0
                && let Some(dir) = std::env::var_os("FILTER_QA")
            {
                let mut bytes = b"P6\n1280 800\n255\n".to_vec();
                bytes.extend(
                    buf.snapshot()
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("page-{}.ppm", page + 1)),
                    bytes,
                )?;
            }
        }
        view.0.players.home.filters.hero = "不存在".into();
        ctx.frame(&mut buf, &mut view);
        assert!(view.0.players.home.matching.is_empty());
        assert!(view.0.players.pages.pending.is_none());

        if player == 1 {
            view.1 = Some(Hit {
                region: "HN1".into(),
                id: "test-1".into(),
                label: "测试".into(),
                source: "好友",
                online: None,
            });
            view.0.players.lookup.records = (0..41).map(game).collect();
            click!("筛选");
            select_unseen!();
            assert!(view.0.players.home.remote.filters == filters);
            view.0.players.lookup.records.extend((41..161).map(game));
            draw!();
            assert!(
                ctx.accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label().or(n.value()) == Some("第 1 / 1 页 · 20 场"))
            );
            shot!("loaded");
            click!("清除筛选");
            assert!(view.0.players.home.remote.filters == HistoryFilters::default());
        }
    }
    Ok(())
}
