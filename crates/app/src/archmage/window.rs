use super::{H, S};
use std::cmp::Ordering;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Immediate,
    Natural,
    AfterEnd,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Input {
    pub target: usize,
    pub duration: u128,
    pub base: [Option<u128>; 4],
    pub enabled: u8,
    pub haste: u128,
    pub basic: u128,
    pub ult: u128,
    pub mode: Mode,
}
#[derive(Debug, Clone, Copy)]
pub(crate) struct Plan {
    pub casts: [u128; 4],
    pub hit: Option<usize>,
    pub boundary: bool,
    // Remaining seconds = left.0 / left.1. None means CD has not started.
    pub left: Option<(u128, u128)>,
    pub ready: bool,
}
#[derive(Debug)]
pub(crate) struct ResultRow {
    pub current: Plan,
    pub at_need: Option<Plan>,
    pub need: Option<u128>,
    pub gap: Option<u128>,
    pub exact: Option<Exact>,
}
// H ticks plus a proper fraction. Denominators <= 13*S*S.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Exact(u128, u128, u128);
impl Ord for Exact {
    fn cmp(&self, b: &Self) -> Ordering {
        self.0
            .cmp(&b.0)
            .then_with(|| (self.1 * b.2).cmp(&(b.1 * self.2)))
    }
}
impl PartialOrd for Exact {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}
impl PartialEq for Exact {
    fn eq(&self, b: &Self) -> bool {
        self.cmp(b) == Ordering::Equal
    }
}
impl Eq for Exact {}
impl Exact {
    fn edge(n: u128, d: u128, offset: u128) -> Self {
        let q = n / d;
        if q < offset {
            Self(0, 0, 1)
        } else {
            Self(q - offset, n % d, d)
        }
    }
    fn ceil(self) -> u128 {
        self.0 + u128::from(self.1 != 0)
    }
}
const LIMIT: u128 = 334 * S * S * H;
struct Model {
    single: u8,
    x: Input,
    r: u128,
    d: u128,
    order: [usize; 4],
    repeat: bool,
}
impl Model {
    fn offset(&self, i: usize) -> u128 {
        100 * H + if i == 3 { self.x.ult } else { self.x.basic }
    }
    fn source(&self, i: usize) -> u128 {
        if i == self.x.target || self.x.enabled & (1 << i) == 0 || self.x.mode != Mode::Immediate {
            0
        } else {
            self.x.base[i].unwrap_or(0)
        }
    }
    // Times in tenths of a microsecond. Split the product before multiplying
    // by H so even 13e12 time units and observed haste fit.
    fn cycles(&self, i: usize, t: u128, h: u128) -> u128 {
        let a = h + self.offset(i);
        (t * (a / H) + t * (a % H) / H) / (1000 * self.source(i))
    }
    fn cap(&self, i: usize, j: usize, h: u128) -> u128 {
        let k = self.cycles(i, self.d, h);
        let count = if !self.repeat {
            k + 1
        } else if i == j {
            (k + 1).min(self.cycles(i, self.d + 3 * self.r, h))
        } else {
            k
        };
        if self.single & (1 << i) != 0 {
            count.min(1)
        } else {
            count
        }
    }
    fn choices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..=4).filter(|&j| j == 4 || self.repeat && self.source(j) > 0)
    }
    // Greedy prefixes minimize casts. A last cast at D precedes the target
    // recast. Only j may then cast again at zero of the next period.
    fn plan(&self, h: u128, j: usize) -> Plan {
        self.prefix(h, j, false)
    }
    fn prefix(&self, h: u128, j: usize, strict: bool) -> Plan {
        let a = h + self.offset(self.x.target);
        let n = 1000 * self.r * H;
        let mut rest = n.saturating_sub(self.d.saturating_mul(a));
        let mut casts = [0; 4];
        let mut hit = None;
        let mut boundary = false;
        for i in self.order {
            let b = self.source(i);
            if b == 0 || rest == 0 {
                continue;
            }
            let unit = (3 * b).saturating_mul(a);
            let mut k = self.cap(i, j, h).min(rest.div_ceil(unit));
            let at_end =
                k > 0 && (k - 1) * 1000 * b * H == self.d.saturating_mul(h + self.offset(i));
            if strict && at_end {
                k -= 1;
            }
            if k == 0 {
                continue;
            }
            casts[i] = k;
            rest = rest.saturating_sub(unit.saturating_mul(k));
            if self.repeat && k > self.cycles(i, self.d, h) {
                hit = Some(i)
            }
            boundary |= at_end && !strict;
        }
        Plan {
            casts,
            hit,
            boundary,
            left: Some((rest, 10 * S * a)),
            ready: rest == 0,
        }
    }
    fn best(&self, h: u128) -> Plan {
        self.choices()
            .flat_map(|j| {
                let p = self.plan(h, j);
                // A smaller refund may suffice without a cast at the endpoint.
                [Some(p), p.boundary.then(|| self.prefix(h, j, true))]
                    .into_iter()
                    .flatten()
            })
            .min_by_key(|p| {
                (
                    p.left.unwrap().0,
                    p.casts.iter().sum::<u128>(),
                    p.hit.is_some(),
                    p.boundary,
                )
            })
            .unwrap()
    }
    // At the first passing H tick, walk backward through all supply edges
    // inside that tick. Adjacent counts for one slot are >=1000*H/(13*S*S)
    // ticks apart. For each capacity vector take max(supply edges,target edge).
    fn refine(&self, h: u128, j: usize) -> Exact {
        let mut counts = [0; 4];
        for i in self.order {
            if self.source(i) > 0 {
                counts[i] = self
                    .cap(i, j, h)
                    .min((10 * self.r).div_ceil(3 * self.source(i)))
            }
        }
        let mut best = Exact(h, 0, 1);
        loop {
            let mut last = Exact(0, 0, 1);
            let mut slot = 0;
            let mut time = self.d;
            for i in self.order {
                let k = counts[i];
                if k == 0 {
                    continue;
                }
                let b = self.source(i);
                time += 3 * b * k;
                let cost = 1000 * b * H;
                let mut edge = Exact::edge((k - 1) * cost, self.d, self.offset(i));
                if self.repeat {
                    edge = edge.max(Exact::edge(
                        k * cost,
                        self.d + if i == j { 3 * self.r } else { 0 },
                        self.offset(i),
                    ));
                }
                if edge > last {
                    last = edge;
                    slot = i
                }
            }
            let target = Exact::edge(1000 * self.r * H, time, self.offset(self.x.target));
            best = best.min(last.max(target));
            if last <= target || last.ceil() < h || last.ceil() == 0 {
                return best;
            }
            counts[slot] -= 1;
        }
    }
}
pub(crate) fn solve(x: Input, repeat: bool) -> Option<ResultRow> {
    solve_limited(x, repeat, 0)
}
pub(super) fn solve_limited(x: Input, repeat: bool, single: u8) -> Option<ResultRow> {
    let r = (*x.base.get(x.target)?)?;
    if r == 0
        || x.duration == 0
        || x.duration > S * S
        || x.base.iter().flatten().any(|&v| v > S * S)
        || [x.haste, x.basic, x.ult].into_iter().any(|v| v > LIMIT)
    {
        return None;
    }
    if x.mode == Mode::AfterEnd {
        return Some(ResultRow {
            current: Plan {
                casts: [0; 4],
                hit: None,
                boundary: false,
                left: None,
                ready: false,
            },
            at_need: None,
            need: None,
            gap: None,
            exact: None,
        });
    }
    let mut order = [0, 1, 2, 3];
    order.sort_by_key(|&i| std::cmp::Reverse(x.base[i]));
    let m = Model {
        single,
        x,
        r,
        d: 10 * x.duration,
        order,
        repeat,
    };
    let mut lo = 0;
    let mut hi = (1000 * r * H).div_ceil(m.d);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if m.choices().any(|j| m.plan(mid, j).ready) {
            hi = mid
        } else {
            lo = mid + 1
        }
    }
    let exact = m
        .choices()
        .filter(|&j| m.plan(lo, j).ready)
        .map(|j| m.refine(lo, j))
        .min()
        .unwrap();
    let need = lo.div_ceil(H);
    Some(ResultRow {
        current: m.best(x.haste),
        at_need: Some(m.best(need * H)),
        need: Some(need),
        gap: Some(lo.saturating_sub(x.haste).div_ceil(H)),
        exact: Some(exact),
    })
}
