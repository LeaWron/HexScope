use super::*;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    time::Duration,
};

#[test]
#[ignore = "requires ARAMKIT_FIXTURES"]
fn real_rollover() -> Result<()> {
    let fixtures = std::path::PathBuf::from(std::env::var("ARAMKIT_FIXTURES")?);
    let root = std::env::temp_dir().join(format!(
        "kit-replay-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let res = "resources/16.24-19bc5a6bb36d";
    let date = "2026-12-25";
    let data = |i| format!("data/16.24-20261225-abc{i}");
    let ranks: serde_json::Value = serde_json::from_slice(&fs::read(
        fixtures.join("data/test/stats/all/champion-rankings.json"),
    )?)?;
    let heroes = ranks["rows"].as_array().unwrap().len();
    let files = 2 + 4 * heroes;
    let server = std::thread::spawn(move || {
        for (i, n) in [
            (1, files + 1),
            (1, heroes),
            (1, 0),
            (2, files),
            (3, files),
            (3, 0),
            (4, files),
            (4, 0),
        ] {
            let batch = data(i);

            let mut count = 0;
            loop {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream).lines().map(|l| l.unwrap());
                let request = reader.next().unwrap();
                let path = request
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .trim_start_matches('/');
                for line in reader {
                    if line.is_empty() {
                        break;
                    }
                }
                let body = if path == "data/versions.json" {
                    serde_json::to_vec(&serde_json::json!({"latest":"16.24","versions":[{
                        "version":"16.24","dataPath":batch,"resourcePath":res,"dataDate":date
                    }]}))
                    .unwrap()
                } else {
                    if n == heroes {
                        assert!(
                            path.contains("/stats/high/")
                                && path.ends_with("-single-augments.json")
                        );
                    }
                    count += 1;
                    fs::read(
                        fixtures.join(
                            path.replace(&batch, "data/test")
                                .replace(res, "resources/test"),
                        ),
                    )
                    .unwrap()
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(&body).unwrap();
                if count == n {
                    break;
                }
            }
        }
    });
    let mut active = String::new();
    let mut last_size = 0;
    let mut fail = true;
    let mut active_date = date.to_owned();
    for i in [1, 1, 1, 2, 3, 3, 4, 4] {
        let cache = KitCache::connect(
            &root,
            crate::DataNetwork::Direct.client(Duration::from_secs(5))?,
            [format!("http://{addr}"), format!("http://{addr}")],
        )?;
        let legacy = active_date.is_empty();
        let mut processed = 1;
        let result = refresh_with_progress(
            cache,
            ("16.24", &active_date, &active, res),
            |m| {
                assert!(legacy || active != data(i));
                assert_eq!(m.kit.sync_date(), date);
                if i == 3 && fail {
                    return Err("commit failed".into());
                }
                Ok(())
            },
            |event| {
                if let KitProgress::Files { done, total } = event {
                    processed += 1;
                    assert_eq!((done, total), (processed, files + 1));
                }
            },
        );
        if result.is_ok() {
            assert_eq!(
                processed,
                if active == data(i) && !legacy {
                    1
                } else {
                    files + 1
                }
            );
        }
        if i == 3 && fail {
            assert_eq!(result.err().unwrap().to_string(), "commit failed");
            assert_eq!(
                fs::read_dir(root.join("objects-v1"))?.count(),
                3 + 3 * files
            );
            fail = false;
            continue;
        }
        let result = result?;
        if active == data(i) && !legacy {
            assert!(result.is_none());
            println!("batch={i} manifest only");
        } else {
            let mut m = result.unwrap();
            if active.is_empty() {
                let high = &m.kit.bands["high"];
                let items: usize = high
                    .values()
                    .map(|h| h.special_items.as_ref().unwrap().len())
                    .sum();
                let builds = high
                    .values()
                    .flat_map(|h| &h.special_builds)
                    .count();
                println!(
                    "heroes={heroes} processed={processed} high_items={items} high_builds={builds} item_bytes={}",
                    items * std::mem::size_of::<KitItem>()
                );
                if let Some(h) = high.get(&83) {
                    let all = m.kit.bands["all"][&83].special_items.as_ref().unwrap();
                    let a = all
                        .iter()
                        .find(|r| r.augment == 1104 && r.item == 3181)
                        .unwrap();
                    let b = h
                        .special_items
                        .as_ref()
                        .unwrap()
                        .iter()
                        .find(|r| r.augment == 1104 && r.item == 3181)
                        .unwrap();
                    assert_eq!((a.games, b.games), (336, 100));
                    assert!((a.win_rate - 50.6).abs() < 1e-8 && (b.win_rate - 55.).abs() < 1e-8);
                    assert!(h.special_builds.iter().any(|r| r.augment == 1104
                        && *r.ids == [3084, 6610, 6662]
                        && r.games == 209));
                    println!(
                        "83/1104/3181 all={:.2}%/{} high={:.2}%/{}",
                        a.win_rate, a.games, b.win_rate, b.games
                    );
                }
                // Simulate the original cache and snapshot without high singles.
                for (id, h) in m.kit.bands.get_mut("high").unwrap() {
                    h.special_items = None;
                    h.special_builds.clear();
                    let path = format!(
                        "{}/stats/high/champion-details/{id}-single-augments.json",
                        data(i)
                    );
                    let hash = ring::digest::digest(&ring::digest::SHA256, path.as_bytes());
                    let key: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
                    fs::remove_file(root.join("objects-v1").join(key))?;
                }
                assert_eq!(m.kit.sync_date(), date);
                // Explicitly force the legacy replay despite the usable all band.
                active_date.clear();
                active = m.kit.data_path;
                continue;
            }
            if legacy {
                println!("upgrade reused={} fetched={heroes}", files + 1 - heroes);
                active_date = m.kit.sync_date().to_owned();
            }
            assert_eq!(m.champions.len(), heroes);
            active = m.kit.data_path;
        }
        let sizes = fs::read_dir(root.join("objects-v1"))?
            .map(|e| e.unwrap().metadata().unwrap().len())
            .collect::<Vec<_>>();
        println!(
            "batch={i} files={} bytes={}",
            sizes.len(),
            sizes.iter().sum::<u64>()
        );
        let size = sizes.iter().sum::<u64>();
        if i >= 3 {
            assert_eq!(size, last_size);
        }
        last_size = size;
        assert_eq!(sizes.len(), 3 + if i == 1 { files } else { files * 2 });
    }
    server.join().unwrap();
    fs::remove_dir_all(root)?;
    Ok(())
}
