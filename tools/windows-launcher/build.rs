#[path = "src/tailscale.rs"]
mod tailscale;
fn main() {
    println!("cargo:rustc-check-cfg=cfg(packed)");
    let github = std::env::var_os("CARGO_FEATURE_GITHUB").is_some();
    if github && std::env::var("TARGET").unwrap() == "x86_64-pc-windows-msvc" {
        for file in [
            "github.rc",
            "launcher.manifest",
            "../installer/windows/LolHelper.ico",
        ] {
            println!("cargo:rerun-if-changed={file}");
        }
        let res = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("github.res");
        assert!(std::process::Command::new("rc.exe")
            .args(["/nologo", "/fo"])
            .arg(&res)
            .arg("github.rc")
            .status()
            .unwrap()
            .success());
        println!("cargo:rustc-link-arg=/MANIFEST:NO");
        println!("cargo:rustc-link-arg={}", res.display());
    }
    if std::env::var("TARGET").unwrap() == "x86_64-pc-windows-gnu" {
        println!("cargo:rerun-if-changed=launcher.manifest");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let rc = if github {
            println!("cargo:rerun-if-changed=../installer/windows/LolHelper.ico");
            println!("cargo:rerun-if-changed=github.rc");
            std::path::PathBuf::from("github.rc")
        } else {
            let rc = out.join("launcher.rc");
            std::fs::write(&rc, "1 24 \"launcher.manifest\"\n").unwrap();
            rc
        };
        let obj = out.join("resource.o");
        assert!(std::process::Command::new("x86_64-w64-mingw32-windres")
            .arg(rc)
            .args(["-O", "coff", "-o"])
            .arg(&obj)
            .status()
            .unwrap()
            .success());
        println!("cargo:rustc-link-arg={}", obj.display());
    }
    if github {
        return;
    }
    for key in [
        "LOLHELPER_FEED_DIR",
        "LOLHELPER_PUBKEY_HEX",
        "LOLHELPER_FEED_URLS",
        "LOLHELPER_TAILSCALE_IP",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    println!("cargo:rerun-if-changed=src/tailscale.rs");
    if let Some(ip) = std::env::var_os("LOLHELPER_TAILSCALE_IP") {
        assert!(
            tailscale::valid(
                ip.to_str().unwrap_or_default(),
                &std::env::var("LOLHELPER_FEED_URLS").unwrap_or_default()
            ),
            "invalid Tailscale feed"
        );
    }
    if let Some(dir) = std::env::var_os("LOLHELPER_FEED_DIR") {
        let dir = std::path::PathBuf::from(dir);
        assert!(dir.is_absolute());
        for file in ["manifest.json", "manifest.sig", "app.exe"] {
            println!("cargo:rerun-if-changed={}", dir.join(file).display());
        }
        println!("cargo:rustc-cfg=packed");
    }
}
