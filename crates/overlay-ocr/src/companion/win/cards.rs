use super::super::draft_cards::{align_rims, card_band, card_tiles, match_cards};
use super::*;

#[derive(PartialEq)]
struct Key {
    context: u64,
    ids: Vec<i64>,
    size: (i32, i32),
}

#[derive(Default)]
pub(super) struct Cache {
    key: Option<Key>,
    last: Option<Instant>,
    busy: bool,
    placements: Vec<(usize, Rect)>,
}

impl Cache {
    pub(super) fn clear(&mut self) {
        self.key = None;
        self.last = None;
        self.placements.clear();
    }
}

struct Job {
    root: isize,
    draft_window: isize,
    area: Rect,
    cards: Vec<DraftCard>,
    started: Instant,
}
impl Job {
    fn read(&self) -> Option<Vec<(usize, Rect)>> {
        let Rect { x, y, w, h } = self.area;
        let band = card_band(w, h);
        let screen = Rect {
            x: x + band.x,
            y: y + band.y,
            ..band
        };
        let pixels = crate::screen::capture_band_pixels(screen, || {
            let root = self.root as HWND;
            let front = unsafe { GetForegroundWindow() };
            (front == root || (self.draft_window != 0 && front == self.draft_window as HWND))
                && draft_target(None, self.draft_window)
                    .is_some_and(|t| t.win == root && (t.x, t.y, t.w, t.h) == (x, y, w, h))
                && scan_above(root, (x, y), |_| false, |r| !r.intersects(band))
        })
        .ok()?;
        let lines = crate::screen::recognize_draft_rgba(band.w as _, band.h as _, &pixels).ok()?;
        let mut placements = match_cards(&self.cards, &lines, band, w, h)?;
        align_rims(&mut placements, band, &pixels, h);
        Some(placements)
    }
}

#[derive(Default)]
pub(super) struct Reader(Option<mpsc::Sender<Job>>);
impl Reader {
    pub(super) fn tiles(
        &mut self,
        mail: &Arc<Mutex<Mail>>,
        f: &Frame,
        t: Target,
        revision: u64,
    ) -> Vec<Tile> {
        // Store indices in canonical ID order even when the bridge reorders a snapshot.
        let mut cards = f.draft_cards.clone();
        cards.sort_by_key(|c| c.id);
        let key = Key {
            context: f.context,
            ids: cards.iter().map(|c| c.id).collect(),
            size: (t.w, t.h),
        };
        let mut m = mail.lock().unwrap();
        if m.revision != revision {
            return vec![];
        }
        let draft_window = m.draft_window;
        let cache = &mut m.cards;
        if cache.key.as_ref() != Some(&key) {
            cache.clear();
            cache.key = Some(key);
        }
        if !cache.placements.is_empty() {
            return card_tiles(&cards, &cache.placements, t.h);
        }
        let front = unsafe { GetForegroundWindow() };
        if cache.busy
            || cache.last.is_some_and(|s| s.elapsed().as_millis() < 250)
            || !(front == t.win || (draft_window != 0 && front == draft_window as HWND))
        {
            return vec![];
        }
        if self.0.is_none() {
            let (tx, rx) = mpsc::channel::<Job>();
            let shared = mail.clone();
            if thread::Builder::new()
                .name("Draft OCR".into())
                .spawn(move || {
                    for job in rx {
                        let placements = job.read();
                        let mut m = shared.lock().unwrap();
                        m.cards.busy = false;
                        if m.stop {
                            break;
                        }
                        if m.cards.last == Some(job.started)
                            && let Some(p) = placements
                        {
                            m.cards.placements = p;
                            unsafe {
                                PostThreadMessageW(m.message_thread, WM_NULL, 0, 0);
                            }
                        }
                    }
                })
                .is_ok()
            {
                self.0 = Some(tx)
            }
        }
        let started = Instant::now();
        cache.last = Some(started);
        let job = Job {
            root: t.win as isize,
            draft_window,
            area: Rect {
                x: t.x,
                y: t.y,
                w: t.w,
                h: t.h,
            },
            cards,
            started,
        };
        cache.busy = self.0.as_ref().is_some_and(|tx| tx.send(job).is_ok());
        vec![]
    }
}
