//! Match the loopback trust policy in game_names. Keep all other rows local.
//! Only accept a full active Riot ID and one matching roster entry.
use reqwest::{Certificate, StatusCode, blocking::Client, redirect::Policy};
use serde_json::Value;
use std::{collections::HashSet, io::Read, time::Duration};
const URL: &str = "https://127.0.0.1:2999/liveclientdata/allgamedata";
const LIMIT: u64 = 2 * 1024 * 1024;

fn client() -> Option<Client> {
    let ca = Certificate::from_pem(include_bytes!("riotgames.pem")).ok()?;
    Client::builder()
        .https_only(true)
        .tls_built_in_root_certs(false)
        .add_root_certificate(ca)
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_millis(500))
        .timeout(Duration::from_millis(1500))
        .build()
        .ok()
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Skills {
    pub ranks: [Option<u8>; 4],
    pub haste: Option<f64>,
}
impl Skills {
    fn from_active(active: &Value) -> Self {
        Self {
            ranks: ["Q", "W", "E", "R"].map(|k| {
                active["abilities"][k]["abilityLevel"]
                    .as_u64()?
                    .try_into()
                    .ok()
            }),
            haste: active["championStats"]["abilityHaste"]
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.),
        }
    }
}
#[derive(Debug)]
pub struct Snapshot {
    pub skills: Skills,
    pub ids: Vec<i64>,
    pub seconds: f64,
    pub level: Option<u8>,
    pub dead: Option<bool>,
}
type Result = std::result::Result<Snapshot, &'static str>;
const ID: &str = "本人身份未核实";
const DATA: &str = "装备数据不完整";
const OFF: &str = "局内连接中断";

fn full(s: &str) -> bool {
    s.split_once('#').is_some_and(|(n, t)| {
        super::roster::known_name(n)
            && n.chars().any(char::is_alphanumeric)
            && !n
                .chars()
                .any(|c| c.is_control() || matches!(c, '*' | '?' | '？' | '•' | '＊'))
            && n.trim() == n
            && !t.is_empty()
            && t.chars().all(char::is_alphanumeric)
    })
}

fn identity(row: &Value) -> Option<String> {
    let (n, t) = super::public_name(row, true);
    let id = format!("{n}#{t}");
    if !full(&id) || super::game_roster::restricted(row) {
        return None;
    }
    for (key, v) in row.as_object()? {
        match key.as_str() {
            "riotId" if v == &id => (),
            "riotIdGameName" if v == n => (),
            "riotIdTagline" | "riotIdTagLine" if v == t => (),
            "gameName" | "displayName" if v == n || v == &id => (),
            "summonerName" if v.is_null() || v == "" || v == n || v == &id => (),
            "tagLine" if v == t => (),
            "riotId" | "riotIdGameName" | "riotIdTagline" | "riotIdTagLine" | "tagLine"
            | "summonerName" | "gameName" | "displayName" => return None,
            _ => (),
        }
    }
    Some(id)
}

fn own_row<'a>(
    v: &'a Value,
    me: &str,
    heroes: &[&str],
) -> std::result::Result<&'a Value, &'static str> {
    if identity(&v["activePlayer"]).as_deref() != Some(me)
        || !v["gameData"].is_object()
        || super::game_roster::restricted(v)
        || super::game_roster::restricted(&v["gameData"])
    {
        return Err(ID);
    }
    let rows = v["allPlayers"].as_array().ok_or(ID)?;
    let mut mine = None;
    for row in rows {
        // Other seats need not have names. A conflicting or restricted row that
        // claims the active identity cannot be silently discarded.
        if super::game_names::claims_owner(row, me, false) {
            if mine.is_some() || identity(row).as_deref() != Some(me) {
                return Err(ID);
            }
            mine = Some(row);
        }
    }
    let row = mine.ok_or(ID)?;
    if row["isBot"] != false
        || !row["championName"].as_str().is_some_and(|n| {
            !n.is_empty() && heroes.iter().any(|name| name.eq_ignore_ascii_case(n))
        })
    {
        return Err("本人英雄未核实");
    }
    Ok(row)
}
fn game_time(v: &Value) -> Option<f64> {
    v["gameData"]["gameTime"]
        .as_f64()
        .filter(|x| x.is_finite() && *x >= 0.)
}
pub fn parse(v: &Value, me: &str, heroes: &[&str]) -> Result {
    parse_with_augments(v, me, heroes).map(|data| data.snapshot)
}

