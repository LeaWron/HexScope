use super::{
    ChampionMeta, MetaSnapshot,
    pick::{Transform, transform},
};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Quality {
    #[default]
    All,
    Prismatic,
    Gold,
    Silver,
}
impl Quality {
    pub(super) const OPTIONS: [(Self, &'static str); 4] = [
        (Self::All, "全部"),
        (Self::Prismatic, "棱彩"),
        (Self::Gold, "黄金"),
        (Self::Silver, "白银"),
    ];
    fn parse(value: &str) -> Self {
        match value {
            "prismatic" | "棱彩" => Self::Prismatic,
            "gold" | "黄金" => Self::Gold,
            "silver" | "白银" => Self::Silver,
            _ => Self::All,
        }
    }
}
fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
struct Entry {
    id: i64,
    name: String,
    english: String,
    initials: String,
    full: String,
    tier: Quality,
    target: Quality,
    score: f64,
    links: Vec<i64>,
}
impl Entry {
    fn rank(&self, q: &str) -> Option<u8> {
        if q.is_empty() {
            return Some(0);
        }
        if self.name == q || self.english == q || self.id.to_string() == q {
            return Some(5);
        }
        if self.name.starts_with(q)
            || self.english.starts_with(q)
            || self.initials.starts_with(q)
        {
            return Some(4);
        }
        if self.initials.contains(q) {
            return Some(3);
        }
        if self.full.starts_with(q) {
            return Some(2);
        }
        (self.full.contains(q) || self.name.contains(q) || self.english.contains(q)).then_some(1)
    }
}
#[derive(Default)]
pub(super) struct Index(Vec<Entry>);
impl Index {
    pub(super) fn new(d: &MetaSnapshot, h: &ChampionMeta) -> Self {
        let stats = h
            .augments
            .iter()
            .map(|r| (r.id, r))
            .collect::<HashMap<_, _>>();
        Self(
            d.assets
                .iter()
                .filter(|a| a.icon.starts_with("augment/") && a.id > 0 && !a.name.trim().is_empty())
                .map(|a| {
                    let name = normalize(&a.name);
                    let mut initials = String::new();
                    let mut full = String::new();
                    for c in name.chars() {
                        let reading = match c {
                            '重' if ["三重", "多重", "双重", "重启"]
                                .iter()
                                .any(|w| name.contains(w)) =>
                            {
                                Some("chong")
                            }
                            '乐' if name.contains("交响乐") || name.contains("灵魂乐") => {
                                Some("yue")
                            }
                            '地' if !name.ends_with('地') => Some("di"),
                            _ => syllable(c),
                        };
                        if let Some(p) = reading {
                            initials.push(p.as_bytes()[0] as char);
                            full.push_str(p)
                        } else {
                            initials.push(c);
                            full.push(c)
                        }
                    }
                    let icon = a
                        .icon
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .split('.')
                        .next()
                        .unwrap_or_default()
                        .trim_end_matches("_large");
                    let english = normalize(match name.as_str() {
                        "珠光护手" => "Jeweled Gauntlet",
                        "关键暴击" => "It's Critical",
                        "大法师" => "Eureka Archmage",
                        "质变黄金阶" => "Transmute Gold",
                        "质变棱彩阶" => "Transmute Prismatic",
                        "潘朵拉的盒子" => "Pandoras Box",
                        _ => icon,
                    });
                    let target = match transform(a) {
                        Some(Transform::All) => Quality::Prismatic,
                        Some(Transform::One(t)) => Quality::parse(t),
                        _ => Quality::All,
                    };
                    let score = stats.get(&a.id).map_or(0., |r| {
                        let n = r.games as f64;
                        (r.win_rate / 100. - 0.5) * n / (n + 20.) + 0.5 + n.ln_1p() * 0.012
                    });
                    let links = h
                        .combos
                        .iter()
                        .filter(|r| r.ids.contains(&a.id))
                        .flat_map(|r| r.ids.iter().copied())
                        .filter(|id| *id != a.id)
                        .collect();
                    Entry {
                        id: a.id,
                        name,
                        english,
                        initials,
                        full,
                        tier: Quality::parse(a.rarity.as_deref().unwrap_or_default()),
                        target,
                        score,
                        links,
                    }
                })
                .collect(),
        )
    }
    pub(super) fn target(&self, id: i64) -> Quality {
        self.0
            .iter()
            .find(|e| e.id == id)
            .map_or(Quality::All, |e| e.target)
    }
    pub(super) fn results(
        &self,
        text: &str,
        tier: Quality,
        held: &[i64],
        slot: Option<usize>,
    ) -> Vec<i64> {
        let q = normalize(text);
        let mut rows = self
            .0
            .iter()
            .filter(|e| (tier == Quality::All || tier == e.tier) && !held.contains(&e.id))
            .filter_map(|e| {
                let linked = held
                    .iter()
                    .enumerate()
                    .any(|(i, id)| Some(i) != slot && e.links.contains(id));
                Some((e.rank(&q)?, e.score + if linked { 0.1 } else { 0. }, e.id))
            })
            .collect::<Vec<_>>();
        rows.sort_unstable_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.total_cmp(&a.1))
                .then(a.2.cmp(&b.2))
        });
        rows.into_iter().map(|r| r.2).collect()
    }
}

