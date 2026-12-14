//! The native app's language (DESIGN §27): the operating system's, read once per launch — the first of the user's
//! preferred languages the app has (Korean or English), English when the OS names only others, Korean when it names
//! none (shared/i18n.ts pickLang). Ported from the Tauri shell (desktop/src-tauri/src/i18n.rs).
//!
//! Texts: one `Texts` value per language, ko.rs (the reference) and en.rs: a text missing in one of them is a compile
//! error. A text with values is a function (`fn(&str) -> String`, …), so each language builds its own sentence. Read
//! them where they are used (`es_i18n::msg().server.starting`). Not translated: log lines, names (easy-study,
//! Node.js, commands, environment variables, file names).
//!
//! Tests run in Korean, like the web client's and the server's (`with_lang` switches one thread).

mod en;
mod ko;

/// A language of the app (shared/i18n.ts `Lang`). To add one: a variant here, a match arm in `of_tag`, `id` and
/// `texts`, and a <id>.rs with every text (the compiler lists what is missing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ko,
    En,
}

impl Lang {
    /// The id the server and the web client use ("ko", "en": shared/i18n.ts).
    pub fn id(self) -> &'static str {
        match self {
            Lang::Ko => "ko",
            Lang::En => "en",
        }
    }

    /// The language of a BCP 47 tag or a POSIX locale name ("ko-KR", "en_US.UTF-8", "ko"), if the app has it.
    pub fn of_tag(tag: &str) -> Option<Lang> {
        let lower = tag.trim().to_ascii_lowercase();
        match lower.split(['-', '_', '.', '@', ';']).next().unwrap_or_default() {
            "ko" => Some(Lang::Ko),
            "en" => Some(Lang::En),
            _ => None,
        }
    }
}

pub const ALL: [Lang; 2] = [Lang::Ko, Lang::En];
/// When the OS names no language at all.
pub const DEFAULT: Lang = Lang::Ko;
/// When it names only languages the app does not have.
pub const FALLBACK: Lang = Lang::En;

/// The language for the user's languages, most preferred first (shared/i18n.ts pickLang).
pub fn pick(tags: &[String]) -> Lang {
    let real: Vec<&str> = tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty() && *t != "*").collect();
    real.iter().find_map(|t| Lang::of_tag(t)).unwrap_or(if real.is_empty() { DEFAULT } else { FALLBACK })
}

/// The texts of the app's language.
pub fn msg() -> &'static Texts {
    texts(lang())
}

pub fn texts(lang: Lang) -> &'static Texts {
    match lang {
        Lang::Ko => &ko::TEXTS,
        Lang::En => &en::TEXTS,
    }
}

// ---------------------------------------------------------------------------------------------------------
// The OS's language, or a thread's own (tests)
// ---------------------------------------------------------------------------------------------------------

static DETECTED: std::sync::OnceLock<(Lang, Vec<String>)> = std::sync::OnceLock::new();

thread_local! {
    static THREAD_LANG: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

fn detected() -> &'static (Lang, Vec<String>) {
    DETECTED.get_or_init(|| {
        // Tests (of this crate and the ones using it) run in Korean whatever the computer's language is.
        if cfg!(test) || std::env::var_os("RUST_TEST_THREADS").is_some() || is_test_binary() {
            return (DEFAULT, Vec::new());
        }
        let tags = os_languages();
        (pick(&tags), tags)
    })
}

/// A `cargo test` binary: <name>-<16 hex digits> (target/<profile>/deps, or since cargo's new build folder
/// target/<profile>/build/<package>/<hash>/out). The app's own binary is `easy-study`.
fn is_test_binary() -> bool {
    std::env::current_exe().ok().and_then(|exe| exe.file_stem().map(|s| s.to_string_lossy().into_owned())).is_some_and(|stem| is_test_name(&stem))
}

fn is_test_name(stem: &str) -> bool {
    stem.rsplit_once('-').is_some_and(|(name, hash)| !name.is_empty() && hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The app's language: this thread's (`with_lang`), else the OS's, read once.
pub fn lang() -> Lang {
    THREAD_LANG.with(|l| l.get()).unwrap_or_else(|| detected().0)
}

/// Runs `f` with the app in `lang` (this thread only).
pub fn with_lang<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    let before = THREAD_LANG.with(|l| l.replace(Some(lang)));
    let result = f();
    THREAD_LANG.with(|l| l.set(before));
    result
}

/// For shell.log: the language and what the OS said ("en (en-US, ja-JP)").
pub fn describe() -> String {
    let (lang, tags) = detected();
    let shown: Vec<&str> = tags.iter().take(4).map(String::as_str).collect();
    format!("{} ({})", lang.id(), if shown.is_empty() { "none".to_string() } else { shown.join(", ") })
}

/// macOS: the user's preferred languages (System Settings › General › Language & Region, or the app's own language
/// there), most preferred first.
#[cfg(target_os = "macos")]
fn os_languages() -> Vec<String> {
    use std::ffi::{CStr, c_char, c_void};
    type CFIndex = isize;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> CFIndex;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: CFIndex) -> *const c_void;
        fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: CFIndex, encoding: u32) -> u8;
        fn CFRelease(cf: *const c_void);
    }
    const UTF8: u32 = 0x0800_0100; // kCFStringEncodingUTF8
    let mut tags = Vec::new();
    // SAFETY: CoreFoundation's documented use. The array is owned here (a Copy function) and released once; its
    // elements are CFStrings it keeps alive until then; the buffer is NUL-terminated by CFStringGetCString on success.
    unsafe {
        let array = CFLocaleCopyPreferredLanguages();
        if array.is_null() {
            return tags;
        }
        for i in 0..CFArrayGetCount(array) {
            let tag = CFArrayGetValueAtIndex(array, i);
            let mut buffer = [0 as c_char; 128];
            if !tag.is_null() && CFStringGetCString(tag, buffer.as_mut_ptr(), buffer.len() as CFIndex, UTF8) != 0 {
                tags.push(CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned());
            }
        }
        CFRelease(array);
    }
    tags
}

/// Windows: the user's preferred UI languages, most preferred first.
#[cfg(windows)]
fn os_languages() -> Vec<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, buffer: *mut u16, size: *mut u32) -> i32;
    }
    const MUI_LANGUAGE_NAME: u32 = 0x8;
    let (mut count, mut size) = (0u32, 0u32);
    // SAFETY: the documented two calls: the size first (a null buffer), then a buffer of that many UTF-16 units,
    // which receives NUL-separated names ending in an empty one.
    unsafe {
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut size) == 0 || size == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u16; size as usize];
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut size) == 0 {
            return Vec::new();
        }
        buffer.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }
}

/// Linux and the other Unixes: LANGUAGE (a colon-separated list, ignored when the locale is C), then LC_ALL,
/// LC_MESSAGES, LANG. No locale at all is C (English).
#[cfg(not(any(target_os = "macos", windows)))]
fn os_languages() -> Vec<String> {
    locale_languages(|name| std::env::var(name).ok())
}

/// The language tags of a POSIX environment (`var` reads a variable).
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn locale_languages(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let set = |name: &str| var(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let locale = set("LC_ALL").or_else(|| set("LC_MESSAGES")).or_else(|| set("LANG")).unwrap_or_else(|| "C".into());
    let c = locale == "C" || locale == "POSIX" || locale.starts_with("C.");
    let mut tags: Vec<String> = Vec::new();
    if !c {
        tags.extend(set("LANGUAGE").iter().flat_map(|l| l.split(':')).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string));
    }
    tags.push(locale);
    tags
}

// ---------------------------------------------------------------------------------------------------------
// The texts
// ---------------------------------------------------------------------------------------------------------

pub struct Texts {
    pub common: Common,
    /// The start screen: where the server runs (DESIGN §19).
    pub chooser: Chooser,
    /// The library folder of the local server.
    pub library: Library,
    /// The remembered connection at launch.
    pub launch: Launch,
    /// The bundled server.
    pub server: Server,
    /// "다른 컴퓨터에 연결": the address and the probe.
    pub remote: Remote,
    /// The window once connected.
    pub main: Main,
    /// The library: courses, groups, units (섹션) and lectures (DESIGN §18).
    pub org: Org,
    /// Organising the library: new, rename, delete, move, upload.
    pub organize: Organize,
    /// The top bar's lecture picker (⌘K).
    pub picker: Picker,
    /// A lecture's slides.
    pub viewer: Viewer,
    /// 새 버전 올리기 (DESIGN §28): the lecture menu entry, the 새 버전 확인 dialog, the viewer's banner and badges.
    pub versions: Versions,
    /// The 정리본 (digest) panel (DESIGN §11).
    pub digest: Digest,
    /// The LLM a session or digest runs on.
    pub llm: Llm,
    /// The settings dialog (⌘,).
    /// The chat (채팅 tab, DESIGN §5).
    pub chat: Chat,
    pub attach: Attach,
    pub settings: Settings,
    /// 필기 on the slides (DESIGN §25, §29): the tools, the selection, the store's notices.
    pub annot: Annot,
    /// The 메모 tab of the side panel (DESIGN §25): every memo of the lecture, searched and filtered.
    pub memos: Memos,
    /// Recording a lecture (DESIGN §22): the 녹음 tab, the recorder bar and strip, speech recognition, the transcript,
    /// playback.
    pub recording: Recording,
    /// In-app updates (DESIGN §24): the banner over the window, 설정 › 정보, the menu.
    pub update: Update,
    /// Dates.
    pub format: Format,
}

