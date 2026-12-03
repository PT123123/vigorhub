//! 生成「VigorHub」应用图标。**Rust 实现**（原来的 Python 版已删）。
//!
//! 图案：深色圆角方块 + 一条明亮的心电波形（青绿 → 蓝渐变 + 柔光），与深色 UI 呼应。
//!
//! 产物（写到 `<仓库根>/assets/`）：
//!   app.ico        多尺寸 ICO（≤128 用 32bpp DIB，256 用 PNG），供 build.rs 内嵌 exe
//!   icon-256.png   256px 预览图（README / 发布页用）
//!   tray.rgba      32x32 原始 RGBA，供托盘 include_bytes! 直接使用
//!
//! 用法：`cargo run --bin make_icon`（`just icon` 就是它）。
//!
//! PNG 编码用 flate2 的 zlib 流（`ZlibEncoder`），不依赖任何外部工具或脚本运行时：
//! 整条构建链路只需要 Rust 工具链。

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use flate2::write::ZlibEncoder;
use flate2::{Compression, Crc};

/// 输出到哪些尺寸。
const SIZES: [usize; 7] = [16, 24, 32, 48, 64, 128, 256];

// ---- 配色 ----
const BG_TOP: [i64; 3] = [0x1E, 0x2B, 0x45]; // 左上，深蓝
const BG_BOTTOM: [i64; 3] = [0x0B, 0x11, 0x1C]; // 右下，近黑
const EDGE: [i64; 3] = [0x54, 0x6B, 0x94]; // 圆角边框高光
const PULSE_A: [i64; 3] = [0x3E, 0xE0, 0xB0]; // 波形左端：青绿
const PULSE_B: [i64; 3] = [0x63, 0x9B, 0xFF]; // 波形右端：蓝

// ---- 心电图折线（归一化 0..1 坐标）----
const POLY: [(f64, f64); 9] = [
    (0.08, 0.52),
    (0.27, 0.52),
    (0.34, 0.42),
    (0.41, 0.52),
    (0.47, 0.52),
    (0.53, 0.25),
    (0.60, 0.77),
    (0.66, 0.52),
    (0.92, 0.52),
];

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// Python 的 `round()` 是「四舍六入五成双」（half to even），Rust 的 `f64::round`
/// 是「四舍五入 away from zero」。两者在 .5 上差 1，这里显式实现前者，
/// 以免换实现后图标每个通道差一个色阶。
fn pyround(v: f64) -> i64 {
    let floor = v.floor();
    let diff = v - floor;
    if diff > 0.5 {
        floor as i64 + 1
    } else if diff == 0.5 {
        // 落在正中：取偶数那个。
        if floor as i64 % 2 == 0 {
            floor as i64
        } else {
            floor as i64 + 1
        }
    } else {
        floor as i64
    }
}

fn lerp(a: [i64; 3], b: [i64; 3], t: f64) -> [i64; 3] {
    let mut out = [0i64; 3];
    for i in 0..3 {
        out[i] = pyround(a[i] as f64 + (b[i] - a[i]) as f64 * t);
    }
    out
}

fn mix(base: [i64; 3], over: [i64; 3], alpha: f64) -> [i64; 3] {
    let mut out = [0i64; 3];
    for i in 0..3 {
        out[i] = pyround(base[i] as f64 + (over[i] - base[i]) as f64 * alpha);
    }
    out
}

