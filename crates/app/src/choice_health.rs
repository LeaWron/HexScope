use league_bridge::inventory::Health;

// The live client reports the local HP bar, not cumulative damage or healing.
// Only integrate consecutive observations on the same life and health scale.
#[derive(Default, Clone, Debug)]
pub(super) struct Totals {
    last: Option<Health>,
    lost: f64,
    gained: f64,
}
impl Totals {
    pub(super) fn observe(&mut self, next: Option<Health>) {
        let Some(now) = next else {
            self.last = None;
            return;
        };
        let Some(before) = self.last.replace(now) else {
            return;
        };
        if now.time < before.time {
            *self = Self::default();
            return;
        }
        if now.time == before.time {
            self.last = Some(before);
            return;
        }
        if now.time - before.time >= 4.
            || before.dead
            || before.current == 0.
            || before.maximum != now.maximum
            || (now.dead && now.current != 0.)
            || (!now.dead && (now.deaths != before.deaths || now.current == 0.))
        {
            return;
        }
        let delta = now.current - before.current;
        self.lost += (-delta).max(0.);
        self.gained += delta.max(0.);
    }
    pub(super) fn label(&self) -> Option<String> {
        self.last?;
        let mut parts = vec![];
        if self.lost.round() > 0. {
            parts.push(format!("承伤 {:.0}", self.lost));
        }
        if self.gained.round() > 0. {
            parts.push(format!("回血 {:.0}", self.gained));
        }
        (!parts.is_empty()).then(|| format!("估算 · {}", parts.join("  ")))
    }
}

#[test]
fn life_cycles_and_missing_samples() {
    let mut meter = Totals::default();
    let sample = |time: f64, current: f64, maximum: f64, dead, deaths| {
        Some(Health {
            time,
            current,
            maximum,
            dead,
            deaths: Some(deaths),
        })
    };
    meter.observe(sample(1., 980., 1000., false, 0));
    assert!(meter.label().is_none());
    meter.observe(sample(2., 840.4, 1000., false, 0));
    meter.observe(sample(2., 700., 1000., false, 0));
    meter.observe(sample(3., 904., 1000., false, 0));
    assert_eq!(meter.label().as_deref(), Some("估算 · 承伤 140  回血 64"));
    meter.observe(sample(4., 1104., 1200., false, 0));
    meter.observe(sample(5., 0., 1200., true, 1));
    meter.observe(sample(6., 1200., 1200., false, 1));
    meter.observe(sample(7., 1200., 1200., false, 2));
    meter.observe(None);
    assert!(meter.label().is_none());
    meter.observe(sample(9., 400., 1200., false, 2));
    assert_eq!(meter.label().as_deref(), Some("估算 · 承伤 1244  回血 64"));
    meter.observe(sample(0., 1200., 1200., false, 0));
    assert_eq!((meter.lost, meter.gained), (0., 0.));
    assert!(meter.label().is_none());
}
