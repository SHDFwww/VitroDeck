//! 內建播放要用的 Soloist：下載、存金鑰、到期前換新版。
//!
//! Soloist 不准轉散布，所以不跟程式一起發，由使用者在精靈裡按下載，從 Spotify 自己的網址抓。
//! 沒有官方校驗碼可比對，改驗執行檔的數位簽章：不是 Spotify AB 簽的就不用。
//!
//! 每個版本只能用 90 天。剩 30 天以內才每天問一次有沒有新版，抓好先放旁邊，
//! 下次要開 Soloist 時才換上去，不打斷正在播的歌。新版起不來就換回舊的。

use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Security::Cryptography::{CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_ORGANIZATION_NAME};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::core::PCWSTR;

use crate::config::{self, Config, Paths};
use crate::i18n::{tr, trf};
use crate::player::{Cmd, Shared, SoloStage};
use crate::sync::lock;

const URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";
const EXE: &str = "soloist.exe";
const SIGNER: &str = "Spotify AB";
const DAY: i64 = 86_400;
/// 一個版本能用多久
const LIFE: i64 = 90 * DAY;
/// 剩多久開始找新版
const RENEW: i64 = 30 * DAY;
/// 剩多久還換不了就要講
const NAG: i64 = 7 * DAY;
/// 壓縮檔與執行檔的大小上限，超過當作抓錯東西（現在是 10 MB 與 23 MB）
const MAX: u64 = 200 << 20;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 同時只抓一份：精靈與背景換版用的是同一個檔名
static ONE: Mutex<()> = Mutex::new(());

/// Soloist 的資料夾。執行檔直接放在裡面或放在 `app\`，金鑰與登入在 `data\`，歌曲快取在 `cache\`
#[derive(Clone)]
pub struct Home {
    pub dir: PathBuf,
}

/// 我們自己記的
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Mark {
    /// 上次抓的那份的版本標記，沒變就不用再抓
    etag: String,
    /// 登入過
    paired: bool,
}

impl Home {
    pub fn of(cfg: &Config, paths: &Paths) -> Self {
        let d = cfg.soloist_dir.trim();
        Self { dir: if d.is_empty() { paths.data.join("soloist") } else { PathBuf::from(d) } }
    }

    fn bin(&self) -> PathBuf {
        if [EXE, "soloist.next.exe", "soloist.old.exe"].iter().any(|n| self.dir.join(n).is_file()) { self.dir.clone() } else { self.dir.join("app") }
    }

    pub fn exe(&self) -> Option<PathBuf> {
        Some(self.bin().join(EXE)).filter(|p| p.is_file())
    }

    /// 抓好、驗過、等著換上去的
    fn next(&self) -> PathBuf {
        self.bin().join("soloist.next.exe")
    }

    /// 換下來的
    fn old(&self) -> PathBuf {
        self.bin().join("soloist.old.exe")
    }

    /// 只看有沒有，不讀內容
    pub fn has_key(&self) -> bool {
        self.dir.join("data").join("credentials").join("api_key").is_file()
    }

    fn mark(&self) -> Mark {
        config::read_json(&self.dir.join("vitrodeck.json"))
    }

    fn set_mark(&self, f: impl FnOnce(&mut Mark)) {
        static G: Mutex<()> = Mutex::new(());
        let _g = lock(&G);
        let mut m = self.mark();
        f(&mut m);
        let _ = config::write_json(&self.dir.join("vitrodeck.json"), &m);
    }

    pub fn paired(&self) -> bool {
        self.mark().paired
    }

    pub fn set_paired(&self, on: bool) {
        if self.paired() != on {
            self.set_mark(|m| m.paired = on);
        }
    }

    /// 有抓好的新版就換上去。Soloist 沒開著的時候才能叫
    pub fn swap(&self) -> bool {
        let (exe, next, old) = (self.bin().join(EXE), self.next(), self.old());
        if !next.is_file() {
            return false;
        }
        let _ = std::fs::remove_file(&old);
        if exe.exists() && let Err(e) = std::fs::rename(&exe, &old) {
            crate::warn!("Soloist 換不了新版：{e}");
            return false;
        }
        if let Err(e) = std::fs::rename(&next, &exe) {
            crate::warn!("Soloist 換不上新版：{e}");
            let _ = std::fs::rename(&old, &exe);
            return false;
        }
        true
    }

