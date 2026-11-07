//! 构建期资源：把 `assets/app.ico` 内嵌成 Windows exe 的图标（RT_GROUP_ICON / RT_ICON）。
//!
//! 这一步决定的是「exe 文件本身的图标」：任务管理器、资源管理器、任务栏与 Alt-Tab
//! 回落都读这份构建期资源，运行期 API 改不了它。托盘图标则另走 `src/tray.rs` 的
//! `include_bytes!("../assets/tray.rgba")`，两者用同一套图案但互不影响。

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=tools/make_icon.py");
    println!("cargo:rerun-if-env-changed=RC_PATH");
    // winresource 把 CARGO_PKG_VERSION 写进 VS_FIXEDFILEINFO 的 FileVersion。
    // deploy-workshop 会在构建前 bump Cargo.toml 的 patch，这里必须让 build.rs
    // 跟着重跑，否则 exe 内嵌版本停留在旧值，部署脚本的「目录名 == exe 版本」自检会失败。
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    // 只有 Windows 目标才需要资源编译。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // winresource 会查注册表定位 Windows SDK；注册表缺失时手动兜底找 rc.exe。
    if std::env::var_os("RC_PATH").is_none() {
        if let Some(rc) = find_rc_exe() {
            std::env::set_var("RC_PATH", rc);
        }
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/app.ico");
    // 版本信息用 ASCII：rc.exe 对 .rc 里的非 ASCII 字符串编码不稳，中文容易乱码。
    res.set("ProductName", "Health Motion");
    res.set("FileDescription", "Health Motion desktop health data hub");
    res.set("OriginalFilename", "health-motion.exe");
    if let Err(e) = res.compile() {
        // 没装 Windows SDK 的机器仍应能编译；只是 exe 缺内嵌图标。
        println!(
            "cargo:warning=未能内嵌 exe 图标（{e}）；请安装 Windows SDK 或把 RC_PATH 指向 rc.exe"
        );
    }
}

/// 在常见的 Windows SDK 安装位置里找 rc.exe，优先用版本号最大的 SDK。
fn find_rc_exe() -> Option<PathBuf> {
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x64",
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => return None,
    };
    let base = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(base)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    versions
        .iter()
        .rev()
        .map(|v| v.join(arch).join("rc.exe"))
        .find(|rc| rc.exists())
}
