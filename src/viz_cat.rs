//! 視覺效果的 preset 分類。電腦版的 `viz.rs` 與 Android 版的替身（`plat/viz.rs`）共用，設定面板也用。

use crate::i18n::tr;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    All,
    /// 沒有逐像素著色器 —— MilkDrop 1 那一代的純網格變形
    Retro,
    /// 有著色器但不長
    Mid,
    /// 著色器長度在中位數以上
    Flashy,
    Fav,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            // 用語與順序照 web 版 viz.js 的 CATS，兩邊的設定面板講的是同一件事
            Category::All => tr("全部"),
            Category::Fav => tr("最愛"),
            Category::Retro => tr("復古"),
            Category::Mid => tr("經典"),
            Category::Flashy => tr("炫技"),
        }
    }
    pub fn next(self) -> Self {
        match self {
            Category::All => Category::Fav,
            Category::Fav => Category::Retro,
            Category::Retro => Category::Mid,
            Category::Mid => Category::Flashy,
            Category::Flashy => Category::All,
        }
    }
    pub(crate) fn parse(s: &str) -> Self {
        match s {
            "retro" => Category::Retro,
            "mid" => Category::Mid,
            "flashy" => Category::Flashy,
            "fav" => Category::Fav,
            _ => Category::All,
        }
    }
    /// 設定面板要從設定檔的字串反推目前是哪一個。
    pub fn parse_pub(s: &str) -> Self {
        Self::parse(s)
    }
    /// 倒著轉。設定面板的左右鍵與滾輪要用。
    pub fn prev(self) -> Self {
        match self {
            Category::All => Category::Flashy,
            Category::Fav => Category::All,
            Category::Retro => Category::Fav,
            Category::Mid => Category::Retro,
            Category::Flashy => Category::Mid,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Category::All => "all",
            Category::Retro => "retro",
            Category::Mid => "mid",
            Category::Flashy => "flashy",
            Category::Fav => "fav",
        }
    }
}