    /// 換上去的起不來，換回舊的
    pub fn back(&self) -> bool {
        let (exe, old) = (self.bin().join(EXE), self.old());
        old.is_file() && std::fs::remove_file(&exe).is_ok() && std::fs::rename(&old, &exe).is_ok()
    }

    /// 上次換到一半被打斷：把能用的那份擺回來
    pub fn repair(&self) {
        if self.exe().is_none() && !self.swap() && self.old().is_file() {
            let _ = std::fs::rename(self.old(), self.bin().join(EXE));
        }
    }

    /// 登入成功：這份能用，舊的可以丟了
    pub fn settle(&self) {
        let _ = std::fs::remove_file(self.old());
        self.set_paired(true);
    }
}

// ---------------------------- 下載與檢查 ----------------------------

/// 抓新版放在旁邊。回傳有沒有可以換上去的。`check` 確認檔案能用並回報是什麼時候建的
fn fetch(home: &Home, url: &str, check: &dyn Fn(&Path) -> anyhow::Result<i64>, progress: &dyn Fn(u64, u64)) -> anyhow::Result<bool> {
    let _one = lock(&ONE);
    let have = home.exe();
    if home.next().is_file() {
        return Ok(true);
    }
    let mut req = config::http().user_agent(config::user_agent()).timeout(Duration::from_secs(30)).build()?.get(url);
    let etag = home.mark().etag;
    if have.is_some() && !etag.is_empty() {
        req = req.header("If-None-Match", etag);
    }
    let mut r = req.send()?.error_for_status()?;
    if r.status().as_u16() == 304 {
        return Ok(false);
    }
    let etag = r.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let total = r.content_length().unwrap_or(0);
    ensure!(total <= MAX, tr("下載的檔案不對"));
    let mut zip = Vec::with_capacity(total as usize);
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        zip.extend_from_slice(&buf[..n]);
        ensure!(zip.len() as u64 <= MAX, tr("下載的檔案不對"));
        progress(zip.len() as u64, total);
    }

    let bin = home.bin();
    std::fs::create_dir_all(&bin)?;
    let tmp = bin.join("soloist.part.exe");
    let mut got = false;
    let unpacked = crate::unzip::each(&zip, |name, src| {
        let to = match name {
            EXE => tmp.clone(),
            // 授權聲明跟著執行檔放
            "THIRD_PARTY_LICENSES.txt" | "CHANGELOG.md" => bin.join(name),
            _ => return Ok(()),
        };
        got |= name == EXE;
        let mut f = std::fs::File::create(to)?;
        std::io::copy(&mut src.take(MAX), &mut f)?;
        Ok(f.sync_all()?)
    });
    let built = unpacked.and_then(|()| if got { check(&tmp) } else { bail!(tr("下載的檔案不對")) });
    let newer = match built {
        Ok(new) => have.and_then(|e| check(&e).ok()).is_none_or(|old| new > old),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    if newer {
        std::fs::rename(&tmp, home.next())?;
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
    home.set_mark(|m| m.etag = etag);
    Ok(newer)
}

/// 官方簽過名、跑得起來。回傳建置時間
fn official(exe: &Path) -> anyhow::Result<i64> {
    ensure!(signer(exe).as_deref() == Some(SIGNER), tr("下載的檔案不是 Spotify 簽署的"));
    built(exe)
}

/// 問執行檔自己是什麼時候建的（Unix 秒）
fn built(exe: &Path) -> anyhow::Result<i64> {
    let out = Command::new(exe).arg("--version").stdin(Stdio::null()).creation_flags(CREATE_NO_WINDOW).output()?;
    parse_built(&String::from_utf8_lossy(&out.stdout)).context("讀不出 Soloist 的版本")
}

/// `soloist 2.1.1.14 build 1798178463 (20261225) …`
fn parse_built(s: &str) -> Option<i64> {
    s.split_whitespace().skip_while(|w| *w != "build").nth(1)?.parse().ok()
}

/// 簽章有效的話，是哪個組織簽的
fn signer(file: &Path) -> Option<String> {
    let wide: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: 結構照 API 規定填；`wide`、`info` 活到關掉狀態之後；憑證指標只在關掉狀態之前用
    unsafe {
        let mut info = WINTRUST_FILE_INFO { cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: PCWSTR(wide.as_ptr()), ..Default::default() };
        let mut data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &raw mut info },
            dwStateAction: WTD_STATEACTION_VERIFY,
            ..Default::default()
        };
        let mut what = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // 沒有視窗可以問人
        let nobody = HWND(HANDLE(-1isize as _).0);
        let ok = WinVerifyTrust(nobody, &mut what, (&raw mut data).cast()) == 0;
        let name = ok.then(|| {
            let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
            let sgnr = if prov.is_null() { return None } else { WTHelperGetProvSignerFromChain(prov, 0, false, 0) };
            let cert = if sgnr.is_null() { return None } else { WTHelperGetProvCertFromChain(sgnr, 0) };
            if cert.is_null() {
                return None;
            }
            let mut buf = [0u16; 256];
            let n = CertGetNameStringW((*cert).pCert, CERT_NAME_ATTR_TYPE, 0, Some(szOID_ORGANIZATION_NAME.0.cast()), Some(&mut buf)) as usize;
            Some(String::from_utf16_lossy(&buf[..n.saturating_sub(1)]))
        });
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(nobody, &mut what, (&raw mut data).cast());
        name.flatten()
    }
}