#[derive(Debug)]
pub struct TrackedSnapshot {
    pub snapshot: Snapshot,
    pub augments: Option<Vec<i64>>,
}

pub fn parse_with_augments(v: &Value, me: &str, heroes: &[&str])
    -> std::result::Result<TrackedSnapshot, &'static str> {
    let row = own_row(v, me, heroes)?;
    equipment(v, row)
}
fn augments(v: &Value, row: &Value) -> Option<Vec<i64>> {
    let mut ids = Vec::new();
    for source in [row, &v["activePlayer"]] {
        let arrays = ["augments", "playerAugments"].into_iter()
            .flat_map(|k| source[k].as_array().into_iter().flatten());
        for item in arrays.chain((1..=6).filter_map(|i| source.get(format!("playerAugment{i}")))) {
            if let Some(id) = [item, &item["id"], &item["augmentId"], &item["augmentID"]]
                .into_iter().filter_map(Value::as_i64).find(|&n| n > 0)
                && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    (!ids.is_empty()).then_some(ids)
}

fn equipment(v: &Value, row: &Value) -> std::result::Result<TrackedSnapshot, &'static str> {
    let seconds = game_time(v).ok_or("缺少游戏时间")?;
    let mut ids = vec![];
    let mut slots = HashSet::new();
    for item in row["items"].as_array().ok_or(DATA)? {
        if !slots.insert(item["slot"].as_u64().ok_or(DATA)?) {
            return Err(DATA);
        }
        ids.push(item["itemID"].as_i64().filter(|n| *n > 0).ok_or(DATA)?);
    }
    let level = row["level"]
        .as_u64()
        .filter(|n| *n > 0 && row["level"] == v["activePlayer"]["level"])
        .and_then(|n| n.try_into().ok());
    let snapshot = Snapshot {
        skills: Skills::from_active(&v["activePlayer"]),
        ids,
        seconds,
        level,
        dead: row["isDead"].as_bool(),
    };
    Ok(TrackedSnapshot { snapshot, augments: augments(v, row) })
}
fn read(mut response: reqwest::blocking::Response) -> std::result::Result<Value, &'static str> {
    if response.status() != StatusCode::OK || response.content_length().is_some_and(|n| n > LIMIT) {
        return Err(OFF);
    }
    let mut bytes = vec![];
    (&mut response)
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OFF)?;
    if bytes.len() as u64 > LIMIT {
        return Err(DATA);
    }
    serde_json::from_slice(&bytes).map_err(|_| DATA)
}
#[derive(Clone)]
pub struct Reader {
    http: Option<Client>,
}
impl Reader {
    pub fn connect() -> Self {
        Self { http: client() }
    }
    pub fn fetch(&self, me: &str, heroes: &[&str]) -> Result {
        self.fetch_with_augments(me, heroes).map(|data| data.snapshot)
    }
    pub fn fetch_with_augments(&self, me: &str, heroes: &[&str])
        -> std::result::Result<TrackedSnapshot, &'static str> {
        if !full(me) {
            return Err(ID);
        }
        let value = self
            .http
            .as_ref()
            .ok_or(OFF)
            .and_then(|http| http.get(URL).send().map_err(|_| OFF))
            .and_then(read)?;
        parse_with_augments(&value, me, heroes)
    }
}
pub fn fetch(me: &str, heroes: &[&str]) -> Result {
    Reader::connect().fetch(me, heroes)
}