pub struct Update {
    // What went wrong (es_update::Problem): never an error's own text (paths, user names).
    pub network: &'static str,
    pub no_file: &'static str,
    pub signature: &'static str,
    pub wrong_file: &'static str,
    pub mac_permission: &'static str,
    pub appimage_permission: &'static str,
    pub installer: &'static str,
    pub other: &'static str,
    // Why this copy updates from the release page (es_update::Reason), or not at all (a trial build).
    pub reason_move_app: &'static str,
    pub reason_extracted: &'static str,
    pub reason_deb: &'static str,
    pub reason_rpm: &'static str,
    pub reason_arch: &'static str,
    pub reason_installer: &'static str,
    pub reason_dev: &'static str,
    pub reason_trial: &'static str,
    /// 설정 › 정보's row and its controls.
    pub title: &'static str,
    pub check: &'static str,
    /// The app menu's entry.
    pub menu_check: &'static str,
    pub auto_check: &'static str,
    pub install_restart: &'static str,
    pub later: &'static str,
    pub open_download: &'static str,
    pub release_notes: &'static str,
    // The state, in the banner and in 설정.
    pub checking: &'static str,
    pub not_checked: &'static str,
    /// (this version)
    pub latest: fn(&str) -> String,
    /// (found version, this version)
    pub available: fn(&str, &str) -> String,
    /// (percent, when the size is known)
    pub downloading: fn(Option<u32>) -> String,
    /// (version)
    pub downloaded: fn(&str) -> String,
    /// (version)
    pub installing: fn(&str) -> String,
    /// (text)
    pub could_not_check: fn(&str) -> String,
    pub failed: fn(&str) -> String,
    /// (this version) The install of the last launch did not take.
    pub did_not_take: fn(&str) -> String,
    /// (this version) The first launch after an update.
    pub updated: fn(&str) -> String,
    /// macOS, after an update: the microphone permission may be asked again (a new signature).
    pub mac_mic_hint: &'static str,
    /// Before an install that would stop an answer or an upload.
    pub confirm_title: &'static str,
    pub busy_warning: &'static str,
    /// No install while a recording runs (the audio would stop).
    pub blocked_recording: &'static str,
    /// (why it waits) The download is kept for later.
    pub kept_download: fn(&str) -> String,
}

pub struct Common {
    pub ok: &'static str,
    pub cancel: &'static str,
    pub close: &'static str,
    pub copy: &'static str,
    pub rename: &'static str,
    pub connect: &'static str,
    pub retry: &'static str,
    /// A request the server did not answer (web common.api.cannotConnect).
    pub cannot_connect: &'static str,
    pub no_resource_dir: fn(&str) -> String,
    pub no_node: fn(&str) -> String,
    pub exit_code: fn(i32) -> String,
    pub exit_signal: fn(i32) -> String,
    pub exit_unknown: &'static str,
}

pub struct Chooser {
    pub sub: &'static str,
    pub local_title: &'static str,
    pub local_hint: &'static str,
    pub library_label: &'static str,
    pub library_default: &'static str,
    pub library_custom: &'static str,
    pub library_from_env: &'static str,
    pub pick_library: &'static str,
    pub use_default: &'static str,
    pub use_this_folder: &'static str,
    pub open_folder: &'static str,
    pub remote_title: &'static str,
    pub remote_hint: &'static str,
    pub address: &'static str,
    pub code: &'static str,
    pub code_placeholder: &'static str,
    pub remote_help: &'static str,
    pub remember: &'static str,
    pub remember_hint: &'static str,
    pub running: &'static str,
    pub checking: &'static str,
    pub connecting: &'static str,
    pub log_summary: &'static str,
    pub log_file: fn(&str) -> String,
    pub settings: &'static str,
    pub theme: &'static str,
    pub theme_system: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub version: fn(&str) -> String,
    /// Where the connection is changed later; {key} is the shortcut.
    pub footer: fn(&str) -> String,
}

pub struct Library {
    pub pick_title: &'static str,
    pub unreadable: fn(&str) -> String,
    pub not_a_library: fn(&str) -> String,
    pub from_env: fn(&str) -> String,
    pub not_a_folder: fn(&str) -> String,
    pub not_writable: fn(&str, &str) -> String,
    pub changed_stopping: &'static str,
    pub changed: &'static str,
}

pub struct Launch {
    pub crashed: &'static str,
    pub connecting: fn(&str) -> String,
    pub saved_failed: fn(&str) -> String,
}

pub struct Server {
    pub starting: &'static str,
    pub no_entry: fn(&str) -> String,
    pub no_library: fn(&str, &str) -> String,
    pub spawn_failed: fn(&str, &str) -> String,
    pub not_ready: fn(u64) -> String,
    pub exited: fn(&str) -> String,
    pub not_started: fn(&str) -> String,
    /// The server answers but is older than this app (no `api` in its health answer, or a lower one).
    pub too_old: fn(&str, &str) -> String,
}

pub struct Remote {
    pub enter_address: fn(&str) -> String,
    pub bad_address: fn(&str) -> String,
    pub http_only: &'static str,
    pub no_host: fn(&str) -> String,
    pub no_credentials: &'static str,
    pub unresolved: fn(&str) -> String,
    pub unresolved_short: fn(&str) -> String,
    pub public_http: fn(&str) -> String,
    pub receive_failed: fn(&str, u16, &str) -> String,
    pub connect_failed: fn(&str, u16) -> String,
    pub local_network: &'static str,
    pub not_https: fn(&str, u16, &str) -> String,
    pub untrusted: fn(&str, &str) -> String,
    pub tls_failed: fn(&str, u16, &str) -> String,
    pub redirected: fn(&str, &str) -> String,
    pub not_easy_study: fn(&str, u16) -> String,
    pub code_needed: &'static str,
    pub code_wrong: &'static str,
}

pub struct Main {
    pub change_connection: &'static str,
    pub connected_local: &'static str,
    pub connected_remote: fn(&str) -> String,
    pub lectures: fn(usize) -> String,
    pub no_lectures: &'static str,
    pub loading: &'static str,
    pub load_failed: fn(&str) -> String,
    pub show_side: &'static str,
    pub hide_side: &'static str,
    /// The top bar's 노트 파일 (the lecture's STUDY_NOTES.md) and the course's COURSE.md, opened with the system's app.
    pub notes_file: &'static str,
    pub open_notes: &'static str,
    pub no_notes_yet: &'static str,
    pub course_file_title: &'static str,
    pub open_file_failed: fn(&str) -> String,
}

pub struct Org {
    pub courses: &'static str,
    pub uncategorized: &'static str,
    pub lecture_count: fn(usize) -> String,
    /// What a group holds: its groups (when any) and the courses in it at any depth.
    pub group_contents: fn(usize, usize) -> String,
    pub group_empty: &'static str,
    pub slide_count: fn(u32) -> String,
    pub uploaded_on: fn(&str) -> String,
    pub converting: &'static str,
    pub failed: &'static str,
    pub processing_error: &'static str,
    pub converting_slides: fn(u32, u32) -> String,
    pub analyzing_pdf: &'static str,
    pub digest_ready: &'static str,
    pub digest_running: &'static str,
    pub digest_partial: &'static str,
    pub course_empty: &'static str,
    pub unit_empty: &'static str,
    pub uncategorized_empty: &'static str,
    pub no_docs_yet: &'static str,
    pub course_hint: &'static str,
    pub load_failed: fn(&str) -> String,
    pub layout_failed: fn(&str) -> String,
    pub back_to_library: &'static str,
    /// The course's badges beside its lecture count: digests made / lectures, then what is under way.
    pub summary_digests: fn(usize, usize) -> String,
    pub summary_running: fn(usize) -> String,
    pub summary_converting: fn(usize) -> String,
    pub summary_failed: fn(usize) -> String,
    pub summary_uploading: fn(usize) -> String,
    /// Before the library folder, under the shelf.
    pub stored_at: &'static str,
}

pub struct Picker {
    pub placeholder: &'static str,
    pub no_docs: &'static str,
    /// The button's tooltip, with the shortcut.
    pub button_title: fn(&str) -> String,
    pub prev_title: fn(&str) -> String,
    pub next_title: fn(&str) -> String,
    pub no_prev: &'static str,
    pub no_next: &'static str,
    pub search_placeholder: &'static str,
    pub recent: &'static str,
    pub courses: &'static str,
    pub all_lectures: &'static str,
    pub results: fn(usize) -> String,
    pub no_results: &'static str,
    pub converting: fn(u32) -> String,
    pub failed: &'static str,
    /// Where the lecture was left on this device.
    pub left_at: fn(u32, u32) -> String,
    pub add_pdf: &'static str,
    pub add_pdf_to: fn(&str) -> String,
}