// Mandarin readings for the local 16.24 augment catalogs.
fn syllable(c: char) -> Option<&'static str> {
    Some(match c {
        '阿' => "a",
        '哎' | '艾' => "ai",
        '暗' => "an",
        '奥' => "ao",
        '巴' | '霸' => "ba",
        '白' => "bai",
        '扳' | '板' => "ban",
        '帮' | '邦' => "bang",
        '保' | '包' | '宝' | '抱' | '暴' | '爆' => "bao",
        '倍' | '背' => "bei",
        '奔' | '本' => "ben",
        '迸' => "beng",
        '币' | '弊' | '避' => "bi",
        '变' | '鞭' => "bian",
        '镖' => "biao",
        '别' => "bie",
        '濒' => "bin",
        '兵' | '冰' => "bing",
        '剥' | '拨' | '玻' => "bo",
        '不' | '步' | '部' => "bu",
        '彩' | '才' | '裁' | '财' | '采' => "cai",
        '残' => "can",
        '藏' => "cang",
        '草' => "cao",
        '叉' | '插' => "cha",
        '场' => "chang",
        '吵' | '巢' | '炒' | '超' => "chao",
        '车' => "che",
        '城' | '惩' => "cheng",
        '吃' | '持' | '炽' => "chi",
        '充' | '冲' => "chong",
        '丑' | '仇' => "chou",
        '出' | '触' => "chu",
        '传' | '穿' => "chuan",
        '吹' | '锤' => "chui",
        '纯' => "chun",
        '刺' | '慈' | '赐' => "ci",
        '丛' | '从' => "cong",
        '粹' => "cui",
        '存' => "cun",
        '大' | '打' | '达' => "da",
        '袋' => "dai",
        '单' | '弹' | '蛋' => "dan",
        '当' | '挡' => "dang",
        '倒' | '刀' | '到' | '导' | '道' => "dao",
        '地' | '得' | '的' => "de",
        '登' | '等' => "deng",
        '低' | '弟' | '敌' | '递' => "di",
        '垫' | '点' | '电' => "dian",
        '叠' | '蝶' => "die",
        '定' => "ding",
        '动' => "dong",
        '都' => "dou",
        '度' | '毒' | '渎' => "du",
        '端' | '锻' => "duan",
        '沌' | '炖' | '盾' | '遁' | '钝' => "dun",
        '堕' | '多' | '夺' | '朵' => "duo",
        '厄' | '恶' | '额' => "e",
        '二' | '尔' | '而' | '饵' => "er",
        '发' | '法' => "fa",
        '凡' | '反' | '翻' | '饭' => "fan",
        '放' | '方' | '防' => "fang",
        '废' | '飞' => "fei",
        '焚' | '粉' => "fen",
        '封' | '峰' | '疯' | '蜂' | '风' => "feng",
        '俯' | '副' | '复' | '富' | '斧' | '福' | '符' | '缚' | '负' | '赴' | '辅' | '附' => {
            "fu"
        }
        '干' | '感' => "gan",
        '钢' => "gang",
        '糕' | '高' => "gao",
        '个' | '格' | '歌' | '革' => "ge",
        '更' => "geng",
        '公' | '共' | '功' | '工' | '拱' => "gong",
        '狗' => "gou",
        '古' | '固' | '孤' | '谷' | '钴' | '鼓' => "gu",
        '怪' => "guai",
        '关' | '冠' | '灌' | '管' => "guan",
        '光' => "guang",
        '归' | '诡' | '轨' | '鬼' => "gui",
        '果' | '过' | '锅' => "guo",
        '海' | '还' => "hai",
        '寒' => "han",
        '号' | '豪' => "hao",
        '合' | '和' | '核' | '盒' | '荷' => "he",
        '黑' => "hei",
        '狠' => "hen",
        '恒' => "heng",
        '红' | '虹' | '轰' => "hong",
        '护' | '狐' | '蝴' => "hu",
        '划' | '化' | '华' | '花' | '话' => "hua",
        '唤' | '幻' | '换' | '焕' | '环' => "huan",
        '簧' | '荒' | '黄' => "huang",
        '会' | '回' | '慧' | '毁' | '灰' => "hui",
        '昏' | '混' | '魂' => "hun",
        '或' | '活' | '火' | '获' => "huo",
        '击' | '即' | '及' | '叽' | '基' | '寄' | '急' | '技' | '机' | '极' | '棘' | '激'
        | '疾' | '祭' | '级' | '计' | '集' | '鸡' => "ji",
        '佳' | '加' | '家' | '架' | '甲' => "jia",
        '剑' | '坚' | '尖' | '监' | '箭' | '肩' | '键' | '间' => "jian",
        '将' | '酱' => "jiang",
        '交' | '椒' | '浇' | '角' => "jiao",
        '戒' | '接' | '界' | '皆' | '结' | '解' | '阶' => "jie",
        '尽' | '进' | '金' => "jin",
        '净' | '境' | '惊' | '精' | '荆' | '镜' => "jing",
        '九' | '就' | '救' => "jiu",
        '具' | '巨' | '惧' | '狙' => "ju",
        '捐' => "juan",
        '决' | '爵' | '绝' => "jue",
        '卡' => "ka",
        '凯' | '开' => "kai",
        '砍' => "kan",
        '考' | '靠' => "kao",
        '克' | '可' | '渴' | '科' | '颗' => "ke",
        '恐' | '空' => "kong",
        '快' => "kuai",
        '狂' => "kuang",
        '困' => "kun",
        '拉' | '辣' => "la",
        '来' | '莱' => "lai",
        '兰' | '栏' | '蓝' => "lan",
        '狼' => "lang",
        '劳' | '老' | '酪' => "lao",
        '乐' | '了' => "le",
        '勒' | '类' | '镭' => "lei",
        '棱' => "leng",
        '利' | '力' | '理' | '璃' | '礼' | '立' | '里' | '黎' => "li",
        '炼' | '练' | '联' | '连' | '链' => "lian",
        '亮' | '晾' | '良' | '量' => "liang",
        '疗' => "liao",
        '列' | '烈' | '猎' | '裂' => "lie",
        '令' | '灵' => "ling",
        '流' => "liu",
        '龙' => "long",
        '律' | '戮' | '路' => "lu",
        '轮' => "lun",
        '罗' | '落' => "luo",
        '略' => "lve",
        '妈' | '马' => "ma",
        '卖' | '脉' => "mai",
        '慢' | '蛮' => "man",
        '帽' | '猫' => "mao",
        '没' => "mei",
        '们' | '门' => "men",
        '盟' => "meng",
        '咪' | '秘' | '米' | '蜜' | '迷' => "mi",
        '面' => "mian",
        '瞄' => "miao",
        '灭' => "mie",
        '冥' | '命' | '明' | '鸣' => "ming",
        '摸' | '末' | '磨' | '魔' => "mo",
        '姆' | '幕' | '母' => "mu",
        '那' => "na",
        '奶' => "nai",
        '男' | '难' => "nan",
        '脑' | '闹' => "nao",
        '能' => "neng",
        '你' | '溺' => "ni",
        '念' => "nian",
        '酿' => "niang",
        '扭' | '牛' => "niu",
        '女' | '怒' => "nu",
        '诺' => "nuo",
        '啪' => "pa",
        '拍' => "pai",
        '潘' | '盘' | '磐' => "pan",
        '炮' | '跑' => "pao",
        '沛' => "pei",
        '皮' => "pi",
        '骗' => "pian",
        '凭' | '屏' | '瓶' => "ping",
        '破' | '魄' => "po",
        '仆' => "pu",
        '启' | '器' | '奇' | '契' | '旗' | '气' | '起' | '齐' => "qi",
        '前' => "qian",
        '强' => "qiang",
        '巧' | '橇' => "qiao",
        '切' | '窃' => "qie",
        '亲' | '侵' => "qin",
        '擎' | '请' | '轻' => "qing",
        '求' | '球' => "qiu",
        '去' | '取' | '曲' | '趣' | '躯' => "qu",
        '全' | '拳' | '权' | '犬' => "quan",
        '然' | '燃' => "ran",
        '热' => "re",
        '人' | '仁' | '任' | '刃' | '忍' | '韧' => "ren",
        '日' => "ri",
        '熔' => "rong",
        '肉' => "rou",
        '入' | '如' => "ru",
        '软' => "ruan",
        '若' => "ruo",
        '三' => "san",
        '色' => "se",
        '杀' | '纱' | '鲨' => "sha",
        '山' | '扇' | '闪' => "shan",
        '上' | '伤' => "shang",
        '少' | '烧' => "shao",
        '射' | '蛇' => "she",
        '伸' | '深' | '神' | '身' => "shen",
        '升' | '圣' | '声' | '牲' | '生' | '绳' | '胜' => "sheng",
        '使' | '匙' | '史' | '噬' | '士' | '始' | '实' | '市' | '师' | '式' | '拾' | '施'
        | '时' | '是' | '石' | '蚀' | '视' | '誓' | '适' => "shi",
        '兽' | '受' | '守' | '手' | '收' | '狩' => "shou",
        '属' | '术' | '束' => "shu",
        '刷' => "shua",
        '甩' => "shuai",
        '双' | '霜' => "shuang",
        '水' | '睡' => "shui",
        '丝' | '司' | '四' | '思' | '斯' | '死' => "si",
        '送' => "song",
        '苏' | '速' => "su",
        '算' => "suan",
        '随' => "sui",
        '损' => "sun",
        '所' | '缩' | '锁' => "suo",
        '他' | '挞' | '踏' => "ta",
        '台' | '态' | '泰' => "tai",
        '叹' | '坦' | '贪' => "tan",
        '堂' | '汤' => "tang",
        '套' | '逃' => "tao",
        '特' => "te",
        '疼' => "teng",
        '体' | '剃' | '替' | '踢' | '题' => "ti",
        '填' | '天' => "tian",
        '条' | '跳' => "tiao",
        '铁' => "tie",
        '停' => "ting",
        '痛' | '铜' => "tong",
        '头' | '投' | '骰' => "tou",
        '徒' | '突' => "tu",
        '腿' | '退' => "tui",
        '吞' => "tun",
        '脱' => "tuo",
        '娃' => "wa",
        '外' => "wai",
        '万' | '完' | '弯' | '玩' | '腕' => "wan",
        '亡' | '妄' | '往' | '望' | '王' => "wang",
        '为' | '位' | '卫' | '味' | '唯' | '喂' | '威' | '未' | '维' => "wei",
        '文' | '稳' | '纹' | '问' => "wen",
        '嗡' => "weng",
        '我' | '握' | '沃' => "wo",
        '务' | '勿' | '午' | '呜' | '巫' | '悟' | '无' | '武' | '物' | '舞' => "wu",
        '习' | '吸' | '息' | '戏' | '昔' | '牺' | '系' | '西' | '隙' => "xi",
        '下' | '匣' | '峡' => "xia",
        '仙' | '显' | '献' | '现' | '线' | '限' | '险' | '陷' | '鲜' => "xian",
        '像' | '向' | '响' | '祥' => "xiang",
        '小' | '效' | '晓' => "xiao",
        '亵' | '邪' => "xie",
        '信' | '心' | '新' => "xin",
        '型' | '形' | '性' | '星' | '醒' => "xing",
        '兄' | '熊' => "xiong",
        '休' | '修' => "xiu",
        '虚' => "xu",
        '旋' | '炫' | '眩' => "xuan",
        '学' | '血' | '雪' | '靴' => "xue",
        '循' => "xun",
        '亚' | '压' | '娅' | '牙' => "ya",
        '延' | '焰' | '眼' | '言' => "yan",
        '洋' | '羊' => "yang",
        '妖' | '耀' | '药' => "yao",
        '业' | '夜' | '液' | '野' => "ye",
        '一' | '义' | '仪' | '屹' | '意' | '易' | '溢' | '移' | '艺' | '衣' => "yi",
        '引' | '银' | '音' | '饮' => "yin",
        '应' | '影' | '盈' | '硬' => "ying",
        '哟' => "yo",
        '勇' | '咏' | '拥' | '永' | '涌' | '用' => "yong",
        '又' | '尤' | '幽' | '有' | '油' | '游' | '由' | '诱' => "you",
        '与' | '御' | '愈' | '欲' | '狱' | '语' | '预' | '鱼' => "yu",
        '元' | '原' | '园' | '愿' | '远' | '院' => "yuan",
        '月' | '约' | '越' | '跃' => "yue",
        '晕' | '运' => "yun",
        '砸' => "za",
        '再' | '在' => "zai",
        '造' => "zao",
        '则' | '择' => "ze",
        '贼' => "zei",
        '赠' => "zeng",
        '榨' | '炸' | '诈' => "zha",
        '战' => "zhan",
        '掌' | '障' => "zhang",
        '召' | '找' | '招' | '爪' => "zhao",
        '折' | '者' | '这' => "zhe",
        '真' | '针' => "zhen",
        '争' | '拯' | '正' => "zheng",
        '之' | '只' | '掷' | '智' | '止' | '汁' | '治' | '职' | '至' | '质' => "zhi",
        '中' | '终' | '重' => "zhong",
        '咒' => "zhou",
        '主' | '助' | '注' | '猪' | '珠' | '祝' | '铸' => "zhu",
        '抓' => "zhua",
        '专' | '转' => "zhuan",
        '装' => "zhuang",
        '追' => "zhui",
        '准' => "zhun",
        '镯' => "zhuo",
        '兹' | '子' | '自' | '资' => "zi",
        '奏' => "zou",
        '祖' | '组' | '阻' => "zu",
        '最' | '罪' => "zui",
        '尊' => "zun",
        '作' => "zuo",
        _ => return None,
    })
}