/// 測試用：`VITRO_SOLOIST_URL` 指到本機的檔案伺服器。抓回來的一樣要過簽章
fn url() -> String {
    std::env::var("VITRO_SOLOIST_URL").unwrap_or_else(|_| URL.into())
}

fn short(e: &anyhow::Error) -> String {
    e.to_string().chars().take(60).collect()
}

// ---------------------------- 換版 ----------------------------

/// 快到期就在背景抓新版。丟掉回傳的東西就停
pub fn watch(home: Home, shared: Arc<Shared>) -> Sender<()> {
    let (tx, rx) = channel();
    let _ = std::thread::Builder::new().name("solofresh".into()).spawn(move || {
        loop {
            let left = home.exe().and_then(|e| built(&e).ok()).map_or(i64::MAX, |b| b + LIFE - config::now_secs() as i64);
            let mut again = DAY as u64;
            if left < RENEW
                && let Err(e) = fetch(&home, &url(), &official, &|_, _| {})
            {
                crate::warn!("Soloist 新版抓不到：{e:#}");
                again = 3600;
                if left < NAG {
                    shared.toast(trf("內建播放快到期，新版抓不到：{0}", &[&short(&e)]));
                }
            }
            if !matches!(rx.recv_timeout(Duration::from_secs(again)), Err(RecvTimeoutError::Timeout)) {
                return;
            }
        }
    });
    tx
}

/// 已經過期：馬上抓。`stopped` 變成真就不等了
pub fn renew(home: &Home, stopped: &dyn Fn() -> bool) -> bool {
    let (tx, rx) = channel();
    let h = home.clone();
    std::thread::spawn(move || {
        let got = fetch(&h, &url(), &official, &|_, _| {}).unwrap_or_else(|e| {
            crate::warn!("Soloist 新版抓不到：{e:#}");
            false
        });
        let _ = tx.send(got);
    });
    while !stopped() {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Err(RecvTimeoutError::Timeout) => {}
            got => return got.unwrap_or(false),
        }
    }
    false
}

// ---------------------------- 精靈 ----------------------------

/// 設定好了沒（下載、金鑰、登入過）。順便把現況寫給精靈看
pub fn configured(cfg: &Config, paths: &Paths, shared: &Shared) -> bool {
    let home = Home::of(cfg, paths);
    let (exe, key) = (home.exe().is_some(), home.has_key());
    let mut v = lock(&shared.solo);
    (v.exe, v.key) = (exe, key);
    exe && key && home.paired()
}

