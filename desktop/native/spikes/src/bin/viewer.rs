// G3 (viewer + ink): 81 slides in one continuous virtualized list, each with a dense page of handwriting (500 strokes),
// scrolled end to end and zoomed 1x→2x→0.5x by script, with the CPU time of every frame measured.
// SLIDES_DIR holds the slide images (s001.webp …), INK = paths (GPUI paths every frame) | raster (tiny-skia, once per
// slide size) | none. SPIKE_EXIT=1 quits after the script and prints the numbers; SPIKE_HOLD keeps the window.
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use es_spikes::frame_probe::FrameProbe;
use es_spikes::ink::{self, Stroke};
use es_spikes::lru_images::LruImageCache;
use gpui_kit::*;

const SLIDES: usize = 81;
const PAGES: usize = 9;
const STROKES: usize = 500;
const GAP: f32 = 12.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum InkMode {
    Paths,
    Raster,
    None,
}

struct Viewer {
    dir: PathBuf,
    pages: Arc<Vec<Vec<Stroke>>>,
    mode: InkMode,
    zoom: f32,
    scroll: UniformListScrollHandle,
    images: Option<Entity<LruImageCache>>,
    rasters: Rc<RefCell<HashMap<(usize, u32), Arc<RenderImage>>>>,
    raster_ms: Rc<RefCell<Vec<f64>>>,
    probe: FrameProbe,
    _task: Task<()>,
}

/// The process's memory in MB: resident set on Linux, physical footprint on macOS (GPU buffers included).
#[cfg(target_os = "linux")]
fn rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()))
        .unwrap_or(0.)
        / 1024.
}

#[cfg(not(target_os = "linux"))]
fn rss_mb() -> f64 {
    let out = std::process::Command::new("footprint").arg(std::process::id().to_string()).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    // "… Footprint: 123 MB (16384 bytes per page)"
    text.lines()
        .find_map(|l| l.split_once("Footprint:").map(|(_, rest)| rest.trim().to_string()))
        .and_then(|rest| {
            let mut parts = rest.split_whitespace();
            let n: f64 = parts.next()?.parse().ok()?;
            Some(match parts.next()? {
                "GB" => n * 1024.,
                "KB" => n / 1024.,
                _ => n,
            })
        })
        .unwrap_or(0.)
}

