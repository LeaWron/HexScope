use crate::{inference::Engine, reader::Reader};

#[test]
#[ignore]
fn installed_cpu() {
    for n in [3, 4] {
        let mut engine = Engine::new().unwrap();
        // Draw 中 and 国 directly in RGBA, independent of desktop and installed fonts.
        let mut pixels = vec![255u8; 1000 * 180 * 4];
        for i in 0..n {
            for j in 0..2 {
                let x0 = 500 - n * 120 + i * 240 + 80 + j * 40;
                for y in 0..36 {
                    for x in 0..36 {
                        let edge = x < 3 || x >= 33;
                        let ink = if j == 0 {
                            (16..19).contains(&x)
                                || (7..28).contains(&y) && (edge || y < 10 || y >= 25)
                        } else {
                            edge || y < 3
                                || y >= 33
                                || (6..30).contains(&x)
                                    && ((7..10).contains(&y)
                                        || (15..18).contains(&y)
                                        || (26..29).contains(&y)
                                        || (16..19).contains(&x) && (7..29).contains(&y)
                                        || (22..26).contains(&x) && (20..24).contains(&y))
                        };
                        if ink {
                            let p = ((70 + y) * 1000 + x0 + x) * 4;
                            pixels[p..p + 3].fill(0);
                        }
                    }
                }
            }
        }
        let lines = Reader::default()
            .read(&pixels, 1000, 180, |a, w| engine.infer(a, w))
            .unwrap();
        for (i, line) in lines.iter().enumerate() {
            let center = (500 - n * 120 + i * 240 + 120) as f32;
            assert!(((line.x + line.width / 2.) * 1000. - center).abs() < 5.);
        }
        assert_eq!(
            lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            vec!["中国"; n]
        );
    }
}

#[cfg(windows)]
#[test]
#[ignore]
fn damaged_runtime() {
    assert_eq!(
        Engine::new().err().as_deref(),
        Some("识别运行库校验失败，请手动修复 x64 安装")
    );
    assert!(libloading::os::windows::Library::open_already_loaded("onnxruntime.dll").is_err());
}
