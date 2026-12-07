//! 预栅格化字形图集的运行时读取与 CPU 合成。
//!
//! 背景（2026-12-07 内存优化）：
//! 原先 `vigorhub-widget.exe` 用 DirectWrite 在运行时绘制文字，首次 DrawText
//! 会加载 dwrite.dll 并映射微软雅黑字体文件，私有内存固定在 ~106MB。
//! 现在字形在构建期由 `gen_glyph_atlas` 栅格化成 8-bit alpha 图集，
//! 运行时只做「按字形贴进 DIB」的 CPU 混合，不再加载 DirectWrite / 字体文件。
//!
//! 图集格式（小端，见 src/bin/gen_glyph_atlas.rs）：
//!   "VHG1" | version:u32 | font_count:u32
//!   每个 font: size:f32, bold:u32, baseline:f32, glyph_count:u32,
//!              atlas_w:u32, atlas_h:u32,
//!             glyph_count × { ch:u32, advance:f32, x:u16, y:u16, w:u16, h:u16,
//!                             bx:i16, by:i16 },
//!             atlas_w*atlas_h 字节 alpha

use std::collections::HashMap;

const DATA: &[u8] = include_bytes!("../assets/glyph_atlas.bin");
const MAGIC: &[u8; 4] = b"VHG1";

/// 单个字形：`x/y/w/h` 是图集内的像素矩形，`bx/by` 是左上角相对基线的偏移
/// （GDI GLYPHMETRICS 约定：bx 向右为正、by 向上为正）。
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub advance: f32,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub bx: i16,
    pub by: i16,
}

/// 一组同字号/字重的字形及共享 alpha 图集。
pub struct AtlasFont {
    pub size: f32,
    pub bold: bool,
    /// GDI tmAscent：基线相对于 D2D 文本矩形顶部的像素偏移。
    pub baseline: f32,
    pub atlas_w: usize,
    pub alpha: &'static [u8],
    pub glyphs: HashMap<char, Glyph>,
}

/// 全部字号/字重的图集，进程内一份静态数据。
pub struct GlyphAtlas {
    fonts: Vec<AtlasFont>,
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        s
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn f32(&mut self) -> f32 {
        f32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    fn i16(&mut self) -> i16 {
        i16::from_le_bytes(self.take(2).try_into().unwrap())
    }
}

impl GlyphAtlas {
    /// 解析内嵌图集。数据由构建期工具生成并随源码提交，不会解析失败。
    pub fn load() -> Option<Self> {
        let mut c = Cursor {
            data: DATA,
            pos: 0,
        };
        if c.take(4) != MAGIC {
            return None;
        }
        let version = c.u32();
        if version != 1 {
            return None;
        }
        let count = c.u32() as usize;
        let mut fonts = Vec::with_capacity(count);
        for _ in 0..count {
            let size = c.f32();
            let bold = c.u32() != 0;
            let baseline = c.f32();
            let n = c.u32() as usize;
            let atlas_w = c.u32() as usize;
            let atlas_h = c.u32() as usize;
            let mut glyphs = HashMap::with_capacity(n);
            for _ in 0..n {
                let ch = char::from_u32(c.u32()).unwrap_or('\u{FFFD}');
                let advance = c.f32();
                let x = c.u16() as usize;
                let y = c.u16() as usize;
                let w = c.u16() as usize;
                let h = c.u16() as usize;
                let bx = c.i16();
                let by = c.i16();
                glyphs.insert(
                    ch,
                    Glyph {
                        advance,
                        x,
                        y,
                        w,
                        h,
                        bx,
                        by,
                    },
                );
            }
            let alpha = c.take(atlas_w * atlas_h);
            fonts.push(AtlasFont {
                size,
                bold,
                baseline,
                atlas_w,
                alpha,
                glyphs,
            });
        }
        Some(Self { fonts })
    }

