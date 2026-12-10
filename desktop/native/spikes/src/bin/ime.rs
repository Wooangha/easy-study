// G1 (Korean IME): gpui-kit's single-line Input and multi-line Textarea side by side, with what each holds and
// every committed change logged, so composition (조합) bugs — lost or doubled jamo, Enter or blur mid-syllable,
// Backspace inside a syllable — show up as text, not just as a feeling.
use gpui_kit::component::input::{self, Input, InputState, Textarea, TextareaState};
use gpui_kit::component::*;
use gpui_kit::*;

struct ImeSpike {
    line: Entity<InputState>,
    area: Entity<TextareaState>,
    log: Vec<String>,
    _subs: Vec<Subscription>,
}

impl ImeSpike {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let line = cx.new(|cx| InputState::new(window, cx).placeholder("한 줄 입력 (Enter = 보내기)"));
        let area = cx.new(|cx| TextareaState::new(window, cx).placeholder("여러 줄 입력"));
        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&line, window, |this, state, event: &input::InputEvent, _window, cx| {
            let text = state.read(cx).value().to_string();
            this.record("line", event, text, cx);
        }));
        subs.push(cx.subscribe_in(&area, window, |this, state, event: &input::InputEvent, _window, cx| {
            let text = state.read(cx).value().to_string();
            this.record("area", event, text, cx);
        }));
        Self { line, area, log: Vec::new(), _subs: subs }
    }

    fn record(&mut self, name: &str, event: &input::InputEvent, text: String, cx: &mut Context<Self>) {
        {
            {
                let entry = match event {
                    input::InputEvent::Change => format!("{name} change: {text:?}"),
                    input::InputEvent::PressEnter { .. } => format!("{name} ENTER: {text:?}"),
                    input::InputEvent::Focus => format!("{name} focus"),
                    input::InputEvent::Blur => format!("{name} blur: {text:?}"),
                };
                eprintln!("{entry}");
                self.log.push(entry);
                if self.log.len() > 30 {
                    self.log.remove(0);
                }
                cx.notify();
            }
        }
    }
}

impl Render for ImeSpike {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .child("한글로 아무거나 써 보세요. 글자 조합 중에 Enter · Backspace · 다른 칸 클릭, 영어 섞어 쓰기, 한자 변환(option+Enter)까지."),
            )
            .child(Input::new(&self.line))
            .child(Textarea::new(&self.area).h(px(160.)))
            .child(
                v_flex()
                    .gap_1()
                    .text_sm()
                    .children(self.log.iter().map(|entry| div().child(entry.clone()))),
            )
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(720.), px(640.)), cx))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            let view = cx.new(|cx| ImeSpike::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
    });
}
