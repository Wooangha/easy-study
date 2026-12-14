//! 새 버전 올리기 (DESIGN §28): a lecture's PDF replaced by a new version. The lecture menu picks the PDF; the 새 버전
//! 확인 dialog uploads it, follows its conversion and shows how the new slides continue the old ones
//! (es_core::versions: the counts, the changed slides old → new, the new and the removed ones, what sits on the
//! removed); 적용 swaps the deck and the remembered slide follows it; 취소, Esc or a click outside drops the upload.
//! After a swap the viewer shows the banner (viewer.rs) with 되돌리기 (Workspace::undo_version).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use es_api::{ApiError, Client, DocMeta, VersionPlan, slide_path};
use es_core::versions::{PlanView, old_to_new_of, plan_view, remap_remembered};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::workspace::{Load, Screen, Workspace};

/// How often the conversion is asked about (web: 800 ms).
const POLL: Duration = Duration::from_millis(800);
const DIALOG_WIDTH: f32 = 640.;
/// A changed slide's two thumbnails, and the new / removed ones.
const CHANGE_THUMB: f32 = 128.;
/// The web's .version-grid: four columns of 142 px in the 600 px body.
const GRID_THUMB: f32 = 142.;

pub enum Phase {
    Uploading,
    /// Converting: slides rendered so far, of `page_count` (0 until the PDF is open).
    Processing { progress: u32, page_count: u32 },
    Ready { created_at: String, plan: Box<VersionPlan>, view: Box<PlanView> },
    Failed(String),
}

/// The 새 버전 확인 dialog's content.
pub struct NewVersion {
    pub doc: DocMeta,
    pub file_name: String,
    pub phase: Phase,
    pub applying: bool,
    pub apply_error: Option<String>,
    /// Applied or dropped: nothing more to poll or drop.
    pub done: bool,
    client: Arc<Client>,
    workspace: WeakEntity<Workspace>,
    dialog: Option<DialogId>,
    scroll: ScrollHandle,
}

impl NewVersion {
    /// Uploads the PDF, then asks how its conversion goes until the plan is there (or it failed).
    fn start(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (client, doc_id, name) = (self.client.clone(), self.doc.id.clone(), self.file_name.clone());
        cx.spawn_in(window, async move |this, cx| {
            let uploaded = cx
                .background_executor()
                .spawn({
                    let (client, doc_id) = (client.clone(), doc_id.clone());
                    async move {
                        let pdf = std::fs::read(&path).map_err(|e| e.to_string())?;
                        client.upload_next_version(&doc_id, pdf, &name).map_err(|e| e.to_string())
                    }
                })
                .await;
            let mut info = match uploaded {
                Ok(info) => info,
                Err(e) => {
                    let _ = this.update(cx, |this, cx| this.fail((es_i18n::msg().versions.failed)(&e), cx));
                    return;
                }
            };
            loop {
                let Ok(done) = this.update(cx, |this, cx| {
                    if this.done {
                        // Closed while it was on its way: what arrived goes too.
                        drop_next(&this.client, &this.doc.id, cx);
                        return true;
                    }
                    this.take(info.clone(), cx)
                }) else {
                    return;
                };
                if done {
                    return;
                }
                cx.background_executor().timer(POLL).await;
                let (client, doc_id) = (client.clone(), doc_id.clone());
                match cx.background_executor().spawn(async move { client.next_version(&doc_id) }).await {
                    Ok(next) => info = next,
                    Err(e) => {
                        let gone = matches!(e, ApiError::Status { status: 404, .. });
                        let text = if gone { es_i18n::msg().versions.gone.to_string() } else { (es_i18n::msg().versions.failed)(&e.to_string()) };
                        let _ = this.update(cx, |this, cx| this.fail(text, cx));
                        return;
                    }
                }
            }
        })
        .detach();
    }

    /// The new version as the server has it; true when there is nothing more to wait for.
    fn take(&mut self, info: es_api::NextVersionInfo, cx: &mut Context<Self>) -> bool {
        let done = match (info.status.as_str(), info.plan) {
            ("ready", Some(plan)) => {
                let view = plan_view(&plan);
                self.phase = Phase::Ready { created_at: info.created_at, plan: Box::new(plan), view: Box::new(view) };
                true
            }
            ("error", _) => {
                self.phase = Phase::Failed((es_i18n::msg().versions.failed)(info.error.as_deref().unwrap_or_default()));
                true
            }
            _ => {
                self.phase = Phase::Processing { progress: info.progress, page_count: info.page_count };
                false
            }
        };
        cx.notify();
        done
    }

