// G1 (Korean IME): gpui-kit's single-line Input and multi-line Textarea, with every change logged, so composition
// (조합) bugs — lost or doubled jamo, Enter or blur mid-syllable, Backspace inside a syllable — show up as text.
//
// Two chat-style send boxes compare what the app does on Enter while a syllable is still being composed. On macOS the
// Enter event arrives before the IME commits the last syllable: A empties the box at once, B waits until the
// composition ends (`is_composing`). A leftover syllable in A after sending is the bug B is meant to avoid.
use std::time::Duration;

use gpui_kit::component::input::{self, Input, InputState, Textarea, TextareaState};
use gpui_kit::component::*;
use gpui_kit::*;

struct ImeSpike {
    send_a: Entity<InputState>,
    send_b: Entity<InputState>,
    area: Entity<TextareaState>,
    /// B got Enter mid-composition: send once the syllable is committed.
    pending_b: bool,
    sent: Vec<String>,
    log: Vec<String>,
    _subs: Vec<Subscription>,
}

impl ImeSpike {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let send_a = cx.new(|cx| InputState::new(window, cx).placeholder("A: Enter로 보내기 (바로 비움)"));
        let send_b = cx.new(|cx| InputState::new(window, cx).placeholder("B: Enter로 보내기 (글자 조합이 끝나면 비움)"));
        let area = cx.new(|cx| TextareaState::new(window, cx).placeholder("여러 줄 입력"));
        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&send_a, window, |this, state, event: &input::InputEvent, window, cx| {
            let (text, composing) = state.read_with(cx, |s, _| (s.value().to_string(), s.is_composing()));
            this.record("A", event, &text, composing, cx);
            if matches!(event, input::InputEvent::PressEnter { .. }) {
                this.send("A", text, cx);
                state.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }));
        subs.push(cx.subscribe_in(&send_b, window, |this, state, event: &input::InputEvent, window, cx| {
            let (text, composing) = state.read_with(cx, |s, _| (s.value().to_string(), s.is_composing()));
            this.record("B", event, &text, composing, cx);
            match event {
                input::InputEvent::PressEnter { .. } if composing => {
                    this.pending_b = true;
                    // If the IME never commits (the composition is cancelled), send what is there shortly after.
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(150)).await;
                        this.update_in(cx, |this, window, cx| this.flush_b(window, cx)).ok();
                    })
                    .detach();
                }
                input::InputEvent::PressEnter { .. } => {
                    this.pending_b = true;
                    this.flush_b(window, cx);
                }
                input::InputEvent::Change if this.pending_b && !composing => this.flush_b(window, cx),
                _ => {}
            }
        }));
        subs.push(cx.subscribe_in(&area, window, |this, state, event: &input::InputEvent, _window, cx| {
            let (text, composing) = state.read_with(cx, |s, _| (s.value().to_string(), s.is_composing()));
            this.record("area", event, &text, composing, cx);
        }));
        Self { send_a, send_b, area, pending_b: false, sent: Vec::new(), log: Vec::new(), _subs: subs }
    }

    fn flush_b(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pending_b || self.send_b.read(cx).is_composing() {
            return;
        }
        self.pending_b = false;
        let text = self.send_b.read(cx).value().to_string();
        self.send("B", text, cx);
        self.send_b.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn send(&mut self, name: &str, text: String, cx: &mut Context<Self>) {
        let entry = format!("{name} 보냄: {text:?}");
        eprintln!("{entry}");
        self.sent.push(entry);
        if self.sent.len() > 8 {
            self.sent.remove(0);
        }
        cx.notify();
    }

    fn record(&mut self, name: &str, event: &input::InputEvent, text: &str, composing: bool, cx: &mut Context<Self>) {
        let mark = if composing { " (조합 중)" } else { "" };
        let entry = match event {
            input::InputEvent::Change => format!("{name} change{mark}: {text:?}"),
            input::InputEvent::PressEnter { .. } => format!("{name} ENTER{mark}: {text:?}"),
            input::InputEvent::Focus => format!("{name} focus"),
            input::InputEvent::Blur => format!("{name} blur{mark}: {text:?}"),
        };
        eprintln!("{entry}");
        self.log.push(entry);
        if self.log.len() > 20 {
            self.log.remove(0);
        }
        cx.notify();
    }
}

impl Render for ImeSpike {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(div().text_sm().child(
                "A와 B에 각각 한글을 쓰고, 마지막 글자를 조합하는 중에(예: '가나다라'의 '라'가 아직 밑줄일 때) Enter를 눌러 보세요. \
                 보낸 뒤 칸에 글자가 남는지 봐 주세요. 한자 변환(option+Enter) 후보창 위치도요.",
            ))
            .child(Input::new(&self.send_a))
            .child(Input::new(&self.send_b))
            .child(
                v_flex()
                    .gap_1()
                    .text_sm()
                    .child(div().font_weight(FontWeight::BOLD).child("보낸 것"))
                    .children(self.sent.iter().map(|entry| div().child(entry.clone()))),
            )
            .child(Textarea::new(&self.area).h(px(120.)))
            .child(
                v_flex()
                    .gap_1()
                    .text_xs()
                    .children(self.log.iter().map(|entry| div().child(entry.clone()))),
            )
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(720.), px(720.)), cx))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            let view = cx.new(|cx| ImeSpike::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
    });
}
