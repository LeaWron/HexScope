use std::{
    fs::OpenOptions,
    io::Write,
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

static ENABLED: AtomicBool = AtomicBool::new(false);
static TX: OnceLock<mpsc::Sender<(chrono::DateTime<chrono::Utc>, Event)>> = OnceLock::new();

enum Event {
    Bridge(league_bridge::DiagEvent),
    Ocr(overlay_ocr::DiagEvent),
    Hud(bool, usize, usize, usize),
}

impl Event {
    fn fields(self) -> (&'static str, &'static str, Vec<i64>) {
        use league_bridge::DiagEvent::*;
        use overlay_ocr::DiagEvent as O;
        match self {
            Self::Bridge(event) => {
                let (name, values) = match event {
                    Phase(stage) => ("phase", vec![stage as i64]),
                    Queue(id) => ("queue", vec![id]),
                    Request { kind, ms, failure } => (
                        "request",
                        vec![kind as i64, ms as i64, failure.map_or(-1, |v| v as i64)],
                    ),
                    Reset {
                        reason,
                        changed_connection,
                    } => ("reset", vec![reason as i64, changed_connection as i64]),
                    Draft { team, bench, cards } => {
                        ("draft", vec![team as i64, bench as i64, cards as i64])
                    }
                };
                ("bridge", name, values)
            }
            Self::Ocr(O::Window {
                kind,
                index,
                total,
                visible,
                topmost,
                width,
                height,
                error,
            }) => (
                "ocr",
                "window",
                vec![
                    kind as i64,
                    index as i64,
                    total as i64,
                    visible as i64,
                    topmost as i64,
                    width as i64,
                    height as i64,
                    error as i64,
                ],
            ),
            Self::Ocr(O::Capture {
                width,
                height,
                mean_rgb,
                masks,
                bright,
            }) => {
                let mut values = vec![width as i64, height as i64, masks as i64, bright as i64];
                if let Some(rgb) = mean_rgb {
                    values.extend(rgb.map(i64::from));
                }
                ("ocr", "capture", values)
            }
            Self::Ocr(O::Draft { blocked_tiles }) => ("ocr", "draft", vec![blocked_tiles as i64]),
            Self::Ocr(O::Occlusion { skipped, blocked }) => {
                ("ocr", "occlusion", vec![skipped as i64, blocked as i64])
            }
            Self::Hud(gear, page, ranked, first) => (
                "app",
                "hud",
                vec![gear as i64, page as i64, ranked as i64, first as i64],
            ),
        }
    }
    fn line(self, utc: chrono::DateTime<chrono::Utc>) -> serde_json::Value {
        let (source, event, values) = self.fields();
        serde_json::json!({"utc":utc.to_rfc3339(), "source":source, "event":event, "values":values})
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
pub fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

fn emit(event: Event) {
    if enabled()
        && let Some(tx) = TX.get()
    {
        let _ = tx.send((chrono::Utc::now(), event));
    }
}
pub fn hud(gear: bool, page: usize, ranked: usize, first: usize) {
    emit(Event::Hud(gear, page, ranked, first));
}

pub fn install(dir: &Path) {
    let path = dir.join("diagnostics.jsonl");
    let (tx, rx) = mpsc::channel();
    if TX.set(tx).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("diagnostics".into())
        .spawn(move || {
            let mut file = None;
            for (utc, event) in rx {
                if file.is_none() {
                    file = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&path)
                        .ok();
                }
                if let Some(out) = &mut file
                    && writeln!(out, "{}", event.line(utc)).is_err()
                {
                    file = None;
                }
            }
        });
    league_bridge::set_diag_hook(Some(Arc::new(|e| emit(Event::Bridge(e)))));
    overlay_ocr::set_diag_hook(|e| emit(Event::Ocr(e)));
}

pub fn open(db: &str) {
    let Some(dir) = Path::new(db).parent() else {
        return;
    };
    let command = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(command).arg(dir).spawn();
}

#[test]
fn only_whitelisted_fields() {
    assert!(!enabled());
    for event in [
        Event::Bridge(league_bridge::DiagEvent::Queue(2400)),
        Event::Ocr(overlay_ocr::DiagEvent::Draft { blocked_tiles: 2 }),
        Event::Ocr(overlay_ocr::DiagEvent::Window {
            kind: 1,
            index: 0,
            total: 2,
            visible: true,
            topmost: true,
            width: 240,
            height: 42,
            error: 0,
        }),
        Event::Hud(false, 0, 3, 2),
    ] {
        let line = event.line(chrono::Utc::now());
        assert_eq!(line.as_object().unwrap().len(), 4);
        assert!(matches!(
            line["source"].as_str(),
            Some("bridge" | "ocr" | "app")
        ));
        assert!(matches!(
            line["event"].as_str(),
            Some("queue" | "draft" | "window" | "hud")
        ));
        assert!(
            line["values"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v.is_i64())
        );
        assert!(
            line["utc"]
                .as_str()
                .unwrap()
                .parse::<chrono::DateTime<chrono::Utc>>()
                .is_ok()
        );
    }
}
