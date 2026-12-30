use super::*;
use serde_json::json;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Check,
    Download,
    Watch,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Offline,
    Invalid,
    Region,
    Unsupported,
    Expired,
    Unknown,
    Waiting,
    Available,
    Downloading,
    Ready,
    Failed,
    Submitted(Action),
}
pub struct Request {
    platform: String,
    id: i64,
    version: String,
    queue: i64,
    action: Action,
}

fn patch(v: &str) -> Option<(u32, u32)> {
    let mut parts = v.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

trait Api {
    fn call(&self, path: &str, body: Option<Value>) -> std::result::Result<Value, State>;
}
struct BoundClient<'a>(&'a LcuClient, &'a str);
impl Api for BoundClient<'_> {
    fn call(&self, path: &str, body: Option<Value>) -> std::result::Result<Value, State> {
        let post = body.is_some();
        let source = if path.starts_with("/lol-replays/v1/metadata/") {
            ReadSource::ReplayMetadata
        } else { ReadSource::ReplayRoute };
        if post {
            let me = self.0.current_summoner().map_err(|e| {
                diag::report(ReadSource::ReplayOwner, diag::classify(e.as_ref()));
                State::Failed
            })?;
            if me["puuid"] != self.1 || !roster::consistent_ids(&me, self.1)
                || !player_search::same_region(&me, &self.0.c.platform_id) {
                return Err(State::Offline);
            }
        }
        let client = self.0;
        client.ensure_active().map_err(|_| State::Offline)?;
        let url = format!("https://127.0.0.1:{}{path}", client.c.port);
        let builder = match body {
            Some(body) => client.http.post(url).json(&body),
            None => client.http.get(url),
        };
        let response = builder
            .basic_auth("riot", Some(&client.c.password))
            .send()
            .map_err(|e| {
                diag::report(source, diag::classify(&e));
                State::Failed
            })?;
        if !response.status().is_success() {
            diag::report(source, if source == ReadSource::ReplayMetadata && response.status().as_u16() == 404 {
                ReadFailure::Missing
            } else { ReadFailure::Http(response.status().as_u16()) });
        }
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(State::Unsupported);
        }
        if !response.status().is_success() {
            return Err(State::Failed);
        }
        if post {
            Ok(Value::Null)
        } else {
            response.json().map_err(|e| { diag::report(source, diag::classify(&e)); State::Failed })
        }
    }
}
impl Request {
    pub fn archived(
        db: &Storage,
        m: &MatchRecord,
        region: &str,
        action: Action,
    ) -> std::result::Result<Self, State> {
        if region.is_empty() {
            return Err(State::Offline);
        }
        if sgp_base_url(&m.platform_id).is_none()
            || m.game_id <= 0
            || m.source != "sgp"
            || m.archived_at <= 0
            || m.game_duration <= 0
            || m.participants.is_empty()
        {
            return Err(State::Invalid);
        }
        if !core_model::same_platform(&region, &m.platform_id) {
            return Err(State::Region);
        }
        let saved = db
            .get_match_detail(&m.platform_id, m.game_id)
            .map_err(|_| State::Failed)?
            .ok_or(State::Invalid)?;
        if saved.source != m.source
            || saved.game_version != m.game_version
            || saved.archived_at != m.archived_at
            || saved.queue_id != m.queue_id
            || saved.game_creation != m.game_creation
            || saved.game_duration != m.game_duration
            || saved.participants.is_empty()
        {
            return Err(State::Invalid);
        }
        Ok(Self {
            platform: region.into(),
            id: m.game_id,
            version: m.game_version.clone(),
            queue: m.queue_id,
            action,
        })
    }
    pub(super) fn run(&self, c: &LcuClient, account: &str) -> State {
        self.evaluate(&c.c.platform_id, &BoundClient(c, account))
            .unwrap_or_else(|s| s)
    }
    fn evaluate(&self, region: &str, api: &impl Api) -> std::result::Result<State, State> {
        use State::*;
        if !core_model::same_platform(&region, &self.platform) {
            return Ok(Region);
        }
        let cfg = api.call("/lol-replays/v1/configuration", None)?;
        if cfg["isLoggedIn"] != true {
            return Ok(Offline);
        }
        if cfg["isReplaysEnabled"] != true || cfg["isReplaysForMatchHistoryEnabled"] != true {
            return Ok(Unsupported);
        }
        if cfg["isPatching"] != false
            || cfg["isPlayingGame"] != false
            || cfg["isPlayingReplay"] != false
        {
            return Ok(Waiting);
        }
        let current = patch(&string(&cfg["gameVersion"])).ok_or(Unknown)?;
        let recorded = patch(&self.version).ok_or(Unknown)?;
        if current != recorded {
            return Ok(Expired);
        }
        let id = self.id;
        let meta = match api.call(&format!("/lol-replays/v1/metadata/{id}"), None) {
            Err(Unsupported) if self.action == Action::Check => {
                api.call(
                    &format!("/lol-replays/v2/metadata/{id}/create"),
                    Some(json!({"gameVersion":self.version,"queueId":self.queue})),
                )?;
                return Ok(Waiting);
            }
            other => other?,
        };
        if meta["gameId"] != id {
            return Ok(Unknown);
        }
        let state = match meta["state"].as_str() {
            Some("download") => Available,
            Some("watch") => Ready,
            Some("checking" | "found") => Waiting,
            Some("downloading") => Downloading,
            Some("incompatible") => Expired,
            Some("failed") => Failed,
            _ => Unknown,
        };
        if matches!(
            (state, self.action),
            (Available, Action::Download) | (Ready, Action::Watch)
        ) {
            api.call(
                &replay_path(id, self.action == Action::Watch),
                Some(json!({"componentType":"replay-button_match-history"})),
            )?;
            return Ok(Submitted(self.action));
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use State::*;
    struct Mock<'a>(&'a str, std::cell::RefCell<Vec<(String, Value)>>);
    impl Api for Mock<'_> {
        fn call(&self, path: &str, body: Option<Value>) -> std::result::Result<Value, State> {
            if let Some(body) = body {
                self.1.borrow_mut().push((path.into(), body));
                return Ok(Value::Null);
            }
            match path {
                "/lol-replays/v1/configuration" => Ok(
                    json!({"isLoggedIn":true,"isReplaysEnabled":true,"isReplaysForMatchHistoryEnabled":true,"isPlayingReplay":false,"isPlayingGame":false,"isPatching":false,"gameVersion":"16.2.34"}),
                ),
                "/lol-replays/v1/metadata/42" => match self.0 {
                    "missing" => Err(Unsupported),
                    "error" => Err(Failed),
                    "wrong" => Ok(json!({"gameId":43,"state":"watch"})),
                    s => Ok(json!({"gameId":42,"state":s})),
                },
                _ => panic!("unexpected route"),
            }
        }
    }
    fn request(action: Action) -> Request {
        Request {
            platform: "HN1".into(),
            id: 42,
            version: "16.2.1".into(),
            queue: 2400,
            action,
        }
    }
    #[test]
    fn stale_replay_replies_offline() {
        let (tx, rx) = CommandSender::channel();
        let (reply, response) = mpsc::channel();
        tx.send(Command::Replay(request(Action::Watch), reply))
            .unwrap();
        let (stamp, cmd) = rx.recv().unwrap();
        let cmd = current_command(stamp, stamp, cmd).unwrap();
        assert!(current_command(stamp, stamp + 1, cmd).is_none());
        assert_eq!(response.try_recv().unwrap(), State::Offline);
    }
    #[test]
    fn metadata_controls_actions() {
        for (s, expected) in [
            ("checking", Waiting),
            ("found", Waiting),
            ("download", Available),
            ("watch", Ready),
            ("downloading", Downloading),
            ("incompatible", Expired),
            ("wrong", Unknown),
            ("other", Unknown),
            ("error", Failed),
        ] {
            let api = Mock(s, Default::default());
            assert_eq!(
                request(Action::Check)
                    .evaluate("HN1", &api)
                    .unwrap_or_else(|s| s),
                expected
            );
            assert!(api.1.borrow().is_empty());
        }
        for (action, s, route) in [
            (Action::Download, "download", "download"),
            (Action::Watch, "watch", "watch"),
        ] {
            let api = Mock(s, Default::default());
            assert_eq!(request(action).evaluate("HN2", &api), Ok(Region));
            assert_eq!(request(action).evaluate("HN1", &api), Ok(Submitted(action)));
            assert_eq!(
                *api.1.borrow(),
                vec![(
                    format!("/lol-replays/v1/rofls/42/{route}"),
                    json!({"componentType":"replay-button_match-history"})
                )]
            );
        }
    }
    #[test]
    fn stale_state_and_bootstrap() {
        let api = Mock("download", Default::default());
        let mut req = request(Action::Watch);
        assert_eq!(req.evaluate("HN1", &api), Ok(Available));
        req.version = "16.1".into();
        assert_eq!(req.evaluate("HN1", &api), Ok(Expired));
        assert!(api.1.borrow().is_empty());
        let api = Mock("missing", Default::default());
        assert_eq!(request(Action::Check).evaluate("HN1", &api), Ok(Waiting));
        assert_eq!(api.1.borrow()[0].0, "/lol-replays/v2/metadata/42/create");
    }
}
