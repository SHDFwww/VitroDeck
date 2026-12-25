//! 畫一幀要一起傳的那幾樣東西。

use crate::gfx::{Gpu, Offscreen};
use crate::glass::Glass;
use crate::quad::QuadRenderer;
use crate::text::Text;

/// 各頁的 `render` 都要這五樣，收成一個參數。新的繪圖函式用這個，舊的改到哪一頁再換。
/// 裡面都是借用，呼叫時當場組一個；函式開頭拆開來用，各自才借得到
pub struct Canvas<'a> {
    pub gpu: &'a Gpu,
    pub target: &'a Offscreen,
    pub quads: &'a mut QuadRenderer,
    pub glass: &'a mut Glass,
    pub text: &'a mut Text,
}
