//! Embed the application icon and version information in Windows executables.

use std::{env, ffi::OsString, io::ErrorKind, path::{Path, PathBuf}, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/qz.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("missing OUT_DIR"));
    embed_provider_assets(&out);
    let mut compilers: Vec<OsString> = Vec::new();
    let resource;
    let args;
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Use the SDK tool from the Visual Studio developer prompt, or an explicit RC.
        println!("cargo:rerun-if-env-changed=RC");
        compilers.push(env::var_os("RC").unwrap_or_else(|| "rc.exe".into()));
        resource = out.join("qz-resource.res");
        args = vec!["/nologo", "/c65001", "/fo"];
    } else {
        println!("cargo:rerun-if-env-changed=WINDRES");
        let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("missing target architecture");
        let (prefix, format) = match arch.as_str() {
            "x86" => ("i686", "pe-i386"),
            "x86_64" => ("x86_64", "pe-x86-64"),
            "aarch64" => ("aarch64", "pe-aarch64-little"),
            _ => panic!("unsupported Windows resource architecture: {arch}"),
        };
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
            link_mingw_runtime(&out, prefix);
        }
        if let Some(tool) = env::var_os("WINDRES") {
            compilers.push(tool);
        } else {
            compilers.push(format!("{prefix}-w64-mingw32-windres").into());
            compilers.push("windres".into());
        }
        resource = out.join("qz-resource.o");
        args = vec!["--codepage=65001", "--output-format=coff", "--target", format, "--output"];
    }

    for compiler in &compilers {
        // Both rc.exe and windres must be able to resolve the relative ICON entry.
        match Command::new(compiler)
            .current_dir("res")
            .args(&args)
            .arg(&resource)
            .arg("app.rc")
            .status()
        {
            Ok(status) if status.success() => {
                println!("cargo:rustc-link-arg={}", resource.display());
                return;
            }
            Ok(status) => panic!("{compiler:?} failed to compile res/app.rc ({status})"),
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => panic!("could not run {compiler:?}: {err}"),
        }
    }
    panic!("no Windows resource compiler found: {compilers:?}. Set RC (MSVC) or WINDRES (MinGW) to the compiler path");
}

// Embed the provider pages in portable and installed clients alike.
fn embed_provider_assets(out: &Path) {
    fn collect(dir: &Path, root: &Path, out: &Path, rows: &mut Vec<String>) {
        println!("cargo:rerun-if-changed={}", dir.display());
        for entry in std::fs::read_dir(dir).expect("read provider resources") {
            let path = entry.unwrap().path();
            if path.is_dir() { collect(&path, root, out, rows); continue; }
            let name = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            let packed = out.join("provider-assets").join(&name);
            std::fs::create_dir_all(packed.parent().unwrap()).unwrap();
            let bytes = std::fs::read(&path).expect("read provider asset");
            std::fs::write(&packed, miniz_oxide::deflate::compress_to_vec(&bytes, 9)).unwrap();
            rows.push(format!("(\"/providers/{}\", include_bytes!({:?}) as &[u8]),", name, packed));
        }
    }
    let root = Path::new("../../web/providers");
    let mut rows = Vec::new();
    for module in ["nodes", "crossdesk"] { collect(&root.join(module), root, out, &mut rows); }
    rows.sort();
    std::fs::write(out.join("provider_assets.rs"), format!("&[{}]", rows.join("\n"))).unwrap();
}

// OpenH264's cc build requests -lstdc++. rustc inserts -Bdynamic before that
// request, so -static-libstdc++ alone can still select libstdc++.dll.a.
fn link_mingw_runtime(out: &Path, prefix: &str) {
    let target = env::var("TARGET").expect("missing target");
    let cxx_keys = [format!("CXX_{target}"), format!("CXX_{}", target.replace('-', "_")), "TARGET_CXX".into(), "CXX".into()];
    for key in &cxx_keys {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let compilers = match cxx_keys.iter().find_map(env::var_os) {
        Some(cxx) => vec![cxx],
        None => vec![format!("{prefix}-w64-mingw32-g++").into(), "g++".into()],
    };
    for compiler in &compilers {
        let Ok(result) = Command::new(compiler).arg("-print-file-name=libstdc++.a").output() else {
            continue;
        };
        let path = PathBuf::from(String::from_utf8_lossy(&result.stdout).trim());
        if result.status.success() && path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            std::fs::copy(&path, out.join("libstdc++.a")).expect("copy static MinGW C++ runtime");
            println!("cargo:rustc-link-search=native={}", out.display());
            println!("cargo:rustc-link-arg=-static");
            return;
        }
    }
    panic!("could not locate libstdc++.a with {compilers:?}; set CXX to the MinGW C++ compiler");
}
