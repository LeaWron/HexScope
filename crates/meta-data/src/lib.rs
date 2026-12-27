mod balance;
pub use balance::mayhem_balance;
mod item_text;
mod sync;
pub mod text;
use core_model::*;
pub use sync::*;
pub trait SyncClient {
    fn sync(&self, patch: &str) -> Result<MetaSnapshot, &'static str>;
}
pub struct CDragon;
pub struct AramHex;
impl SyncClient for CDragon {
    fn sync(&self, _: &str) -> Result<MetaSnapshot, &'static str> {
        sync_cdragon_dictionary().map_err(|_| "字典同步失败")
    }
}
impl SyncClient for AramHex {
    fn sync(&self, _: &str) -> Result<MetaSnapshot, &'static str> {
        sync_aramhex_meta().map_err(|_| "统计同步失败")
    }
}

pub const SPELLS: &[(i64, &str, &str)] = &[
    (4, "SummonerFlash", "闪现"),
    (32, "SummonerSnowball", "标记 / 雪球"),
    (21, "SummonerBarrier", "屏障"),
    (7, "SummonerHeal", "治疗"),
    (6, "SummonerHaste", "疾跑"),
    (14, "SummonerDot", "点燃"),
    (3, "SummonerExhaust", "虚弱"),
    (1, "SummonerBoost", "净化"),
];
// CommunityDragon cdragon/arena/zh_cn.json: id, name, rarity, iconSmall, description
pub const AUGMENTS: &[(i64, &str, usize, &str, &str)] = &[
    (
        93,
        "热身动作",
        0,
        "assets/ux/cherry/augments/icons/warmuproutine_small.png",
        "获得召唤师技能。引导舞蹈期间每秒提高 2% 伤害，最多提高 20%。",
    ),
    (
        89,
        "遁入暗影",
        1,
        "assets/ux/cherry/augments/icons/vanish_small.png",
        "获得召唤师技能。施放后潜行 3 秒，同时获得 25% 移动速度，方便脱离战斗或调整位置。",
    ),
    (
        133,
        "魔法飞弹",
        1,
        "assets/ux/cherry/augments/icons/magicmissile_small.png",
        "技能造成伤害时发射 3 枚飞弹，每枚按目标最大生命值的一定比例造成真实伤害。",
    ),
    (
        79,
        "战争交响乐",
        2,
        "assets/ux/cherry/augments/icons/symphonyofwar_small.png",
        "同时获得致命节奏和征服者。普攻叠加攻速，持续战斗积累自适应之力，征服者满层后造成伤害还能回复生命。",
    ),
    (
        27,
        "大地苏醒",
        2,
        "assets/ux/cherry/augments/icons/earthwake_small.png",
        "冲刺、闪烁或传送后，沿移动路径留下轨迹。轨迹短暂延迟后爆炸，对范围内敌人造成伤害。",
    ),
    (
        98,
        "急急小子",
        1,
        "assets/ux/cherry/augments/icons/withhaste_small.png",
        "额外获得相当于技能急速 120% 的移动速度。例如 50 点技能急速提供 60 点移动速度。",
    ),
    (
        301,
        "神圣干预",
        1,
        "assets/ux/cherry/augments/icons/slowactingpainkillers_small.png",
        "战斗开始后自动召唤护体星星。落地时你和附近友军免疫伤害 2.5 秒，之后每 25 秒自动触发一次。",
    ),
    (
        225,
        "双刀流",
        2,
        "assets/ux/cherry/augments/icons/dualwield_small.png",
        "总攻击速度提高 15%。每次攻击额外发射一支弩箭，造成 40% 伤害，并以 40% 效能施加攻击特效。",
    ),
    (
        18,
        "巨像的勇气",
        2,
        "assets/ux/cherry/augments/icons/courageofthecolossus_small.png",
        "定身或缚地敌方英雄时为自己提供护盾，护盾值随最大生命值提高。同一技能有触发间隔。",
    ),
    (
        48,
        "珠光护手",
        2,
        "assets/ux/cherry/augments/icons/jeweledgauntlet_small.png",
        "获得 25% 暴击几率。技能伤害也可以暴击，因此暴击几率能同时提高普攻与技能的爆发能力。",
    ),
];
pub const HEROES: [i64; 12] = [157, 4, 114, 10, 112, 223, 887, 222, 412, 43, 236, 81];
pub fn dictionary() -> MetaSnapshot {
    let mut assets = vec![];
    let mut add = |kind: &str, id, name: &str, d: &str| {
        assets.push(Asset {
            summary: format!("{}…", d.chars().take(20).collect::<String>()),
            rarity: AUGMENTS
                .iter()
                .find(|x| kind == "augment" && x.0 == id)
                .map(|x| ["silver", "gold", "prismatic"][x.2].into()),
            price: ITEMS
                .iter()
                .find(|x| kind == "item" && x.0 == id)
                .map(|x| x.3 as i64),
            id,
            name: name.into(),
            description: d.into(),
            icon: format!("{kind}/{id}.png"),
        })
    };
    for (id, (n, d)) in HEROES.into_iter().zip([
        ("亚索", "疾风剑豪"),
        ("崔斯特", "卡牌大师"),
        ("菲奥娜", "无双剑姬"),
        ("凯尔", "正义天使"),
        ("维克托", "奥术先驱"),
        ("塔姆", "河流之王"),
        ("格温", "灵罗娃娃"),
        ("金克丝", "暴走萝莉"),
        ("锤石", "魂锁典狱长"),
        ("卡尔玛", "天启者"),
        ("卢锡安", "圣枪游侠"),
        ("伊泽瑞尔", "探险家"),
    ]) {
        add("champion", id, n, d)
    }
    for &(id, _, n) in SPELLS {
        add("spell", id, n, "")
    }
    for &(id, n, _, _, d) in AUGMENTS {
        add("augment", id, n, d)
    }
    for &(id, n, d, _) in ITEMS {
        add("item", id, n, d)
    }
    MetaSnapshot {
        source: "cdragon".into(),
        patch_version: "演示".into(),
        assets,
        ..Default::default()
    }
}
pub fn sample() -> MetaSnapshot {
    let champions = HEROES
        .into_iter()
        .enumerate()
        .map(|(i, id)| {
            let (build, ids) = match id {
                223 | 412 => (
                    vec![3111, 3075, 3083, 3065, 3190, 3107],
                    vec![18, 301, 98, 93],
                ),
                43 => (
                    vec![3111, 3504, 3107, 6617, 3190, 3157],
                    vec![301, 98, 93, 133],
                ),
                157 | 114 | 222 | 236 | 81 => (
                    vec![3006, 6672, 3031, 3046, 3153, 3078],
                    vec![79, 225, 27, 89],
                ),
                _ => (
                    vec![3020, 3118, 3089, 3157, 3115, 3107],
                    vec![48, 133, 98, 93],
                ),
            };
            let win_rate = 55.2 - i as f64 * 0.9;
            ChampionMeta {
                rank: 0,
                spells: vec![],
                games: 0,
                pick_rate: 0.,
                id,
                win_rate,
                tier: ["S", "A", "B", "C"][i / 3].into(),
                balance: if i % 2 == 0 {
                    "输出 −5%"
                } else {
                    "承伤 −3%"
                }
                .into(),
                build,
                augments: ids
                    .iter()
                    .enumerate()
                    .map(|(n, &id)| AugmentMeta {
                        games: 0,
                        low_sample: false,
                        id,
                        win_rate: win_rate + 2. - n as f64,
                    })
                    .collect(),
                combos: vec![AugmentComboMeta {
                    ids,
                    win_rate: Some(win_rate + 4.),
                }],
            }
        })
        .collect();
    MetaSnapshot {
        source: "aramhex".into(),
        patch_version: "演示".into(),
        champions,
        ..Default::default()
    }
}

