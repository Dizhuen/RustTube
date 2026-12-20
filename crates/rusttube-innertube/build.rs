use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target = env::var("TARGET").unwrap_or_default();
    let qjs_dir = manifest_dir.join("vendor").join("quickjs");

    let sources = ["quickjs.c", "dtoa.c", "libregexp.c", "libunicode.c", "shim.c"];
    for src in &sources {
        println!("cargo:rerun-if-changed={}", qjs_dir.join(src).display());
    }
    println!("cargo:rerun-if-changed={}", qjs_dir.join("quickjs.h").display());
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=AR");
    println!("cargo:rerun-if-env-changed=CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_LINKER");

    let (cc, ar) = resolve_toolchain(&target);

    let mut objs = Vec::new();
    for src in &sources {
        let src_path = qjs_dir.join(src);
        let obj_name = format!("{}.o", src.trim_end_matches(".c"));
        let obj_path = out_dir.join(&obj_name);

        let mut cmd = Command::new(&cc);
        cmd.arg("-c")
            .arg(&src_path)
            .arg("-o")
            .arg(&obj_path)
            .arg("-I")
            .arg(&qjs_dir)
            .arg("-Os")
            .arg("-std=c11")
            .arg("-fPIC")
            .arg("-D_GNU_SOURCE")
            .arg("-DCONFIG_VERSION=\"quickjs-ng\"")
            .arg("-fno-asynchronous-unwind-tables")
            .arg("-ffunction-sections")
            .arg("-fdata-sections")
            .arg("-Wno-unused-parameter")
            .arg("-Wno-sign-compare")
            .arg("-Wno-implicit-fallthrough")
            .arg("-Wno-array-bounds");

        let status = cmd
            .status()
            .unwrap_or_else(|e| panic!("Failed to invoke C compiler `{}` for {}: {}", cc, src, e));
        if !status.success() {
            panic!("C compiler `{}` failed compiling {} (status {:?})", cc, src, status.code());
        }
        objs.push(obj_path);
    }

    let lib_path = out_dir.join("librt_quickjs.a");
    let _ = std::fs::remove_file(&lib_path);
    let mut ar_cmd = Command::new(&ar);
    ar_cmd.arg("rcs").arg(&lib_path);
    for obj in &objs {
        ar_cmd.arg(obj);
    }
    let ar_status = ar_cmd
        .status()
        .unwrap_or_else(|e| panic!("Failed to invoke archiver `{}`: {}", ar, e));
    if !ar_status.success() {
        panic!("Archiver `{}` failed (status {:?})", ar, ar_status.code());
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=rt_quickjs");
    println!("cargo:rustc-link-lib=m");
    if target.contains("linux") {
        println!("cargo:rustc-link-lib=pthread");
        println!("cargo:rustc-link-lib=rt");
    }
}

fn resolve_toolchain(target: &str) -> (String, String) {
    if target == "armv7-unknown-linux-gnueabi" {
        let cc = env::var("CC_armv7_unknown_linux_gnueabi")
            .or_else(|_| env::var("CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_LINKER"))
            .unwrap_or_else(|_| "arm-webos-linux-gnueabi-gcc".to_string());
        let ar = env::var("AR_armv7_unknown_linux_gnueabi").unwrap_or_else(|_| {
            if let Some(parent) = Path::new(&cc).parent() {
                let candidate = parent.join("arm-webos-linux-gnueabi-ar");
                if candidate.exists() {
                    return candidate.to_string_lossy().into_owned();
                }
            }
            "arm-webos-linux-gnueabi-ar".to_string()
        });
        return (cc, ar);
    }
    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let ar = env::var("AR").unwrap_or_else(|_| "ar".to_string());
    (cc, ar)
}
