//! English (ko.rs is the reference).

use super::*;

pub static TEXTS: Texts = Texts {
    common: Common {
        ok: "OK",
        cancel: "Cancel",
        close: "Close",
        copy: "Copy",
        connect: "Connect",
        retry: "Try again",
        no_resource_dir: |e| format!("Couldn't find the app's resource folder: {e}"),
        no_node: |path| format!("Couldn't find the Node.js that comes with the app: {path}. Try reinstalling the app."),
        exit_code: |code| format!("exit code {code}"),
        exit_signal: |sig| format!("signal {sig}"),
        exit_unknown: "exit status unknown",
    },
    chooser: Chooser {
        sub: "Where do you want to study?",
        local_title: "Run on this computer",
        local_hint: "The app runs the easy-study server on this computer. Lecture files and history are saved in the library folder below.",
        library_label: "Library",
        library_default: "This is the default location. To use an existing folder such as the repository's library/, press ‘Choose library folder…’.",
        library_custom: "You chose this folder. A server running from npm start can't use the same folder at the same time.",
        library_from_env: "This folder is set by the EASY_STUDY_DESKTOP_LIBRARY environment variable.",
        pick_library: "Choose library folder…",
        use_default: "Use default location",
        use_this_folder: "Use this folder",
        open_folder: "Open folder",
        remote_title: "Connect to another computer",
        remote_hint: "Connects to an easy-study server running in remote mode on another computer.",
        address: "Address",
        code: "Access code",
        code_placeholder: "Only the first time (e.g. k7qm2-x9fda-…)",
        remote_help: "The address and access code are shown in that computer's easy-study app (⚙ App settings › Access from \
                      other devices) or in the terminal that ran npm run start:remote. http only works on the same network \
                      (home or school Wi-Fi, Tailscale), and https needs a certificate this computer trusts (e.g. tailscale serve).",
        remember: "Connect right away next time",
        remember_hint: "When on, the app connects right away next time without this screen. You can change this anytime in ⚙ App settings.",
        running: "The server on this computer is running. Press ‘Connect’ to go back to it.",
        checking: "Checking the connection…",
        connecting: "Connecting…",
        log_summary: "Server log (last lines)",
        log_file: |path| format!("Full log: {path}"),
        settings: "⚙ App settings",
        theme: "Theme",
        theme_system: "Use system setting",
        theme_light: "Light",
        theme_dark: "Dark",
        version: |v| format!("Version {v}"),
    },
    library: Library {
        pick_title: "Choose library folder",
        unreadable: |e| format!("Can't read this folder ({e}). Use it anyway?"),
        not_a_library: |name| {
            format!("The folder ‘{name}’ isn't empty and doesn't look like an easy-study library. Each lecture gets its own folder inside it. Use this folder anyway?")
        },
        from_env: |var| format!("The {var} environment variable sets the library folder."),
        not_a_folder: |path| format!("Not a folder: {path}"),
        not_writable: |path, e| format!("Can't write to this folder: {path} ({e})"),
        changed_stopping: "Library folder changed. The server that was running was stopped — press ‘Connect’ to start it with the new folder.",
        changed: "Library folder changed.",
    },
    launch: Launch {
        crashed: "The app closed right after it connected last time, so the connection screen comes first this time. Choose where to connect.",
        connecting: |saved| format!("Connecting to {saved}…"),
        saved_failed: |e| format!("Couldn't connect to the saved server. {e}"),
    },
    server: Server {
        starting: "Starting the easy-study server on this computer…",
        no_entry: |path| format!("Couldn't find the easy-study server that comes with the app: {path}. Try reinstalling the app."),
        no_library: |path, e| format!("Can't create the library folder: {path} ({e})"),
        spawn_failed: |e, node| format!("Couldn't start the server: {e} ({node})"),
        not_ready: |secs| format!("The easy-study server on this computer wasn't ready within {secs} seconds, so it was stopped."),
        exited: |how| format!("The easy-study server on this computer stopped unexpectedly ({how}). Press ‘Connect’ to start it again."),
        not_started: |how| format!("Couldn't start the easy-study server on this computer ({how})."),
        too_old: |origin, version| {
            format!("The easy-study server at {origin} ({version}) is older than this app. Update easy-study on that computer, then connect again.")
        },
    },
    remote: Remote {
        enter_address: |example| format!("Enter the address of the computer to connect to (e.g. {example})."),
        bad_address: |example| format!("That address isn't valid (e.g. {example})."),
        http_only: "Only http:// or https:// addresses work.",
        no_host: |example| format!("The address has no computer name or IP (e.g. {example})."),
        no_credentials: "Don't put a user name or password in the address. Enter the access code in the field below.",
        unresolved: |host| format!("Can't find the address {host}. Check the computer name or IP address."),
        unresolved_short: |host| format!("Can't find the address {host}."),
        public_http: |shown| {
            format!(
                "{shown} is outside this network. Unencrypted http:// only connects to computers on the same network (home or \
                 school Wi-Fi, Tailscale). To connect over the internet, use an https:// address (e.g. tailscale serve)."
            )
        },
        receive_failed: |host, port, e| format!("No answer from {host}:{port}: {e}"),
        connect_failed: |host, port| {
            format!(
                "Can't connect to {host}:{port}. Check that easy-study runs in remote mode on that computer \
                 (npm run start:remote), that it's on the same network, and that a firewall isn't blocking it."
            )
        },
        local_network: " This Mac may be keeping easy-study off the local network: turn on easy-study in System Settings › \
                        Privacy & Security › Local Network, then connect again.",
        not_https: |host, port, err| {
            format!(
                "{host}:{port} doesn't answer over HTTPS ({err}). An easy-study server started without a certificate \
                 (npm run start:remote) opens over http: on the same network, try changing the address to http://."
            )
        },
        untrusted: |host, err| {
            format!(
                "This computer doesn't trust the HTTPS certificate of {host} ({err}). The app can't accept a \
                 self-signed certificate: use a trusted certificate such as tailscale serve / tailscale cert, or install \
                 mkcert's root certificate on this computer. On the same network, an http:// address works too."
            )
        },
        tls_failed: |host, port, err| {
            format!(
                "Couldn't make an HTTPS connection to {host}:{port} ({err}). Check the address and port, and that the \
                 server is open over https. On the same network, an http:// address works too."
            )
        },
        redirected: |origin, to| format!("{origin} redirects to another address ({to}). Try connecting to that address."),
        not_easy_study: |origin, status| format!("No easy-study server found at {origin} (HTTP {status}). Check the address and port number."),
        code_needed: "This server needs an access code. Enter the access code shown on that computer.",
        code_wrong: "The access code isn't right. Check the code shown on that computer (if a new code was made, enter the new one).",
    },
    main: Main {
        change_connection: "Change connection…",
        connected_local: "This computer",
        connected_remote: |origin| format!("Connected to {origin}"),
        lectures: |n| if n == 1 { "1 lecture".to_string() } else { format!("{n} lectures") },
        no_lectures: "No lectures yet.",
        loading: "Loading…",
        load_failed: |e| format!("Couldn't load: {e}"),
        show_side: "Show side panel",
        hide_side: "Hide side panel",
    },
    org: Org {
        courses: "Courses",
        uncategorized: "Uncategorized",
        lecture_count: |n| if n == 1 { "1 lecture".to_string() } else { format!("{n} lectures") },
        group_contents: |groups, courses| {
            let c = if courses == 1 { "1 course".to_string() } else { format!("{courses} courses") };
            if groups == 0 { c } else if groups == 1 { format!("1 group · {c}") } else { format!("{groups} groups · {c}") }
        },
        group_empty: "Empty",
        slide_count: |n| if n == 1 { "1 slide".to_string() } else { format!("{n} slides") },
        uploaded_on: |date| format!("uploaded {date}"),
        converting: "Converting",
        failed: "Failed",
        processing_error: "Something went wrong while processing it",
        converting_slides: |done, total| format!("Converting slides {done} / {total}"),
        analyzing_pdf: "Analyzing the PDF…",
        digest_ready: "Digest",
        digest_running: "Making digest",
        digest_partial: "Partial digest",
        course_empty: "No lectures yet.",
        unit_empty: "This section is empty.",
        uncategorized_empty: "No uncategorized lectures.",
        no_docs_yet: "No documents yet. Upload the PDF of your lecture slides.",
        course_hint: "Put lectures in a course and the LLM knows the earlier ones when it explains the next.",
        load_failed: |e| format!("Couldn't load the courses: {e}"),
        layout_failed: |e| format!("Couldn't load the arrangement of the courses (groups, order), so they're shown in the order they were made: {e}"),
        back_to_library: "Library",
    },
    picker: Picker {
        placeholder: "Choose a lecture…",
        no_docs: "No lectures",
        button_title: |shortcut| format!("Choose a lecture ({shortcut})"),
        prev_title: |title| format!("Previous lecture: {title}"),
        next_title: |title| format!("Next lecture: {title}"),
        no_prev: "It's the course's first lecture",
        no_next: "It's the course's last lecture",
        search_placeholder: "Find by lecture or course name…",
        recent: "Recent",
        courses: "Courses",
        all_lectures: "Lectures",
        results: |n| if n == 1 { "1 result".to_string() } else { format!("{n} results") },
        no_results: "No lecture matches",
        converting: |percent| format!("Converting {percent}%"),
        failed: "Conversion failed",
        left_at: |slide, total| format!("{slide}/{total}"),
        add_pdf: "Add PDF",
        add_pdf_to: |course| format!("Add PDF ({course})"),
    },
    versions: Versions {
        menu: "Upload new version",
        pick_pdf: "Choose the new version's PDF",
        title: "New version",
        uploading: "Uploading…",
        analyzing: "Analyzing the PDF…",
        converting: |done, total| format!("Converting slides {done} / {total}"),
        same: |n| format!("Same {n}"),
        changed: |n| format!("Changed {n}"),
        added: |n| format!("New {n}"),
        removed: |n| format!("Removed {n}"),
        unchanged: "No slide changed",
        changed_heading: "Changed slides",
        added_heading: "New slides",
        removed_heading: "Removed slides",
        moved: "Moved",
        page: |n| format!("p.{n}"),
        kept_on_removed: |items, memos| {
            let plural = |n: u32, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
            let mut parts = Vec::new();
            if items > 0 {
                parts.push(plural(items, "annotation", "annotations"));
            }
            if memos > 0 {
                parts.push(plural(memos, "memo", "memos"));
            }
            format!("{} on the removed slides will be kept in Memos › Removed slides", parts.join(" and "))
        },
        questions_moved: |n| format!("{n} {} to the nearest slide", if n == 1 { "question moves" } else { "questions move" }),
        unrelated: "This is very different from the lecture. Make sure it is not another lecture’s PDF.",
        apply: "Switch to the new version",
        applying: "Switching…",
        gone: "The new version is gone. Upload it again.",
        failed: |m| format!("Could not prepare the new version: {m}"),
        applied: |t| format!("‘{t}’ now uses the new version"),
        banner_applied: "Switched to the new version",
        banner_undone: "Back to the previous version",
        banner_changed: |n| format!("{n} changed"),
        banner_added: |n| format!("{n} new"),
        banner_removed: |n| format!("{n} removed"),
        prev: "Previous changed slide",
        next: "Next changed slide",
        undo: "Undo",
        dismiss: "Close",
        undo_confirm_title: "Go back to the version before the upload?",
        undo_confirm_message: "Annotations and chats made since then move along.",
        undone_toast: "Back to the previous version",
        undo_failed: |m| format!("Could not undo: {m}"),
        badge_changed: "Changed",
        badge_added: "New",
    },
    organize: Organize {
        add_course: "＋ Course",
        add_group: "＋ Group",
        upload_pdf: "Upload PDF",
        add_lecture: "＋ Add lecture",
        create: "Create",
        new_course_name: "New course name",
        new_group_name: "New group name",
        new_unit_name: "Name of the new section",
        name_keys: "Enter to save · Esc to cancel",
        group_add_course: "New course inside",
        group_add_group: "New group inside",
        rename: "Rename",
        delete: "Delete",
        delete_group: "Delete group",
        delete_course: "Delete course",
        add_unit: "Add section",
        delete_unit: "Delete section",
        move_to_course: "Move to course",
        remove_from_course: "Remove from course",
        move_to_unit: "Move to section",
        remove_from_unit: "Take out of the section",
        delete_course_title: |t| format!("Delete the course ‘{t}’?"),
        delete_course_kept: |n| {
            if n == 1 { "Its lecture isn't deleted; it moves to ‘Uncategorized’.".to_string() } else { format!("Its {n} lectures aren't deleted; they move to ‘Uncategorized’.") }
        },
        delete_course_empty: "This course is empty.",
        delete_group_title: |t| format!("Delete the group ‘{t}’?"),
        delete_group_kept: |groups, courses| {
            let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
            if groups > 0 {
                let and = if courses > 0 { format!(" and {}", plural(courses, "course", "courses")) } else { String::new() };
                format!("The {}{and} in it aren't deleted; they stay where the group was.", plural(groups, "group", "groups"))
            } else if courses == 1 {
                "The course in it and its lectures aren't deleted; they stay where the group was.".to_string()
            } else {
                format!("The {courses} courses in it and their lectures aren't deleted; they stay where the group was.")
            }
        },
        delete_group_empty: "This group is empty.",
        delete_unit_title: |t| format!("Delete the section ‘{t}’?"),
        delete_unit_kept: |n, into| {
            let lectures = if n == 1 { "1 lecture".to_string() } else { format!("{n} lectures") };
            match into {
                None => format!("Its {lectures} stay, outside any section (at the top of the course)."),
                Some(u) => format!("Its {lectures} stay and join the section above, ‘{u}’."),
            }
        },
        delete_lecture_title: |t| format!("Delete ‘{t}’?"),
        delete_lecture_message: "The uploaded PDF and every file made from it (slide images, conversations, notes, digest, annotations, recordings) will be deleted, and it will be removed from its course.",
        conflict: "Another tab or device changed this first. The lists are reloaded, so try again",
        failed: |what, e| format!("{what}: {e}"),
        fail: crate::OrganizeFailed {
            uncategorize_lecture: "Couldn't take the lecture out of its course, so it was put back",
            move_lecture: "Couldn't move the lecture, so it was put back",
            move_course: "Couldn't move the course, so it was put back",
            move_group: "Couldn't move the group, so it was put back",
            rename_course: "Couldn't rename the course",
            rename_group: "Couldn't rename the group",
            delete_course: "Couldn't delete the course",
            delete_group: "Couldn't delete the group",
            create_course: "Couldn't create the course",
            create_group: "Couldn't create the group",
            move_unit: "Couldn't move the section, so it was put back",
            create_unit: "Couldn't create the section",
            rename_unit: "Couldn't rename the section",
            delete_unit: "Couldn't delete the section",
            refresh: "Couldn't load the courses",
            rename_lecture: "Couldn't rename the lecture",
            delete_lecture: "Couldn't delete the lecture",
        },
        gone: crate::OrganizeGone {
            target_course: "The course to move it to was deleted elsewhere",
            course: "This course was deleted elsewhere",
            target_group: "The group to move it to was deleted elsewhere",
            group: "This group was deleted elsewhere",
            unit: "This section was deleted elsewhere",
        },
        uploading: |name| format!("Uploading ‘{name}’…"),
        upload_failed: |name, e| format!("Couldn't upload ‘{name}’: {e}"),
        not_pdf: |name| format!("‘{name}’ isn't a PDF"),
        pick_pdfs: "Lecture PDFs to upload",
        drop_here: |place| format!("Drop to upload to ‘{place}’"),
    },
    viewer: Viewer { fit: "Fit" },
    digest: Digest {
        tab: "Digest",
        partial: "Partial",
        redo_confirm_title: "Make the digest again from scratch?",
        redo_confirm_message: "Every slide is shown to the LLM and digested again (this takes time and uses your LLM quota).",
        start_title: |llm| format!("Uses {llm} — change the LLM under ‘New chat’ in the Chat tab or in Settings › Study"),
        made_with: |llm| format!("Uses {llm} · may take a few minutes"),
        outdated: "This summary was made before the slide digests changed. Use ‘Redo lecture summary’ above to make a new one.",
        load_failed: |e| format!("Couldn't load the digest: {e}"),
        intro_title: "No digest yet",
        intro: (
            "The LLM reads the images of the ",
            " itself, transcribes them as they are (formulas, tables and code included), then adds explanations and key points. Once made, the digest is reused.",
        ),
        slides: |n| if n == 1 { "1 slide".into() } else { format!("{n} slides") },
        tip_faster: "New chats get this text instead of the images, which is faster and cheaper",
        tip_formulas: "Formulas, tables and symbols (α, ε, ∪, ∈ …) that text extraction garbles are read accurately from the images",
        tip_course: "In a course, this lecture's summary is sent along when you study the next lectures",
        tip_auto: "It starts by itself when you create the first chat",
        make: "Make digest",
        still_running: |done, total| format!("Still being digested ({done} / {total} done)"),
        not_yet: "This slide isn't digested yet. Use ‘Continue’ to fill it in.",
        whole_summary: |outdated| format!("Summary of the whole lecture{}", if outdated { " (earlier summary)" } else { "" }),
        summary: "Lecture summary",
        no_summary: "No lecture summary yet.",
        mode_current: "Current slide",
        mode_all: "All",
        tokens: |n| format!("{n} tokens"),
        redo: "Redo",
        stop: "Stop",
        refresh: "Refresh",
        hint: "New chats reuse the digest instead of the slide images, which is faster and cheaper.",
        refresh_failed: |e| format!("Couldn't refresh: {e}"),
        untitled: "(untitled)",
        slide_failed: "Couldn't digest this slide — try again with ‘Continue’",
        waiting: "Waiting…",
        not_digested: "Not digested yet",
        go_to_slide: "Go to this slide",
        copy_path: "Click to copy the path",
        path_copied: "Path copied",
        continue_: "Continue",
        retry_failed: "Retry failed slides",
        redo_summary: "Redo lecture summary",
        make_summary: "Make lecture summary",
        status_running: "Making digest",
        status_failed: |n| format!("Digest · {n} failed"),
        status_partial: "Digest (partial)",
        status_summary_outdated: |n| format!("Digest done · {} · summary needs updating", if n == 1 { "1 slide".into() } else { format!("{n} slides") }),
        status_no_summary: |n| format!("Digest done · {} · no summary", if n == 1 { "1 slide".into() } else { format!("{n} slides") }),
        status_complete: |n| format!("Digest done · {}", if n == 1 { "1 slide".into() } else { format!("{n} slides") }),
        status_aborted: "Stopped",
        status_error: "Stopped by an error",
        status_none: "Digest",
        hint_outdated: "The lecture summary shown was made before the slide digests changed. Use ‘Redo lecture summary’ to redo just the summary.",
        hint_missing: "Use ‘Make lecture summary’ to make just the summary.",
        done: "The digest is done",
        done_with_failures: |n| format!("Digest made ({} failed)", if n == 1 { "1 slide".into() } else { format!("{n} slides") }),
        failed: |e| format!("Couldn't make the digest: {e}"),
        already_running: "The digest is already being made.",
        start_failed: |e| format!("Couldn't start the digest: {e}"),
        abort_failed: |e| format!("Couldn't stop the digest: {e}"),
        external_image: "External image",
    },
    llm: Llm {
        effort_name: |e| match e {
            "none" => Some("none"),
            "minimal" => Some("minimal"),
            "low" => Some("low"),
            "medium" => Some("medium"),
            "high" => Some("high"),
            "xhigh" => Some("very high"),
            "max" => Some("max"),
            "ultra" => Some("ultra"),
            _ => None,
        },
        reasoning: |e| format!("{e} reasoning"),
        no_llm: "No LLM available",
    },
    annot: Annot {
        tools: ["Select", "Box select", "Pen", "Eraser", "Highlighter", "Text highlight", "Rectangle", "Circle", "Text", "Memo"],
        tool_titles: [
            "Select: click an annotation to move or delete it · Shift+click for several",
            "Box select: drag on an empty area to select several annotations at once · Shift+click to add or remove (press again or Esc to turn off)",
            "Pen: write with the mouse or a tablet pen (press again or Esc to turn off)",
            "Eraser: erases the pen strokes it passes over (press again or Esc to turn off)",
            "Highlighter: drag over a line of text to highlight along it (press again or Esc to turn off)",
            "Text highlight: drag over text to highlight whole words (press again or Esc to turn off)",
            "Rectangle: drag to draw (press again or Esc to turn off)",
            "Circle: drag to draw (press again or Esc to turn off)",
            "Text box: click or drag to create one, then type (press again or Esc to turn off)",
            "Memo: click to stick a memo where you clicked (press again or Esc to turn off)",
        ],
        group: "Annotation tools",
        colors: ["Yellow", "Green", "Pink", "Blue", "Black", "Red"],
        color_title: |c| format!("Color for new annotations: {c}"),
        ink_color_title: |c| format!("Pen color: {c}"),
        ink_widths: ["Thin", "Medium", "Thick"],
        ink_width_title: |w| format!("Pen width: {w}"),
        undo_title: "Undo: takes back the last annotation edit (⌘Z/Ctrl+Z)",
        redo_title: "Redo: does the undone edit again (⌘⇧Z/Ctrl+Y)",
        undone: "Undone",
        redone: "Redone",
        show_layer: "Show annotations",
        hide_layer: "Hide annotations",
        unsaved: "Not saved",
        unsaved_title: "Couldn't save this slide's annotations to the server. They'll be saved with your next edit once you're connected.",
        conflict_reloaded: "The annotations changed elsewhere, so they were reloaded",
        too_many_items: |max| format!("This slide can't take more annotations (up to {max})"),
        too_many_hidden: "Too many hidden question markers",
        too_much_on_slide: "There is too much on this slide",
        save_failed: |reason| format!("Couldn't save the annotations: {reason}"),
        layout_pending: "The text positions of this slide are still being prepared — try again in a moment",
        no_text: "No text was found on this slide",
        delete_title: "Delete this annotation (Delete)",
        delete_many_title: |n| if n == 1 { "Delete 1 selected annotation (Delete)".into() } else { format!("Delete {n} selected annotations (Delete)") },
        deselect_title: "Deselect (Esc)",
        color_all_title: |c| format!("All selected: {c}"),
        text_placeholder: "Text…",
        memo_fallback: "Memo",
        memo_placeholder: "Memo…",
        collapse_title: "Collapse memo",
        expand_title: "Expand memo",
        confirm_delete_title: |n| if n == 1 { "Delete 1 annotation?".into() } else { format!("Delete {n} annotations?") },
        confirm_delete_message: |memos| if memos == 1 { "A memo with text will be deleted too".into() } else { format!("{memos} memos with text will be deleted too") },
        confirm_delete_memo: "Delete this memo?",
        delete: "Delete",
        count: |n| format!("{n}"),
        collapse: "Collapse",
        expand: "Expand",
        size_down: "Decrease text size",
        size_up: "Increase text size",
        memo_size_down: "Decrease memo text size",
        memo_size_up: "Increase memo text size",
        size_title: |pt| format!("Text size {pt} pt (4–72 pt, at slide scale)"),
        memo_size_title: |pt| format!("Memo text size {pt} pt (4–72 pt, at slide scale)"),
        fonts: ["Default", "Serif", "Monospace"],
        font_title: |f| format!("Font: {f}"),
        bold: "Bold",
        tutor_shown_title: "Shown to tutor — this memo goes along when you ask a question (click to hide)",
        tutor_hidden_title: "Hidden from tutor — the tutor doesn't see this memo (click to show)",
    },
    format: Format {
        date: |y, m, d| format!("{} {d}, {y}", MONTHS[(m.clamp(1, 12) - 1) as usize]),
        time: |h, m| clock(h, m),
        day_time: |mo, d, h, m| format!("{} {d}, {}", MONTHS[(mo.clamp(1, 12) - 1) as usize], clock(h, m)),
        tokens: crate::tokens_en,
    },
};

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "3:42 PM".
fn clock(h: i8, m: i8) -> String {
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    format!("{h12}:{m:02} {}", if h < 12 { "AM" } else { "PM" })
}