    fn fail(&mut self, text: String, cx: &mut Context<Self>) {
        if !self.done {
            self.phase = Phase::Failed(text);
            cx.notify();
        }
    }

    /// 취소, Esc, a click outside: the uploaded new version is dropped (not after it was applied).
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.done || self.applying {
            return;
        }
        self.done = true;
        drop_next(&self.client, &self.doc.id, cx);
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
        if let Some(id) = self.dialog {
            window.close_dialog_by_id(id, cx);
        }
    }

    /// 새 버전으로 바꾸기: the deck is swapped; a refusal (409: busy, the deck changed since) stays in the dialog.
    pub fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Ready { plan, .. } = &self.phase else { return };
        if self.applying || self.done {
            return;
        }
        self.applying = true;
        self.apply_error = None;
        let old_to_new = old_to_new_of(plan);
        let (client, doc_id) = (self.client.clone(), self.doc.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.apply_next_version(&doc_id) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.applying = false;
                match result {
                    Ok(meta) => {
                        this.done = true;
                        if let Some(id) = this.dialog {
                            window.close_dialog_by_id(id, cx);
                        }
                        let _ = this.workspace.update(cx, |w, cx| w.version_applied(meta, Some(&old_to_new), window, cx));
                    }
                    Err(e) => this.apply_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_body(&self, window: &Window, cx: &App) -> AnyElement {
        let (m, theme) = (&es_i18n::msg().versions, cx.theme());
        let progress = |bar: Progress, text: String| v_flex().gap_1().child(bar).child(div().text_sm().text_color(theme.muted_foreground).child(text));
        match &self.phase {
            Phase::Uploading => progress(Progress::new("version-progress").loading(true), m.uploading.into()).into_any_element(),
            Phase::Processing { page_count: 0, .. } => progress(Progress::new("version-progress").loading(true), m.analyzing.into()).into_any_element(),
            Phase::Processing { progress: done, page_count } => {
                let done = (*done).min(*page_count);
                progress(Progress::new("version-progress").value(done as f32 * 100. / *page_count as f32), (m.converting)(done, *page_count)).into_any_element()
            }
            Phase::Failed(text) => h_flex()
                .gap_2()
                .text_sm()
                .text_color(theme.danger)
                .child(Icon::new(IconName::TriangleAlert).small())
                .child(text.clone())
                .into_any_element(),
            Phase::Ready { created_at, view, .. } => {
                let max_h = (window.viewport_size().height * 0.6).max(px(160.));
                div()
                    .id("version-body")
                    .max_h(max_h)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(self.render_plan(view, created_at, cx))
                    .into_any_element()
            }
        }
    }

    fn render_plan(&self, view: &PlanView, created_at: &str, cx: &App) -> impl IntoElement {
        let (m, theme) = (&es_i18n::msg().versions, cx.theme());
        let t = crate::palette::tokens(cx);
        // The web's .version-chip: the count of each kind in its soft color.
        let chip = |text: String, bg: Hsla, fg: Hsla| {
            div().px(px(10.)).py(px(1.)).rounded_full().bg(bg).text_color(fg).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(text)
        };
        let ratio = if self.doc.aspect_ratio > 0. { self.doc.aspect_ratio as f32 } else { 16. / 9. };
        let thumb = |url: String, width: f32, faded: bool| {
            div()
                .flex_none()
                .w(px(width))
                .h(px((width / ratio).round()))
                .rounded(px(6.))
                .overflow_hidden()
                .border_1()
                .border_color(t.border)
                .bg(gpui::white())
                .when(faded, |t| t.opacity(0.6))
                .child(img(self.client.url(&url)).size_full().object_fit(ObjectFit::Contain))
        };
        let old = |n: u32, width: f32, faded: bool| thumb(slide_path::thumb(&self.doc.id, self.doc.deck_rev.unwrap_or(0), n), width, faded);
        let new = |n: u32, width: f32| thumb(slide_path::next_thumb(&self.doc.id, n, created_at), width, false);
        let caption = |n: u32| div().text_size(px(12.)).text_color(t.muted).child((m.page)(n));
        let heading = |text: &'static str| div().text_size(px(13.)).font_weight(FontWeight::BOLD).child(text);
        let grid = |slides: &[u32], removed: bool| {
            h_flex().flex_wrap().gap_2p5().items_start().children(slides.iter().map(|n| {
                let image = if removed { old(*n, GRID_THUMB, true) } else { new(*n, GRID_THUMB) };
                v_flex().gap_1().child(image).child(caption(*n))
            }))
        };
        let mut notes = Vec::new();
        if let Some((items, memos)) = view.kept_on_removed {
            notes.push((m.kept_on_removed)(items, memos));
        }
        if view.questions_moved > 0 {
            notes.push((m.questions_moved)(view.questions_moved));
        }
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(chip((m.same)(view.counts.same), t.surface_2, t.text_2))
                    .child(chip((m.changed)(view.counts.changed), t.warn_soft, t.warn))
                    .child(chip((m.added)(view.counts.added), t.ok_soft, t.ok))
                    .child(chip((m.removed)(view.counts.removed), t.danger_soft, t.danger)),
            )
            .when(view.unrelated, |c| {
                c.child(
                    h_flex()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(theme.warning.opacity(0.14))
                        .text_color(theme.warning)
                        .text_sm()
                        .child(Icon::new(IconName::TriangleAlert).small())
                        .child(m.unrelated),
                )
            })
            .when(view.unchanged, |c| c.child(div().text_sm().text_color(theme.muted_foreground).child(m.unchanged)))
            .when(!notes.is_empty(), |c| {
                c.child(v_flex().gap_0p5().text_sm().text_color(theme.muted_foreground).children(notes.into_iter().map(|n| format!("• {n}"))))
            })
            .when(!view.changed.is_empty(), |c| {
                c.child(
                    v_flex().gap_2().child(heading(m.changed_heading)).child(h_flex().flex_wrap().gap_x_4().gap_y_2p5().children(view.changed.iter().map(|ch| {
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(v_flex().gap_1().child(old(ch.from, CHANGE_THUMB, false)).child(caption(ch.from)))
                            .child(Icon::new(IconName::ArrowRight).small().text_color(theme.muted_foreground))
                            .child(
                                v_flex().gap_1().child(new(ch.slide, CHANGE_THUMB)).child(h_flex().gap_1p5().child(caption(ch.slide)).when(ch.moved, |c| {
                                    c.child(
                                        div()
                                            .px_1p5()
                                            .rounded_full()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .bg(theme.accent)
                                            .text_color(theme.accent_foreground)
                                            .child(m.moved),
                                    )
                                })),
                            )
                    }))),
                )
            })
            .when(!view.added.is_empty(), |c| c.child(v_flex().gap_2().child(heading(m.added_heading)).child(grid(&view.added, false))))
            .when(!view.removed.is_empty(), |c| c.child(v_flex().gap_2().child(heading(m.removed_heading)).child(grid(&view.removed, true))))
    }
}

