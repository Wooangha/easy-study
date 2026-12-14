//! The icons: gpui-kit's component set, and the few more the app draws (only those are embedded).

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Baseline, Circle, Download, Eraser, Folders, GraduationCap, GripVertical, Highlighter, Hourglass, Image, Link, ListPlus, Lock, MapPin,
        MessageCircle, MousePointer2, NotebookPen, Paperclip, PenLine, Pin, RotateCcw, RotateCcwClock, Save, Send, SquareDashed, SquarePen, StickyNote,
        Type, Upload, Zap,
    ]
);

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
