use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=src/trash.m");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let object = out.join("trash.o");
    assert!(
        Command::new("clang")
            .args(["-fobjc-arc", "-c", "src/trash.m", "-o"])
            .arg(&object)
            .status()
            .expect("clang required")
            .success()
    );
    assert!(
        Command::new("ar")
            .arg("crs")
            .arg(out.join("libmacctltrash.a"))
            .arg(object)
            .status()
            .expect("ar required")
            .success()
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=macctltrash");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