impl Render for NewVersion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (m, common) = (&es_i18n::msg().versions, &es_i18n::msg().common);
        let theme = cx.theme().clone();
        let t = crate::palette::tokens(cx);
        let failed = matches!(self.phase, Phase::Failed(_));
        let ready = matches!(self.phase, Phase::Ready { .. });
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme.muted_foreground)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(format!("{} · {}", self.doc.title, self.file_name)),
            )
            .child(self.render_body(window, cx))
            .when_some(self.apply_error.clone(), |c, e| {
                c.child(h_flex().gap_2().text_sm().text_color(theme.danger).child(Icon::new(IconName::TriangleAlert).small()).child(e))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        // The web's .ghost-btn.
                        h_flex()
                            .id("version-cancel")
                            .h(px(30.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(t.border)
                            .bg(t.surface)
                            .text_size(px(13.))
                            .child(if failed { common.close } else { common.cancel })
                            .when(self.applying, |b| b.opacity(0.5))
                            .when(!self.applying, |b| {
                                b.cursor_pointer()
                                    .hover(move |s| s.bg(t.surface_2).border_color(t.border_strong))
                                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                            }),
                    )
                    .when(!failed, |c| {
                        let enabled = ready && !self.applying;
                        c.child(
                            // The web's .primary-btn.
                            h_flex()
                                .id("version-apply")
                                .h(px(35.))
                                .px(px(16.))
                                .rounded(px(8.))
                                .bg(t.accent)
                                .text_color(t.accent_contrast)
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if self.applying { m.applying } else { m.apply })
                                .when(!enabled, |b| b.opacity(0.5))
                                .when(enabled, |b| {
                                    b.cursor_pointer().hover(move |s| s.bg(t.accent_strong)).on_click(cx.listener(|this, _, window, cx| this.apply(window, cx)))
                                }),
                        )
                    }),
            )
    }
}

/// DELETE …/versions/next, in the background (idempotent: nothing to drop when the upload never arrived).
fn drop_next(client: &Arc<Client>, doc_id: &str, cx: &mut App) {
    let (client, doc_id) = (client.clone(), doc_id.to_string());
    cx.background_executor().spawn(async move { client.drop_next_version(&doc_id) }).detach();
}

