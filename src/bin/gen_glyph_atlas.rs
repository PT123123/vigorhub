//! 构建期字形图集生成器（只在 Windows 开发机上运行一次）。
//!
//! 目的：把桌面卡片用到的全部字形预先栅格化成一张 8-bit alpha 图集，
//! 运行时 `vigorhub-widget.exe` 只需在 CPU 上把字形贴进 DIB，
//! 不再加载 dwrite.dll / 微软雅黑字体文件（这是私有内存 90MB 的主要来源）。
//!
//! 用法（在项目根目录）：
//!   cargo run --release --bin gen_glyph_atlas
//! 产物：`assets/glyph_atlas.bin`，提交进仓库；运行时用 include_bytes! 内联。
//!
//! 字符集维护：皮肤里新增中文文案后，必须把新字加进 `charset()` 并重跑本工具。
//! `src/glyph_atlas.rs` 的测试会检查所有静态文案字符是否都在图集里。

#![cfg(windows)]

use std::io::Write;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetDC, GetGlyphOutlineW, GetTextMetricsW,
    ReleaseDC, SelectObject, ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, FIXED, FW_BOLD, FW_NORMAL, GGO_GRAY8_BITMAP, GLYPHMETRICS, HGDIOBJ,
    MAT2, OUT_TT_PRECIS, TEXTMETRICW,
};

/// 与 widget_skins.rs 的 FONT_FAMILY 保持一致。
const FONT_FAMILY: &str = "Microsoft YaHei UI";
/// 皮肤里实际用到的全部字号（96dpi 逻辑像素）。
const SIZES: [i32; 6] = [8, 9, 10, 11, 12, 30];
/// 图集宽度：512 足够放下所有小字号字形；30px 的大字会换行。
const ATLAS_W: usize = 512;
/// 魔数 + 版本。
const MAGIC: &[u8; 4] = b"VHG1";
const VERSION: u32 = 1;

/// 图集里必须覆盖的字符。
///
/// 静态文案来自 widget_skins.rs 的 draw_fragment / draw_sleep；
/// 动态文案来自 hm() / night_range() / local_hhmm() / epoch_day_to_*()：
///   `11h39分`、`23:10 → 07:00`、`2026-12-03`、`12-03`、`48 天`、`—`。
/// ASCII 全量收进来的代价很小（几十个字形），顺便兜住未来新增的英文标签。
fn charset() -> Vec<char> {
    let mut v: Vec<char> = (' '..='~').collect();
    v.extend(
        "今日碎片昨晚睡眠近晚天起睡分—→：，。（）·／"
            .chars(),
    );
    v.sort_unstable();
    v.dedup();
    v
}

