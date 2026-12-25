//! 讀 zip。只用來拆下載回來的小壓縮檔，不值得多一個相依。

use std::io::Read;

use anyhow::{anyhow, bail};

/// 裡面的檔案一個一個交給 `f`（檔名不含資料夾, 解壓後的內容）
pub fn each(zip: &[u8], mut f: impl FnMut(&str, &mut dyn Read) -> anyhow::Result<()>) -> anyhow::Result<()> {
    let u16le = |i: usize| zip.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32le = |i: usize| zip.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let bad = || anyhow!("zip 壞了");
    let end = (0..zip.len().saturating_sub(21)).rev().find(|&i| zip[i..].starts_with(b"PK\x05\x06")).ok_or_else(bad)?;
    let count = u16le(end + 10).ok_or_else(bad)?;
    let mut p = u32le(end + 16).ok_or_else(bad)?;
    for _ in 0..count {
        if !zip.get(p..).is_some_and(|z| z.starts_with(b"PK\x01\x02")) {
            return Err(bad());
        }
        let method = u16le(p + 10).ok_or_else(bad)?;
        let size = u32le(p + 20).ok_or_else(bad)?;
        let (n, x, c) = (u16le(p + 28).ok_or_else(bad)?, u16le(p + 30).ok_or_else(bad)?, u16le(p + 32).ok_or_else(bad)?);
        let local = u32le(p + 42).ok_or_else(bad)?;
        let name = String::from_utf8_lossy(zip.get(p + 46..p + 46 + n).ok_or_else(bad)?).replace('\\', "/");
        p += 46 + n + x + c;
        let start = local + 30 + u16le(local + 26).ok_or_else(bad)? + u16le(local + 28).ok_or_else(bad)?;
        let mut raw = zip.get(start..start + size).ok_or_else(bad)?;
        let file = name.rsplit('/').next().unwrap_or("");
        match method {
            0 => f(file, &mut raw)?,
            8 => f(file, &mut flate2::read::DeflateDecoder::new(raw))?,
            m => bail!("zip 的壓縮法 {m}"),
        }
    }
    Ok(())
}
