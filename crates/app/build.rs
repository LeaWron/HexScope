use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(feature, values(\"draft-ci\"))");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = "../../tools/installer/windows/LolHelper.ico";
    println!("cargo:rerun-if-changed={icon}");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Stage both inputs together so RC resolves the icon without absolute path escaping.
    fs::copy(icon, out.join("LolHelper.ico")).unwrap();
    fs::write(out.join("app.rc"), "1 ICON \"LolHelper.ico\"\r\n").unwrap();
    let (tool, args, resource) = match env::var("CARGO_CFG_TARGET_ENV").unwrap().as_str() {
        "msvc" => (
            "rc.exe",
            &["/nologo", "/fo", "app.res", "app.rc"][..],
            "app.res",
        ),
        "gnu" => (
            "x86_64-w64-mingw32-windres",
            &["app.rc", "-O", "coff", "-o", "app.o"][..],
            "app.o",
        ),
        _ => return,
    };
    assert!(
        Command::new(tool)
            .current_dir(&out)
            .args(args)
            .status()
            .expect("Windows resource compiler required")
            .success()
    );
    println!(
        "cargo:rustc-link-arg-bin=app={}",
        out.join(resource).display()
    );
}
