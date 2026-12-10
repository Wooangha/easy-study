//! Korean: the reference texts (lib.rs). Every other language has the same fields (en.rs).

use super::*;

pub static TEXTS: Texts = Texts {
    common: Common {
        ok: "확인",
        cancel: "취소",
        close: "닫기",
        copy: "복사",
        connect: "연결",
        retry: "다시 시도",
        no_resource_dir: |e| format!("앱의 리소스 폴더를 찾지 못했어요: {e}"),
        no_node: |path| format!("앱에 들어 있는 Node.js를 찾지 못했어요: {path}. 앱을 다시 설치해 보세요."),
        exit_code: |code| format!("종료 코드 {code}"),
        exit_signal: |sig| format!("신호 {sig}"),
        exit_unknown: "종료 상태를 알 수 없음",
    },
    chooser: Chooser {
        sub: "어디에서 공부할까요?",
        local_title: "이 컴퓨터에서 실행",
        local_hint: "앱이 이 컴퓨터에서 easy-study 서버를 실행해요. 강의 자료와 기록은 아래 라이브러리 폴더에 저장돼요.",
        library_label: "라이브러리",
        library_default: "기본 위치예요. 저장소의 library/ 같은 기존 폴더를 쓰려면 \"라이브러리 폴더 선택…\"을 누르세요.",
        library_custom: "직접 고른 폴더예요. 같은 폴더를 npm start로 실행 중인 서버와 함께 쓸 수는 없어요.",
        library_from_env: "EASY_STUDY_DESKTOP_LIBRARY 환경 변수로 지정된 폴더예요.",
        pick_library: "라이브러리 폴더 선택…",
        use_default: "기본 위치로",
        use_this_folder: "이 폴더 쓰기",
        open_folder: "폴더 열기",
        remote_title: "다른 컴퓨터에 연결",
        remote_hint: "다른 컴퓨터에서 원격 모드로 실행 중인 easy-study 서버에 접속해요.",
        address: "주소",
        code: "접속 코드",
        code_placeholder: "처음 연결할 때만 (예: k7qm2-x9fda-…)",
        remote_help: "주소와 접속 코드는 그 컴퓨터의 easy-study 앱(⚙ 앱 설정 › 다른 기기에서 접속) 또는 npm run start:remote를 \
                      실행한 터미널에 표시돼요. http는 같은 네트워크(집·학교 Wi-Fi, Tailscale)에서만 쓸 수 있고, https는 이 컴퓨터가 \
                      신뢰하는 인증서(예: tailscale serve)여야 해요.",
        remember: "다음에도 바로 연결",
        remember_hint: "켜 두면 다음부터 이 화면 없이 바로 연결해요. ⚙ 앱 설정에서 언제든 바꿀 수 있어요.",
        running: "이 컴퓨터의 서버가 실행 중이에요. \"연결\"을 누르면 돌아가요.",
        checking: "연결할 수 있는지 확인하는 중…",
        connecting: "연결하는 중…",
        log_summary: "서버 로그 (마지막 줄)",
        log_file: |path| format!("전체 로그: {path}"),
        settings: "⚙ 앱 설정",
        theme: "화면 테마",
        theme_system: "시스템 설정 따르기",
        theme_light: "라이트",
        theme_dark: "다크",
        version: |v| format!("버전 {v}"),
    },
    library: Library {
        pick_title: "라이브러리 폴더 선택",
        unreadable: |e| format!("이 폴더를 읽을 수 없어요 ({e}). 그래도 쓸까요?"),
        not_a_library: |name| {
            format!("'{name}' 폴더는 비어 있지 않고 easy-study 라이브러리처럼 보이지 않아요. 강의마다 폴더가 이 안에 만들어져요. 그래도 이 폴더를 쓸까요?")
        },
        from_env: |var| format!("{var} 환경 변수가 라이브러리 폴더를 정하고 있어요."),
        not_a_folder: |path| format!("폴더가 아니에요: {path}"),
        not_writable: |path, e| format!("이 폴더에 쓸 수 없어요: {path} ({e})"),
        changed_stopping: "라이브러리 폴더를 바꿨어요. 실행 중이던 서버를 껐어요 — \"연결\"을 누르면 새 폴더로 시작해요.",
        changed: "라이브러리 폴더를 바꿨어요.",
    },
    launch: Launch {
        crashed: "지난번에 연결한 직후 앱이 닫혀서 이번에는 연결 선택 화면을 먼저 보여 드려요. 연결할 곳을 골라 주세요.",
        connecting: |saved| format!("{saved} 에 연결하는 중…"),
        saved_failed: |e| format!("저장된 연결 대상에 연결하지 못했어요. {e}"),
    },
    server: Server {
        starting: "이 컴퓨터에서 easy-study 서버를 시작하는 중…",
        no_entry: |path| format!("앱에 들어 있는 easy-study 서버를 찾지 못했어요: {path}. 앱을 다시 설치해 보세요."),
        no_library: |path, e| format!("라이브러리 폴더를 만들 수 없어요: {path} ({e})"),
        spawn_failed: |e, node| format!("서버를 시작하지 못했어요: {e} ({node})"),
        not_ready: |secs| format!("이 컴퓨터의 easy-study 서버가 {secs}초 안에 준비되지 않아 멈췄어요."),
        exited: |how| format!("이 컴퓨터의 easy-study 서버가 예기치 않게 종료됐어요 ({how}). \"연결\"을 누르면 다시 시작해요."),
        not_started: |how| format!("이 컴퓨터에서 easy-study 서버를 시작하지 못했어요 ({how})."),
        too_old: |origin, version| {
            format!("{origin} 의 easy-study 서버({version})가 이 앱보다 오래됐어요. 그 컴퓨터의 easy-study를 업데이트한 뒤 다시 연결하세요.")
        },
    },
    remote: Remote {
        enter_address: |example| format!("연결할 컴퓨터의 주소를 입력하세요 (예: {example})."),
        bad_address: |example| format!("주소 형식이 올바르지 않아요 (예: {example})."),
        http_only: "http:// 또는 https:// 주소만 쓸 수 있어요.",
        no_host: |example| format!("주소에 컴퓨터 이름이나 IP가 없어요 (예: {example})."),
        no_credentials: "주소에 사용자 이름이나 비밀번호를 넣지 마세요. 접속 코드는 아래 칸에 입력하세요.",
        unresolved: |host| format!("{host} 주소를 찾을 수 없어요. 컴퓨터 이름이나 IP 주소를 확인하세요."),
        unresolved_short: |host| format!("{host} 주소를 찾을 수 없어요."),
        public_http: |shown| {
            format!(
                "{shown}은(는) 이 네트워크 밖의 주소예요. 암호화되지 않은 http:// 로는 같은 네트워크(집·학교 Wi-Fi, Tailscale)의 \
                 컴퓨터에만 연결할 수 있어요. 인터넷을 거쳐 연결하려면 https:// 주소(예: tailscale serve)를 쓰세요."
            )
        },
        receive_failed: |host, port, e| format!("{host}:{port}에서 응답을 받지 못했어요: {e}"),
        connect_failed: |host, port| {
            format!(
                "{host}:{port}에 연결할 수 없어요. 그 컴퓨터에서 easy-study가 원격 모드로 실행 중인지 \
                 (npm run start:remote), 같은 네트워크에 있는지, 방화벽이 막고 있지 않은지 확인하세요."
            )
        },
        local_network: " 이 Mac이 easy-study의 로컬 네트워크 접근을 막고 있을 수도 있어요: 시스템 설정 › 개인정보 보호 및 보안 › \
                        로컬 네트워크에서 easy-study를 켠 뒤 다시 연결하세요.",
        not_https: |host, port, err| {
            format!(
                "{host}:{port}은(는) HTTPS로 응답하지 않아요 ({err}). 인증서 없이 켠 easy-study 서버(npm run start:remote)는 \
                 http로 열려요: 같은 네트워크라면 주소를 http:// 로 바꿔 보세요."
            )
        },
        untrusted: |host, err| {
            format!(
                "{host}의 HTTPS 인증서를 이 컴퓨터가 신뢰하지 않아요 ({err}). 앱은 자체 서명 인증서를 받아들일 수 없어요: \
                 tailscale serve / tailscale cert처럼 신뢰받는 인증서를 쓰거나, mkcert의 루트 인증서를 이 컴퓨터에 설치하세요. \
                 같은 네트워크라면 http:// 주소도 쓸 수 있어요."
            )
        },
        tls_failed: |host, port, err| {
            format!(
                "{host}:{port}와(과) HTTPS 연결을 맺지 못했어요 ({err}). 주소와 포트가 맞는지, 그 서버가 https로 열려 있는지 \
                 확인하세요. 같은 네트워크라면 http:// 주소도 쓸 수 있어요."
            )
        },
        redirected: |origin, to| format!("{origin} 은(는) 다른 주소({to})로 넘어가요. 그 주소로 연결해 보세요."),
        not_easy_study: |origin, status| format!("{origin} 에서 easy-study 서버를 찾지 못했어요 (HTTP {status}). 주소와 포트 번호를 확인하세요."),
        code_needed: "이 서버는 접속 코드가 필요해요. 그 컴퓨터에 표시된 접속 코드를 입력하세요.",
        code_wrong: "접속 코드가 맞지 않아요. 그 컴퓨터에 표시된 코드를 다시 확인하세요 (코드를 새로 만들었다면 새 코드를 입력하세요).",
    },
    main: Main {
        change_connection: "연결 대상 바꾸기…",
        connected_local: "이 컴퓨터",
        connected_remote: |origin| format!("{origin} 에 연결됨"),
        lectures: |n| format!("강의 {n}개"),
        no_lectures: "아직 강의가 없어요.",
        loading: "불러오는 중…",
        load_failed: |e| format!("불러오지 못했어요: {e}"),
    },
    org: Org {
        courses: "과목",
        uncategorized: "미분류",
        lecture_count: |n| format!("강의 {n}개"),
        group_contents: |groups, courses| if groups > 0 { format!("그룹 {groups}개 · 과목 {courses}개") } else { format!("과목 {courses}개") },
        group_empty: "비어 있음",
        slide_count: |n| format!("{n}장"),
        uploaded_on: |date| format!("{date} 올림"),
        converting: "변환 중",
        failed: "처리 실패",
        processing_error: "처리 중 오류가 발생했어요",
        converting_slides: |done, total| format!("슬라이드 변환 중 {done} / {total}"),
        analyzing_pdf: "PDF 분석 중…",
        digest_ready: "정리본",
        digest_running: "정리 중",
        digest_partial: "정리본 일부",
        course_empty: "아직 강의가 없어요.",
        unit_empty: "비어 있는 섹션이에요.",
        uncategorized_empty: "미분류 강의가 없어요.",
        no_docs_yet: "아직 문서가 없어요. 강의 자료 PDF를 올려 보세요.",
        course_hint: "과목을 만들어 강의를 묶으면, 다음 강의를 공부할 때 LLM이 이전 강의들을 알고 설명해요.",
        load_failed: |e| format!("과목 목록을 불러오지 못했어요: {e}"),
        layout_failed: |e| format!("과목 배치(그룹·순서)를 불러오지 못해서 과목을 만든 순서대로 보여 줘요: {e}"),
        back_to_library: "라이브러리",
    },
    picker: Picker {
        placeholder: "강의 선택…",
        no_docs: "강의 없음",
        button_title: |shortcut| format!("강의 선택 ({shortcut})"),
        prev_title: |title| format!("이전 강의: {title}"),
        next_title: |title| format!("다음 강의: {title}"),
        no_prev: "과목의 첫 강의예요",
        no_next: "과목의 마지막 강의예요",
        search_placeholder: "강의나 과목 이름으로 찾기…",
        recent: "최근",
        courses: "과목",
        all_lectures: "강의",
        results: |n| format!("검색 결과 {n}개"),
        no_results: "찾는 강의가 없어요",
        converting: |percent| format!("변환 중 {percent}%"),
        failed: "변환 실패",
        left_at: |slide, total| format!("{slide}/{total}"),
        add_pdf: "PDF 추가",
        add_pdf_to: |course| format!("PDF 추가 ({course})"),
    },
    versions: Versions {
        menu: "새 버전 올리기",
        pick_pdf: "새 버전 PDF 고르기",
        title: "새 버전 확인",
        uploading: "올리는 중…",
        analyzing: "PDF 분석 중…",
        converting: |done, total| format!("슬라이드 변환 중 {done} / {total}"),
        same: |n| format!("그대로 {n}"),
        changed: |n| format!("수정 {n}"),
        added: |n| format!("새로 {n}"),
        removed: |n| format!("빠짐 {n}"),
        unchanged: "바뀐 장이 없어요",
        changed_heading: "수정된 장",
        added_heading: "새로 생긴 장",
        removed_heading: "빠지는 장",
        moved: "이동",
        page: |n| format!("p.{n}"),
        kept_on_removed: |items, memos| {
            let parts: Vec<String> = [(items, "필기"), (memos, "메모")].iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{what} {n}개")).collect();
            format!("빠지는 장의 {}는 메모 탭 › 빠진 슬라이드에 보관돼요", parts.join("·"))
        },
        questions_moved: |n| format!("질문 {n}개는 가까운 장으로 옮겨져요"),
        unrelated: "이 강의와 많이 달라요. 다른 강의 PDF가 아닌지 확인해 주세요.",
        apply: "새 버전으로 바꾸기",
        applying: "바꾸는 중…",
        gone: "새 버전을 찾을 수 없어요. 다시 올려 주세요.",
        failed: |m| format!("새 버전을 준비하지 못했어요: {m}"),
        applied: |t| format!("{} 새 버전으로 바꿨어요", crate::with_particle(&format!("‘{t}’"), "을", "를")),
        banner_applied: "새 버전으로 바꿨어요",
        banner_undone: "이전 버전으로 되돌렸어요",
        banner_changed: |n| format!("수정 {n}"),
        banner_added: |n| format!("새로 {n}"),
        banner_removed: |n| format!("빠짐 {n}"),
        prev: "이전 바뀐 장",
        next: "다음 바뀐 장",
        undo: "되돌리기",
        dismiss: "닫기",
        undo_confirm_title: "새 버전을 올리기 전으로 되돌릴까요?",
        undo_confirm_message: "그 뒤에 한 필기·대화도 함께 옮겨져요.",
        undone_toast: "이전 버전으로 되돌렸어요",
        undo_failed: |m| format!("되돌리지 못했어요: {m}"),
        badge_changed: "수정",
        badge_added: "새로",
    },
    organize: Organize {
        add_course: "＋ 과목",
        add_group: "＋ 그룹",
        upload_pdf: "PDF 올리기",
        add_lecture: "＋ 강의 추가",
        create: "만들기",
        new_course_name: "새 과목 이름",
        new_group_name: "새 그룹 이름",
        new_unit_name: "새 섹션 이름",
        name_keys: "Enter로 저장 · Esc로 취소",
        group_add_course: "안에 과목 만들기",
        group_add_group: "안에 그룹 만들기",
        rename: "이름 바꾸기",
        delete: "삭제",
        delete_group: "그룹 삭제",
        delete_course: "과목 삭제",
        add_unit: "섹션 추가",
        delete_unit: "섹션 삭제",
        move_to_course: "과목으로 이동",
        remove_from_course: "과목에서 빼기",
        move_to_unit: "섹션으로 이동",
        remove_from_unit: "섹션에서 빼기",
        delete_course_title: |t| format!("과목 {} 삭제할까요?", crate::with_particle(&format!("‘{t}’"), "을", "를")),
        delete_course_kept: |n| format!("강의 {n}개는 지워지지 않고 ‘미분류’로 옮겨져요."),
        delete_course_empty: "비어 있는 과목이에요.",
        delete_group_title: |t| format!("그룹 {} 삭제할까요?", crate::with_particle(&format!("‘{t}’"), "을", "를")),
        delete_group_kept: |groups, courses| {
            if groups > 0 {
                let and = if courses > 0 { format!("와 과목 {courses}개") } else { String::new() };
                format!("안에 있는 그룹 {groups}개{and}는 지워지지 않고, 그룹이 있던 자리에 그대로 남아요.")
            } else {
                format!("안에 있는 과목 {courses}개와 강의는 지워지지 않고, 그룹이 있던 자리에 그대로 남아요.")
            }
        },
        delete_group_empty: "비어 있는 그룹이에요.",
        delete_unit_title: |t| format!("섹션 {} 삭제할까요?", crate::with_particle(&format!("‘{t}’"), "을", "를")),
        delete_unit_kept: |n, into| match into {
            None => format!("강의 {n}개는 지워지지 않고 섹션 밖(과목 맨 위)으로 옮겨져요."),
            Some(u) => format!("강의 {n}개는 지워지지 않고 바로 위 ‘{u}’ 섹션으로 합쳐져요."),
        },
        delete_lecture_title: |t| format!("{} 삭제할까요?", crate::with_particle(&format!("‘{t}’"), "을", "를")),
        delete_lecture_message: "업로드한 PDF와 여기서 만든 파일(슬라이드 이미지, 대화, 노트, 정리본, 필기, 녹음)이 모두 지워지고, 과목에서도 빠져요.",
        conflict: "다른 탭이나 기기에서 먼저 바뀌었어요. 새로 불러왔으니 다시 해 주세요",
        failed: |what, e| format!("{what}: {e}"),
        fail: crate::OrganizeFailed {
            uncategorize_lecture: "강의를 과목에서 빼지 못해 원래대로 되돌렸어요",
            move_lecture: "강의를 옮기지 못해 원래대로 되돌렸어요",
            move_course: "과목을 옮기지 못해 원래대로 되돌렸어요",
            move_group: "그룹을 옮기지 못해 원래대로 되돌렸어요",
            rename_course: "과목 이름을 바꾸지 못했어요",
            rename_group: "그룹 이름을 바꾸지 못했어요",
            delete_course: "과목을 삭제하지 못했어요",
            delete_group: "그룹을 삭제하지 못했어요",
            create_course: "과목을 만들지 못했어요",
            create_group: "그룹을 만들지 못했어요",
            move_unit: "섹션을 옮기지 못해 원래대로 되돌렸어요",
            create_unit: "섹션을 만들지 못했어요",
            rename_unit: "섹션 이름을 바꾸지 못했어요",
            delete_unit: "섹션을 삭제하지 못했어요",
            refresh: "과목 목록을 불러오지 못했어요",
            rename_lecture: "강의 이름을 바꾸지 못했어요",
            delete_lecture: "강의를 삭제하지 못했어요",
        },
        gone: crate::OrganizeGone {
            target_course: "옮길 과목이 다른 곳에서 삭제됐어요",
            course: "이 과목은 다른 곳에서 삭제됐어요",
            target_group: "옮길 그룹이 다른 곳에서 삭제됐어요",
            group: "이 그룹은 다른 곳에서 삭제됐어요",
            unit: "이 섹션은 다른 곳에서 삭제됐어요",
        },
        uploading: |name| format!("‘{name}’ 올리는 중…"),
        upload_failed: |name, e| format!("‘{name}’을(를) 올리지 못했어요: {e}"),
        not_pdf: |name| format!("‘{name}’은(는) PDF가 아니에요"),
        pick_pdfs: "올릴 강의 PDF",
        drop_here: |place| format!("놓으면 ‘{place}’에 올려요"),
    },
    viewer: Viewer { fit: "맞춤" },
    format: Format { date: |y, m, d| format!("{y}.{m}.{d}") },
};
