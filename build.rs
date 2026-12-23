use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=c/msbc.c");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let obj = out_dir.join("msbc.o");
    let lib = out_dir.join("libmsbc.a");

    let status = Command::new("cc")
        .args(["-O2", "-fPIC", "-c", "c/msbc.c", "-o"])
        .arg(&obj)
        .status()
        .expect("failed to run C compiler (install gcc/cc)");
    assert!(status.success(), "failed to compile c/msbc.c");

    let status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to run ar (install binutils)");
    assert!(status.success(), "failed to archive libmsbc.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=msbc");
    println!("cargo:rustc-link-lib=sbc");
}