/// 单位正方形内、带 inset 边距的圆角矩形有向距离（负数在内部）。
fn sd_round_box(x: f64, y: f64, radius: f64, inset: f64) -> f64 {
    let half = 0.5 - inset;
    let qx = (x - 0.5).abs() - (half - radius);
    let qy = (y - 0.5).abs() - (half - radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

fn dist_segment(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let (vx, vy) = (bx - ax, by - ay);
    let (wx, wy) = (px - ax, py - ay);
    let denom = vx * vx + vy * vy;
    let t = if denom != 0.0 {
        clamp((wx * vx + wy * vy) / denom, 0.0, 1.0)
    } else {
        0.0
    };
    (px - (ax + t * vx)).hypot(py - (ay + t * vy))
}

fn pulse_distance(x: f64, y: f64) -> f64 {
    let mut best = 10.0;
    for i in 0..POLY.len() - 1 {
        let (ax, ay) = POLY[i];
        let (bx, by) = POLY[i + 1];
        let d = dist_segment(x, y, ax, ay, bx, by);
        if d < best {
            best = d;
        }
    }
    best
}

/// 渲染 size×size 的 RGBA 字节（straight alpha）。
fn render(size: usize) -> Vec<u8> {
    // 小尺寸线条加粗，避免 16px 下细到看不见
    let line_w = if size <= 24 {
        0.090
    } else if size <= 48 {
        0.072
    } else {
        0.058
    };
    let half = line_w / 2.0;
    let px = 1.0 / size as f64;
    let mut buf = Vec::with_capacity(size * size * 4);
    for iy in 0..size {
        let y = (iy as f64 + 0.5) * px;
        for ix in 0..size {
            let x = (ix as f64 + 0.5) * px;

            let d_box = sd_round_box(x, y, 0.22, 0.02);
            let cover = clamp(0.5 - d_box / px, 0.0, 1.0); // 边缘 1px 抗锯齿

            // 背景：左上 → 右下渐变
            let bg = lerp(BG_TOP, BG_BOTTOM, clamp((x + y) / 2.0, 0.0, 1.0));
            // 圆角内沿的一圈细高光
            let edge = clamp((0.020 - (d_box + 0.010).abs()) / px * 0.8, 0.0, 1.0);
            let mut rgb = mix(bg, EDGE, edge * 0.75);

            let d = pulse_distance(x, y);
            let pulse = lerp(PULSE_A, PULSE_B, clamp(x, 0.0, 1.0));
            // 柔光 + 实线（距离场做 1px 平滑）
            let glow = clamp((half + 0.055 - d) / px, 0.0, 1.0) * 0.20;
            let line = clamp((half - d) / px + 0.5, 0.0, 1.0);
            rgb = mix(rgb, pulse, glow * (1.0 - line));
            rgb = mix(rgb, pulse, line);

            buf.push(rgb[0] as u8);
            buf.push(rgb[1] as u8);
            buf.push(rgb[2] as u8);
            buf.push(pyround(cover * 255.0) as u8);
        }
    }
    buf
}

/// PNG 的一个 chunk：长度 + 类型 + 数据 + CRC32。
fn png_chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc = Crc::new();
    crc.update(tag);
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
    out
}

/// 编码一张 RGBA8 PNG（每行 filter=0，zlib 压缩）。
fn png_bytes(size: usize, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(size * (1 + size * 4));
    for y in 0..size {
        raw.push(0); // filter: None
        raw.extend_from_slice(&rgba[y * size * 4..(y + 1) * size * 4]);
    }
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
    enc.write_all(&raw).expect("写 PNG 原始数据失败");
    let idat = enc.finish().expect("压缩 PNG 数据失败");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(size as u32).to_be_bytes());
    ihdr.extend_from_slice(&(size as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8 位 RGBA，无交错

    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &idat));
    out.extend_from_slice(&png_chunk(b"IEND", b""));
    out
}