#[repr(C)]
#[derive(Clone, Copy)]
struct GlyphRec {
    ch: u32,
    advance: f32,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    bx: i16,
    by: i16,
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_i16(out: &mut Vec<u8>, v: i16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn main() {
    unsafe {
        let hdc = GetDC(None);
        let charset = charset();
        let ident = MAT2 {
            eM11: FIXED { fract: 0, value: 1 },
            eM12: FIXED { fract: 0, value: 0 },
            eM21: FIXED { fract: 0, value: 0 },
            eM22: FIXED { fract: 0, value: 1 },
        };
        let family: Vec<u16> = FONT_FAMILY.encode_utf16().chain(std::iter::once(0)).collect();

        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        put_u32(&mut out, VERSION);
        put_u32(&mut out, (SIZES.len() * 2) as u32); // (size, normal/bold) 组合数

        for &size in &SIZES {
            for &bold in &[false, true] {
                let font = CreateFontW(
                    -size,
                    0,
                    0,
                    0,
                    if bold {
                        FW_BOLD.0 as i32
                    } else {
                        FW_NORMAL.0 as i32
                    },
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_TT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    DEFAULT_PITCH.0 as u32,
                    PCWSTR(family.as_ptr()),
                );
                let old = SelectObject(hdc, HGDIOBJ(font.0));
                let mut tm = TEXTMETRICW::default();
                let _ = GetTextMetricsW(hdc, &mut tm);
                let baseline = tm.tmAscent.max(1);

                let mut glyphs: Vec<GlyphRec> = Vec::new();
                // 先把每行的原始像素取回来，再统一排版（行高取该字号最大字形高度）。
                // 先把每行的原始像素取回来，再统一排版（行高取该字号最大字形高度）。
                // GGO_GRAY8 的行距是 DWORD 对齐的，取数和写入都用 align4(bw)，
                // 保证两处一致（用两次 GetGlyphOutline 返回的字段混算会错位）。
                let mut raw: Vec<(char, Vec<u8>, GLYPHMETRICS)> = Vec::new();
                let mut row_h: usize = 1;
                for &ch in &charset {
                    // 注意：没传 GGO_GLYPH_INDEX 时 uChar 必须是 Unicode 码点，
                    // 不是 GetGlyphIndicesW 的 glyph index（传错会取到别的字形）。
                    let mut gm = GLYPHMETRICS::default();
                    let cb = GetGlyphOutlineW(
                        hdc,
                        ch as u32,
                        GGO_GRAY8_BITMAP,
                        &mut gm,
                        0,
                        None,
                        &ident,
                    );
                    let mut px = Vec::new();
                    if cb > 0 && cb != u32::MAX {
                        // 第一次探测拿到需要的字节数 cb，第二次取数时 GDI 会
                        // 同时重写 gm（blackbox/advance）。行距必须用「第二次
                        // 的 gmBlackBoxY + 第二次返回的字节数」推导；混用两次
                        // 的字段会让字形行错位（实测中文变竖线堆叠）。
                        px = vec![0u8; cb as usize];
                        let mut gm2 = GLYPHMETRICS::default();
                        let got = GetGlyphOutlineW(
                            hdc,
                            ch as u32,
                            GGO_GRAY8_BITMAP,
                            &mut gm2,
                            cb,
                            Some(px.as_mut_ptr().cast()),
                            &ident,
                        );
                        if got == u32::MAX {
                            px.clear();
                        } else {
                            gm = gm2;
                            // got 是实际写入字节数；按 gmBlackBoxY 均分行距。
                            let bh = gm.gmBlackBoxY as usize;
                            let stride = if bh > 0 {
                                (got as usize) / bh
                            } else {
                                got as usize
                            };
                            px.truncate(stride * bh);
                            // GGO_GRAY8 返回 0..=64，放大到 0..=255 的 alpha。
                            for b in &mut px {
                                *b = (*b * 4).min(255);
                            }
                        }
                    }
                    // GDI 对 `:` / `'` 这类点状字形会返回 cb=0（无轮廓数据），
                    // 但 gm 仍报 1x1 的 blackbox。补一个实心点：在 8~12px 字号下
                    // 与真实字形视觉等同，且比缺字（时间变成 "1234"）好得多。
                    if px.is_empty() && gm.gmBlackBoxX > 0 && gm.gmBlackBoxY > 0 {
                        let stride = (((gm.gmBlackBoxX + 3) / 4) * 4) as usize;
                        px = vec![255u8; stride * gm.gmBlackBoxY as usize];
                        eprintln!("solid dot fallback: size={size} bold={bold} ch={ch:?}");
                    }
                    if gm.gmBlackBoxY as usize > row_h {
                        row_h = gm.gmBlackBoxY as usize;
                    }
                    raw.push((ch, px, gm));
                }
                row_h += 2;

                let mut atlas = vec![0u8; ATLAS_W * ATLAS_W];
                let mut pen_x: usize = 1;
                let mut pen_y: usize = 1;
                for (ch, mut px, gm) in raw {
                    let bw = gm.gmBlackBoxX as usize;
                    let bh = gm.gmBlackBoxY as usize;
                    if bw > 0 && bh > 0 {
                        if pen_x + bw + 1 > ATLAS_W {
                            pen_x = 1;
                            pen_y += row_h;
                        }
                        if pen_y + bh > ATLAS_W {
                            panic!("atlas overflow at size {size}, char {ch:?}");
                        }
                        let stride = (((bw + 3) / 4) * 4) as usize;
                        let need = stride * bh;
                        if px.len() < need {
                            eprintln!("pad size={size} bold={bold} ch={ch:?} len={} need={need} bw={bw} bh={bh}", px.len());
                            px.resize(need, 0);
                        }
                        for y in 0..bh {
                            let src = &px[y * stride..y * stride + bw];
                            let dst = &mut atlas[(pen_y + y) * ATLAS_W + pen_x..];
                            dst[..bw].copy_from_slice(src);
                        }
                    }
                    glyphs.push(GlyphRec {
                        ch: ch as u32,
                        // advance 用 GDI 的 cell advance；空格等无轮廓字形也有正确值。
                        advance: gm.gmCellIncX as f32,
                        x: if bw == 0 { 0 } else { pen_x as u16 },
                        y: if bh == 0 { 0 } else { pen_y as u16 },
                        w: bw as u16,
                        h: bh as u16,
                        bx: gm.gmptGlyphOrigin.x as i16,
                        by: gm.gmptGlyphOrigin.y as i16,
                    });
                    if bw > 0 && bh > 0 {
                        pen_x += bw + 1;
                    }
                }

                // 写出：size / bold / baseline / glyph 数 / glyph 表 / 图集
                put_f32(&mut out, size as f32);
                put_u32(&mut out, bold as u32);
                put_f32(&mut out, baseline as f32);
                put_u32(&mut out, glyphs.len() as u32);
                put_u32(&mut out, ATLAS_W as u32);
                put_u32(&mut out, ATLAS_W as u32);
                for g in &glyphs {
                    put_u32(&mut out, g.ch);
                    put_f32(&mut out, g.advance);
                    put_u16(&mut out, g.x);
                    put_u16(&mut out, g.y);
                    put_u16(&mut out, g.w);
                    put_u16(&mut out, g.h);
                    put_i16(&mut out, g.bx);
                    put_i16(&mut out, g.by);
                }
                out.extend_from_slice(&atlas);
                eprintln!(
                    "generated: size={size} bold={bold} glyphs={} baseline={}",
                    glyphs.len(),
                    baseline
                );
                SelectObject(hdc, old);
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
        ReleaseDC(None, hdc);

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/glyph_atlas.bin");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(&out).unwrap();
        eprintln!(
            "wrote {} ({} bytes, {} fonts)",
            path.display(),
            out.len(),
            SIZES.len() * 2
        );
    }
}