// Data Dragon zh_CN 15.24.1 · 总价（金币）
pub const ITEMS: &[(i64, &str, &str, i64)] = &[
    (
        3031,
        "无尽之刃",
        "65攻击力 · 25%暴击几率 · 40%暴击伤害。提高暴击命中时的伤害。",
        3450,
    ),
    (
        3089,
        "灭世者的死亡之帽",
        "130法术强度。总法术强度提高 30%。",
        3500,
    ),
    (
        3157,
        "中娅沙漏",
        "105法术强度 · 50护甲。主动进入凝滞 2.5 秒，期间无法行动，也不会受到伤害或被选取。",
        3250,
    ),
    (
        3046,
        "幻影之舞",
        "65%攻击速度 · 25%暴击几率 · 10%移动速度。进入幽灵状态，移动时可以穿过其他单位。",
        2650,
    ),
    (
        3006,
        "狂战士胫甲",
        "25%攻击速度 · 45移动速度。提高普攻频率和移动速度。",
        1100,
    ),
    (
        3020,
        "法师之靴",
        "12法术穿透 · 45移动速度。法术穿透可忽略目标的部分魔法抗性。",
        1100,
    ),
    (
        3078,
        "三相之力",
        "36攻击力 · 30%攻击速度 · 333生命值 · 15技能急速。施放技能后下一次普攻附加物理伤害。攻击单位还会提供 20 移速，持续 2 秒。",
        3333,
    ),
    (
        3153,
        "破败王者之刃",
        "40攻击力 · 25%攻击速度 · 10%生命偷取。普攻按目标当前生命值附加物理伤害。攻击同一英雄 3 次后使其减速 30%，持续 1 秒。",
        3200,
    ),
    (
        3083,
        "狂徒铠甲",
        "1000生命值 · 100%基础生命回复。额外获得装备生命值的 12% 作为生命值。拥有至少 2000 额外生命值且 8 秒未受伤时，每秒快速回复生命。",
        3100,
    ),
    (
        3115,
        "纳什之牙",
        "80法术强度 · 50%攻击速度 · 15技能急速。普攻附带额外魔法伤害，伤害随法术强度提高。",
        2900,
    ),
    (
        3504,
        "炽热香炉",
        "45法术强度 · 10%治疗和护盾强度 · 125%基础法力回复 · 4%移动速度。治疗或护盾作用于友方英雄时，双方获得 25% 攻速，普攻附带 20 魔法伤害，持续 6 秒。",
        2200,
    ),
    (
        3107,
        "救赎",
        "200生命值 · 15技能急速 · 100%基础法力回复 · 10%治疗和护盾强度。主动指定区域，2.5 秒后治疗友军 150–350 点，并对敌方英雄造成其最大生命值 10% 的真实伤害。",
        2300,
    ),
    (
        3075,
        "荆棘之甲",
        "150生命值 · 75护甲。被普攻命中时反弹魔法伤害，对攻击你的英雄施加 40% 重伤，持续 3 秒。",
        2450,
    ),
    (
        6672,
        "海妖杀手",
        "45攻击力 · 40%攻击速度 · 4%移动速度。每第三次普攻附加物理伤害，目标已损失的生命值越多，伤害越高。",
        3000,
    ),
    (
        3118,
        "残疫",
        "90法术强度 · 600法力 · 15技能急速。额外获得 20 终极技能急速。大招伤害敌方英雄时，在其脚下生成持续 3 秒的区域，每秒造成魔法伤害并降低魔抗。",
        2700,
    ),
    (
        3065,
        "振奋盔甲",
        "400生命值 · 50魔法抗性 · 10技能急速 · 100%基础生命回复。你受到的治疗和护盾效果提高 25%。",
        2700,
    ),
    (
        3111,
        "水银之靴",
        "20魔法抗性 · 45移动速度 · 30%韧性。韧性缩短大部分控制效果的持续时间。",
        1250,
    ),
    (
        3190,
        "钢铁烈阳之匣",
        "200生命值 · 25护甲 · 25魔法抗性 · 10技能急速。主动为附近友军提供 200–360 点护盾，护盾在 2.5 秒内逐渐衰减。",
        2200,
    ),
    (
        6617,
        "月石再生器",
        "25法术强度 · 200生命值 · 20技能急速 · 125%基础法力回复。治疗或护盾会连锁至另一名友方英雄，提供原治疗量的 30% 或原护盾量的 35%，不会连锁至自己。",
        2200,
    ),
];
#[test]
fn inspectable_assets() {
    let dict = dictionary();
    for (kind, count) in [("item", 19), ("augment", 10)] {
        let assets: Vec<_> = dict
            .assets
            .iter()
            .filter(|a| a.icon.starts_with(kind))
            .collect();
        assert_eq!(assets.len(), count);
        assert!(
            assets
                .iter()
                .all(|a| a.description.chars().count() > 15 && a.description.contains('。'))
        );
    }
}
