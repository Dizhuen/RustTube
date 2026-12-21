use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let vendor_dir = manifest_dir.join("vendor").join("quickjs");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target = env::var("TARGET").unwrap_or_default();

    let sources = [
        "quickjs.c",
        "dtoa.c",
        "libregexp.c",
        "libunicode.c",
        "shim.c",
    ];

    println!("cargo:rerun-if-changed={}", vendor_dir.display());
    for src in &sources {
        println!("cargo:rerun-if-changed={}", vendor_dir.join(src).display());
    }

    let cc = resolve_c_compiler(&target);
    let ar = resolve_archiver(&cc, &target);

    let mut objs = Vec::with_capacity(sources.len());
    for src in &sources {
        let src_path = vendor_dir.join(src);
        let obj_path = out_dir.join(format!("{}.o", src.trim_end_matches(".c")));
        let mut cmd = Command::new(&cc);
        cmd.arg("-c")
            .arg(&src_path)
            .arg("-o")
            .arg(&obj_path)
            .arg("-Os")
            .arg("-std=gnu11")
            .arg("-fno-strict-aliasing")
            .arg("-fwrapv")
            .arg("-fPIC")
            .arg("-D_GNU_SOURCE")
            .arg("-DCONFIG_VERSION=\"2026-11-01\"")
            .arg("-I")
            .arg(&vendor_dir)
            .arg("-Wno-unused-parameter")
            .arg("-Wno-unused-function")
            .arg("-Wno-sign-compare")
            .arg("-Wno-implicit-fallthrough")
            .arg("-Wno-array-bounds")
            .arg("-Wno-format-truncation");
        if target.starts_with("armv7") {
            cmd.arg("-march=armv7-a");
        }
        if let Ok(extra) = env::var("CFLAGS") {
            for flag in extra.split_whitespace() {
                cmd.arg(flag);
            }
        }
        let status = cmd
            .status()
            .unwrap_or_else(|e| panic!("failed to invoke C compiler `{}` for {}: {}", cc, src, e));
        if !status.success() {
            panic!("C compiler `{}` failed compiling {}", cc, src);
        }
        objs.push(obj_path);
    }

    let lib_path = out_dir.join("librt_quickjs.a");
    if lib_path.exists() {
        let _ = std::fs::remove_file(&lib_path);
    }
    let mut ar_cmd = Command::new(&ar);
    ar_cmd.arg("crus").arg(&lib_path);
    for obj in &objs {
        ar_cmd.arg(obj);
    }
    let status = ar_cmd
        .status()
        .unwrap_or_else(|e| panic!("failed to invoke archiver `{}`: {}", ar, e));
    if !status.success() {
        panic!("archiver `{}` failed creating librt_quickjs.a", ar);
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=rt_quickjs");
    println!("cargo:rustc-link-lib=m");
    if target.contains("linux") {
        println!("cargo:rustc-link-lib=pthread");
        println!("cargo:rustc-link-lib=rt");
    }
    if target.starts_with("armv7") && probe_libatomic(&cc, &out_dir) {
        println!("cargo:rustc-link-lib=atomic");
    }
}

fn resolve_c_compiler(target: &str) -> String {
    let target_underscored = target.replace('-', "_");
    let target_upper = target_underscored.to_uppercase();
    for var in [
        format!("CC_{}", target_underscored),
        format!("CARGO_TARGET_{}_LINKER", target_upper),
        "CC".to_string(),
    ] {
        if let Ok(val) = env::var(&var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    if target == "armv7-unknown-linux-gnueabi" {
        return "arm-linux-gnueabi-gcc".to_string();
    }
    if target == "armv7-unknown-linux-gnueabihf" {
        return "arm-linux-gnueabihf-gcc".to_string();
    }
    "cc".to_string()
}

fn resolve_archiver(cc: &str, target: &str) -> String {
    let target_underscored = target.replace('-', "_");
    for var in [format!("AR_{}", target_underscored), "AR".to_string()] {
        if let Ok(val) = env::var(&var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    let cc_path = Path::new(cc);
    if let Some(fname) = cc_path.file_name().and_then(|s| s.to_str()) {
        if let Some(prefix) = fname.strip_suffix("gcc") {
            let candidate = cc_path.with_file_name(format!("{}ar", prefix));
            if !prefix.is_empty() && candidate.exists() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    "ar".to_string()
}


fn probe_libatomic(cc: &str, out_dir: &Path) -> bool {
    let probe_c = out_dir.join("rt_atomic_probe.c");
    let probe_bin = out_dir.join("rt_atomic_probe");
    if std::fs::write(&probe_c, "int main(void) { return 0; }\n").is_err() {
        return false;
    }
    let ok = Command::new(cc)
        .arg(&probe_c)
        .arg("-latomic")
        .arg("-o")
        .arg(&probe_bin)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = std::fs::remove_file(&probe_c);
    let _ = std::fs::remove_file(&probe_bin);
    ok
}