pub struct Versions {
    pub menu: &'static str,
    /// What 새 버전 올리기 takes.
    pub menu_hint: &'static str,
    pub pick_pdf: &'static str,
    pub title: &'static str,
    pub uploading: &'static str,
    pub analyzing: &'static str,
    pub converting: fn(u32, u32) -> String,
    pub same: fn(usize) -> String,
    pub changed: fn(usize) -> String,
    pub added: fn(usize) -> String,
    pub removed: fn(usize) -> String,
    pub unchanged: &'static str,
    pub changed_heading: &'static str,
    pub added_heading: &'static str,
    pub removed_heading: &'static str,
    /// A changed slide that was elsewhere in the order.
    pub moved: &'static str,
    pub page: fn(u32) -> String,
    /// What sits on the removed slides (only the non-zero counts are named): 필기 items, memos.
    pub kept_on_removed: fn(u32, u32) -> String,
    pub questions_moved: fn(u32) -> String,
    pub unrelated: &'static str,
    pub apply: &'static str,
    pub applying: &'static str,
    pub gone: &'static str,
    pub failed: fn(&str) -> String,
    pub applied: fn(&str) -> String,
    /// The viewer's banner after a swap.
    pub banner_applied: &'static str,
    pub banner_undone: &'static str,
    pub banner_changed: fn(usize) -> String,
    pub banner_added: fn(usize) -> String,
    pub banner_removed: fn(usize) -> String,
    pub prev: &'static str,
    pub next: &'static str,
    pub undo: &'static str,
    pub dismiss: &'static str,
    pub undo_confirm_title: &'static str,
    pub undo_confirm_message: &'static str,
    pub undone_toast: &'static str,
    pub undo_failed: fn(&str) -> String,
    pub badge_changed: &'static str,
    pub badge_added: &'static str,
}

pub struct Organize {
    pub add_course: &'static str,
    pub add_group: &'static str,
    pub upload_pdf: &'static str,
    pub add_lecture: &'static str,
    pub create: &'static str,
    pub new_course_name: &'static str,
    pub new_group_name: &'static str,
    pub new_unit_name: &'static str,
    pub name_keys: &'static str,
    pub group_add_course: &'static str,
    pub group_add_group: &'static str,
    pub rename: &'static str,
    pub delete: &'static str,
    pub delete_group: &'static str,
    pub delete_course: &'static str,
    pub add_unit: &'static str,
    pub delete_unit: &'static str,
    pub move_to_course: &'static str,
    pub remove_from_course: &'static str,
    pub move_to_unit: &'static str,
    pub remove_from_unit: &'static str,
    /// The menu items' hints (dimmed after the label, the web's PopoverMenu): where a lecture goes.
    pub remove_from_unit_hint: &'static str,
    pub remove_from_course_hint: &'static str,
    /// A lecture's 녹음 파일 올리기, and what it takes.
    pub upload_recording: &'static str,
    pub upload_recording_hint: &'static str,
    /// A course's 정리본 N개 만들기 (its ready lectures with none), and which.
    pub make_digests: fn(usize) -> String,
    pub make_digests_hint: &'static str,
    pub delete_course_title: fn(&str) -> String,
    pub delete_course_kept: fn(usize) -> String,
    pub delete_course_empty: &'static str,
    pub delete_group_title: fn(&str) -> String,
    /// Groups and courses that stay where the group was.
    pub delete_group_kept: fn(usize, usize) -> String,
    pub delete_group_empty: &'static str,
    pub delete_unit_title: fn(&str) -> String,
    /// Its lectures, and the section above that takes them (None: they go above the first section).
    pub delete_unit_kept: fn(usize, Option<&str>) -> String,
    pub delete_lecture_title: fn(&str) -> String,
    pub delete_lecture_message: &'static str,
    /// A change refused because it was made from stale data, still after the lists were loaded again.
    pub conflict: &'static str,
    /// What failed ("과목을 옮기지 못해 원래대로 되돌렸어요") and why.
    pub failed: fn(&str, &str) -> String,
    pub fail: OrganizeFailed,
    pub gone: OrganizeGone,
    pub uploading: fn(&str) -> String,
    pub upload_failed: fn(&str, &str) -> String,
    pub not_pdf: fn(&str) -> String,
    pub pick_pdfs: &'static str,
    pub drop_here: fn(&str) -> String,
}

/// web/src/i18n shell.organizer.failed, and the lecture's own.
pub struct OrganizeFailed {
    pub uncategorize_lecture: &'static str,
    pub move_lecture: &'static str,
    pub move_course: &'static str,
    pub move_group: &'static str,
    pub rename_course: &'static str,
    pub rename_group: &'static str,
    pub delete_course: &'static str,
    pub delete_group: &'static str,
    pub create_course: &'static str,
    pub create_group: &'static str,
    pub move_unit: &'static str,
    pub create_unit: &'static str,
    pub rename_unit: &'static str,
    pub delete_unit: &'static str,
    pub refresh: &'static str,
    pub rename_lecture: &'static str,
    pub delete_lecture: &'static str,
}

pub struct OrganizeGone {
    pub target_course: &'static str,
    pub course: &'static str,
    pub target_group: &'static str,
    pub group: &'static str,
    pub unit: &'static str,
}

pub struct Viewer {
    /// The zoom button at "fit width".
    pub fit: &'static str,
    pub fit_title: &'static str,
    pub zoom_out_title: &'static str,
    pub zoom_in_title: &'static str,
    /// The toolbar's one-line hint, per tool (hint_draw: the tool's name, whether it makes things with a click).
    pub hint_select: &'static str,
    pub hint_marquee: &'static str,
    pub hint_pen: &'static str,
    pub hint_eraser: &'static str,
    pub hint_draw: fn(&str, bool) -> String,
    /// The hint's tooltip: the keyboard.
    pub keyboard_title: &'static str,
    /// The ⋯ 필기 button (필기 hidden: its other label), its tooltip.
    pub layer_button: &'static str,
    pub layer_button_hidden: &'static str,
    pub layer_title: &'static str,
}

