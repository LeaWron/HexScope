use super::*;
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
    thread,
};

const DATA: &str = "data/16.24-20261225-eb63a9af5022";
const RES: &str = "resources/16.24-19bc5a6bb36d";
const OK: &str = r#"{"rows":[1]}"#;

fn manifest(data: &str, resources: &str) -> String {
    serde_json::json!({"latest":"16.24","versions":[{
        "version":"16.24","dataPath":data,"resourcePath":resources,"dataDate":"2026-12-25"
    }]})
    .to_string()
}

#[test]
fn rejects_bad_manifest() {
    for bad in [
        "<html>",
        "{}",
        &manifest("data/../x", RES),
        &manifest(DATA, "https://host/path"),
        &manifest(DATA, "resources/16.23-abcd"),
    ] {
        assert!(parse_manifest(bad.as_bytes()).is_err());
    }
}

// One listener with two origin prefixes. Every unexpected request fails the script.
#[test]
fn loopback() {
    let root = std::env::temp_dir().join(format!(
        "kit-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let open = || {
        KitCache::connect(
            &root,
            DataNetwork::Direct.client(Duration::from_secs(5)).unwrap(),
            ["a", "b"].map(|side| format!("http://{addr}/{side}")),
        )
    };
    let data = format!("{DATA}/stats/all/champion-rankings.json");
    let res = format!("{RES}/zh-CN/resources/augments.json");
    let d2 = format!("{DATA}1");
    let r2 = format!("{RES}2");
    let new_data = data.replace(DATA, &d2);
    let new_res = res.replace(RES, &r2);
    let m = manifest(DATA, RES);
    let md = manifest(&d2, RES);
    let mr = manifest(&d2, &r2);
    let script = [
        ("a", MANIFEST, m.as_str()),
        ("a", &data, OK),
        ("a", &res, OK),
        ("a", MANIFEST, &m),
        ("a", MANIFEST, &md),
        ("a", &new_data, OK),
        ("a", MANIFEST, &mr),
        ("a", &new_res, OK),
        ("a", MANIFEST, "<html>"),
        ("b", MANIFEST, "{}"),
        ("a", MANIFEST, "503"),
        ("b", MANIFEST, &mr),
        ("b", &new_data, "<html>"),
        ("a", &new_data, "503"),
        ("b", &new_data, &mr),
        ("a", &new_data, r#"{"error":"unavailable"}"#),
        ("a", MANIFEST, &mr),
        ("a", &new_data, "cut"),
        ("b", &new_data, "503"),
        ("a", MANIFEST, &mr),
        ("a", &new_data, "resume"),
    ];
    thread::scope(|scope| {
        let server = scope.spawn(move || {
            for (side, path, reply) in script {
                serve(&listener, side, path, reply);
            }
        });
        let wake = Wake(addr);
        let first = open().unwrap();
        assert_eq!((first.patch(), first.date()), ("16.24", "2026-12-25"));
        for suffix in [
            "../x.json",
            "%2e%2e/x.json",
            "x.json?q",
            "/x.json",
            "C:\\x.json",
        ] {
            assert!(first.get(&format!("{DATA}/{suffix}")).is_err());
        }
        thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| assert_eq!(first.get(&data).unwrap(), OK.as_bytes()));
            }
        });
        let check = |cache: KitCache, d: &str, r: &str| {
            for p in [d, r] {
                assert_eq!(cache.get(p).unwrap(), OK.as_bytes());
            }
        };
        check(first, &data, &res);
        check(open().unwrap(), &data, &res);
        check(open().unwrap(), &new_data, &res);
        let changed = open().unwrap();
        assert!(changed.get(&res).is_err());
        check(changed, &new_data, &new_res);
        assert!(open().is_err());
        let cache = open().unwrap();
        let file = cache.root.join(cache_key(&new_data));
        let mut corrupted = fs::read(&file).unwrap();
        corrupted[9] = b'2';
        fs::write(&file, &corrupted).unwrap();
        assert!(cache.get(&new_data).is_err());
        assert!(cache.get(&new_data).is_err());
        assert_eq!(fs::read(&file).unwrap(), corrupted);
        assert!(open().unwrap().get(&new_data).is_err());
        check(open().unwrap(), &new_data, &new_res);
        assert!(!file.with_extension("part").exists());
        drop(wake);
        server.join().unwrap();
    });
    fs::remove_dir_all(root).unwrap();
}

// Unblock accept on an early assertion failure or a missing expected request.
struct Wake(std::net::SocketAddr);
impl Drop for Wake {
    fn drop(&mut self) {
        let _ = std::net::TcpStream::connect(self.0);
    }
}

