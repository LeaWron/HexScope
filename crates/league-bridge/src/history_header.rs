use super::*;

#[derive(Default, Clone)]
pub struct Header {
    pub icon: Option<i64>,
    pub solo: SoloRank,
    pub flex: SoloRank,
}

pub struct HeaderRequest {
    id: String,
    job: Job<Header>,
    result: Option<Header>,
}

impl HeaderRequest {
    pub fn current(&mut self) -> Option<&Header> {
        if let Some(Ok(header)) = self.job.poll() {
            self.result = Some(header);
        }
        let ctx = &self.job.session;
        if ctx.header_allowed(&self.id).is_err() {
            self.result = None;
        }
        self.result.as_ref()
    }
}

impl Session {
    fn header_allowed(&self, id: &str) -> Outcome<()> {
        self.allowed(id)?;
        let st = self.state.lock().unwrap();
        if st.history_paused
            || st.rank_denied.contains(id)
            || (id != self.owner && st.privacy.public(id) == Some(false))
        {
            return Err(Hidden);
        }
        Ok(())
    }

    fn header(&self, uid: &str) -> Outcome<HeaderRequest> {
        self.header_allowed(uid)?;
        let id = uid.to_owned();
        let job = self.clone().background(move |ctx| {
            ctx.header_allowed(&id)?;
            let me = ctx.me()?;
            ctx.header_allowed(&id)?;
            let profile = if id == ctx.owner {
                me
            } else {
                let row = ctx.read(&format!("/lol-summoner/v2/summoners/puuid/{id}"), None)?;
                if !profile_source::local_region(&row, &ctx.client.c.platform_id)
                    || profile_source::disclosure(&row, &id).is_err()
                {
                    return Err(Hidden);
                }
                row
            };
            let mut header = Header {
                icon: profile["profileIconId"].as_i64().filter(|&n| n >= 0),
                ..Default::default()
            };
            ctx.header_allowed(&id)?;
            match ctx.read(&format!("/lol-ranked/v1/ranked-stats/{id}"), None) {
                Ok(rank)
                    if rank.get("puuid").is_none_or(|x| x == &id)
                        && roster::consistent_ids(&rank, &id)
                        && roster::name_visible(&rank)
                        && profile_source::local_region(&rank, &ctx.client.c.platform_id) =>
                {
                    header.solo = ranks::queue_rank(&rank, "RANKED_SOLO_5x5");
                    header.flex = ranks::queue_rank(&rank, "RANKED_FLEX_SR");
                }
                Err(e @ (Unauthorized | Forbidden)) => {
                    let mut st = ctx.state.lock().unwrap();
                    ctx.check_scope(&st)?;
                    st.rank_denied.insert(id);
                    return Err(e);
                }
                Err(e @ (RateLimited | Stale)) => return Err(e),
                _ => {}
            }
            ctx.verify_owner()?;
            ctx.header_allowed(&id)?;
            Ok(header)
        })?;
        Ok(HeaderRequest {
            id: uid.into(),
            job,
            result: None,
        })
    }
}

impl History {
    pub fn header(&mut self) -> Option<&Header> {
        if self.header.is_none() {
            self.access().ok()?;
            self.header = Some(self.job.session.header(&self.id).ok()?);
        }
        self.header.as_mut()?.current()
    }
}

impl BridgeWorker {
    pub fn archived_header(
        &self,
        account: &str,
        game: &MatchRecord,
        id: &str,
    ) -> Outcome<HeaderRequest> {
        let st = self.state.lock().unwrap();
        let client = st.privacy.current().ok_or(Stale)?.clone();
        if !core_model::same_platform(&game.platform_id, &client.c.platform_id)
            || game.game_id <= 0
            || !game
                .participants
                .iter()
                .any(|p| p.puuid == id && public_identity(id, &p.riot_name))
            || (id != account && st.privacy.public(id) != Some(true))
        {
            return Err(Hidden);
        }
        let ctx = Session {
            summary: Default::default(),
            cancelled: Default::default(),
            queue: Default::default(),
            state: self.state.clone(),
            client,
            owner: account.into(),
            connection: st.connection,
            serial: st.search.serial,
            live: None,
            transient: true,
            attempt: Instant::now(),
        };
        drop(st);
        ctx.header(id)
    }
}
