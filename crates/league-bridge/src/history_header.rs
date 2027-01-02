use super::*;

fn report_read(source: ReadSource, error: Error) {
    diag::report(source, match error {
        Timeout => ReadFailure::Timeout,
        Malformed => ReadFailure::Decode,
        Unauthorized => ReadFailure::Http(401),
        Forbidden => ReadFailure::Http(403),
        RateLimited => ReadFailure::Http(429),
        NotFound => ReadFailure::Missing,
        _ => ReadFailure::Unavailable,
    });
}

#[derive(Default, Clone)]
pub struct Header {
    pub icon: Option<i64>,
    pub solo: SoloRank,
    pub flex: SoloRank,
}

pub struct HeaderRequest {
    id: String,
    job: Job<(Header, [Option<RankFields>; 2], Option<i64>)>,
    level: Option<i64>,
    ranks: [Option<RankFields>; 2],
    result: Option<Header>,
    icon: mpsc::Receiver<i64>,
    error: Option<Error>,
    rank_error: mpsc::Receiver<Error>,
}

impl HeaderRequest {
    pub(super) fn pending(&self) -> bool { self.job.rx.is_some() }
    /// Solo and flex fields, in that order. Missing LP is distinct from zero.
    pub fn ranks(&mut self) -> &[Option<RankFields>; 2] { self.current(); &self.ranks }
    pub fn error(&self) -> Option<Error> { self.error }
    pub fn current(&mut self) -> Option<&Header> {
        if let Some(result) = self.job.poll() {
            self.error = result.as_ref().err().copied().or_else(|| self.rank_error.try_recv().ok());
            self.result = result.ok().map(|(header, ranks, level)| { self.level = level; self.ranks = ranks; header });
        } else if self.job.rx.is_some() && let Ok(icon) = self.icon.try_recv() {
            self.result = Some(Header { icon: Some(icon), ..Default::default() });
        }
        let ctx = &self.job.session;
        if ctx.header_allowed(&self.id).is_err() {
            self.ranks = Default::default();
            self.result = None;
        } else if let Some(header) = &mut self.result
            && ctx.state.lock().unwrap().rank_denied.contains(&self.id)
        {
            self.ranks = Default::default();
            header.solo = SoloRank::NotLoaded;
            header.flex = SoloRank::NotLoaded;
        }
        self.result.as_ref()
    }
}

impl Session {
    fn header_allowed(&self, id: &str) -> Outcome<()> {
        self.resource_allowed(id, false)?;
        let st = self.state.lock().unwrap();
        if st.history_paused || st.privacy.identity_stopped(id) {
            return Err(Hidden);
        }
        Ok(())
    }

