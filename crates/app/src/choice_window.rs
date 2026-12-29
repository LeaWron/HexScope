use super::{Dashboard, Ui};
use overlay_ocr::companion::{GameStyle, Hud};

const KEY: &str = "game_window_style";
const ANCHORS: [(i32, i32); 4] = [(200, 0), (9800, 580), (200, 9800), (9800, 9800)];

pub(super) fn load(db: &crate::Storage) -> GameStyle {
    db.setting(KEY)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<[i32; 3]>(&s).ok())
        .and_then(|[x, y, transparency]| GameStyle { x, y, transparency }.checked())
        .unwrap_or_default()
}

impl Dashboard {
    pub(super) fn save_game_window(&mut self, style: GameStyle) {
        if self.assist.style == style {
            return;
        }
        let record = [style.x, style.y, style.transparency];
        if let Err(e) = self
            .db
            .save_setting(KEY, &serde_json::json!(record).to_string())
        {
            Hud::set_game_style(self.assist.style);
            self.save_error = Some(format!("浮窗设置保存失败 · {e}"));
            return;
        }
        self.assist.style = style;
        Hud::set_game_style(style);
    }

    pub(crate) fn game_window_settings(&mut self, ui: &mut Ui) {
        let mut style = self.assist.style;
        let mut pos = ANCHORS
            .iter()
            .position(|&xy| xy == (style.x, style.y))
            .unwrap_or(4);
        let mut places = vec![(0, "左上"), (1, "右上"), (2, "左下"), (3, "右下")];
        if pos == 4 {
            places.push((4, "自定义"));
        }
        ui.flow().items_center().w_fill().gap(12).children(|ui| {
            ui.row().items_center().gap(10).children(|ui| {
                ui.text("背景透明度");
                ui.slider(&mut style.transparency, 0..=100).w(144);
                ui.text(format!("{}%", style.transparency)).w(40);
            });
            ui.row().items_center().gap(10).children(|ui| {
                ui.text("浮窗位置").tooltip("按住浮窗标题栏拖动");
                ui.select(&mut pos, &places).w(110);
            });
        });
        if let Some(&(x, y)) = ANCHORS.get(pos) {
            style.x = x;
            style.y = y;
        }
        self.save_game_window(style);
    }
}

#[test]
fn remembers_drag_and_transparency() -> crate::Result<()> {
    let mut app = Dashboard::load(crate::Storage::open(":memory:")?, String::new())?;
    assert_eq!(
        app.assist.style,
        GameStyle {
            x: ANCHORS[1].0,
            y: ANCHORS[1].1,
            transparency: 25
        }
    );
    let pos = GameStyle {
        x: 7315,
        y: 8924,
        transparency: 87,
    };
    app.save_game_window(pos);
    assert_eq!(load(&app.db), pos);
    assert_eq!(super::Assist::load(&app.db).style, pos);
    app.db.save_setting(KEY, "[42,11000,0]")?;
    assert_eq!(load(&app.db), GameStyle::default());
    app.db.save_setting(KEY, "[0,0,100]")?;
    assert_eq!(load(&app.db).transparency, 100);
    Hud::set_game_style(GameStyle::default());
    Ok(())
}