impl Viewer {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dir = PathBuf::from(std::env::var("SLIDES_DIR").expect("SLIDES_DIR"));
        let mode = match std::env::var("INK").as_deref() {
            Ok("raster") => InkMode::Raster,
            Ok("none") => InkMode::None,
            _ => InkMode::Paths,
        };
        let t = Instant::now();
        let pages = Arc::new((0..PAGES).map(|i| ink::page(i as u64 + 1, STROKES)).collect::<Vec<_>>());
        eprintln!("ink: {mode:?}, {PAGES} pages × {STROKES} strokes built in {:?}", t.elapsed());
        let exit = std::env::var("SPIKE_EXIT").is_ok();
        let hold = std::env::var("SPIKE_HOLD").is_ok();
        let task = cx.spawn_in(window, async move |this, cx| {
            let tick = Duration::from_millis(16);
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |this, _| {
                eprintln!("{} | rss {:.0} MB", this.probe.report("first screen"), rss_mb());
                this.probe.reset();
            });
            if hold {
                return;
            }
            // Scroll the whole deck at 80 px per frame (PASSES times, jumping back to the top in between).
            let passes: usize = std::env::var("PASSES").ok().and_then(|p| p.parse().ok()).unwrap_or(1);
            for pass in 0..passes {
            if pass > 0 {
                let _ = this.update(cx, |this, cx| {
                    this.scroll.0.borrow().base_handle.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                });
            }
            let start = Instant::now();
            let mut ticks = 0;
            loop {
                cx.background_executor().timer(tick).await;
                ticks += 1;
                let done = this
                    .update(cx, |this, cx| {
                        let handle = this.scroll.0.borrow().base_handle.clone();
                        let offset = handle.offset();
                        let max = handle.max_offset().y;
                        if max > px(0.) && -offset.y >= max {
                            return true;
                        }
                        handle.set_offset(point(offset.x, (offset.y - px(80.)).max(-max)));
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| {
                let secs = start.elapsed().as_secs_f64();
                eprintln!(
                    "{} | {ticks} ticks in {secs:.1} s | rss {:.0} MB",
                    this.probe.report("scroll 81 slides (80 px / tick)"),
                    rss_mb()
                );
                this.probe.reset();
            });
            }
            // Zoom 1x → 2x → 0.5x → 1x in small steps, one per frame, around the current slide.
            let steps: Vec<f32> = (0..=40)
                .map(|i| 1.0 + i as f32 * 0.025)
                .chain((0..=60).map(|i| 2.0 - i as f32 * 0.025))
                .chain((0..=20).map(|i| 0.5 + i as f32 * 0.025))
                .collect();
            for zoom in steps {
                cx.background_executor().timer(tick).await;
                let _ = this.update(cx, |this, cx| {
                    this.zoom = zoom;
                    cx.notify();
                });
            }
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                eprintln!("{} | rss {:.0} MB", this.probe.report("zoom 1→2→0.5→1x"), rss_mb());
                eprintln!(
                    "lru: {} loads, {} dropped",
                    es_spikes::lru_images::LOADS.load(std::sync::atomic::Ordering::Relaxed),
                    es_spikes::lru_images::DROPPED.load(std::sync::atomic::Ordering::Relaxed)
                );
                let raster = this.raster_ms.borrow();
                if !raster.is_empty() {
                    let total: f64 = raster.iter().sum();
                    let max = raster.iter().cloned().fold(0., f64::max);
                    eprintln!("raster: {} slide rasters, mean {:.1} ms, max {:.1} ms", raster.len(), total / raster.len() as f64, max);
                }
                if exit {
                    window.remove_window();
                    cx.quit();
                }
            });
        });
        Self {
            dir,
            pages,
            mode,
            zoom: 1.0,
            scroll: UniformListScrollHandle::new(),
            images: std::env::var("LRU").ok().map(|n| LruImageCache::new(n.parse().unwrap_or(20), cx)),
            rasters: Rc::default(),
            raster_ms: Rc::default(),
            probe: FrameProbe::default(),
            _task: task,
        }
    }

    fn slide(&self, ix: usize, width: Pixels, window: &Window) -> AnyElement {
        let height = width * (9. / 16.);
        let path = self.dir.join(format!("s{:03}.webp", ix + 1));
        let page = ix % PAGES;
        let ink: AnyElement = match self.mode {
            InkMode::None => div().into_any_element(),
            InkMode::Paths => {
                let pages = self.pages.clone();
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        for stroke in &pages[page] {
                            if let Some(path) = ink::gpui_path(stroke, bounds) {
                                window.paint_path(path, rgb(stroke.color));
                            }
                        }
                    },
                )
                .size_full()
                .into_any_element()
            }
            InkMode::Raster => {
                let scale = window.scale_factor();
                let (w, h) = ((f32::from(width) * scale) as u32, (f32::from(height) * scale) as u32);
                let image = self
                    .rasters
                    .borrow_mut()
                    .entry((page, w))
                    .or_insert_with(|| {
                        let t = Instant::now();
                        let image = ink::raster(&self.pages[page], w, h);
                        self.raster_ms.borrow_mut().push(t.elapsed().as_secs_f64() * 1000.);
                        image
                    })
                    .clone();
                img(image).size_full().into_any_element()
            }
        };
        div()
            .pb(px(GAP))
            .child(
                div()
                    .relative()
                    .w(width)
                    .h(height)
                    .bg(white())
                    .shadow_sm()
                    .child(img(path).size_full())
                    .child(div().absolute().top_0().left_0().size_full().child(ink)),
            )
            .into_any_element()
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.probe.begin();
        let width = (window.viewport_size().width - px(2. * GAP)) * self.zoom;
        let list = uniform_list(
                    "slides",
                    SLIDES,
                    cx.processor(move |this, range: std::ops::Range<usize>, window, _cx| {
                        range.map(|ix| this.slide(ix, width, window)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .p(px(GAP))
                .size_full();
        let body = match &self.images {
            Some(cache) => image_cache(cache.clone()).size_full().child(list).into_any_element(),
            None => list.into_any_element(),
        };
        div().size_full().bg(rgb(0xe5e7eb)).child(body).child(self.probe.end())
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(900.), px(900.)), cx))),
            focus: false,
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Viewer::new(window, cx))).detach_and_log_err(cx);
    });
}
