// G2 (markdown + math): a long Korean tutor answer — headings, lists, tables, code in several languages, inline and
// display math — streamed into gpui-kit's TextView in small chunks every 50 ms, the way chat answers arrive over SSE,
// with the CPU time of every frame measured. ES_TEX2SVG points at the MathJax helper (the stand-in for /api/math).
// SPIKE_EXIT=1 quits after the stream and a scroll pass and prints the numbers.
use std::time::Duration;

use es_spikes::frame_probe::FrameProbe;
use es_spikes::math::{self, DisplayMath, InlineMath};
use gpui_kit::component::text::{MarkdownExtensions, TextView, TextViewState};
use gpui_kit::component::*;
use gpui_kit::*;

const LANGS: [(&str, &str); 4] = [
    (
        "python",
        "def softmax(x):\n    e = np.exp(x - x.max())\n    return e / e.sum()  # 수치 안정성\n\nprint(softmax(np.array([1.0, 2.0, 3.0])))",
    ),
    (
        "c",
        "#include <stdio.h>\n\nint gcd(int a, int b) {\n    while (b != 0) { int t = a % b; a = b; b = t; }\n    return a;  // 유클리드 호제법\n}",
    ),
    (
        "java",
        "public class Node<T> {\n    T value;\n    Node<T> next;\n    Node(T value) { this.value = value; }  // 연결 리스트\n}",
    ),
    (
        "rust",
        "fn fib(n: u64) -> u64 {\n    let (mut a, mut b) = (0, 1);\n    for _ in 0..n { (a, b) = (b, a + b); }\n    a // 반복으로 O(n)\n}",
    ),
];

const INLINE: [&str; 6] = [
    "e^{i\\pi}+1=0",
    "O(n \\log n)",
    "\\nabla_\\theta J(\\theta)",
    "p(x \\mid \\theta)",
    "\\sigma(z)=\\frac{1}{1+e^{-z}}",
    "\\lambda_{\\max}",
];

const DISPLAY: [&str; 3] = [
    "\\sum_{k=1}^{n} k = \\frac{n(n+1)}{2}",
    "\\mathcal{L}(\\theta) = -\\frac{1}{N}\\sum_{i=1}^{N} \\left[ y_i \\log \\hat{y}_i + (1-y_i)\\log(1-\\hat{y}_i) \\right]",
    "A = \\begin{pmatrix} a_{11} & a_{12} \\\\ a_{21} & a_{22} \\end{pmatrix},\\quad \\det A = a_{11}a_{22}-a_{12}a_{21}",
];

fn sample() -> String {
    let mut out = String::from("# 7주차 정리: 최적화와 확률 모델\n\n");
    for i in 0..8 {
        let (lang, code) = LANGS[i % LANGS.len()];
        let a = INLINE[i % INLINE.len()];
        let b = INLINE[(i + 3) % INLINE.len()];
        let d = DISPLAY[i % DISPLAY.len()];
        out.push_str(&format!(
            "## {n}. 슬라이드 {s} 설명\n\n\
             이 슬라이드의 핵심은 ${a}$ 와 ${b}$ 의 관계예요. 강의에서 교수님이 **gradient descent** 를 설명할 때 \
             learning rate 를 너무 크게 잡으면 발산한다고 하셨는데, 이건 손실 함수의 곡률과 관련이 있어요. \
             아래 식을 보면 왜 그런지 바로 보여요.\n\n$$\n{d}\n$$\n\n\
             정리하면 다음과 같아요.\n\n\
             - 첫째, 수렴 속도는 조건수(condition number)에 달려 있어요.\n\
             - 둘째, *모멘텀* 을 쓰면 진동이 줄어요. 예를 들어 ${a}$ 처럼요.\n\
             - 셋째, 배치 크기가 작으면 `noise` 가 커지지만 일반화에는 도움이 되기도 해요.\n\n\
             | 방법 | 수렴 | 메모리 | 비고 |\n|---|---|---|---|\n\
             | SGD | 느림 | 적음 | 기본 |\n| Momentum | 보통 | 적음 | 진동 감소 |\n\
             | Adam | 빠름 | 2배 | 적응형 학습률 ${b}$ |\n\n\
             > 시험에 자주 나오는 부분: 슬라이드 {s}의 그림 {n}-{s} 을 꼭 다시 보세요.\n\n\
             예제 코드는 이래요.\n\n```{lang}\n{code}\n```\n\n\
             마지막으로, 이 개념은 다음 주 정규화(regularization) 와 이어지니 미리 ${a}$ 를 복습해 두면 좋아요.\n\n",
            n = i + 1,
            s = 10 + i * 3,
        ));
    }
    out
}

