//! 内嵌 SVG 资源：界面图标随二进制一起发布，运行时不依赖磁盘上的文件。
//!
//! GPUI 会把 SVG 渲染成 alpha 遮罩，再用元素的 `text_color` 上色，所以 SVG 本身
//! 用什么颜色无所谓，形状（不透明描边）才是关键。选中态因此可以直接换色。

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let bytes: Option<&'static [u8]> = match path {
            "icons/logo.svg" => Some(&include_bytes!("../../assets/icons/logo.svg")[..]),
            "icons/sync.svg" => Some(&include_bytes!("../../assets/icons/sync.svg")[..]),
            "icons/overview.svg" => Some(&include_bytes!("../../assets/icons/overview.svg")[..]),
            "icons/chart.svg" => Some(&include_bytes!("../../assets/icons/chart.svg")[..]),
            "icons/training.svg" => Some(&include_bytes!("../../assets/icons/training.svg")[..]),
            "icons/band.svg" => Some(&include_bytes!("../../assets/icons/band.svg")[..]),
            "icons/usage.svg" => Some(&include_bytes!("../../assets/icons/usage.svg")[..]),
            "icons/lan.svg" => Some(&include_bytes!("../../assets/icons/lan.svg")[..]),
            "icons/log.svg" => Some(&include_bytes!("../../assets/icons/log.svg")[..]),
            "icons/report.svg" => Some(&include_bytes!("../../assets/icons/report.svg")[..]),
            "icons/settings.svg" => Some(&include_bytes!("../../assets/icons/settings.svg")[..]),
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
