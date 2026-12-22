//! Embed the Oxide icon in the Windows executable using the installed SDK.
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/oxide.ico");
    println!("cargo:rerun-if-changed=assets/oxide.rc");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    let mut compilers: Vec<_> = env::var_os("ProgramFiles(x86)")
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .flat_map(|p| {
            fs::read_dir(p.join("Windows Kits/10/bin"))
                .into_iter()
                .flatten()
                .flatten()
        })
        .map(|dir| dir.path().join("x64/rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    compilers.sort();
    let result = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("oxide.res");
    if let Some(rc) = compilers.pop()
        && Command::new(rc)
            .current_dir("assets")
            .args(["/nologo", "/fo"])
            .arg(&result)
            .arg("oxide.rc")
            .status()
            .is_ok_and(|s| s.success())
    {
        println!("cargo:rustc-link-arg-bins={}", result.display());
    } else {
        println!(
            "cargo:warning=Windows resource compiler unavailable. Using the default executable icon."
        );
    }
}