/// 32bpp DIB 图标条目：BITMAPINFOHEADER + bottom-up BGRA + 全 0 AND mask。
fn dib_bytes(size: usize, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(40 + size * size * 4 + size * 4);
    // BITMAPINFOHEADER（40 字节）
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // 高度含 AND mask
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bpp
    out.extend_from_slice(&0u32.to_le_bytes()); // compression
    out.extend_from_slice(&0u32.to_le_bytes()); // sizeimage
    out.extend_from_slice(&0i32.to_le_bytes()); // xppm
    out.extend_from_slice(&0i32.to_le_bytes()); // yppm
    out.extend_from_slice(&0u32.to_le_bytes()); // clrused
    out.extend_from_slice(&0u32.to_le_bytes()); // clrimportant
    // XOR 位图：自下而上、每像素 BGRA
    for y in (0..size).rev() {
        let row = &rgba[y * size * 4..(y + 1) * size * 4];
        for x in 0..size {
            let p = &row[x * 4..x * 4 + 4];
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    // AND mask：每行按 4 字节对齐，全 0
    let stride = ((size + 31) / 32) * 4;
    out.extend(std::iter::repeat(0u8).take(stride * size));
    out
}

/// 组装 ICO：entries = [(size, bytes)]，按尺寸升序，首个条目是默认图标。
fn build_ico(entries: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = icon
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * entries.len();
    let mut payload: Vec<u8> = Vec::new();
    for (size, data) in entries {
        let wh = if *size >= 256 { 0u8 } else { *size as u8 }; // ICO 里 0 表示 256
        out.extend_from_slice(&[wh, wh, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
        payload.extend_from_slice(data);
    }
    out.extend_from_slice(&payload);
    out
}

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets")
}

fn main() {
    let dir = assets_dir();
    fs::create_dir_all(&dir).expect("创建 assets 目录失败");

    let images: Vec<(usize, Vec<u8>)> = SIZES.iter().map(|&s| (s, render(s))).collect();
    let lookup = |s: usize| -> &Vec<u8> {
        images
            .iter()
            .find(|(k, _)| *k == s)
            .map(|(_, v)| v)
            .expect("尺寸齐备")
    };

    let mut entries: Vec<(usize, Vec<u8>)> = Vec::new();
    for s in SIZES {
        // 微软规范：小尺寸用 DIB，256 允许 PNG；混合写法兼容性最好
        let data = if s >= 256 {
            png_bytes(s, lookup(s))
        } else {
            dib_bytes(s, lookup(s))
        };
        entries.push((s, data));
    }

    fs::write(dir.join("app.ico"), build_ico(&entries)).expect("写 app.ico 失败");
    fs::write(dir.join("icon-256.png"), png_bytes(256, lookup(256))).expect("写 icon-256.png 失败");
    fs::write(dir.join("tray.rgba"), lookup(32)).expect("写 tray.rgba 失败");

    println!("generated:");
    for name in ["app.ico", "icon-256.png", "tray.rgba"] {
        let p = dir.join(name);
        let size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        println!("  {:<16} {:>7} bytes", name, size);
    }
    println!(
        "ico sizes: {}",
        SIZES
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyround_matches_python_half_to_even() {
        assert_eq!(pyround(0.5), 0);
        assert_eq!(pyround(1.5), 2);
        assert_eq!(pyround(2.5), 2);
        assert_eq!(pyround(3.5), 4);
        assert_eq!(pyround(-0.5), 0);
        assert_eq!(pyround(-1.5), -2);
        assert_eq!(pyround(-2.5), -2);
        assert_eq!(pyround(4.2), 4);
        assert_eq!(pyround(4.7), 5);
    }

    #[test]
    fn render_is_deterministic_and_sized() {
        let a = render(16);
        let b = render(16);
        assert_eq!(a.len(), 16 * 16 * 4);
        assert_eq!(a, b, "同样输入必须画出同样的图");
    }

    #[test]
    fn render_covers_the_canvas_with_transparent_corners() {
        // 左上角在圆角之外 → alpha 应为 0（图标是圆角方块，不是整块方图）。
        let img = render(32);
        assert_eq!(img[3], 0, "左上角应是透明的");
        // 中心应完全不透明。
        let c = ((16 * 32 + 16) * 4) as usize;
        assert_eq!(img[c + 3], 255, "中心应不透明");
    }

    #[test]
    fn png_has_valid_header_and_ihdr() {
        let img = render(16);
        let png = png_bytes(16, &img);
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
        // IHDR 紧跟签名：长度(4) + "IHDR"(4) + 宽高各 4 字节
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 16);
        assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 16);
        // 位深 8、颜色类型 6（RGBA）
        assert_eq!(png[24], 8);
        assert_eq!(png[25], 6);
    }

    #[test]
    fn dib_header_is_windows_icon_dib() {
        let img = render(32);
        let dib = dib_bytes(32, &img);
        assert_eq!(
            u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]),
            40,
            "biSize 应为 BITMAPINFOHEADER 的 40"
        );
        assert_eq!(
            i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]),
            32,
            "biWidth"
        );
        assert_eq!(
            i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]),
            64,
            "biHeight = 2 × 尺寸（含 AND mask）"
        );
        assert_eq!(
            u16::from_le_bytes([dib[14], dib[15]]),
            32,
            "biBitCount 应为 32"
        );
        // 40 头 + 32*32*4 像素 + 4 字节对齐的 AND mask 行
        let stride = ((32 + 31) / 32) * 4;
        assert_eq!(dib.len(), 40 + 32 * 32 * 4 + stride * 32);
    }

    #[test]
    fn ico_header_lists_every_size() {
        let img = render(16);
        let entries: Vec<(usize, Vec<u8>)> = SIZES
            .iter()
            .map(|&s| (s, dib_bytes(16, &img)))
            .collect();
        let ico = build_ico(&entries);
        assert_eq!(u16::from_le_bytes([ico[0], ico[1]]), 0);
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1, "type 必须是 icon");
        assert_eq!(
            u16::from_le_bytes([ico[4], ico[5]]),
            SIZES.len() as u16,
            "条目数应等于尺寸数"
        );
        // 256 那条在 ICO 里记成 0。
        let last = 6 + 16 * (SIZES.len() - 1);
        assert_eq!(ico[last], 0, "256 的宽高字段应写 0");
        assert_eq!(ico[last + 1], 0);
        // 目录里的偏移必须指向真实数据。
        let off = u32::from_le_bytes([
            ico[last + 12],
            ico[last + 13],
            ico[last + 14],
            ico[last + 15],
        ]) as usize;
        assert!(off < ico.len(), "条目偏移应落在文件内");
    }
}