struct StreamSpike {
    state: Entity<TextViewState>,
    extensions: MarkdownExtensions,
    probe: FrameProbe,
    _task: Task<()>,
}

impl StreamSpike {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let helper = std::env::var("ES_TEX2SVG").expect("ES_TEX2SVG");
        let mut formulas: Vec<(String, bool)> = INLINE.iter().map(|t| (t.to_string(), false)).collect();
        formulas.extend(DISPLAY.iter().map(|t| (t.to_string(), true)));
        let cache = math::render_all(&helper, &formulas, cx.theme().foreground);
        eprintln!("math: {} of {} formulas as SVG", cache.len(), formulas.len());
        let extensions = MarkdownExtensions::default().plugin(InlineMath(cache.clone())).plugin(DisplayMath(cache));
        let state = cx.new(|cx| TextViewState::markdown("", cx).scrollable(true).selectable(true));
        let text = sample();
        eprintln!("answer: {} chars", text.chars().count());
        let exit = std::env::var("SPIKE_EXIT").is_ok();
        let task = cx.spawn_in(window, async move |this, cx| {
            let chars: Vec<char> = text.chars().collect();
            let chunk = if std::env::var("SPIKE_HOLD").is_ok() { chars.len().max(1) } else { 24 };
            for chunk in chars.chunks(chunk) {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let piece: String = chunk.iter().collect();
                let _ = this.update(cx, |this, cx| {
                    this.state.update(cx, |state, cx| state.push_str(&piece, cx));
                    cx.notify();
                });
            }
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, _| {
                eprintln!("{}", this.probe.report("streaming (24 chars / 50 ms)"));
                this.probe.reset();
            });
            if std::env::var("SPIKE_HOLD").is_ok() {
                // Leave the finished answer on screen, scrolled to `SPIKE_HOLD` pixels, for a screenshot.
                let offset: f32 = std::env::var("SPIKE_HOLD").unwrap().parse().unwrap_or(0.);
                let _ = this.update(cx, |this, cx| {
                    let list = this.state.read(cx).list_state().clone();
                    list.scroll_by(px(offset));
                    cx.notify();
                });
                eprintln!("READY");
                return;
            }
            // Scroll the finished answer top to bottom, one wheel-sized step per frame.
            for step in 0..240 {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let _ = this.update(cx, |this, cx| {
                    let list = this.state.read(cx).list_state().clone();
                    list.scroll_by(px(if step < 120 { 60. } else { -60. }));
                    cx.notify();
                });
            }
            let _ = this.update_in(cx, |this, window, cx| {
                eprintln!("{}", this.probe.report("scrolling (60 px / frame)"));
                if exit {
                    window.remove_window();
                    cx.quit();
                }
            });
        });
        Self { state, extensions, probe: FrameProbe::default(), _task: task }
    }
}

impl Render for StreamSpike {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.probe.begin();
        v_flex()
            .size_full()
            .p_4()
            .child(TextView::new(&self.state).markdown_extensions(self.extensions.clone()).flex_1())
            .child(self.probe.end())
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(820.), px(900.)), cx))),
            focus: false,
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            let view = cx.new(|cx| StreamSpike::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
    });
}
