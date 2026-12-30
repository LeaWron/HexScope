use super::Dashboard;
use cpui::Ui;
use league_bridge::{Draft, DraftListener};
use overlay_ocr::companion::Hud;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
struct Hero {
    tier: String,
    rank: Option<usize>,
    name: String,
    stat: Option<(f64, u64)>,
    build: Vec<(i64, String)>,
    augment: Option<String>,
}
struct Book {
    total: usize,
    heroes: HashMap<i64, Hero>,
}
#[path = "draft_window.rs"]
mod window;
pub(super) use window::Assist;
impl Book {
    fn new(app: &Dashboard) -> Self {
        let mut heroes = HashMap::new();
        let patch = app.meta.patch_version.trim();
        for h in app.band_rows() {
            let stat = (!patch.is_empty()
                && patch != "演示"
                && h.games > 0
                && (0.0..=100.).contains(&h.win_rate))
            .then_some((h.win_rate, h.games));
            let build = if stat.is_some() {
                let core = app.draft_core(h.id).filter(|r| {
                    matches!(
                        (app.band, r.core_band.as_deref()),
                        (0, Some("all")) | (3, Some("high"))
                    )
                });
                let items = core.map_or(h.build.as_slice(), |r| r.ids.as_slice());
                items
                    .iter()
                    .take(2)
                    .map(|&id| (id, app.item_name(id)))
                    .collect()
            } else {
                Vec::new()
            };
            let augment = stat.and_then(|_| {
                super::metaui::ordered(h)
                    .into_iter()
                    .filter(|a| !a.low_sample && (100..=h.games).contains(&a.games))
                    .map(|a| app.names("augment", &[a.id]))
                    .find(|name| name.chars().any(char::is_alphabetic))
            });
            heroes.insert(
                h.id,
                Hero {
                    tier: h.tier.clone(),
                    name: app.champion_name(h.id),
                    rank: stat.and_then(|_| (h.rank > 0).then_some(h.rank)),
                    stat,
                    build,
                    augment,
                },
            );
        }
        for (id, title) in Dashboard::indexed_titles() {
            heroes.entry(id).or_insert_with(|| Hero {
                name: title.to_owned(),
                ..Default::default()
            });
        }
        for a in &app.dict.assets {
            if a.icon.starts_with("champion/") {
                heroes.entry(a.id).or_insert_with(|| Hero {
                    name: app.champion_name(a.id),
                    ..Default::default()
                });
            }
        }
        Self {
            heroes,
            total: app.band_rows().len(),
        }
    }
    #[cfg(any(windows, test))]
    fn card_rate(&self, id: i64) -> Option<f64> {
        let (rate, games) = self.heroes.get(&id)?.stat?;
        (games > 0 && (0.0..=100.).contains(&rate)).then_some(rate)
    }
    #[cfg(any(windows, test))]
    fn preferred_card(&self, cards: &[i64]) -> Option<i64> {
        let mut scores: Vec<_> = cards
            .iter()
            .filter_map(|&id| {
                let rate = self.card_rate(id)?;
                let rank = self.heroes[&id]
                    .rank
                    .filter(|r| (1..=self.total).contains(r))
                    .unwrap_or(usize::MAX);
                Some((((rate * 10.).round() as i32, std::cmp::Reverse(rank)), id))
            })
            .collect();
        scores.sort_unstable();
        let (score, id) = scores.pop()?;
        (!scores.last().is_some_and(|x| x.0 == score)).then_some(id)
    }
    #[cfg(any(windows, test))]
    fn attached(&self, d: &Draft) -> overlay_ocr::companion::Frame {
        use overlay_ocr::companion::{DraftBadge, DraftCard, Frame, Slot};
        let mut frame = Frame {
            context: d.game as u64,
            ..Default::default()
        };
        if d.current == 0 && d.cards.len() >= 2 {
            let best = self.preferred_card(&d.cards);
            for &id in &d.cards {
                let preferred = best == Some(id);
                let mut text = String::new();
                if let Some(rate) = self.card_rate(id) {
                    let h = &self.heroes[&id];
                    if preferred {
                        text.push_str("推荐 · ");
                    }
                    if matches!(h.tier.as_str(), "S" | "A" | "B" | "C" | "D") {
                        text.push_str(&h.tier);
                        text.push(' ');
                    }
                    text.push_str(&format!("{rate:.1}%"));
                    if let Some(rank) = h.rank.filter(|r| (1..=self.total).contains(r)) {
                        text.push_str(&format!("\n#{rank}/{}", self.total));
                    }
                }
                frame.draft_cards.push(DraftCard {
                    id,
                    title: self
                        .heroes
                        .get(&id)
                        .map(|h| h.name.clone())
                        .unwrap_or_default(),
                    text,
                    preferred,
                });
            }
        }
        let bench = d
            .bench
            .iter()
            .enumerate()
            .map(|(i, &id)| (Slot::Bench(i), id, false));
        let team = d
            .team
            .iter()
            .enumerate()
            .map(|(i, &(id, me))| (Slot::Team(i), id, me));
        for (slot, id, me) in bench.chain(team) {
            if id <= 0 {
                continue;
            }
            let Some(h) = self.heroes.get(&id) else {
                continue;
            };
            let Some((rate, _)) = h.stat else { continue };
            let mut text = if matches!(h.tier.as_str(), "S" | "A" | "B" | "C" | "D") {
                format!("{} {rate:.1}%", h.tier)
            } else {
                format!("{rate:.1}%")
            };
            if matches!(slot, Slot::Team(_)) {
                let rank = h.rank.filter(|&r| r <= self.total);
                if me || rank.is_some() {
                    text.push('\n')
                }
                if me {
                    text.push('我')
                }
                if let Some(rank) = rank {
                    if me {
                        text.push('·')
                    }
                    text.push_str(&format!("英雄榜 #{rank}"));
                }
            }
            frame.draft.push(DraftBadge { slot, text, me });
        }
        frame
    }
    fn preferred(&self, d: &Draft) -> Option<i64> {
        let mut best = None;
        let mut score = -1;
        for &id in d.cards.iter().chain(&d.bench) {
            if let Some(h) = self.heroes.get(&id)
                && !h.name.is_empty()
                && h.name != id.to_string()
                && let Some((rate, n)) = h.stat
                && n >= 100
            {
                let r = (rate * 10.).round() as i32;
                if r > score {
                    score = r;
                    best = Some(id)
                } else if r == score && best != Some(id) {
                    best = None
                }
            }
        }
        best
    }
}
#[cfg(test)]
fn fixture() -> Book {
    Book {
        total: 173,
        heroes: (1..=16)
            .map(|id| {
                (
                    id,
                    Hero {
                        tier: "B".into(),
                        name: [
                            "安妮",
                            "奥拉夫",
                            "加里奥",
                            "卡牌",
                            "赵信",
                            "厄加特",
                            "乐芙兰",
                            "弗拉基米尔",
                            "费德提克",
                            "凯尔",
                            "易",
                            "阿利斯塔",
                            "瑞兹",
                            "赛恩",
                            "希维尔",
                            "安妮",
                        ][id as usize - 1]
                            .into(),
                        rank: (id != 4).then_some(112 - id as usize),
                        stat: (id != 4)
                            .then_some((45. + id as f64, if id == 16 { 10 } else { 800 })),
                        build: vec![(1, "装备甲".into()), (2, "装备乙".into())],
                        augment: None,
                    },
                )
            })
            .collect(),
    }
}

