//! The icons: gpui-kit's component set, and the few more the app draws (only those are embedded).

use std::borrow::Cow;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Baseline, Circle, ClipboardList, Download, Eraser, FileText, FileUp, FolderPlus, Folders, GraduationCap, GripVertical, Highlighter, Hourglass,
        Image, Library, Link, ListPlus, ListTree, Lock, MapPin, MessageCircle, MousePointer2, NotebookPen, Paperclip, PartyPopper, PenLine, Pencil,
        Pin, RotateCcw, RotateCcwClock, Save, Send, Shuffle, SquareDashed, SquareDashedMousePointer, SquarePen, StickyNote, Trash, Type, Upload, Zap,
    ]
);

/// Play, pause and stop drawn filled, as the web draws them (lucide's shapes with fill="currentColor"); the app's own
/// files, served beside the kit's icons.
const FILLED: [(&str, &[u8]); 3] = [
    ("icons/play-fill.svg", include_bytes!("../assets/icons/play-fill.svg")),
    ("icons/pause-fill.svg", include_bytes!("../assets/icons/pause-fill.svg")),
    ("icons/square-fill.svg", include_bytes!("../assets/icons/square-fill.svg")),
];

/// An icon where play, pause and stop (a media control, a stopped answer) are the filled ones; any other is the kit's.
pub fn media_icon(name: IconName) -> Icon {
    match name {
        IconName::Play => Icon::empty().path(FILLED[0].0),
        IconName::Pause => Icon::empty().path(FILLED[1].0),
        IconName::Square => Icon::empty().path(FILLED[2].0),
        other => Icon::new(other),
    }
}

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = FILLED.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.extend(FILLED.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| SharedString::from(*p)));
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