fn serve(listener: &TcpListener, side: &str, path: &str, reply: &str) {
    let (mut stream, _) = listener.accept().unwrap();
    let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
    let request = lines.next().expect("missing request");
    let headers = lines
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(
            "
",
        )
        .to_lowercase();
    let label = if reply.starts_with('{') && reply.len() > 2 {
        "json"
    } else {
        reply
    };
    println!("{request} {label}");
    assert_eq!(request, format!("GET /{side}/{path} HTTP/1.1"));
    if path == MANIFEST {
        assert!(headers.contains("cache-control: no-cache"));
    }
    let (code, extra, len, body) = match reply {
        "503" => (503, String::new(), 0, ""),
        "cut" => (200, String::new(), OK.len(), &OK[..5]),
        "resume" => {
            assert!(headers.contains("range: bytes=5-"));
            (
                206,
                format!("Content-Range: bytes 5-{}/{}\r\n", OK.len() - 1, OK.len()),
                OK.len() - 5,
                &OK[5..],
            )
        }
        _ => (200, String::new(), reply.len(), reply),
    };
    write!(
        stream,
        "HTTP/1.1 {code} Test\r\n{extra}Content-Length: {len}\r\nConnection: close\r\n\r\n{body}"
    )
    .unwrap();
}

#[test]
fn rollover_and_retry() {
    let root = std::env::temp_dir().join(format!(
        "kit-roll-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let open = || {
        KitCache::connect(
            &root,
            DataNetwork::Direct.client(Duration::from_secs(5)).unwrap(),
            ["a", "b"].map(|s| format!("http://{addr}/{s}")),
        )
        .unwrap()
    };
    let batches = ["a", "b", "c", "d"].map(|s| format!("{DATA}{s}"));
    let paths = batches
        .each_ref()
        .map(|b| format!("{b}/stats/all/champion-rankings.json"));
    let folder = root.join("objects-v1");
    let object = |i: usize| folder.join(cache_key(&paths[i]));
    fs::create_dir_all(&folder).unwrap();
    let foreign = folder.join("a".repeat(64));
    fs::write(&foreign, b"user").unwrap();
    thread::scope(|scope| {
        let server = scope.spawn(|| {
            for (i, side, body) in [
                (0, "a", OK),
                (1, "a", OK),
                (2, "a", "cut"),
                (3, "a", r#"{"rows":[]}"#),
                (3, "b", OK),
            ] {
                serve(&listener, "a", MANIFEST, &manifest(&batches[i], RES));
                serve(&listener, side, &paths[i], body);
                if i == 2 {
                    serve(&listener, "b", &paths[i], "503");
                }
            }
        });
        let wake = Wake(addr);
        for path in paths.iter().take(2) {
            let cache = open();
            let mut tx = cache.begin(None).unwrap();
            tx.get(path).unwrap();
            tx.finish(true).unwrap();
        }
        let cache = open();
        let mut tx = cache.begin(None).unwrap();
        assert!(tx.get(&paths[2]).is_err());
        tx.finish(false).unwrap();
        assert!(object(2).with_extension("part").exists());
        let cache = open();
        let mut tx = cache.begin(None).unwrap();
        assert_eq!(tx.get(&paths[3]).unwrap(), br#"{"rows":[]}"#);
        tx.finish(false).unwrap();
        assert!(object(0).exists() && object(1).exists());
        assert!(!object(2).with_extension("part").exists());
        let cache = open();
        let mut tx = cache.begin(None).unwrap();
        assert_eq!(tx.get(&paths[3]).unwrap(), OK.as_bytes());
        tx.finish(true).unwrap();
        assert!(!object(0).exists() && object(1).exists() && object(3).exists());
        assert_eq!(fs::read(&foreign).unwrap(), b"user");
        drop(wake);
        server.join().unwrap();
    });
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "public HTTPS, requires a new ARAMKIT_TRANSFER_DIR"]
fn live_transfer() -> Result<(), String> {
    let root = PathBuf::from(std::env::var_os("ARAMKIT_TRANSFER_DIR").unwrap());
    fs::create_dir(&root).unwrap();
    let client = DataNetwork::System.client(Duration::from_secs(120))?;
    let report = probe(&client, ORIGINS);
    println!("{report}");
    let cache = KitCache::open(&root)?;
    let path = format!("{}/stats/all/champion-rankings.json", cache.data_path());
    let bytes = cache.get(&path)?;
    let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let count = data["rows"].as_array().unwrap().len();
    assert!(count > 0);
    assert_eq!(cached(&cache.root.join(cache_key(&path)))?.unwrap(), bytes);
    println!(
        "{path} bytes={} rows={count} {:?}",
        bytes.len(),
        digest(&SHA256, &bytes)
    );
    assert!(!report.contains("versions.json"));
    Ok(())
}

fn gzip(body: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    encoder.write_all(body).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn gzip_resume_probe_and_corruption() {
    let root = std::env::temp_dir().join(format!("kit-transfer-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let origins = ["a", "b"].map(|s| format!("http://{addr}/{s}"));
    let client = DataNetwork::Direct.client(Duration::from_secs(3)).unwrap();
    let path = format!("{DATA}/detail.json");
    let body = format!(r#"{{"text":"{}"}}"#, "中".repeat(20000));
    let encoded = gzip(body.as_bytes());
    let manifest = gzip(manifest(DATA, RES).as_bytes());
    thread::scope(|scope| {
        let server = scope.spawn(|| {
            let respond = |side: &str, file: &str, status: u16, extra: &str, len: usize, data: &[u8]| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
                assert_eq!(lines.next().unwrap(), format!("GET /{side}/{file} HTTP/1.1"));
                let headers = lines.take_while(|l| !l.is_empty()).collect::<Vec<_>>().join("\n").to_lowercase();
                write!(stream, "HTTP/1.1 {status} secret\r\n{extra}Content-Length: {len}\r\nConnection: close\r\n\r\n").unwrap();
                stream.write_all(data).unwrap();
                headers
            };
            let gz = "Content-Encoding: gzip\r\n";
            for side in ["a", "b", "a"] {
                let h = respond(side, MANIFEST, 200, gz, manifest.len(), &manifest);
                assert!(h.contains("accept-encoding: gzip") && h.contains("cache-control: no-cache"));
            }
            let h = respond("a", &path, 200, gz, encoded.len(), &encoded[..30000]);
            assert!(h.contains("accept-encoding: gzip"));
            let h = respond("b", &path, 503, "", 0, &[]);
            assert!(h.contains("accept-encoding: identity"));
            let offset: usize = h.split("range: bytes=").nth(1).unwrap().split('-').next().unwrap().parse().unwrap();
            assert!(offset > 0 && offset < 30000);
            let suffix = &body.as_bytes()[offset..];
            let range = format!("Content-Range: bytes {offset}-{}/{}\r\n",body.len()-1,body.len());
            let h = respond("a", &path, 206, &range, suffix.len(), suffix);
            assert!(h.contains(&format!("range: bytes={offset}-")));
            respond("a", &path, 200, gz, encoded.len(), &encoded);
            let mut damaged = encoded.clone();
            damaged[encoded.len()-8] ^= 1;
            for side in ["a","b"] {
                respond(side, &path, 200, gz, damaged.len(), &damaged);
            }
        });
        let wake = Wake(addr);
        assert_eq!(
            probe(&client, origins.each_ref().map(String::as_str)),
            "ARAMKit CN 16.24；COM 16.24"
        );
        let cache = KitCache::connect(&root, client, origins).unwrap();
        let file = cache.root.join(cache_key(&path));
        let error = cache.get(&path).unwrap_err();
        println!("{error}");
        assert!(
            error.contains("detail.json")
                && error.contains("HTTP 503")
                && !error.contains("secret")
                && !error.contains("127.")
                && !error.contains("://")
        );
        let prefix = cached(&file.with_extension("part")).unwrap().unwrap();
        assert!(body.as_bytes().starts_with(&prefix));
        assert_eq!(cache.get(&path).unwrap(), body.as_bytes());
        assert!(!file.with_extension("part").exists());
        assert!(fs::read(&file).unwrap().starts_with(&[0x1f, 0x8b]));
        assert_eq!(cache.read_object(&path, true).unwrap(), body.as_bytes());
        let stored = fs::read(&file).unwrap();
        assert_eq!(&stored[..stored.len() - SHA256.output_len()], encoded);
        assert!(cache.read_object(&path, true).unwrap_err().contains("损坏"));
        assert_eq!(cache.get(&path).unwrap(), body.as_bytes());
        save(&file, body.as_bytes()).unwrap();
        assert_eq!(cache.get(&path).unwrap(), body.as_bytes());
        drop(wake);
        server.join().unwrap();
    });
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stalled_body_preserves_prefix() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let client = DataNetwork::Direct
        .client(Duration::from_millis(300))
        .unwrap();
    let part = std::env::temp_dir().join(format!("kit-stall-{}.part", std::process::id()));
    thread::scope(|scope| {
        let (done, wait) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
            assert!(lines.any(|l| l.is_empty()));
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                OK.len(),
                &OK[..5]
            )
            .unwrap();
            let _ = wait.recv();
        });
        let error = download(&client, &format!("http://{addr}/stall.json"), &part).unwrap_err();
        drop(done);
        assert_eq!(error, "HTTP 200 下载超时");
        assert_eq!(cached(&part).unwrap().unwrap(), &OK.as_bytes()[..5]);
    });
    fs::remove_file(part).unwrap();
}

#[test]
fn manifest_build_ids() {
    let raw = manifest(DATA, "resources/16.24-rc_1.2+Z").replace("16.24", "16.24.1");
    assert!(parse_manifest(raw.as_bytes()).is_ok());
    for bad in ["../x", r"..\x", "%2f", "a/b", "a?b", ".."] {
        assert!(parse_manifest(raw.replace("rc_1.2+Z", bad).as_bytes()).is_err());
    }
}