#[test]
fn draft_positions() {
    let book = fixture();
    for n in [10, 12, 42] {
        for cards in [vec![15, 16], vec![13, 15, 16]] {
            let mut d = Draft {
                side: None,
                team: vec![],
                game: 10,
                current: 2,
                bench: (1..=n).collect(),
                cards,
            };
            d.bench[1] = 0;
            d.bench[2] = 1;
            assert_eq!(book.preferred(&d), Some(15));
            d.cards.push(15);
            assert_eq!(book.preferred(&d), Some(15));
            assert!(book.heroes[&4].stat.is_none());
            let mut tied = fixture();
            tied.heroes.get_mut(&1).unwrap().stat = book.heroes[&15].stat;
            assert_eq!(tied.preferred(&d), None);
        }
    }
}
#[test]
fn draft_switch_clicks() -> super::Result<()> {
    let mut app = Dashboard::load(super::Storage::open(":memory:")?, String::new())?;
    app.page = 4;
    let mut buf = cpui::Offscreen::new(1160., 800., 1.)?;
    let mut ctx = cpui::Context::new(super::palette(false));
    assert!(app.tips.auto);
    assert!(app.db.setting("selection_tips_auto")?.is_none());
    for (label, on) in [
        ("选人时自动打开独立窗口", false),
        ("选人时自动打开独立窗口", true),
    ] {
        for _ in 0..4 {
            ctx.frame(&mut buf, &mut app);
        }
        let b = ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.label().or(n.value()) == Some(label))
            .and_then(|(_, n)| n.bounds())
            .expect(label);
        ctx.input.pointer = Some((((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = true;
        ctx.input.pressed = true;
        ctx.frame(&mut buf, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut buf, &mut app);
        assert_eq!(app.tips.auto, on);
        assert_eq!(crate::selection_tips::Tips::load(&app.db)?.auto, on);
    }
    Ok(())
}

#[cfg(all(test, windows, feature = "draft-ci"))]
pub(crate) use window::probe;

#[test]
fn source_rank_follows_band() -> super::Result<()> {
    let mut app = Dashboard::load(super::Storage::open(":memory:")?, String::new())?;
    app.meta.patch_version = "16.24".into();
    let mut h = meta_data::sample().champions.remove(0);
    h.id = 1;
    h.games = 110872;
    h.rank = 60;
    h.win_rate = 50.7197;
    app.meta.champions = vec![h.clone()];
    assert_eq!(Book::new(&app).heroes[&1].rank, Some(60));
    h.rank = 2;
    let mut tie = h.clone();
    tie.id = 2;
    tie.win_rate = 51.;
    let mut missing = h.clone();
    missing.id = 3;
    missing.rank = 0;
    app.meta.bands.insert("high".into(), vec![tie, h, missing]);
    app.band = 3;
    let book = Book::new(&app);
    assert_eq!(book.heroes[&1].rank, Some(2));
    assert_eq!(book.heroes[&2].rank, Some(2));
    assert_eq!(book.heroes[&3].rank, None);
    Ok(())
}

#[test]
fn attached_rows_keep_holes_and_identity() {
    use overlay_ocr::companion::Slot;
    let mut b = fixture();
    let mut d = Draft {
        side: None,
        game: 1,
        team: vec![(1, false), (2, false), (1, true), (6, false), (7, false)],
        current: 1,
        bench: vec![0, 5, 0, 8],
        cards: vec![],
    };
    let f = b.attached(&d);
    assert_eq!(f.draft.len(), 7);
    assert_eq!(f.draft[0].slot, Slot::Bench(1));
    assert_eq!(f.draft[1].slot, Slot::Bench(3));
    assert_eq!(f.draft.iter().filter(|t| t.me).count(), 1);
    assert_eq!(f.draft[4].text, "B 46.0%\n我·英雄榜 #111");
    d.team[2].0 = 6;
    d.team[3].0 = 1;
    d.current = 6;
    assert_eq!(b.attached(&d).draft[4].text, "B 51.0%\n我·英雄榜 #106");
    b.heroes.get_mut(&6).unwrap().tier = "S+".into();
    assert_eq!(b.attached(&d).draft[4].text, "51.0%\n我·英雄榜 #106");
    b.heroes.get_mut(&6).unwrap().stat = None;
    assert!(!b.attached(&d).draft.iter().any(|t| t.me));
}

#[test]
fn titles_without_band_or_dictionary() -> super::Result<()> {
    let mut app = Dashboard::load(super::Storage::open(":memory:")?, String::new())?;
    app.band = 3;
    app.meta.bands.clear();
    app.dict.assets.clear();
    let book = Book::new(&app);
    assert_eq!(book.total, 0);
    for (id, title) in Dashboard::indexed_titles() {
        assert_eq!(book.heroes[&id].name, title);
        assert!(book.heroes[&id].stat.is_none());
        assert_ne!(app.champion_personal_name(id).unwrap(), title);
    }
    assert_eq!(book.heroes[&11].name, "无极剑圣");
    assert_eq!(app.champion_personal_name(11), Some("易"));
    assert_eq!(app.champion_personal_name(9999), None);
    Ok(())
}

#[test]
fn initial_card_badges() {
    let mut b = fixture();
    let mut d = Draft {
        side: None,
        game: 9,
        team: vec![],
        current: 0,
        bench: vec![],
        cards: vec![1, 2, 3],
    };
    let f = b.attached(&d);
    assert!(f.has_draft() && f.draft.is_empty());
    assert_eq!(f.draft_cards.iter().filter(|c| c.preferred).count(), 1);
    assert_eq!(f.draft_cards[2].text, "推荐 · B 48.0%\n#109/173");
    d.bench.push(16);
    b.heroes.get_mut(&2).unwrap().stat = Some((48., 1));
    assert_eq!(b.preferred_card(&d.cards), Some(3));
    b.heroes.get_mut(&2).unwrap().rank = Some(109);
    assert_eq!(b.preferred_card(&d.cards), None);
    b.heroes.get_mut(&2).unwrap().stat = Some((99., 0));
    b.heroes.get_mut(&3).unwrap().tier.clear();
    assert_eq!(b.attached(&d).draft_cards[2].text, "推荐 · 48.0%\n#109/173");
    d.current = 3;
    assert!(b.attached(&d).draft_cards.is_empty());
    d.current = 0;
    d.cards.clear();
    assert!(b.attached(&d).draft_cards.is_empty());
}