/// 精靈的「下載」。金鑰已經有的話抓完直接開
pub fn install(cfg: &Config, paths: &Paths, shared: &Arc<Shared>, tx: &Sender<Cmd>) {
    {
        let mut v = lock(&shared.solo);
        if v.exe || v.loading.is_some() {
            return;
        }
        v.loading = Some(0);
        v.err.clear();
    }
    let (home, shared, tx) = (Home::of(cfg, paths), shared.clone(), tx.clone());
    std::thread::spawn(move || {
        let res = fetch(&home, &url(), &official, &|done, total| {
            lock(&shared.solo).loading = Some((done * 100).checked_div(total).unwrap_or(0).min(100) as u8);
        });
        if res.is_ok() {
            home.swap();
        }
        let mut v = lock(&shared.solo);
        v.loading = None;
        v.exe = home.exe().is_some();
        match res {
            Err(e) => {
                crate::warn!("Soloist 下載失敗：{e:#}");
                v.err = trf("下載失敗：{0}", &[&short(&e)]);
            }
            Ok(_) if !v.exe => v.err = tr("程式所在的資料夾不能寫入").into(),
            Ok(_) if v.key && v.wizard => {
                let _ = tx.send(Cmd::Builtin(true));
            }
            Ok(_) => {}
        }
    });
}

/// 金鑰的格式。官方只收一行、可見的 ASCII、不能有空白
pub fn valid_key(raw: &str) -> Option<String> {
    let k = raw.trim();
    ((1..=4096).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_graphic())).then(|| k.to_string())
}

