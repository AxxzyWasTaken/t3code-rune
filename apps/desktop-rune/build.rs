use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=packaging/windows/app.rc");
    println!("cargo:rerun-if-env-changed=T3CODE_VERSION");

    let version = env::var("T3CODE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
    let numbers = version.split('-').next().unwrap().replace('.', ",");
    let resource = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("app.res");
    let compiler = if cfg!(windows) { "rc.exe" } else { "llvm-rc" };
    let status = Command::new(compiler)
        .args(["/d", &format!("VERSION=\"{version}\""), "/d", &format!("NUMBERS={numbers},0")])
        .arg("/fo")
        .arg(&resource)
        .arg("packaging/windows/app.rc")
        .status()
        .expect("Windows resource compiler required");
    assert!(status.success(), "could not compile app.rc");
    println!("cargo:rustc-link-arg-bin=t3code={}", resource.display());
}
