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
    viewer: Viewer { fit: "Fit" },
    format: Format {
        date: |y, m, d| {
            const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            format!("{} {d}, {y}", MONTHS[(m.clamp(1, 12) - 1) as usize])
        },
    },
};
