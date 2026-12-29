use crate::{Details, ParticipantRecord};
pub const MATCH_RESULT: &str = "matchResult";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum ParticipantResult {
    Unknown = 0,
    Win = 1,
    Loss = 2,
    Remake = 3,
    Abort = 4,
}
impl ParticipantResult {
    pub fn counted_win(self) -> Option<bool> {
        match self {
            Self::Win => Some(true),
            Self::Loss => Some(false),
            _ => None,
        }
    }
    pub fn code(self) -> i64 {
        self as i64
    }
    pub fn from_code(code: i64) -> Self {
        match code {
            1 => Self::Win,
            2 => Self::Loss,
            3 => Self::Remake,
            4 => Self::Abort,
            _ => Self::Unknown,
        }
    }
    pub fn write_to(self, details: &mut Details, puuid: &str) {
        details
            .entry(puuid.into())
            .or_default()
            .insert(MATCH_RESULT.into(), self.code() as f64);
    }
}
pub fn compute_result(
    end_of_game_result: Option<&str>,
    game_ended_in_early_surrender: Option<bool>,
    team_early_surrendered: Option<bool>,
    win: Option<bool>,
) -> ParticipantResult {
    use ParticipantResult::*;
    if end_of_game_result.is_some_and(is_abort) {
        Abort
    } else if game_ended_in_early_surrender == Some(true)
        || end_of_game_result.is_some_and(is_remake)
    {
        Remake
    } else if team_early_surrendered == Some(true) {
        Loss
    } else {
        match win {
            Some(true) => Win,
            Some(false) => Loss,
            None => Unknown,
        }
    }
}
pub fn participant_result(p: &ParticipantRecord, details: Option<&Details>) -> ParticipantResult {
    let row = details.and_then(|d| d.get(&p.puuid));
    let value = |key: &str| row.and_then(|r| r.get(key)).copied();
    if let Some(code) = value(MATCH_RESULT) {
        return ParticipantResult::from_code(code as i64);
    }
    compute_result(
        None,
        value("gameEndedInEarlySurrender").map(|n| n != 0.),
        value("teamEarlySurrendered").map(|n| n != 0.),
        Some(p.win),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use ParticipantResult::*;
    #[test]
    fn priority() {
        let yes = Some(true);
        for end in ["Abort", "Abort_Tutorial", "ABORT_ANTICHEAT", "aBoRt"] {
            assert_eq!(compute_result(Some(end), yes, yes, yes), Abort)
        }
        assert_eq!(compute_result(Some("REMAKE"), None, None, yes), Remake);
        assert_eq!(compute_result(Some("ABORT_ANTICHEAT"), None, None, yes), Abort);
        assert_eq!(compute_result(None, None, yes, yes), Loss);
        assert_eq!(compute_result(None, None, None, None), Unknown);
        for (result, win) in [
            (Win, yes),
            (Loss, Some(false)),
            (Abort, None),
            (Remake, None),
            (Unknown, None),
        ] {
            assert_eq!(ParticipantResult::from_code(result.code()), result);
            assert_eq!(result.counted_win(), win);
        }
    }
    #[test]
    fn duration_and_surrender() {
        for (seconds, early, win, result) in [
            (40, false, true, Win),
            (3600, true, false, Remake),
            (900, false, false, Loss),
        ] {
            let raw = serde_json::json!({"gameDuration":seconds,"participants":[{"puuid":"a","gameEndedInSurrender":!win,"gameEndedInEarlySurrender":early,"win":win}]});
            let d = crate::details(raw.to_string().as_bytes()).unwrap();
            assert_eq!(d["a"][MATCH_RESULT], result.code() as f64);
        }
    }
    #[test]
    fn legacy() {
        let p = ParticipantRecord {
            win: true,
            ..Default::default()
        };
        let mut d = Details::new();
        assert_eq!(participant_result(&p, None), Win);
        for (key, result) in [
            ("teamEarlySurrendered", Loss),
            ("gameEndedInEarlySurrender", Remake),
        ] {
            d.entry(p.puuid.clone()).or_default().insert(key.into(), 1.);
            assert_eq!(participant_result(&p, Some(&d)), result);
        }
        Unknown.write_to(&mut d, &p.puuid);
        assert_eq!(participant_result(&p, Some(&d)), Unknown);
    }
}

pub fn is_remake(s: &str) -> bool {
    let mut words = s.split('_');
    !words.clone().any(|w| w.eq_ignore_ascii_case("NOT"))
        && words.any(|w| w.eq_ignore_ascii_case("REMAKE"))
}

pub fn is_abort(s: &str) -> bool {
    s.split_once('_').map_or(s, |(prefix, _)| prefix).eq_ignore_ascii_case("abort")
}

#[test]
fn remake_tokens() {
    assert!(!is_remake("NOT_REMAKE"));
    assert!(!is_remake("PREMAKE"));
    assert!(is_remake("Game_Remake"));
}
