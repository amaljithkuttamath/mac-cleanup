use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=src/native.m");
    println!("cargo:rerun-if-changed=src/monitors.m");
    println!("cargo:rerun-if-changed=src/images.m");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let object = out.join("native.o");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("Unsupported macOS architecture"),
    };
    assert!(
        Command::new("clang")
            .args(["-arch", arch, "-fobjc-arc", "-c", "src/native.m", "-o"])
            .arg(&object)
            .status()
            .expect("clang")
            .success()
    );
    let monitors = out.join("monitors.o");
    assert!(
        Command::new("clang")
            .args(["-arch", arch, "-fobjc-arc", "-c", "src/monitors.m", "-o"])
            .arg(&monitors)
            .status()
            .expect("clang monitors")
            .success()
    );
    let images = out.join("images.o");
    assert!(
        Command::new("clang")
            .args(["-arch", arch, "-fobjc-arc", "-c", "src/images.m", "-o"])
            .arg(&images)
            .status()
            .expect("clang images")
            .success()
    );
    assert!(
        Command::new("ar")
            .arg("crs")
            .arg(out.join("libmacctlnativestorage.a"))
            .arg(object)
            .arg(monitors)
            .arg(images)
            .status()
            .expect("ar")
            .success()
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=macctlnativestorage");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=IOKit");
    println!("cargo:rustc-link-lib=framework=Vision");
    println!("cargo:rustc-link-lib=framework=ImageIO");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=SystemConfiguration");
}
