// CPU time of a frame, measured from the root view's render() to the paint of a canvas placed as the root's last
// child (GPUI renders, lays out, prepaints and paints the whole tree in that order on the main thread), so it covers
// every element of the frame except the GPU's own work.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::*;

#[derive(Clone, Default)]
pub struct FrameProbe(Rc<RefCell<ProbeState>>);

#[derive(Default)]
struct ProbeState {
    start: Option<Instant>,
    frames: Vec<Duration>,
}

impl FrameProbe {
    /// Call first thing in the root view's render().
    pub fn begin(&self) {
        self.0.borrow_mut().start = Some(Instant::now());
    }

    /// The root's last child.
    pub fn end(&self) -> impl IntoElement {
        let probe = self.clone();
        canvas(
            |_, _, _| {},
            move |_, _, _, _| {
                let mut state = probe.0.borrow_mut();
                if let Some(start) = state.start.take() {
                    state.frames.push(start.elapsed());
                }
            },
        )
        .size_0()
    }

    pub fn report(&self, label: &str) -> String {
        let mut frames = self.0.borrow().frames.clone();
        if frames.is_empty() {
            return format!("{label}: no frames");
        }
        frames.sort();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let at = |p: f64| frames[((frames.len() - 1) as f64 * p).round() as usize];
        let over = frames.iter().filter(|d| ms(**d) > 8.0).count();
        format!(
            "{label}: {} frames, p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, max {:.2} ms, over 8 ms: {over}",
            frames.len(),
            ms(at(0.5)),
            ms(at(0.95)),
            ms(at(0.99)),
            ms(*frames.last().unwrap()),
        )
    }

    pub fn reset(&self) {
        self.0.borrow_mut().frames.clear();
    }
}