#[test]
fn inventory_http() {
    use serde_json::json;
    use std::{io::Write, net::TcpListener};
    let me = "旅人#001";
    let rows=(0..16).map(|i|json!({"riotId":format!("旅人#{:03}",i),"isBot":false,"championName":"安妮","level":3,"items":[{"slot":0,"itemID":1000+i}]})).collect::<Vec<_>>();
    let mut v = json!({"gameData":{"gameTime":32.5},"activePlayer":{"riotId":me,"level":3},"allPlayers":rows});
    assert_eq!(parse_with_augments(&v, me, &["安妮"]).unwrap().augments, None);
    v["allPlayers"][1]["augments"] = json!([1,0,-3,{"id":2},{"augmentId":1}]);
    v["activePlayer"]["playerAugments"] = json!([{"augmentID":3},null]);
    v["activePlayer"]["playerAugment6"] = json!(4);
    let data = parse_with_augments(&v, me, &["安妮"]).unwrap();
    assert_eq!(data.augments.unwrap(), [1,2,3,4]);
    assert_eq!(data.snapshot.ids, [1001]);
    v["newField"] = json!(true);
    v["activePlayer"]["future"] = json!(1);
    v["allPlayers"][1]["future"] = json!([]);
    v["allPlayers"][1]["items"][0]["slot"] = json!(99);
    let mut duplicate = v.clone();
    duplicate["allPlayers"][1]["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"slot":99,"itemID":1}));
    assert_eq!(parse(&duplicate, me, &["安妮"]).unwrap_err(), DATA);
    v["gameData"]["future"] = json!(1);
    v["allPlayers"][2]["isBot"] = json!(true);
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let body = v.to_string();
    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf = [0; 2048];
        let n = conn.read(&mut buf).unwrap();
        let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
        assert!(req.starts_with("get /liveclientdata/allgamedata "));
        assert!(!req.contains("authorization"));
        write!(
            conn,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });
    let response = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap()
        .get(format!("http://{addr}/liveclientdata/allgamedata"))
        .send()
        .unwrap();
    let s = parse(&read(response).unwrap(), me, &["安妮"]).unwrap();
    server.join().unwrap();
    assert_eq!((s.ids, s.level, s.seconds), (vec![1001], Some(3), 32.5));
    assert_eq!(s.dead, None);
    assert_eq!(s.skills, Skills::default());
    v["activePlayer"]["abilities"] = json!({"Q":{"abilityLevel":0},"W":{"abilityLevel":-1},"E":{"abilityLevel":4},"R":{"abilityLevel":3}});
    v["activePlayer"]["championStats"] = json!({"cooldownReduction":0.5});
    for haste in [None, Some(0.), Some(200.25)] {
        if let Some(x) = haste {
            v["activePlayer"]["championStats"]["abilityHaste"] = json!(x);
        }
        assert_eq!(
            parse(&v, me, &["安妮"]).unwrap().skills,
            Skills {
                ranks: [Some(0), None, Some(4), Some(3)],
                haste
            }
        );
    }
    v["allPlayers"][1]["isDead"] = json!(true);
    assert_eq!(parse(&v, me, &["安妮"]).unwrap().dead, Some(true));
    assert!(parse(&v, me, &["其他"]).is_err());
    assert!(parse(&v, "旅人#002", &["安妮"]).is_err());
    for (path, value) in [
        ("/activePlayer", json!({"summonerName":"旅人"})),
        ("/activePlayer", Value::Null),
        ("/allPlayers/1/items", Value::Null),
        ("/allPlayers/0/riotId", json!(me)),
        ("/allPlayers/1/items/0/itemID", json!(0)),
    ] {
        let mut bad = v.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(parse(&bad, me, &["安妮"]).is_err());
    }
    v["allPlayers"][1]["items"] = json!([]);
    assert!(parse(&v, me, &["安妮"]).unwrap().ids.is_empty());
}