impl Workspace {
    /// 새 버전 올리기 of a lecture menu: pick the PDF, then the dialog.
    pub fn pick_new_version(&mut self, doc_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(es_i18n::msg().versions.pick_pdf.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.new_version_from(&doc_id, path, window, cx));
        })
        .detach();
    }

    /// The 새 버전 확인 dialog for `path`, a new version of the lecture.
    pub fn new_version_from(&mut self, doc_id: &str, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<NewVersion>> {
        let doc = self.doc(doc_id)?.clone();
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !file_name.to_lowercase().ends_with(".pdf") || !path.is_file() {
            crate::toast::error((es_i18n::msg().organize.not_pdf)(&file_name), cx);
            return None;
        }
        let workspace = cx.entity().downgrade();
        let client = self.client.clone();
        let dialog = cx.new(|_| NewVersion {
            doc,
            file_name,
            phase: Phase::Uploading,
            applying: false,
            apply_error: None,
            done: false,
            client,
            workspace,
            dialog: None,
            scroll: ScrollHandle::new(),
        });
        dialog.update(cx, |d, cx| d.start(path, window, cx));
        let content = dialog.clone();
        let id = window.open_dialog(cx, move |d, _, _| {
            let closed = content.clone();
            // The web's .version-dialog: no ×, 20 px around (16 under the buttons).
            d.title(es_i18n::msg().versions.title)
                .close_button(false)
                .w(px(DIALOG_WIDTH))
                .px(px(20.))
                .pt(px(20.))
                .pb(px(16.))
                .child(content.clone())
                .on_close(move |_, _, cx| closed.update(cx, |d, cx| d.cancel(cx)))
        });
        dialog.update(cx, |d, _| d.dialog = Some(id));
        Some(dialog)
    }

    /// The deck was swapped (applied here, or undone): the lecture as the server has it now, the remembered slide
    /// carried into the new numbering (`old_to_new`; without it the number is kept), the open viewer showing it.
    pub fn version_applied(&mut self, meta: DocMeta, old_to_new: Option<&[Option<u32>]>, window: &mut Window, cx: &mut Context<Self>) {
        let rev = meta.deck_rev.unwrap_or(0);
        let stored = self.ui.get().slides.get(&meta.id).copied();
        let moved = match old_to_new {
            Some(map) => remap_remembered(stored, rev, map),
            None => stored.filter(|(_, at)| *at < rev).map(|(slide, _)| (slide.min(meta.page_count.max(1)), rev)),
        };
        if let Some((slide, rev)) = moved {
            self.ui.server().remember_slide(&meta.id, slide, rev);
            self.ui.save();
        }
        let open = matches!(&self.screen, Screen::Lecture(v) if v.read(cx).doc.id == meta.id);
        let (id, title) = (meta.id.clone(), meta.title.clone());
        if let Load::Ready(docs) = &mut self.lib.docs
            && let Some(doc) = docs.iter_mut().find(|d| d.id == meta.id)
        {
            *doc = meta;
        }
        if open {
            self.open_lecture(&id, window, cx);
        }
        if old_to_new.is_some() {
            crate::toast::success((es_i18n::msg().versions.applied)(&title), cx);
        }
        cx.notify();
    }

    /// 되돌리기 of the viewer's banner: after a question, the deck before the last new version comes back.
    pub fn undo_version(&mut self, doc_id: String, from_rev: u32, window: &mut Window, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().versions;
        let ws = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (ws, doc_id) = (ws.clone(), doc_id.clone());
            alert
                .title(m.undo_confirm_title)
                .description(m.undo_confirm_message)
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(m.undo)
                .ok_variant(ButtonVariant::Primary)
                .on_ok(move |_, window, cx| {
                    let doc_id = doc_id.clone();
                    let _ = ws.update(cx, |w, cx| {
                        let client = w.client.clone();
                        cx.spawn_in(window, async move |this, cx| {
                            let result = cx.background_executor().spawn(async move { client.undo_last_version(&doc_id, from_rev) }).await;
                            let _ = this.update_in(cx, |this, window, cx| match result {
                                Ok(meta) => {
                                    this.version_applied(meta, None, window, cx);
                                    crate::toast::success(m.undone_toast, cx);
                                }
                                Err(e) => crate::toast::error((m.undo_failed)(&e.to_string()), cx),
                            });
                        })
                        .detach();
                    });
                    true
                })
        });
    }
}
