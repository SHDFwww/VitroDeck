//! 把圖示與版本資訊嵌進 exe（檔案總管、工作列、內容 → 詳細資料看到的那些），
//! 並把這一版的 release notes 整理好嵌進去（首次啟動新版時彈一次，見 `src/scene_notes.rs`）。
//!
//! 需要 Windows SDK 的 rc.exe，winresource 會自己從登錄檔找到它。

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rustc-env=VITRO_VERSION={}", version());
    notes("", "release_notes.txt");
    notes(".en", "release_notes_en.txt");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set("FileDescription", "VitroDeck（原生版）")
        .set("ProductName", "VitroDeck")
        .set("FileVersion", &version())
        .set("ProductVersion", &version());
    let num = version().split('.').chain(["0"; 4]).take(4).fold(0u64, |n, p| n << 16 | p.parse::<u64>().unwrap_or(0));
    res.set_version_info(winresource::VersionInfo::FILEVERSION, num)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, num);
    if let Err(e) = res.compile() {
        // 沒有 rc.exe 也要編得過，只是 exe 沒有圖示
        println!("cargo:warning=圖示沒有嵌進去：{e}");
    }
}

/// 顯示用的版號。Cargo 只收三段，第四段寫在 `+` 後面（2.1.0+1 → 2.1.0.1）
fn version() -> String {
    std::env::var("CARGO_PKG_VERSION").unwrap_or_default().replace('+', ".")
}

/// 讀 `RELEASE_NOTES_v<版本>.md`，只留條列（去掉標題、`<details>` 以後的校驗碼與聲明），
/// 一行一條寫到 `OUT_DIR/<out_name>`。`lang` 是檔名裡的語言後綴（英文是 `.en`）。沒有那份檔案就寫空的（程式不彈窗）。
/// 內容沒變就不重寫，免得每次都把主程式重編一遍。
fn notes(lang: &str, out_name: &str) {
    let ver = version();
    // android/ 子專案用同一支 build.rs，release notes 在上一層
    let name = format!("RELEASE_NOTES_v{ver}{lang}.md");
    let src = [std::path::PathBuf::from(&name), std::path::Path::new("..").join(&name)]
        .into_iter()
        .find(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from(&name));
    println!("cargo:rerun-if-changed={}", src.display());
    let body = std::fs::read_to_string(&src).unwrap_or_default();
    let mut out = String::new();
    for line in body.lines() {
        let t = line.trim();
        if t.starts_with("<details") {
            break;
        }
        let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) else { continue };
        out.push_str(&item.replace("**", "").replace('`', ""));
        out.push('\n');
    }
    let dst = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default()).join(out_name);
    if std::fs::read_to_string(&dst).ok().as_deref() != Some(out.as_str()) {
        let _ = std::fs::write(&dst, out);
    }
}
