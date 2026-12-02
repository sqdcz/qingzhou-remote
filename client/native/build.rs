//! 构建脚本：把图标 + 版本信息嵌进 Windows exe。
//!
//! 只在交叉/本地编译 Windows 目标时执行；其它平台直接返回，
//! 不影响本机 Linux 回归。
//!
//! 为什么需要这一步：Rust 自己不会给 exe 加资源节，
//! 没有 `.rsrc` 就表现为「资源管理器里是白纸图标、任务栏没有图标」。
//! 做法与 `winres` 等 crate 相同：`windres` 把 .rc 编成 COFF 对象，再交给链接器。

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/qz.ico");

    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let obj = out_dir.join("qz-resource.o");

    // 目标三元组 → windres 的 --target 参数
    let rc_target = if target.starts_with("x86_64") {
        "pe-x86-64"
    } else if target.starts_with("i686") || target.starts_with("i586") {
        "pe-i386"
    } else if target.starts_with("aarch64") {
        "pe-aarch64-linux-gnu"
    } else {
        "pe-x86-64"
    };

    // 允许用环境变量覆盖，装在不同前缀的工具链也能用
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| {
        let prefix = target.replace("-pc-windows-gnu", "-w64-mingw32");
        format!("{prefix}-windres")
    });

    let status = Command::new(&windres)
        .args(["--input", "res/app.rc", "--output"])
        .arg(&obj)
        .args(["--output-format=coff", &format!("--target={rc_target}")])
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg={}", obj.display());
        }
        Ok(s) => {
            // 编不出来不能把整个构建打断：没有图标还能用，构建失败就没得用了
            println!("cargo:warning=windres 退出码 {s}，exe 将不带图标");
        }
        Err(e) => {
            println!("cargo:warning=找不到 {windres}（{e}），exe 将不带图标");
        }
    }
}