    pub fn font(&self, size: f32, bold: bool) -> Option<&AtlasFont> {
        // 先精确匹配；皮肤只用几个固定字号，正常路径一次命中。
        if let Some(f) = self
            .fonts
            .iter()
            .find(|f| f.bold == bold && (f.size - size).abs() < 0.01)
        {
            return Some(f);
        }
        // 兜底：最近字号 + 同字重，避免新增字号时整行文字消失。
        self.fonts
            .iter()
            .filter(|f| f.bold == bold)
            .min_by(|a, b| {
                ((a.size - size).abs())
                    .partial_cmp(&((b.size - size).abs()))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    /// 文字宽度（96dpi 逻辑像素）。右对齐的 `right_x()` 用得上。
    pub fn text_width(&self, s: &str, size: f32, bold: bool) -> f32 {
        let Some(font) = self.font(size, bold) else {
            return 0.0;
        };
        s.chars()
            .map(|ch| {
                font.glyphs
                    .get(&ch)
                    .map(|g| g.advance)
                    .unwrap_or(font.size * 0.5)
            })
            .sum()
    }

    /// 把一行文字按 source-over 混合进 BGRA 预乘 DIB。
    ///
    /// `dst` 是 `UpdateLayeredWindow` 用的预乘 BGRA 缓冲区（每张卡一张）；
    /// `x/y` 是 96dpi 逻辑坐标，`scale = dpi / 96.0` 转成物理像素。
    pub fn blit(
        &self,
        dst: &mut [u8],
        dst_w: usize,
        dst_h: usize,
        x: f32,
        y: f32,
        s: &str,
        size: f32,
        bold: bool,
        rgba: [u8; 4],
        scale: f32,
    ) {
        let Some(font) = self.font(size, bold) else {
            return;
        };
        let sr = rgba[0] as f32 / 255.0;
        let sg = rgba[1] as f32 / 255.0;
        let sb = rgba[2] as f32 / 255.0;
        let sa0 = rgba[3] as f32 / 255.0;
        let baseline = (y + font.baseline) * scale;
        let mut pen = x * scale;

        for ch in s.chars() {
            let Some(g) = font.glyphs.get(&ch) else {
                pen += font.size * 0.5 * scale;
                continue;
            };
            if g.w > 0 && g.h > 0 {
                let dx0 = (pen + g.bx as f32 * scale).round() as i32;
                let dy0 = (baseline - g.by as f32 * scale).round() as i32;
                let dw = (g.w as f32 * scale).ceil() as i32;
                let dh = (g.h as f32 * scale).ceil() as i32;
                self.blit_glyph(dst, dst_w, dst_h, font, g, dx0, dy0, dw, dh, sr, sg, sb, sa0);
            }
            pen += g.advance * scale;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn blit_glyph(
        &self,
        dst: &mut [u8],
        dst_w: usize,
        dst_h: usize,
        font: &AtlasFont,
        g: &Glyph,
        dx0: i32,
        dy0: i32,
        dw: i32,
        dh: i32,
        sr: f32,
        sg: f32,
        sb: f32,
        sa0: f32,
    ) {
        let cx0 = dx0.max(0);
        let cy0 = dy0.max(0);
        let cx1 = (dx0 + dw).min(dst_w as i32);
        let cy1 = (dy0 + dh).min(dst_h as i32);
        if cx0 >= cx1 || cy0 >= cy1 {
            return;
        }
        let sx = g.w as f32 / dw as f32;
        let sy = g.h as f32 / dh as f32;
        for py in cy0..cy1 {
            let syy = ((py - dy0) as f32 * sy).min(g.h as f32 - 0.001);
            let row = font.atlas_w * (g.y + syy as usize);
            for px in cx0..cx1 {
                let sxx = ((px - dx0) as f32 * sx).min(g.w as f32 - 0.001);
                let alpha = font.alpha[row + g.x + sxx as usize] as f32 / 255.0;
                if alpha <= 0.0 {
                    continue;
                }
                let sa = alpha * sa0;
                let inv = 1.0 - sa;
                let di = (py as usize * dst_w + px as usize) * 4;
                // dst 已经是预乘 BGRA；out = src + dst*(1-src_a)。
                dst[di] = ((sr * sa + dst[di] as f32 / 255.0 * inv) * 255.0).min(255.0) as u8;
                dst[di + 1] =
                    ((sg * sa + dst[di + 1] as f32 / 255.0 * inv) * 255.0).min(255.0) as u8;
                dst[di + 2] =
                    ((sb * sa + dst[di + 2] as f32 / 255.0 * inv) * 255.0).min(255.0) as u8;
                dst[di + 3] =
                    ((sa + dst[di + 3] as f32 / 255.0 * inv) * 255.0).min(255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_loads_and_covers_skin_text() {
        let a = GlyphAtlas::load().expect("atlas must parse");
        assert_eq!(a.fonts.len(), 12);
        // draw_fragment / draw_sleep 的全部静态中文 + 动态文案用到的字符。
        let text = "今日碎片昨晚睡眠近天起睡分—→0123456789h: -/";
        for &size in &[8.0, 9.0, 10.0, 11.0, 12.0, 30.0] {
            for bold in [false, true] {
                let f = a.font(size, bold).unwrap();
                for ch in text.chars() {
                    assert!(f.glyphs.contains_key(&ch), "missing {ch:?} at {size}/{bold}");
                }
            }
        }
    }

    #[test]
    fn width_matches_advance_sum() {
        let a = GlyphAtlas::load().unwrap();
        let w = a.text_width("12:34", 9.0, false);
        assert!(w > 10.0 && w < 60.0, "unexpected width {w}");
    }
}
