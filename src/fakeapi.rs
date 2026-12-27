//! 測試用的假 Spotify：只聽本機，照給的規則回應，記下每個請求什麼時候到、什麼時候回完。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::{self, Config, Paths, Tokens};
use crate::spotify::Spotify;
use crate::sync::lock;

pub struct Reply {
    pub status: u16,
    pub body: String,
    pub delay_ms: u64,
}

pub fn ok(body: serde_json::Value) -> Reply {
    Reply { status: 200, body: body.to_string(), delay_ms: 0 }
}

pub fn status(status: u16) -> Reply {
    Reply { status, body: String::new(), delay_ms: 0 }
}

impl Reply {
    pub fn after(mut self, ms: u64) -> Self {
        self.delay_ms = ms;
        self
    }
}

#[derive(Clone, Debug)]
pub struct Req {
    /// 「GET /me/albums」，不含查詢字串
    pub what: String,
    pub body: String,
    pub at: Instant,
    pub done: Option<Instant>,
}

pub struct Fake {
    pub base: String,
    pub log: Arc<Mutex<Vec<Req>>>,
    pub paths: Paths,
}

type Rule = dyn Fn(&str, &str) -> Reply + Send + Sync;

impl Fake {
    /// `rule` 收「方法 路徑」與 Authorization 標頭
    pub fn new(rule: impl Fn(&str, &str) -> Reply + Send + Sync + 'static) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let log: Arc<Mutex<Vec<Req>>> = Arc::default();
        let (rule, out): (Arc<Rule>, _) = (Arc::new(rule), log.clone());
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (rule, out) = (rule.clone(), out.clone());
                std::thread::spawn(move || serve(s, &*rule, &out));
            }
        });
        let port = base.rsplit(':').next().unwrap();
        let dir = std::env::temp_dir().join(format!("vitro-fake-{}-{port}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = |n: &str| -> PathBuf { dir.join(n) };
        let paths = Paths {
            lyrics: f("lyrics"),
            config: f("config.json"),
            tokens: f("tokens.json"),
            albums: f("albums.json"),
            playlists: f("playlists.json"),
            resolved: f("resolved_albums.json"),
            tracks: f("tracks_cache.json"),
            cache: dir.clone(),
            data: dir.clone(),
        };
        Self { base, log, paths }
    }

    /// 已登入的用戶端。`left` 是權杖還有幾秒過期
    pub fn spotify(&self, left: f64) -> Spotify {
        let t = Tokens {
            access_token: "old".into(),
            refresh_token: "r0".into(),
            expires_at: config::now_secs() + left,
            scope: Some(config::SCOPES.into()),
        };
        config::write_json(&self.paths.tokens, &t).unwrap();
        Spotify::new(&Config::default(), self.paths.tokens.clone()).at(&self.base)
    }

    pub fn reqs(&self, what: &str) -> Vec<Req> {
        lock(&self.log).iter().filter(|r| r.what == what).cloned().collect()
    }
}

impl Drop for Fake {
    /// 逐一刪掉測試寫的檔，資料夾空了才刪得掉。工作執行緒可能還在收尾、會再寫一行紀錄，
    /// 所以多試幾次；真的刪不掉就算了
    fn drop(&mut self) {
        let p = &self.paths;
        for _ in 0..30 {
            for f in [&p.tokens, &p.albums, &p.playlists, &p.resolved, &p.tracks, &p.data.join("api_log.txt"), &p.data.join("smtc_lead.json"), &p.data.join("last_played.json"), &p.data.join("searches.json"), &p.data.join("soloist_volume.json")] {
                let _ = std::fs::remove_file(f);
            }
            std::thread::sleep(Duration::from_millis(50));
            if std::fs::remove_dir(&p.data).is_ok() {
                return;
            }
        }
    }
}

fn serve(s: TcpStream, rule: &Rule, log: &Mutex<Vec<Req>>) {
    let mut r = BufReader::new(s);
    let mut line = String::new();
    if r.read_line(&mut line).is_err() || line.is_empty() {
        return;
    }
    let mut it = line.split_whitespace();
    let (m, p) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
    let what = format!("{m} {}", p.split('?').next().unwrap_or(""));
    let (mut auth, mut len) = (String::new(), 0usize);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).is_err() || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            match k.to_ascii_lowercase().as_str() {
                "authorization" => auth = v.trim().to_string(),
                "content-length" => len = v.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    let mut body = vec![0; len];
    let _ = r.read_exact(&mut body);
    let body = String::from_utf8_lossy(&body).into_owned();
    let i = {
        let mut g = lock(log);
        g.push(Req { what: what.clone(), body, at: Instant::now(), done: None });
        g.len() - 1
    };
    let a = rule(&what, &auth);
    std::thread::sleep(Duration::from_millis(a.delay_ms));
    lock(log)[i].done = Some(Instant::now());
    let _ = write!(
        r.get_mut(),
        "HTTP/1.1 {} X\r\nRetry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        a.status,
        a.body.len(),
        a.body
    );
}

/// 等到 `f` 成立；五秒還沒有就算失敗
pub fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(5), "等不到：{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}