pub struct Annot {
    // 질문 표시 (viewer.markers).
    /// A question sent with attachments only.
    pub marker_no_text: &'static str,
    pub marker_title: fn(usize) -> String,
    pub marker_more: fn(usize) -> String,
    /// The tooltip's last line: a click goes to the question, a right-click hides the marker.
    pub marker_hint: &'static str,
    /// The item menu: the questions asked with the selected item.
    pub item_questions_title: fn(usize) -> String,
    /// The tools, in es_core::annotations::Tool::ALL order (select, marquee, pen, eraser, highlight, textHighlight,
    /// rect, ellipse, text, memo).
    pub tools: [&'static str; 10],
    /// Their tooltips, same order.
    pub tool_titles: [&'static str; 10],
    /// The toolbar's group: 필기 도구.
    pub group: &'static str,
    /// The colors: yellow, green, pink, blue, black, red (shared/types.ts AnnotationColor).
    pub colors: [&'static str; 6],
    pub color_title: fn(&str) -> String,
    pub ink_color_title: fn(&str) -> String,
    /// shared/types.ts INK_WIDTHS, in that order.
    pub ink_widths: [&'static str; 3],
    pub ink_width_title: fn(&str) -> String,
    pub undo_title: &'static str,
    pub redo_title: &'static str,
    pub undone: &'static str,
    pub redone: &'static str,
    /// 필기 보기 / 숨기기.
    pub show_layer: &'static str,
    pub hide_layer: &'static str,
    /// A slide whose writes failed.
    pub unsaved: &'static str,
    pub unsaved_title: &'static str,
    pub conflict_reloaded: &'static str,
    pub too_many_items: fn(usize) -> String,
    pub too_many_hidden: &'static str,
    pub too_much_on_slide: &'static str,
    pub save_failed: fn(&str) -> String,
    /// 텍스트 형광 / 형광펜 snapping: the slide's word boxes are not ready, or there are none.
    pub layout_pending: &'static str,
    pub no_text: &'static str,
    /// The selection's menu.
    pub delete_title: &'static str,
    pub delete_many_title: fn(usize) -> String,
    pub deselect_title: &'static str,
    pub color_all_title: fn(&str) -> String,
    /// A text box without text, and its field.
    pub text_placeholder: &'static str,
    /// A memo without text (its header, its pill).
    pub memo_fallback: &'static str,
    pub memo_placeholder: &'static str,
    pub collapse_title: &'static str,
    pub expand_title: &'static str,
    /// Deleting several items, `memos` of them memos with text.
    pub confirm_delete_title: fn(usize) -> String,
    pub confirm_delete_message: fn(usize) -> String,
    pub confirm_delete_memo: &'static str,
    pub delete: &'static str,
    // The menu of the selected items.
    pub count: fn(usize) -> String,
    pub collapse: &'static str,
    pub expand: &'static str,
    pub size_down: &'static str,
    pub size_up: &'static str,
    pub memo_size_down: &'static str,
    pub memo_size_up: &'static str,
    /// The size shown between − and +: its label and the points (4–72, at slide scale).
    pub size_title: fn(u32) -> String,
    pub memo_size_title: fn(u32) -> String,
    /// es_core::annotation_text::TEXT_FONTS: sans, serif, mono.
    pub fonts: [&'static str; 3],
    pub font_title: fn(&str) -> String,
    pub bold: &'static str,
    pub tutor_shown_title: &'static str,
    pub tutor_hidden_title: &'static str,
    /// A memo's 튜터에게 보이기 (its foot).
    pub tutor_show: &'static str,
    /// A memo's ⋯ menu: its name, 질문에 첨부 and its hint, 슬라이드·강의 연결, 튜터에게 숨기기, 메모 삭제.
    pub memo_menu: &'static str,
    pub memo_menu_attach: &'static str,
    pub memo_menu_attach_hint: &'static str,
    pub memo_menu_link: &'static str,
    pub tutor_hide: &'static str,
    pub memo_delete: &'static str,
    // A memo's tags and links.
    pub tag_placeholder: &'static str,
    pub tag_remove_title: &'static str,
    pub link: &'static str,
    pub link_title: &'static str,
    pub remove_link_title: &'static str,
    pub this_lecture: &'static str,
    pub other_lecture: &'static str,
    pub no_others: &'static str,
    /// A link to another lecture: its title, and " · p.3" or nothing.
    pub open_lecture: fn(&str, Option<u32>) -> String,
    pub deleted_lecture: &'static str,
    pub too_many_links: fn(usize) -> String,
    pub recording_later: &'static str,
    /// A memo's link to a moment of a recording, and "지금 재생 위치 연결" while one plays; the recording is gone.
    pub play_moment: &'static str,
    pub menu_link_now: fn(&str) -> String,
    pub recording_missing: &'static str,
}

pub struct Memos {
    pub tab: &'static str,
    pub tab_title: &'static str,
    pub search: &'static str,
    pub current_only: &'static str,
    pub refresh: &'static str,
    pub only_tag: fn(&str) -> String,
    pub clear_tag: &'static str,
    pub load_failed: fn(&str) -> String,
    pub empty: &'static str,
    pub empty_hint: &'static str,
    pub no_match: &'static str,
    pub none: &'static str,
    pub open_title: &'static str,
    pub hidden_from_tutor: &'static str,
    /// A row's ⋯ (the web's PopoverMenu): open it on its slide, delete it.
    pub menu: &'static str,
    pub open_on_slide: &'static str,
    pub delete: &'static str,
    pub delete_title: &'static str,
    pub already_deleted: &'static str,
    pub go_to_slide: fn(u32) -> String,
    /// A memo with no text.
    pub blank: &'static str,
    // 빠진 슬라이드: the 필기 of the slides new versions dropped.
    pub removed_heading: &'static str,
    pub removed_title: &'static str,
    pub old_page: fn(u32) -> String,
    pub removed_load_failed: fn(&str) -> String,
    pub ink_strokes: fn(usize) -> String,
    /// An item's kind by its type name on the wire (ItemKind::name).
    pub kind: fn(&str) -> &'static str,
}

/// web/src/i18n recording: the 녹음 tab, the recorder bar and its strip, speech recognition (ASR) settings, the
/// transcript, playback. A text with an element inside (the web's `rich`: a bold name, a button's label) is the pieces
/// around it, in order: a tuple of texts, or a function that returns them when the sentence also has values.
pub struct Recording {
    /// The status badge of a recording (es_core recording::labels StatusText, StatusTitle).
    pub status: RecordingStatus,
    /// How the slides were assigned: a badge and its tooltip.
    pub alignment: RecordingAlignment,
    /// The model of "AI 정밀 정렬" when the provider names none.
    pub default_model: &'static str,
    /// A live recording's length and how far it is transcribed (two clocks): "12:34 · 받아쓰기 11:50까지".
    pub duration_live: fn(&str, &str) -> String,
    /// The lecture language options of a recording (RecordingLanguage).
    pub languages: RecordingLanguages,
    /// A language whisper can report for an 'auto' recording, by its code ("en" → "영어"); None for the others, which
    /// are shown as their code.
    pub detected_languages: fn(&str) -> Option<&'static str>,
    /// An 'auto' recording once whisper found its language: "자동 감지 (영어)".
    pub auto_detected: fn(&str) -> String,
    /// Why transcription cannot run.
    pub asr: RecordingAsr,
    /// Microphone problems: a failed start, a lost or silent input.
    pub mic: RecordingMic,
    /// Why a page cannot record at all (a browser's).
    pub unavailable: RecordingUnavailable,
    /// The one-time notice before the first recording.
    pub consent: RecordingConsent,
    /// A picked recording file refused before uploading.
    pub files: RecordingFiles,
    /// A span of time in a sentence (es_core recording::timeline Span): "45초", "3분 12초", "1시간 2분".
    pub span: RecordingSpan,
    /// "여기부터 p.N" markers.
    pub markers: RecordingMarkers,
    /// The speech recognition settings, and the model's download and removal.
    pub asr_settings: RecordingAsrSettings,
    /// The composer's chip while the lecture is being recorded.
    pub speech: RecordingSpeech,
    /// A lecture's recording files uploading (percent).
    pub upload_badge: fn(u32) -> String,
    /// The top bar's record button and running recording.
    pub bar: RecordingBar,
    /// The strip under the top bar.
    pub strip: RecordingStrip,
    /// The transcript's lines.
    pub transcript: RecordingTranscript,
    /// The 녹음 tab's toolbar and list.
    pub panel: RecordingPanel,
    /// The selected recording: player, transcript, markers, menu.
    pub detail: RecordingDetail,
    /// "AI 정밀 정렬".
    pub ai_align: RecordingAiAlign,
    /// The playback speed.
    pub rate: RecordingRate,
    /// The record buttons' dialogs and toasts.
    pub actions: RecordingActions,
    /// Uploading recording files.
    pub uploads: RecordingUploads,
    /// The live recorder's errors and toasts.
    pub recorder: RecordingRecorder,
    /// Why the live upload is retrying or gave up (a tooltip, or the detail of a toast).
    pub uploader: RecordingUploader,
}

pub struct RecordingStatus {
    pub recording: &'static str,
    pub paused: &'static str,
    pub converting: &'static str,
    pub converting_title: &'static str,
    pub error: &'static str,
    pub queued: &'static str,
    pub queued_title: &'static str,
    /// The share transcribed is unknown.
    pub transcribing: &'static str,
    pub transcribing_percent: fn(u32) -> String,
    pub transcribed: &'static str,
    pub transcript_failed: &'static str,
    pub not_transcribed: &'static str,
}

/// es_core AlignmentKind: timeline, lexical, llm.
pub struct RecordingAlignment {
    pub timeline: &'static str,
    pub timeline_title: &'static str,
    pub lexical: &'static str,
    pub lexical_title: &'static str,
    pub llm: &'static str,
    pub llm_title: &'static str,
}

pub struct RecordingLanguages {
    pub ko: &'static str,
    pub en: &'static str,
    pub auto: &'static str,
}

pub struct RecordingAsr {
    pub engine_missing: &'static str,
    pub no_model: &'static str,
    /// The recording goes on, but the engine is missing (why).
    pub blocked_engine: fn(&str) -> String,
    /// …or its model is not downloaded yet (the model, its size).
    pub blocked_model: fn(&str, &str) -> String,
}

pub struct RecordingMic {
    /// Where each system keeps the microphone permission.
    pub privacy_setting: RecordingPrivacySetting,
    /// Where the permission is (privacy_setting).
    pub not_allowed: fn(&str) -> String,
    /// Added after not_allowed on macOS (after a space).
    pub not_allowed_mac: &'static str,
    pub not_found: &'static str,
    pub not_found_linux: &'static str,
    pub not_readable: &'static str,
    pub not_supported: &'static str,
    pub failed: &'static str,
    pub failed_detail: fn(&str) -> String,
    pub disconnected: &'static str,
    pub silent: &'static str,
}

/// es_core MicPlatform.
pub struct RecordingPrivacySetting {
    pub mac: &'static str,
    pub windows: &'static str,
    pub linux: &'static str,
    pub ios: &'static str,
    pub android: &'static str,
    pub other: &'static str,
}

pub struct RecordingUnavailable {
    /// Not a secure context (the page's origin).
    pub insecure: fn(&str) -> String,
    pub no_media_devices: &'static str,
    pub no_audio_worklet: &'static str,
}

pub struct RecordingConsent {
    pub title: &'static str,
    pub message: &'static str,
    pub confirm_label: &'static str,
}

pub struct RecordingFiles {
    pub not_audio: fn(&str) -> String,
    pub empty: fn(&str) -> String,
    /// The file's name, the largest upload ("4.3 GB").
    pub too_large: fn(&str, &str) -> String,
}

/// A zero second or minute is left out.
pub struct RecordingSpan {
    pub seconds: fn(u64) -> String,
    /// Minutes, seconds.
    pub minutes: fn(u64, u64) -> String,
    /// Hours, minutes.
    pub hours: fn(u64, u64) -> String,
}

pub struct RecordingMarkers {
    pub from_slide: fn(u32) -> String,
    pub from_here_off: &'static str,
    /// The short forms on a marker chip.
    pub to_slide: fn(u32) -> String,
    pub to_off: &'static str,
    pub save_failed: fn(&str) -> String,
}

pub struct RecordingAsrSettings {
    // A model's state and badges in the model picker.
    pub installed: &'static str,
    pub downloading: &'static str,
    pub download_failed: &'static str,
    pub needs_download: &'static str,
    pub recommended: &'static str,
    pub accel_metal: &'static str,
    pub accel_vulkan: &'static str,
    pub cpu_after_gpu_error: &'static str,
    pub status_failed: fn(&str) -> String,
    pub problem_hint: &'static str,
    /// Around the model's name (bold), with the sizes received and in all: (before, after).
    pub downloading_model: fn(&str, &str) -> (String, String),
    pub downloading_hint: &'static str,
    /// Around the model's name (bold), with its size: (before, after).
    pub needs_model: fn(&str) -> (String, String),
    pub last_download_failed: fn(&str) -> String,
    pub download: &'static str,
    pub download_again: &'static str,
    pub model_stays_local: &'static str,
    pub remove_confirm: RecordingRemoveConfirm,
    pub model: &'static str,
    /// Around the smaller model's name (bold), with its size: (before, after).
    pub cpu_hint: fn(&str) -> (String, String),
    pub integrated_gpu_hint: fn(&str) -> (String, String),
    pub lecture_language: &'static str,
    pub live_transcribe: &'static str,
    pub live_transcribe_hint: &'static str,
    pub engine: &'static str,
    pub none: &'static str,
    pub file_conversion: &'static str,
    pub available: &'static str,
    pub remove_model: fn(&str) -> String,
    pub applies_here: &'static str,
    pub model_download_failed: fn(&str) -> String,
    pub model_removed: &'static str,
    pub model_remove_failed: fn(&str) -> String,
}

pub struct RecordingRemoveConfirm {
    pub title: fn(&str) -> String,
    /// The model's size.
    pub message: fn(&str) -> String,
    pub confirm_label: &'static str,
}

pub struct RecordingSpeech {
    pub chip_title: &'static str,
    pub recent_minutes: fn(u32) -> String,
    pub recording_paused: &'static str,
}

pub struct RecordingBar {
    pub start: &'static str,
    pub start_title: &'static str,
    pub starting_mic: &'static str,
    pub saving_title: &'static str,
    pub saving: &'static str,
    /// How much is left to send (a span: "3분 12초").
    pub saving_left: fn(&str) -> String,
    pub login_to_continue: &'static str,
    /// How much is kept unsent (a span).
    pub offline: fn(&str) -> String,
    pub label: &'static str,
    /// Recording another lecture (its title).
    pub other_doc_title: fn(&str) -> String,
    /// Recording this one (the recording's title).
    pub this_doc_title: fn(&str) -> String,
    pub paused: &'static str,
    pub resume: &'static str,
    pub pause_title: &'static str,
    pub pause: &'static str,
    pub stop_title: &'static str,
    pub stop: &'static str,
}

pub struct RecordingStrip {
    pub label: &'static str,
    /// Around the recording's title (bold, in ‘’), with how much is saved (a clock): (before, after).
    pub interrupted: fn(&str) -> (String, String),
    /// …and how much is still being sent (a span).
    pub interrupted_sending: fn(&str, &str) -> (String, String),
    pub continue_: &'static str,
    pub finish_here: &'static str,
    pub finish_here_title: &'static str,
    pub not_persistent: &'static str,
    pub ios_keep_open: &'static str,
    pub live_title: &'static str,
    pub waiting_first: &'static str,
    /// How far the transcript lags.
    pub behind: fn(&str) -> String,
    pub nearly_live: &'static str,
    pub after_stop: &'static str,
    pub recording_tab: &'static str,
    pub expand_title: &'static str,
    pub collapse_title: &'static str,
    pub expand: &'static str,
    pub collapse: &'static str,
}

pub struct RecordingTranscript {
    pub empty_live: &'static str,
    pub empty: &'static str,
    pub nothing_on_slide: &'static str,
    pub nothing_on_slide_yet: &'static str,
    pub off_slide_title: &'static str,
    pub off_slide: &'static str,
    pub go_to_slide: &'static str,
    pub play_from_here: &'static str,
    /// The slide being viewed.
    pub mark_title: fn(u32) -> String,
    /// A clock.
    pub play_from: fn(&str) -> String,
    /// What the marker says (markers.from_slide / from_here_off).
    pub marker_title: fn(&str) -> String,
    /// A marker of "슬라이드 밖" on its line (a marker of a slide shows "p.N").
    pub marker_off: &'static str,
    pub sentence_menu: fn(&str) -> String,
    pub off_slide_hint: &'static str,
    pub remove_marker: &'static str,
}

pub struct RecordingPanel {
    pub live_chip_title: &'static str,
    pub saving: &'static str,
    pub recording_elsewhere: &'static str,
    pub start_title: &'static str,
    pub start: &'static str,
    pub upload_no_ffmpeg: &'static str,
    pub upload_title: &'static str,
    pub upload: &'static str,
    pub settings_title: &'static str,
    pub refresh: &'static str,
    pub list_failed: fn(&str) -> String,
    pub empty_title: &'static str,
    /// Around the start button's label (start), then the upload button's (upload): (before, between, after).
    pub empty_body: (&'static str, &'static str, &'static str),
    pub tip_ask: &'static str,
    pub tip_slides: &'static str,
    pub tip_replay: &'static str,
    pub tip_local: &'static str,
    pub list: &'static str,
}

pub struct RecordingDetail {
    pub no_playable_file: &'static str,
    pub audio_errors: RecordingAudioErrors,
    pub rename_failed: fn(&str) -> String,
    pub delete_confirm: RecordingDeleteConfirm,
    pub deleted: fn(&str) -> String,
    pub delete_failed: fn(&str) -> String,
    pub marked_off: &'static str,
    pub marked_slide: fn(u32) -> String,
    pub finish: &'static str,
    pub finish_hint: &'static str,
    pub clear_markers: &'static str,
    pub delete: &'static str,
    pub name_label: &'static str,
    pub aligning_title: &'static str,
    pub align_after_transcript: &'static str,
    pub align_title: &'static str,
    pub aligning: &'static str,
    pub align: &'static str,
    /// The recording's title.
    pub menu: fn(&str) -> String,
    pub manual_markers: &'static str,
    pub markers_elsewhere: &'static str,
    pub markers: &'static str,
    pub markers_realigning: &'static str,
    /// A clock.
    pub remove_marker_at: fn(&str) -> String,
    pub view_mode: &'static str,
    pub current_slide: fn(u32) -> String,
    pub all: &'static str,
    pub sentences: fn(usize) -> String,
    pub transcript_failed: fn(&str) -> String,
    pub pause: &'static str,
    pub play: &'static str,
    pub position: &'static str,
    pub follow_title: &'static str,
    pub follow: &'static str,
    pub replay_title: &'static str,
    pub replay: &'static str,
    pub latest_title: &'static str,
    pub latest: &'static str,
    pub preparing: &'static str,
}

/// The player's errors.
pub struct RecordingAudioErrors {
    pub format: &'static str,
    pub play: &'static str,
    pub press_play: &'static str,
    pub load: &'static str,
}

pub struct RecordingDeleteConfirm {
    pub title: fn(&str) -> String,
    pub message: &'static str,
    /// Deleting the recording being made.
    pub message_live: &'static str,
    pub confirm_label: &'static str,
}

pub struct RecordingAiAlign {
    pub started: &'static str,
    pub failed: fn(&str) -> String,
    /// Around the map-pin icon of the markers: (before, after).
    pub intro: (&'static str, &'static str),
    pub no_llm: &'static str,
    pub llm_label: &'static str,
    pub starting: &'static str,
    pub start: &'static str,
    pub model: fn(&str) -> String,
}

/// The rates are es_core recording::rate format_rate's ("1.25").
pub struct RecordingRate {
    pub title: &'static str,
    pub button: fn(&str) -> String,
    pub reset: &'static str,
    pub reset_title: &'static str,
    pub value_text: fn(&str) -> String,
    pub slider_title: &'static str,
    pub not_a_number: &'static str,
    /// The lowest rate, the highest, the rate set.
    pub clamped: fn(&str, &str, &str) -> String,
    pub box_title: &'static str,
    pub box_label: &'static str,
}

pub struct RecordingActions {
    pub unavailable_title: &'static str,
    /// Ending a recording that another device is making.
    pub finish_elsewhere: RecordingFinishElsewhere,
    /// It kept a new recording from starting (the recording's title).
    pub finished_blocking: fn(&str) -> String,
    pub finished: fn(&str) -> String,
    pub finish_failed: fn(&str) -> String,
    pub stop_failed: fn(&str) -> String,
}

pub struct RecordingFinishElsewhere {
    pub title_blocking: &'static str,
    pub title: fn(&str) -> String,
    /// The recording's title, how much of it the server has (a clock).
    pub message: fn(&str, &str) -> String,
    /// Added after the message when the recording keeps a new one from starting.
    pub blocking_note: &'static str,
    pub confirm_label: &'static str,
}

pub struct RecordingUploads {
    /// The recording's title, the lecture's.
    pub uploaded: fn(&str, &str) -> String,
    pub canceled: fn(&str) -> String,
    pub too_large: fn(&str) -> String,
    /// The file's name, why.
    pub failed: fn(&str, &str) -> String,
}

pub struct RecordingRecorder {
    pub all_uploaded: fn(&str) -> String,
    pub gone: fn(&str) -> String,
    pub not_live: fn(&str) -> String,
    pub local_missing: fn(&str) -> String,
    /// The recording's title, why (an uploader text).
    pub cannot_upload: fn(&str, &str) -> String,
    pub still_saving: &'static str,
    pub already_recording: &'static str,
    /// A start refused because another recording is live (after the server's own message and " — ").
    pub busy: &'static str,
    pub start_failed: fn(&str) -> String,
    pub cannot_store: fn(&str) -> String,
    pub cannot_continue: &'static str,
    pub storing_again: &'static str,
    pub storage_full: &'static str,
    pub store_failed_quota: &'static str,
    pub store_failed: fn(&str) -> String,
    pub paused_store_failed: fn(&str) -> String,
    /// How much is unsent (a span).
    pub backlog: fn(&str) -> String,
    pub resume_store_failed: &'static str,
    /// How much was lost (a span).
    pub last_part_lost: fn(&str) -> String,
    pub read_failed: fn(&str) -> String,
    pub saved: fn(&str) -> String,
    pub saved_transcribing: fn(&str) -> String,
}

pub struct RecordingUploader {
    pub timeout: &'static str,
    pub local_missing: &'static str,
    pub gone: &'static str,
    /// The offset (bytes) after which this device has nothing.
    pub data_lost_at: fn(u64) -> String,
    pub out_of_sync: &'static str,
    pub not_live: &'static str,
    /// How many bytes the server has.
    pub server_ahead: fn(u64) -> String,
    pub data_lost: &'static str,
}

pub struct Format {
    /// "2026.9.21" (year, month 1-12, day).
    pub date: fn(i16, i8, i8) -> String,
    /// A time of today: "15:42" (hour 0-23, minute).
    pub time: fn(i8, i8) -> String,
    /// A time of another day: "9/21 15:42" (month, day, hour, minute).
    pub day_time: fn(i8, i8, i8, i8) -> String,
    /// A compact token count: "820", "9,876", "4.7만" ("47.2K").
    pub tokens: fn(u64) -> String,
    /// "3.0초" (toFixed(1)).
    pub seconds: fn(&str) -> String,
    pub minutes_seconds: fn(u64, u64) -> String,
}

pub struct Llm {
    /// The app's names of the effort levels it knows ("높음").
    pub effort_name: fn(&str) -> Option<&'static str>,
    /// "추론 높음" after the model.
    pub reasoning: fn(&str) -> String,
    pub no_llm: &'static str,
    // The LLM picker (provider, model, reasoning effort).
    pub checking: &'static str,
    pub none_available: &'static str,
    pub unavailable: &'static str,
    pub unavailable_suffix: &'static str,
    pub version: fn(&str) -> String,
    pub choose: &'static str,
    pub choose_model: &'static str,
    pub effort: &'static str,
    pub effort_not_supported: &'static str,
    pub effort_default: &'static str,
    pub effort_option: fn(&str) -> String,
    pub unavailable_list: fn(&str) -> String,
}

/// Attachments of a question (web chat.attachments and the composer's).
pub struct Attach {
    /// What a region made from a 필기 is called on its chip (by the item's type): "메모".
    pub kind: fn(&str) -> Option<&'static str>,
    /// …and in the longer description (type, where).
    pub kind_title: fn(&str, &str) -> Option<String>,
    pub on_slide: fn(u32) -> String,
    pub some_slide: &'static str,
    pub region_title: fn(&str) -> String,
    /// "p.12 영역" (slide, what).
    pub on_page: fn(u32, &str) -> String,
    pub on_removed_page: fn(u32, &str, u32) -> String,
    pub region: &'static str,
    pub selected_region: &'static str,
    pub image: &'static str,
    pub pasted_image: &'static str,
    pub image_title: &'static str,
    pub image_title_named: fn(&str) -> String,
    pub explain_region: &'static str,
    pub explain_image: &'static str,
    /// Max, refused.
    pub limit: fn(usize, usize) -> String,
    pub too_large: fn(usize) -> String,
    /// Max MB, name, size.
    pub too_large_file: fn(usize, &str, &str) -> String,
    pub unsupported: fn(&str) -> String,
    /// Formats, names.
    pub only_images: fn(&str, &str) -> String,
    pub doc_not_ready: &'static str,
    pub doc_not_found: &'static str,
    pub missing: fn(&str) -> String,
    pub missing_count: fn(usize) -> String,
    pub attach_failed: fn(&str, &str) -> String,
    pub region_failed: fn(&str) -> String,
    pub annotation_failed: fn(&str) -> String,
    pub already_attached: &'static str,
    pub some_already_attached: fn(usize) -> String,
    /// 이 부분 설명해줘 while an answer runs: the region waits in the composer.
    pub region_attached_busy: &'static str,
    /// 📎 첨부 of the item menu (one item, several, a memo).
    pub item_attach_title: &'static str,
    pub item_attach_many_title: &'static str,
    pub memo_attach_title: &'static str,
    pub open_region_title: fn(&str) -> String,
    pub open_image_title: fn(&str) -> String,
    pub cropping: &'static str,
    pub uploading: fn(i64) -> String,
    pub remove_title: &'static str,
    pub show_on_slide: fn(u32) -> String,
    // The composer.
    pub still_uploading: &'static str,
    pub send_with_attachments: fn(usize) -> String,
    pub attach_title: &'static str,
    pub drop_image: &'static str,
    // The menu of a region selected on a slide (its ask button says explain_region).
    pub menu_label: fn(u32) -> String,
    pub menu_attach: &'static str,
    pub menu_attach_title: &'static str,
    pub menu_ask_title: fn(&str) -> String,
    pub menu_cancel: &'static str,
}

pub struct Chat {
    // The side panel's tabs.
    pub tab: &'static str,
    pub notes_tab: &'static str,
    pub recordings_tab: &'static str,
    pub recordings_tab_title: &'static str,
    // ChatPanel: the empty states and the header.
    pub creating: &'static str,
    pub empty_title: &'static str,
    /// The LLM named in empty_intro when none is chosen.
    pub llm_fallback: &'static str,
    /// (the LLM, the slide count, the digest is ready, neighbors).
    pub empty_intro: fn(&str, u32, bool, u32) -> String,
    pub start_session: &'static str,
    pub tip_keys: &'static str,
    pub tip_pin: &'static str,
    pub tip_notes: &'static str,
    pub tip_digest: &'static str,
    /// The bold deck in empty_intro ("전체 슬라이드 9장").
    pub deck: fn(u32) -> String,
    /// The course badge after its title in the header (index, total): "2/4강".
    pub course_badge: fn(usize, usize) -> String,
    // The course of the lecture (chat.course): what the LLM gets about the earlier lectures.
    /// Appended when the provider can open files.
    pub course_opens_files: &'static str,
    /// Course, index.
    pub course_first: fn(&str, usize) -> String,
    /// Course, index, total.
    pub course_all_summaries: fn(&str, usize, usize) -> String,
    /// Course, index, total, running.
    pub course_no_summaries: fn(&str, usize, usize, usize) -> String,
    /// Course, index, total, with summary, running.
    pub course_some_summaries: fn(&str, usize, usize, usize, usize) -> String,
    pub course_summaries_later: &'static str,
    pub digest_earlier: fn(usize) -> String,
    /// Count, the LLM.
    pub digest_confirm_title: fn(usize, &str) -> String,
    pub digest_confirm_note: &'static str,
    pub digest_confirm_label: &'static str,
    pub digests_started: fn(usize) -> String,
    pub digests_failed: fn(&str) -> String,
    pub loading_session: &'static str,
    pub not_primed: &'static str,
    pub prime_all: &'static str,
    pub prime_later: &'static str,
    pub type_question: &'static str,
    pub viewed_slide: &'static str,
    pub unpin_title: &'static str,
    pub pin_title: &'static str,
    pub pinned: fn(u32) -> String,
    pub pin: &'static str,
    pub neighbors_title: &'static str,
    pub neighbors: &'static str,
    pub switch_title: fn(&str) -> String,
    pub switch_title_running: fn(&str) -> String,
    pub close_notice: &'static str,
    /// Where the session's LLM changed: "여기부터 Codex · gpt-5.5 · 추론 높음".
    pub switch_marker: fn(&str) -> String,
    pub switch_notice: fn(&str) -> String,
    // LlmSwitchDialog.
    pub switch_dialog_title: &'static str,
    pub switch_current: fn(&str) -> String,
    pub switch_dialog_about: &'static str,
    pub switch_apply: &'static str,
    // MessageList.
    pub sending: &'static str,
    pub copied: &'static str,
    pub tutor: &'static str,
    pub copy_title: &'static str,
    pub requesting: &'static str,
    pub reading_slides: &'static str,
    pub thinking: &'static str,
    pub stopping: &'static str,
    pub unfinished_elsewhere: &'static str,
    pub retry: &'static str,
    pub retry_prime_title: &'static str,
    pub retry_prime: &'static str,
    pub answer_failed: fn(&str) -> String,
    pub answer_aborted: &'static str,
    pub stop: &'static str,
    /// The card that feeds the whole deck (its slide count).
    pub prime_sending: fn(u32) -> String,
    pub prime_sent: fn(u32) -> String,
    pub prime_failed_card: fn(u32) -> String,
    pub prime_aborted: fn(u32) -> String,
    pub prime_unknown: fn(u32) -> String,
    // NotesPanel and what it shares with the chat.
    pub current_slide_only: &'static str,
    pub refresh: &'static str,
    pub path_copied: &'static str,
    pub path_copied_remote: &'static str,
    pub path_title: &'static str,
    pub path_title_remote: &'static str,
    pub notes_clear_filter: &'static str,
    pub notes_only_slide: fn(u32) -> String,
    pub notes_collapse_all: &'static str,
    pub notes_expand_all: &'static str,
    pub notes_open_file: &'static str,
    pub notes_load_failed: fn(&str) -> String,
    pub notes_empty: &'static str,
    pub notes_empty_hint: &'static str,
    pub notes_none_for_slide: fn(u32) -> String,
    pub notes_count: fn(usize) -> String,
    pub notes_no_answer: &'static str,
    pub notes_go_to_slide: fn(u32) -> String,
    pub show_older: fn(usize) -> String,
    pub show_all: fn(usize) -> String,
    pub context_title: &'static str,
    pub overview: &'static str,
    pub retry_with_attachments: fn(usize) -> String,
    pub go_to_slide: &'static str,
    /// When, from, to.
    pub switch_marker_title: fn(&str, &str, &str) -> String,
    // The context line of a question (what the LLM was given with it).
    pub ctx_resume_invalid: &'static str,
    pub ctx_resume_invalid_title: &'static str,
    pub ctx_context_overflow: &'static str,
    pub ctx_context_overflow_title: &'static str,
    pub ctx_switched: &'static str,
    pub ctx_switched_title: &'static str,
    pub ctx_rollover: &'static str,
    pub ctx_deck_updated: &'static str,
    pub ctx_deck_updated_title: &'static str,
    pub ctx_primed: &'static str,
    pub ctx_overview: fn(u32) -> String,
    /// "p.12·13 첨부".
    pub ctx_attached: fn(&str) -> String,
    pub ctx_reused: fn(&str) -> String,
    pub ctx_attachments: fn(u32) -> String,
    pub ctx_attachments_title: &'static str,
    pub ctx_memos: fn(u32) -> String,
    pub ctx_memos_title: &'static str,
    // Token usage (input, cached or None, output: es_i18n tokens).
    pub usage_line: fn(&str, Option<&str>, &str) -> String,
    pub usage_answer_heading: &'static str,
    pub usage_input: fn(&str) -> String,
    pub usage_cache_read: fn(&str) -> String,
    pub usage_cache_write: fn(&str) -> String,
    pub usage_output: fn(&str) -> String,
    pub usage_reasoning: fn(&str) -> String,
    pub usage_total: fn(&str) -> String,
    pub usage_session_heading: &'static str,
    pub usage_session_priming: fn(&str) -> String,
    pub usage_unrecorded: fn(usize) -> String,
    pub usage_session: fn(&str) -> String,
    // The limit windows: "5시간", "주간", "주간(Opus)".
    pub usage_weekly: &'static str,
    pub usage_days: fn(u32) -> String,
    pub usage_hours: fn(u32) -> String,
    pub usage_minutes: fn(u32) -> String,
    pub usage_window_of: fn(&str, &str) -> String,
    pub usage_reached: &'static str,
    pub usage_near: &'static str,
    /// Name, the first item, percent, resets at.
    pub usage_limit: fn(&str, bool, i64, Option<&str>) -> String,
    pub usage_as_of: fn(&str) -> String,
    pub usage_limits_heading: fn(&str, &str) -> String,
    pub usage_window_line: fn(&str, i64, Option<&str>) -> String,
    pub usage_reached_note: &'static str,
    pub usage_near_note: &'static str,
    // Composer.
    pub quick_prompts: [&'static str; 4],
    pub placeholder: fn(u32) -> String,
    pub placeholder_running: &'static str,
    pub send: &'static str,
    pub send_title: &'static str,
    pub stop_title: &'static str,
    pub target_pinned: &'static str,
    pub target_focused: &'static str,
    pub with_neighbors: fn(u32, u32) -> String,
    // ChatHistory: 대화 기록 and 새 대화.
    pub history: &'static str,
    pub history_title: fn(usize) -> String,
    pub no_history: &'static str,
    pub loading: &'static str,
    pub message_count: fn(u32) -> String,
    pub current: &'static str,
    pub delete: &'static str,
    pub delete_running: &'static str,
    pub delete_confirm_title: &'static str,
    pub delete_confirm_message: &'static str,
    pub delete_confirm_label: &'static str,
    pub new_chat: &'static str,
    pub new_chat_head: &'static str,
    pub start: &'static str,
    pub start_running: &'static str,
    /// Under the picker of 새 대화: the open chat's LLM is changed from the chat header.
    pub new_chat_hint: &'static str,
    /// The LLM chip under 새 대화 시작 (the LLM): its tooltip.
    pub new_chat_llm: fn(&str) -> String,
    // useStudySession's notices.
    pub list_failed: fn(&str) -> String,
    pub load_failed: fn(&str) -> String,
    pub connection_lost_reload: &'static str,
    pub connection_lost: fn(&str) -> String,
    pub create_failed: fn(&str) -> String,
    pub prime_failed: &'static str,
    pub switch_while_running: &'static str,
    pub switch_failed: fn(&str) -> String,
    pub delete_while_running: &'static str,
    pub delete_failed: fn(&str) -> String,
    pub deleted: &'static str,
    pub busy_answering: &'static str,
}

pub struct Settings {
    pub title: &'static str,
    /// The head's ×.
    pub close_title: &'static str,
    pub open: &'static str,
    pub display: &'static str,
    pub study: &'static str,
    /// 녹음: the speech-recognition settings, and the recording notice shown again.
    pub recording: &'static str,
    pub show_notice_again: &'static str,
    pub notice_reset: &'static str,
    pub desktop: &'static str,
    pub about: &'static str,
    pub theme: &'static str,
    pub theme_system: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub theme_hint: &'static str,
    pub language_hint: &'static str,
    pub llm: &'static str,
    pub llm_hint: &'static str,
    pub llm_offline: &'static str,
    pub neighbors: &'static str,
    pub neighbors_none: &'static str,
    /// An option of the picker: "앞뒤 2장".
    pub neighbors_count: fn(u32) -> String,
    pub neighbors_hint: &'static str,
    pub annotations: &'static str,
    pub memos_to_tutor: &'static str,
    pub memos_to_tutor_hint: &'static str,
    pub question_markers: &'static str,
    pub question_markers_hint: &'static str,
    pub connection: &'static str,
    pub connected_local: &'static str,
    pub connected_remote: fn(&str) -> String,
    pub startup_auto: &'static str,
    pub startup_ask: &'static str,
    pub change_connection: &'static str,
    pub share_title: &'static str,
    pub share_allow: &'static str,
    pub share_about: &'static str,
    pub share_restart_for_addresses: &'static str,
    pub share_addresses: &'static str,
    pub share_no_addresses: &'static str,
    pub share_code: &'static str,
    pub share_show_code: &'static str,
    pub share_reset_code: &'static str,
    pub share_hint: &'static str,
    pub restart_title: &'static str,
    pub restart_message: &'static str,
    pub restart: &'static str,
    pub copied: &'static str,
    pub app_version: &'static str,
    pub server_version: &'static str,
    pub unknown: &'static str,
    pub older_server: &'static str,
    pub library_folder: &'static str,
    pub open_folder: &'static str,
    pub shortcuts: &'static str,
    pub shortcuts_hint: &'static str,
    /// What each shortcut does, in the order the dialog lists them.
    pub keys: [&'static str; 14],
}

pub struct Digest {
    pub tab: &'static str,
    /// The tab's badge while slides are missing.
    pub partial: &'static str,
    pub redo_confirm_title: &'static str,
    pub redo_confirm_message: &'static str,
    pub start_title: fn(&str) -> String,
    pub made_with: fn(&str) -> String,
    pub outdated: &'static str,
    pub load_failed: fn(&str) -> String,
    pub intro_title: &'static str,
    /// The intro, around the bold slide count.
    pub intro: (&'static str, &'static str),
    pub slides: fn(u32) -> String,
    pub tip_faster: &'static str,
    pub tip_formulas: &'static str,
    pub tip_course: &'static str,
    pub tip_auto: &'static str,
    pub make: &'static str,
    pub still_running: fn(u32, u32) -> String,
    pub not_yet: &'static str,
    pub whole_summary: fn(bool) -> String,
    pub summary: &'static str,
    pub no_summary: &'static str,
    pub mode_current: &'static str,
    pub mode_all: &'static str,
    pub tokens: fn(&str) -> String,
    pub redo: &'static str,
    pub stop: &'static str,
    pub refresh: &'static str,
    pub hint: &'static str,
    pub refresh_failed: fn(&str) -> String,
    pub untitled: &'static str,
    pub slide_failed: &'static str,
    pub waiting: &'static str,
    pub not_digested: &'static str,
    pub go_to_slide: &'static str,
    /// The link to DIGEST.md once a slide has its digest.
    pub open_file: &'static str,
    pub copy_path: &'static str,
    pub path_copied: &'static str,
    pub continue_: &'static str,
    pub retry_failed: &'static str,
    pub redo_summary: &'static str,
    pub make_summary: &'static str,
    pub status_running: &'static str,
    pub status_failed: fn(u32) -> String,
    pub status_partial: &'static str,
    pub status_summary_outdated: fn(u32) -> String,
    pub status_no_summary: fn(u32) -> String,
    pub status_complete: fn(u32) -> String,
    pub status_aborted: &'static str,
    pub status_error: &'static str,
    pub status_none: &'static str,
    pub hint_outdated: &'static str,
    pub hint_missing: &'static str,
    pub done: &'static str,
    pub done_with_failures: fn(u32) -> String,
    pub failed: fn(&str) -> String,
    pub already_running: &'static str,
    pub start_failed: fn(&str) -> String,
    pub abort_failed: fn(&str) -> String,
    /// A remote image's name when it has none (it is never loaded).
    pub external_image: &'static str,
}

/// `word` and the Korean particle that fits its last sound (web/src/lib/korean.ts withParticle): with_particle("강의",
/// "을", "를") → "강의를", "‘Lecture 7’" → "‘Lecture 7’을"; an ending it cannot tell (Latin letters) gets both, "OS을(를)".
pub fn with_particle(word: &str, after_consonant: &str, after_vowel: &str) -> String {
    let trimmed = word.trim().trim_end_matches(|c: char| c.is_whitespace() || "’'\"”)]}.!?".contains(c));
    let consonant = trimmed.chars().last().and_then(|c| {
        let code = c as u32;
        if (0xac00..=0xd7a3).contains(&code) {
            Some(!(code - 0xac00).is_multiple_of(28))
        } else if c.is_ascii_digit() {
            Some("013678".contains(c))
        } else {
            None
        }
    });
    match consonant {
        Some(true) => format!("{word}{after_consonant}"),
        Some(false) => format!("{word}{after_vowel}"),
        None => format!("{word}{after_consonant}({after_vowel})"),
    }
}

/// The local time of an ISO 8601 timestamp: "15:42" today, "9/21 15:42" another day; "" when it is not one.
pub fn format_time(iso: &str) -> String {
    let Ok(ts) = iso.parse::<jiff::Timestamp>() else { return String::new() };
    let tz = jiff::tz::TimeZone::system();
    let at = ts.to_zoned_datetime(tz.clone());
    let today = jiff::Timestamp::now().to_zoned_datetime(tz).date();
    if at.date() == today {
        (msg().format.time)(at.hour(), at.minute())
    } else {
        (msg().format.day_time)(at.month(), at.day(), at.hour(), at.minute())
    }
}

/// A count with thousands separators: "47,213".
pub fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// How long an answer took (web format.ts formatDuration): "3.0초", "2분 5초".
pub fn format_duration(ms: f64) -> String {
    if !ms.is_finite() {
        return String::new();
    }
    let f = &msg().format;
    let s = ms / 1000.;
    if s < 60. {
        let fixed = one_decimal(s);
        return (f.seconds)(&if fixed.contains('.') { fixed } else { format!("{fixed}.0") });
    }
    let m = (s / 60.).floor();
    // Math.round: halves up.
    (f.minutes_seconds)(m as u64, (s - m * 60. + 0.5).floor() as u64)
}

/// One decimal without a trailing ".0", as JavaScript's `toFixed(1)` writes it: the double's exact value rounded, an
/// exact tie upwards.
pub fn one_decimal(x: f64) -> String {
    let twenty = x * 20.;
    let tie = twenty.fract() == 0. && (twenty as i64) % 2 == 1 && twenty / 20. == x;
    let s = if tie { format!("{:.1}", x + 0.01) } else { format!("{x:.1}") };
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

/// "820", "9,876", "4.7만", "123만", "1.2억" (web/src/i18n/ko/format.ts).
pub fn tokens_ko(n: u64) -> String {
    if n < 10_000 {
        group_digits(n)
    } else if n < 100_000_000 {
        if n >= 999_500 { format!("{}만", group_digits((n + 5_000) / 10_000)) } else { format!("{}만", one_decimal(n as f64 / 10_000.)) }
    } else {
        format!("{}억", one_decimal(n as f64 / 100_000_000.))
    }
}

/// "820", "9,876", "47.2K", "1.2M" (Intl's compact notation with one decimal at most, halves away from zero).
pub fn tokens_en(n: u64) -> String {
    if n < 10_000 {
        return group_digits(n);
    }
    let units: [(u128, &str); 4] = [(1_000, "K"), (1_000_000, "M"), (1_000_000_000, "B"), (1_000_000_000_000, "T")];
    let mut at = units.iter().rposition(|(u, _)| n as u128 >= *u).unwrap_or(0);
    loop {
        let (unit, name) = units[at];
        let tenths = (n as u128 * 10 + unit / 2) / unit;
        if tenths >= 10_000 && at + 1 < units.len() {
            at += 1;
            continue;
        }
        let whole = group_digits((tenths / 10) as u64);
        return if tenths.is_multiple_of(10) { format!("{whole}{name}") } else { format!("{whole}.{}{name}", tenths % 10) };
    }
}

/// The local date of an ISO 8601 timestamp ("2026-09-21T03:00:00.000Z"), "" when it is not one.
pub fn format_date(iso: &str) -> String {
    let Ok(ts) = iso.parse::<jiff::Timestamp>() else { return String::new() };
    let date = ts.to_zoned_datetime(jiff::tz::TimeZone::system()).date();
    (msg().format.date)(date.year(), date.month(), date.day())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn korean_particles() {
        assert_eq!(with_particle("강의", "을", "를"), "강의를");
        assert_eq!(with_particle("과목", "을", "를"), "과목을");
        assert_eq!(with_particle("‘Lecture 7’", "을", "를"), "‘Lecture 7’을");
        assert_eq!(with_particle("‘OS’", "을", "를"), "‘OS’을(를)");
        assert_eq!(with_particle("‘운영체제’", "을", "를"), "‘운영체제’를");
    }

    #[test]
    fn token_counts() {
        let ko = texts(Lang::Ko).format.tokens;
        let en = texts(Lang::En).format.tokens;
        for (n, k, e) in [
            (0, "0", "0"),
            (820, "820", "820"),
            (9_876, "9,876", "9,876"),
            (47_213, "4.7만", "47.2K"),
            (123_456, "12.3만", "123.5K"),
            (999_499, "99.9만", "999.5K"),
            (999_600, "100만", "999.6K"),
            (1_234_567, "123만", "1.2M"),
            (123_456_789, "1.2억", "123.5M"),
            (1_234_567_890, "12.3억", "1.2B"),
            (10_000, "1만", "10K"),
            (999_950, "100만", "1M"),
            (99_950_000, "9,995만", "100M"),
            (99_999_999, "10,000만", "100M"),
            (1_000_000_000_000, "10000억", "1T"),
            (15_050, "1.5만", "15.1K"),
            (15_150, "1.5만", "15.2K"),
            (12_500, "1.3만", "12.5K"),
            (1_050_000, "105만", "1.1M"),
        ] {
            assert_eq!((ko(n), en(n)), (k.to_string(), e.to_string()), "{n}");
        }
    }

    #[test]
    fn dates_in_each_language() {
        assert_eq!((texts(Lang::Ko).format.date)(2026, 9, 21), "2026.9.21");
        assert_eq!((texts(Lang::En).format.date)(2026, 9, 21), "Sep 21, 2026");
        assert_eq!(format_date("not a date"), "");
        // Noon UTC is the same day in every time zone from UTC-11 to UTC+11.
        assert_eq!(format_date("2026-09-21T12:00:00.000Z"), "2026.9.21");
    }

    #[test]
    fn picks_the_first_language_it_has() {
        let tags = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pick(&tags(&["ja-JP", "en-US", "ko-KR"])), Lang::En);
        assert_eq!(pick(&tags(&["ko-KR", "en-US"])), Lang::Ko);
        assert_eq!(pick(&tags(&["ja-JP"])), FALLBACK);
        assert_eq!(pick(&tags(&[])), DEFAULT);
        assert_eq!(pick(&tags(&["", "*"])), DEFAULT);
        assert_eq!(Lang::of_tag("ko_KR.UTF-8"), Some(Lang::Ko));
        assert_eq!(Lang::of_tag("en@euro"), Some(Lang::En));
    }

    #[test]
    fn posix_locales() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
        assert_eq!(locale_languages(env(&[("LANG", "ko_KR.UTF-8")])), ["ko_KR.UTF-8"]);
        assert_eq!(locale_languages(env(&[("LANGUAGE", "en:ko"), ("LANG", "ko_KR.UTF-8")])), ["en", "ko", "ko_KR.UTF-8"]);
        assert_eq!(locale_languages(env(&[("LANGUAGE", "ko"), ("LC_ALL", "C")])), ["C"]);
        assert_eq!(locale_languages(env(&[])), ["C"]);
    }

    #[test]
    fn tests_run_in_korean_unless_a_thread_switches() {
        assert_eq!(lang(), Lang::Ko);
        assert_eq!(msg().common.cancel, "취소");
        with_lang(Lang::En, || assert_eq!(msg().common.cancel, "Cancel"));
        assert_eq!(lang(), Lang::Ko);
    }

    // The other crates' test binaries are known by their names (cfg!(test) is this crate's only), wherever cargo
    // puts them: an English CI runner gave their tests English texts once the build folder moved them out of deps/.
    #[test]
    fn test_binaries_are_known_by_name() {
        assert!(is_test_name("es_api-a505c3827b4ef8ad"));
        assert!(is_test_name("local_server-0123456789ABCDEF"));
        assert!(is_test_binary());
        for name in ["easy-study", "easy-study-next", "es_api-a505c3827b4ef8a", "-a505c3827b4ef8ad", "es_api-a505c3827b4ef8zz"] {
            assert!(!is_test_name(name), "{name}");
        }
    }
}