    fn header(&self, uid: &str, platform: &str) -> Outcome<HeaderRequest> {
        self.header_allowed(uid)?;
        let id = uid.to_owned();
        let target = platform.to_owned();
        let (errors, rank_error) = mpsc::channel();
        let (tx, icon) = mpsc::channel();
        let job = self.clone().background(move |ctx| {
            ctx.header_allowed(&id)?;
            let me = ctx.me()?;
            ctx.header_allowed(&id)?;
            let remote = !same_platform(&target, &ctx.client.c.platform_id);
            let prefer = ctx.state.lock().unwrap().prefer_sgp;
            let cached = std::cell::OnceCell::new();
            let sgp = || cached.get_or_init(|| ctx.cached_sgp()).as_ref().map_err(|e| *e);
            let (profile, from_sgp) = if !remote && id == ctx.owner {
                (me, false)
            } else {
                let regional = || {
                    let client = sgp()?;
                    ctx.header_allowed(&id)?;
                    ctx.regional_profiles(client, &target, std::slice::from_ref(&id))?
                        .into_iter().find(|r| r["puuid"] == id).map(|row| (row, true)).ok_or(NotFound)
                };
                let local = || {
                    ctx.header_allowed(&id)?;
                    ctx.read(&format!("/lol-summoner/v2/summoners/puuid/{id}"), None)
                        .inspect_err(|e| report_read(ReadSource::LocalProfile, *e))
                        .map(|row| (row, false))
                };
                if !remote && ctx.state.lock().unwrap().search.profile_retry.is_some_and(|t| t > Instant::now()) {
                    return Err(RateLimited);
                }
                let (row, from_sgp) = if remote { regional()? }
                    else if sgp_base_url(&target).is_some() && ctx.queue.upgrade().is_some() {
                        preferred(prefer, regional, local)?
                    } else { local()? };
                if !profile_source::local_region(&row, &target)
                    || !matches!(
                        if from_sgp { profile_source::sgp_summoner_disclosure(&row, &id) }
                        else { profile_source::header_disclosure(&row, &id) },
                        Ok(()) | Err(profile_source::Error::MissingPrivacy)
                    )
                {
                    return Err(Hidden);
                }
                (row, from_sgp)
            };
            let visible = if from_sgp { profile_source::sgp_summoner_disclosed(&profile) }
                else { disclosed(&profile) };
            if !visible { return Err(Hidden); }
            let mut fields = [None,None];
            let mut header = Header {
                icon: pick::number(&profile["profileIconId"]).filter(|&n| n > 0),
                ..Default::default()
            };
            ctx.header_allowed(&id)?;
            if !remote && !ctx.state.lock().unwrap().rank_denied.contains(&id) {
                if let Some(icon) = header.icon && tx.send(icon).is_ok() {
                    let wake = ctx.state.lock().unwrap().search.wake.clone();
                    if let Some(wake) = wake {
                        wake();
                    }
                }
                let local = || {
                    ctx.header_allowed(&id)?;
                    ctx.read(&format!("/lol-ranked/v1/ranked-stats/{id}"), None)
                };
                let regional = || {
                    let client = sgp()?;
                    ctx.header_allowed(&id)?;
                    ranks::regional_rank(client, &id).map_err(|err| {
                        if let Some(history::RetryAt(end)) = err.downcast_ref() {
                            let mut st = ctx.state.lock().unwrap();
                            if ctx.check_scope(&st).is_err() { return Stale; }
                            st.search.rank_retry = st.search.rank_retry.max(Some(*end));
                            return RateLimited;
                        }
                        match history::denial(err.as_ref()) {
                            Some(401) => Unauthorized,
                            Some(403) => Forbidden,
                            _ => Unavailable,
                        }
                    })
                };
                let cooling = ctx.state.lock().unwrap().search.rank_retry.is_some_and(|t| t > Instant::now());
                let rank = if cooling { Err(RateLimited) }
                    else if ranks::league_host(&target).is_some() && ctx.queue.upgrade().is_some() {
                        preferred(prefer, regional, local)
                    } else { local() };
                if let Err(e) = rank { report_read(ReadSource::Rank, e); }
                match rank {
                    Ok(rank)
                        if rank.get("puuid").is_none_or(|x| x == &id)
                            && roster::consistent_ids(&rank, &id)
                            && disclosed(&rank)
                            && profile_source::local_region(&rank, &ctx.client.c.platform_id) =>
                    {
                        fields = ["RANKED_SOLO_5x5", "RANKED_FLEX_SR"].map(|key| ranks::fields(&rank, key));
                        header.solo = fields[0].as_ref().map_or(SoloRank::Unknown, RankFields::legacy);
                        header.flex = fields[1].as_ref().map_or(SoloRank::Unknown, RankFields::legacy);
                    }
                    Err(e @ (Unauthorized | Forbidden)) => {
                        let _ = errors.send(e);
                        let mut st = ctx.state.lock().unwrap();
                        ctx.check_scope(&st)?;
                        st.rank_denied.insert(id.clone());
                    }
                    Err(Stale) => return Err(Stale),
                    Err(e) => { let _ = errors.send(e); }
                    Ok(_) => { let _ = errors.send(Hidden); }
                }
            }
            ctx.header_allowed(&id)?;
            Ok((header, fields, pick::number(&profile["summonerLevel"]).or_else(|| pick::number(&profile["level"])).filter(|&n| n > 0)))
        })?;
        Ok(HeaderRequest {
            id: uid.into(),
            level: None,
            job,
            result: None,
            ranks: Default::default(),
            icon,
            error: None,
            rank_error,
        })
    }
}

impl History {
    pub fn profile(&mut self) -> &Player {
        self.header();
        &self.player
    }
    pub fn header_level(&mut self) -> Option<i64> {
        self.header()?;
        self.header.as_ref()?.level
    }
    pub fn rank_fields(&mut self) -> Option<&[Option<RankFields>; 2]> {
        self.header()?;
        Some(self.header.as_mut()?.ranks())
    }
    pub fn header_error(&self) -> Option<Error> {
        self.header.as_ref().and_then(HeaderRequest::error).or(self.header_failure)
    }
    pub fn header(&mut self) -> Option<&Header> {
        if self.header.is_none() {
            if let Some(e) = self.terminal
                && e != Forbidden
            {
                return None;
            }
            match self.job.session.header(&self.id, &self.player.platform) {
                Ok(request) => {
                    self.header_failure = None;
                    self.header = Some(request);
                }
                Err(e) => {
                    self.header_failure = Some(e);
                    diag::report(ReadSource::HeaderStart, ReadFailure::Unavailable);
                    return None;
                }
            }
        }
        let request = self.header.as_mut()?;
        request.current();
        if let Some(value) = &request.result {
            self.player.profile_icon_id = value.icon.or(self.player.profile_icon_id);
            self.player.level = request.level.and_then(|n| n.try_into().ok()).or(self.player.level);
        } else if request.error == Some(Hidden) {
            self.player.private = Some(true);
            self.player.profile_icon_id = None;
            self.player.level = None;
        }
        request.result.as_ref()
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
        if !reachable(&client.c.platform_id, &game.platform_id)
            || game.game_id <= 0
            || !game
                .participants
                .iter()
                .any(|p| p.puuid == id && public_identity(id, &p.riot_name))
            || st.privacy.identity_stopped(id)
        {
            return Err(Hidden);
        }
        let ctx = Session {
            missing_lcu_route: Default::default(),
            cancelled: Default::default(),
            queue: self.commands.pages.as_ref().map(Arc::downgrade).unwrap_or_default(),
            state: self.state.clone(),
            client,
            owner: account.into(),
            connection: st.connection,
            serial: st.search.serial,
            live: None,
            transient: false,
            attempt: Instant::now(),
        };
        drop(st);
        ctx.header(id, &game.platform_id)
    }
}