/// 交給 Soloist 自己存（它要沒開著）。走標準輸入，金鑰才不會出現在行程的參數裡
pub fn save_key(cfg: &Config, paths: &Paths, shared: &Shared, key: &str) -> bool {
    let home = Home::of(cfg, paths);
    let res = (|| -> anyhow::Result<()> {
        let exe = home.exe().context(tr("先下載 Soloist"))?;
        let mut p = Command::new(exe)
            .args(["setup-api-key", "-D"])
            .arg(home.dir.join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        // 寫完就丟掉那一頭，它才知道沒有下文了
        let wrote = p.stdin.take().map(|mut i| writeln!(i, "{key}"));
        let st = p.wait()?;
        wrote.transpose()?;
        ensure!(st.success(), "{}", st.code().unwrap_or(-1));
        Ok(())
    })();
    let mut v = lock(&shared.solo);
    v.key = home.has_key();
    match res {
        Ok(()) => {
            v.err.clear();
            true
        }
        Err(e) => {
            crate::warn!("Soloist 金鑰存不進去：{e:#}");
            v.err = trf("金鑰存不進去：{0}", &[&short(&e)]);
            v.stage = SoloStage::Off;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::net::TcpListener;

    /// 不壓縮的 zip，只填讀的時候會看的欄位
    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut out, mut dir) = (Vec::new(), Vec::new());
        for (name, body) in files {
            let at = out.len() as u32;
            let mut h = [0u8; 30];
            h[..4].copy_from_slice(b"PK\x03\x04");
            h[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&h);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(body);
            let mut c = [0u8; 46];
            c[..4].copy_from_slice(b"PK\x01\x02");
            c[20..24].copy_from_slice(&(body.len() as u32).to_le_bytes());
            c[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
            c[42..46].copy_from_slice(&at.to_le_bytes());
            dir.extend_from_slice(&c);
            dir.extend_from_slice(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend_from_slice(&dir);
        let mut e = [0u8; 22];
        e[..4].copy_from_slice(b"PK\x05\x06");
        e[10..12].copy_from_slice(&(files.len() as u16).to_le_bytes());
        e[16..20].copy_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&e);
        out
    }

    /// 一直給同一份檔案；要求帶著一樣的 ETag 就回 304。回傳網址
    fn serve(etag: &'static str, body: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/s.zip", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut req = Vec::new();
                let mut b = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b) {
                        Ok(n) if n > 0 => req.extend_from_slice(&b[..n]),
                        _ => break,
                    }
                }
                if String::from_utf8_lossy(&req).contains(etag) {
                    let _ = s.write_all(b"HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n");
                } else {
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = s.write_all(&body);
                }
            }
        });
        url
    }

    /// 內容就是建置時間的假執行檔
    fn check(p: &Path) -> anyhow::Result<i64> {
        Ok(std::fs::read_to_string(p)?.parse()?)
    }

    fn home(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("vitro-solo-{name}-{}-{}", std::process::id(), rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        Home { dir }
    }

    fn now(h: &Home) -> String {
        std::fs::read_to_string(h.exe().unwrap()).unwrap()
    }

    #[test]
    fn 第一次下載裝在_app_裡_一樣的版本不重抓() {
        let h = home("a");
        let url = serve("\"e1\"", zip(&[("x/soloist.exe", b"100"), ("CHANGELOG.md", b"c"), ("evil.dll", b"d")]));
        let seen = Cell::new((0, 0));
        assert!(fetch(&h, &url, &check, &|d, t| seen.set((d, t))).unwrap());
        assert!(seen.get().0 > 0 && seen.get().0 == seen.get().1);
        assert!(h.exe().is_none(), "還沒換上去");
        assert!(h.swap() && now(&h) == "100" && h.exe().unwrap().parent().unwrap().ends_with("app"));
        assert!(!h.dir.join("app").join("evil.dll").exists(), "只拿要用的");
        assert!(!fetch(&h, &url, &|_| panic!("304 不該再檢查"), &|_, _| {}).unwrap());
        // 網站上換了標記但版本沒比較新
        let url = serve("\"e2\"", zip(&[("soloist.exe", b"100")]));
        assert!(!fetch(&h, &url, &check, &|_, _| {}).unwrap() && !h.swap());
        assert_eq!(h.mark().etag, "\"e2\"");
    }

    #[test]
    fn 新版先放旁邊_換上去起不來就換回舊的() {
        let h = home("b");
        // 執行檔直接放在資料夾裡的那種
        std::fs::write(h.dir.join(EXE), "100").unwrap();
        let url = serve("\"n\"", zip(&[("soloist.exe", b"200")]));
        assert!(fetch(&h, &url, &check, &|_, _| {}).unwrap() && now(&h) == "100");
        assert!(h.swap() && now(&h) == "200" && !h.swap());
        assert!(h.back() && now(&h) == "100" && !h.back());
        assert!(!fetch(&h, &url, &check, &|_, _| {}).unwrap(), "壞的那版不會再抓一次");
        // 換到一半被打斷
        std::fs::rename(h.dir.join(EXE), h.old()).unwrap();
        h.repair();
        assert_eq!(now(&h), "100");
        std::fs::write(h.old(), "50").unwrap();
        h.settle();
        assert!(h.paired() && !h.old().exists());
    }

    #[test]
    fn 檢查不過的不留下來() {
        let h = home("c");
        let url = serve("\"bad\"", zip(&[("soloist.exe", b"not signed")]));
        assert!(fetch(&h, &url, &check, &|_, _| {}).is_err());
        assert!(h.exe().is_none() && !h.next().exists() && !h.dir.join("app").join("soloist.part.exe").exists());
        assert!(h.mark().etag.is_empty(), "下次還要再試");
        let url = serve("\"empty\"", zip(&[("readme.txt", b"x")]));
        assert!(fetch(&h, &url, &check, &|_, _| {}).is_err());
    }

    #[test]
    fn 版本與金鑰的格式() {
        assert_eq!(parse_built("soloist 2.1.1.14 build 1798178463 (20261225) (gf827bc67b2)"), Some(1_798_178_463));
        assert_eq!(parse_built("soloist"), None);
        assert_eq!(valid_key("  abc-123\r\n").as_deref(), Some("abc-123"));
        assert!(valid_key("a b").is_none() && valid_key(" ").is_none() && valid_key("金鑰").is_none());
    }

    #[test]
    fn 沒簽名或別人簽的不收() {
        let h = home("d");
        let f = h.dir.join("x.exe");
        std::fs::write(&f, b"MZ").unwrap();
        assert!(signer(&f).is_none());
        // 微軟簽的：看得出是誰，但不是 Spotify
        let ms = Path::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe");
        if ms.exists() {
            assert_eq!(signer(ms).as_deref(), Some("Microsoft Corporation"));
            assert!(official(ms).is_err());
        }
    }
}
