//! Startup, shutdown, everyday-action and idle costs on a copy of a real profile and a synthetic one: `NYAWIT_BENCH_DATA=<dir holding workspace files> cargo test --bin nyawit app::boot::bench -- --ignored --nocapture --test-threads=1`
//!
//! The standalone 10k-request benchmark builds its own data and needs no env var:
//! `cargo test --bin nyawit app::boot::bench::bench_10k -- --ignored --nocapture --test-threads=1`
//! (optionally `NYAWIT_BENCH_REQUESTS=N` to change the scale).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use iced::advanced::graphics::text::font_system;
use iced::advanced::renderer::{Headless, Style};
use iced::advanced::text::{self, Paragraph as _};
use iced::{Color, Pixels, Size, Task, alignment, mouse};
use iced_runtime::Action;
use iced_runtime::user_interface::{Cache, UserInterface};

use crate::app::AppState;
use crate::domain::collection::{Collection, SavedRequest};
use crate::domain::group::{Group, ImportedGroup};
use crate::domain::request::{BodyType, KeyValue, RawBodyType};
use crate::domain::response::HttpResponse;
use crate::i18n::t;
use crate::jobs::JobKind;
use crate::message::{
    AppMsg, ImportMsg, Message, PaletteMsg, RequestMsg, RequestTab, ResponseMsg, SettingsMsg,
    SidebarMsg,
};
use crate::services::storage;
use crate::state::session::AppSession;
use crate::state::tabs::{RequestTabState, TabManager, TabSnapshot};
use crate::test_support::bench_data;
use crate::ui::theme::{MONO, TEXT_MD, UI_FONT};

const FONTS: [&[u8]; 4] = [
    include_bytes!("../../../assets/fonts/lucide.ttf"),
    include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    include_bytes!("../../../assets/fonts/NotoSans-Medium.ttf"),
];
const VIEWPORT: Size = Size::new(1280.0, 800.0);
const CHILD: &str = "RM_BENCH_CHILD";
const SYNTH_TABS: usize = 50;
const SYNTH_FOLDERS: usize = 30;
const SYNTH_REQUESTS: usize = 2000;
/// Default scale of the standalone 10k benchmark. Can be lowered at runtime
/// with `NYAWIT_BENCH_REQUESTS` (see `bench_request_count`).
const SYNTH_REQUESTS_10K: usize = 10_000;
const LARGE_BODY: usize = 5 * 1024 * 1024;
const LARGE_RESPONSE: usize = 10 * 1024 * 1024;

fn ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1e3)
}

fn report(scenario: &str, stage: &str, d: Duration) {
    eprintln!("BENCH {scenario} | {stage} | {} ms", ms(d));
}

fn note(scenario: &str, what: &str) {
    eprintln!("BENCH {scenario} | {what}");
}

fn timed<T>(scenario: &str, stage: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    report(scenario, stage, start.elapsed());
    out
}

fn data() -> Option<PathBuf> {
    std::env::var_os("NYAWIT_BENCH_DATA").map(PathBuf::from)
}

/// Scale for `bench_10k`. `NYAWIT_BENCH_REQUESTS=N` overrides the 10,000
/// default (e.g. `N=100` for a quick debug smoke test). Values must leave at
/// least `SYNTH_TABS + 1` requests so the tab session can be restored.
fn bench_request_count() -> usize {
    std::env::var("NYAWIT_BENCH_REQUESTS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > SYNTH_TABS)
        .unwrap_or(SYNTH_REQUESTS_10K)
}

/// A copy of a profile on the data's own filesystem, so SQLite pays real
/// fsyncs (the test temp dir is a tmpfs here).
struct Scratch(PathBuf);

impl Scratch {
    fn copy_of(from: &Path, label: &str) -> Self {
        let parent = from.parent().unwrap_or(from);
        let path = parent.join(format!("bench-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        copy_dir(from, &path);
        Self(path)
    }

    /// A brand-new data dir for benchmarks that generate their own profile.
    /// Note: on this machine the system temp dir is a tmpfs, so SQLite does
    /// not pay real fsyncs here (unlike the `NYAWIT_BENCH_DATA` copies).
    fn fresh(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bench-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> PathBuf {
        self.0.clone()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Runs one `#[ignore]`d child test in a new process, so process-wide caches
/// (the font system, syntect, the glyph metrics) start cold.
fn in_fresh_process(test: &str, envs: &[(&str, &str)]) {
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("app::boot::bench::{test}"),
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .envs(envs.iter().copied())
        .status()
        .unwrap();
    assert!(status.success(), "{test} failed");
}

fn is_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

fn load_fonts() {
    let mut fonts = font_system().write().unwrap();
    for bytes in FONTS {
        fonts.load_font(std::borrow::Cow::Borrowed(bytes));
    }
}

fn glyph_width(content: &str) -> f32 {
    let text = text::Text {
        content,
        bounds: Size::INFINITE,
        size: Pixels(TEXT_MD),
        line_height: text::LineHeight::default(),
        font: MONO,
        align_x: text::Alignment::Left,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::default(),
    };
    <iced::Renderer as text::Renderer>::Paragraph::with_text(text).min_width()
}

/// Whole-window frames: view+layout (what iced rebuilds after every
/// message) and the draw pass (editor canvases build geometry here). The
/// app renders on wgpu, so the tiny-skia raster only runs with
/// `RM_BENCH_RENDER` set.
struct Frames {
    renderer: iced::Renderer,
    cache: Option<Cache>,
    render: bool,
}

struct Frame {
    layout: Duration,
    draw: Duration,
    render: Duration,
}

impl Frames {
    fn new() -> Self {
        let renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        Self {
            renderer,
            cache: None,
            render: std::env::var_os("RM_BENCH_RENDER").is_some(),
        }
    }

    fn frame(&mut self, scenario: &str, label: &str, state: &AppState) -> Frame {
        let theme = crate::ui::theme::Palette::iced_theme();
        let style = Style {
            text_color: state.tokens().text,
        };
        let start = Instant::now();
        let mut ui = UserInterface::build(
            crate::ui::layout::view(state),
            VIEWPORT,
            self.cache.take().unwrap_or_default(),
            &mut self.renderer,
        );
        let layout = start.elapsed();
        ui.draw(
            &mut self.renderer,
            &theme,
            &style,
            mouse::Cursor::Unavailable,
        );
        let drawn = start.elapsed();
        self.cache = Some(ui.into_cache());
        if self.render {
            let _ = self
                .renderer
                .screenshot(Size::new(1280, 800), 1.0, Color::BLACK);
        }
        let total = start.elapsed();
        let frame = Frame {
            layout,
            draw: drawn - layout,
            render: total - drawn,
        };
        let render = if self.render {
            format!(", render {} ms", ms(frame.render))
        } else {
            String::new()
        };
        note(
            scenario,
            &format!(
                "{label}: view+layout {} ms, draw {} ms{render}",
                ms(frame.layout),
                ms(frame.draw)
            ),
        );
        frame
    }

    /// One frame's pixels (RGBA, `VIS_W` x `VIS_H`), for the visual
    /// regression harness: the same draw + `renderer.screenshot` path as
    /// `frame`, minus the timing and the `RM_BENCH_RENDER` gate.
    fn screenshot_frame(&mut self, state: &AppState) -> Vec<u8> {
        self.screenshot_frame_size(state, VIS_W, VIS_H)
    }

    fn screenshot_frame_size(&mut self, state: &AppState, w: u32, h: u32) -> Vec<u8> {
        let theme = crate::ui::theme::Palette::iced_theme();
        let style = Style {
            text_color: state.tokens().text,
        };
        let mut ui = UserInterface::build(
            crate::ui::layout::view(state),
            Size::new(w as f32, h as f32),
            self.cache.take().unwrap_or_default(),
            &mut self.renderer,
        );
        ui.draw(
            &mut self.renderer,
            &theme,
            &style,
            mouse::Cursor::Unavailable,
        );
        self.cache = Some(ui.into_cache());
        self.renderer.screenshot(Size::new(w, h), 1.0, Color::BLACK)
    }
}

/// The messages `task` produces, as the runtime would deliver them.
fn outputs(task: Task<Message>) -> Vec<Message> {
    let Some(stream) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(
            stream
                .filter_map(|action| async move {
                    match action {
                        Action::Output(message) => Some(message),
                        _ => None,
                    }
                })
                .collect(),
        )
}

fn send(state: &mut AppState, msg: Message) -> Task<Message> {
    crate::app::update::update(state, msg)
}

/// `update` on the UI thread, then the task's background work, then the
/// messages it produced, each timed.
fn round_trip(scenario: &str, label: &str, state: &mut AppState, msg: Message) {
    let task = timed(scenario, &format!("{label}: update"), || send(state, msg));
    let follow_ups = timed(scenario, &format!("{label}: background task"), || {
        outputs(task)
    });
    for (i, msg) in follow_ups.into_iter().enumerate() {
        let task = timed(scenario, &format!("{label}: update for result {i}"), || {
            send(state, msg)
        });
        drop(task);
    }
}

fn json_array(min_bytes: usize, pretty: bool) -> String {
    let mut body = String::from("[");
    let mut id = 0;
    while body.len() < min_bytes {
        if pretty {
            let _ = write!(
                body,
                "\n  {{\"id\": {id}, \"name\": \"user-{id}\", \"email\": \"user{id}@example.com\", \"active\": true}},"
            );
        } else {
            let _ = write!(
                body,
                "{{\"id\":{id},\"name\":\"user-{id}\",\"email\":\"user{id}@example.com\",\"active\":true}},"
            );
        }
        id += 1;
    }
    body.push_str("{}]");
    body
}

fn small_request(collection: &str, group: Option<String>, i: usize) -> SavedRequest {
    let mut req = SavedRequest::new_in_group(
        collection.to_owned(),
        group,
        format!("Request {i}"),
        i64::try_from(i).unwrap_or(i64::MAX),
    );
    req.url = format!("https://api.example.com/v1/resource/{i}?page=1&limit=20");
    req.headers = vec![KeyValue {
        key: "Accept".to_owned(),
        value: "application/json".to_owned(),
        ..KeyValue::new_empty()
    }];
    req.body_type = BodyType::Raw(RawBodyType::Json);
    req.body = format!("{{\"id\": {i}, \"name\": \"item-{i}\", \"tags\": [\"a\", \"b\"]}}");
    req
}

fn snapshot_of(req: &SavedRequest) -> TabSnapshot {
    (&RequestTabState::from_saved(req)).into()
}

/// Adds 2,000 requests in 30 folders and a 50-tab session (one tab holds a
/// 5 MB body) to the profile in `dir`.
fn make_synthetic(dir: &Path) -> String {
    make_synthetic_with(dir, SYNTH_REQUESTS)
}

/// Same builder with a configurable request count. `count` must be greater
/// than `SYNTH_TABS` so the restored tab session can be filled.
fn make_synthetic_with(dir: &Path, count: usize) -> String {
    let col = Collection {
        id: "synthetic".to_owned(),
        name: "Synthetic".to_owned(),
        created_at: 1,
        source: None,
        variables: std::collections::BTreeMap::new(),
        variable_descriptions: std::collections::BTreeMap::new(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    };
    let mut groups = Vec::new();
    let mut requests = Vec::with_capacity(count);
    for f in 0..SYNTH_FOLDERS {
        let group = Group {
            id: format!("folder-{f}"),
            parent_id: col.id.clone(),
            parent_is_collection: true,
            name: format!("Folder {f}"),
            display_name: String::new(),
            sort_order: i64::try_from(f).unwrap_or(i64::MAX),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        };
        let mut group_requests = Vec::new();
        for i in (f..count).step_by(SYNTH_FOLDERS) {
            let req = small_request(&col.id, Some(group.id.clone()), i);
            group_requests.push(req.clone());
            requests.push(req);
        }
        groups.push(ImportedGroup {
            id: group.id,
            parent_id: group.parent_id,
            parent_is_collection: group.parent_is_collection,
            name: group.name,
            display_name: String::new(),
            sort_order: group.sort_order,
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            requests: group_requests,
            groups: Vec::new(),
            defaults: Default::default(),
        });
    }
    // The collection is a Bruno folder in the workspace, as boot reads it.
    let root = dir.join("collections/synthetic");
    storage::collection_folder::create(&root, &col.name).unwrap();
    let flat_groups: Vec<Group> = groups.iter().map(Group::from).collect();
    storage::collection_folder::write(
        &root,
        &col,
        &flat_groups,
        &requests,
        Some(&[]),
        nyawit_formats::import::ExportOptions {
            include_secrets: true,
        },
    )
    .unwrap();
    super::ensure_bruno_workspace(dir, "Default").unwrap();
    let conn = storage::open_with_state(dir, &super::bruno_state_root(dir, dir)).unwrap();
    let mut session: AppSession = storage::load_session(&conn)
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut large = requests[0].clone();
    large.body = json_array(LARGE_BODY, true);
    let mut tabs = vec![snapshot_of(&large)];
    tabs[0].active_request_tab = RequestTab::Body;
    tabs.extend(requests[1..SYNTH_TABS].iter().map(snapshot_of));
    session.tabs = tabs;
    session.active_tab = SYNTH_TABS - 1;
    storage::save_session(&conn, &session).unwrap();
    col.id
}

fn body_bytes(snap: &TabSnapshot) -> usize {
    snap.body.len()
        + snap.graphql_variables.len()
        + snap.pre_request_script.len()
        + snap.test_script.len()
}

// â”€â”€ Startup â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// Startup in fresh processes: the app's own order, the same split into
/// stages, and the profile scaled up.
#[test]
#[ignore = "bench: startup on a copy of NYAWIT_BENCH_DATA"]
fn bench_startup() {
    if is_child() || bench_data().is_none() {
        return;
    }
    in_fresh_process("startup_as_app", &[("RM_BENCH_PROFILE", "real")]);
    in_fresh_process("startup_stages", &[]);
    in_fresh_process("startup_as_app", &[("RM_BENCH_PROFILE", "synthetic")]);
}

/// What runs before the first frame, in the order the app runs it.
#[test]
#[ignore = "bench: child process of bench_startup, not run directly"]
fn startup_as_app() {
    let (true, Some(data)) = (is_child(), data()) else {
        return;
    };
    let profile = std::env::var("RM_BENCH_PROFILE").unwrap_or_default();
    let s = format!("startup/{profile}");
    let s = s.as_str();
    let scratch = Scratch::copy_of(&data, "startup");
    if profile == "synthetic" {
        make_synthetic(&scratch.path());
    }
    let process = Instant::now();
    timed(s, "window icon decode (app::run)", crate::app::app_icon);
    let executor = timed(s, "tokio runtime (iced executor)", || {
        <iced::executor::Default as iced::Executor>::new().unwrap()
    });
    let state = timed(
        s,
        "boot::load (cold: font system starts in the first editor)",
        || super::load(scratch.path()),
    );
    let deferred = state
        .tabs
        .tabs
        .iter()
        .filter(|t| t.deferred_editors.is_some())
        .count();
    let snaps: Vec<TabSnapshot> = state.tabs.tabs.iter().map(Into::into).collect();
    let bytes: usize = snaps.iter().map(body_bytes).sum();
    note(
        s,
        &format!(
            "restored {} tabs ({deferred} with deferred editors), {bytes} bytes of editor text",
            snaps.len()
        ),
    );
    let task = timed(s, "boot tasks: build (git branch + update check)", || {
        Task::batch([crate::app::update::git_branch_task(&state)])
    });
    let _ = timed(s, "git branch task (runs off the UI thread)", || {
        outputs(task)
    });
    timed(s, "compositor font registration (4 fonts)", load_fonts);
    let mut frames = Frames::new();
    let first = frames.frame(s, "first frame", &state);
    report(
        s,
        "process start to first frame, CPU stages (no window/wgpu)",
        process.elapsed() - first.render,
    );
    frames.frame(s, "second frame", &state);
    let mut state = state;
    let active = state.tabs.active;
    state.tabs.tabs[active].active_request_tab = RequestTab::Body;
    frames.frame(
        s,
        "first frame with a code editor on screen (syntect loads)",
        &state,
    );
    frames.frame(s, "next frame", &state);
    drop(executor);
}

/// The same work split into the stages `boot::load` runs, fonts first.
#[test]
#[ignore = "bench: child process of bench_startup, not run directly"]
fn startup_stages() {
    let (true, Some(data)) = (is_child(), data()) else {
        return;
    };
    let s = "startup stages/real";
    let scratch = Scratch::copy_of(&data, "stages");
    let dir = scratch.path();
    timed(s, "font system init (fontdb scans system fonts)", || {
        let _ = font_system();
    });
    timed(s, "register the 4 bundled fonts", load_fonts);
    timed(s, "measure 'a' in MONO", || glyph_width("a"));
    timed(
        s,
        "measure 'æ±‰' in MONO (fallback font search)",
        || glyph_width("æ±‰"),
    );
    let conn = timed(s, "state store open", || storage::open(&dir).unwrap());
    let manifest = storage::bruno_workspace::read_manifest(&dir).unwrap();
    let collections = timed(s, "collections (folder reads)", || {
        manifest
            .collections
            .iter()
            .map(|reference| {
                storage::collection_folder::read(&reference.path)
                    .unwrap()
                    .collections
                    .into_iter()
                    .next()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    });
    timed(s, "history summaries", || {
        storage::history_summaries(&conn, crate::state::sidebar::HISTORY_LISTED).unwrap()
    });
    timed(s, "environments", || {
        storage::bruno_workspace::global_environments(&dir)
    });
    timed(s, "requests (already in the folder reads)", || {
        collections
            .iter()
            .map(|c| c.all_requests().len())
            .sum::<usize>()
    });
    let session: AppSession = timed(s, "session read + decode", || {
        storage::load_session(&conn).unwrap().unwrap_or_default()
    });
    let tabs = timed(
        s,
        "restore tabs (deferred editors; active tab materialized)",
        || {
            let mut tabs: Vec<_> = session
                .tabs
                .iter()
                .cloned()
                .map(RequestTabState::from_snapshot_deferred)
                .collect();
            let active = session.active_tab.min(tabs.len().saturating_sub(1));
            if let Some(tab) = tabs.get_mut(active) {
                tab.materialize_editors();
            }
            tabs
        },
    );
    for snap in session.tabs.iter().filter(|t| body_bytes(t) > 0).take(2) {
        let snap = snap.clone();
        let bytes = body_bytes(&snap);
        timed(
            s,
            &format!("  one tab with {bytes} bytes of editor text"),
            || RequestTabState::from_snapshot(snap),
        );
    }
    timed(s, "  one empty tab", RequestTabState::new);
    timed(s, "git repo registry", || {
        crate::services::repos::load(&dir)
    });
    timed(s, "git identity (repo config)", || {
        crate::services::vcs::resolve_identity(&dir.join("collections"))
    });
    drop((tabs, conn));
    timed(s, "boot::load again (warm caches)", || {
        super::load(dir.clone())
    });
}

// â”€â”€ Shutdown â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// What a close request and the teardown after it cost, real and synthetic.
#[test]
#[ignore = "bench: close and teardown on a copy of NYAWIT_BENCH_DATA"]
fn bench_shutdown() {
    let (false, Some(data)) = (is_child(), bench_data()) else {
        return;
    };
    load_fonts();
    for profile in ["real", "synthetic"] {
        let s = format!("shutdown/{profile}");
        let s = s.as_str();
        let scratch = Scratch::copy_of(&data, "shutdown");
        let dir = scratch.path();
        if profile == "synthetic" {
            make_synthetic(&dir);
        }
        let mut state = super::load(dir.clone());
        for _ in 0..5 {
            crate::app::session::persist_session(&mut state);
        }
        let session = timed(
            s,
            "persist: snapshot every tab (editor content copies)",
            || crate::app::session::session_from_state(&state),
        );
        let json = timed(s, "persist: serde_json::to_string", || {
            serde_json::to_string(&session).unwrap()
        });
        note(
            s,
            &format!(
                "session blob {} bytes, {} tabs",
                json.len(),
                session.tabs.len()
            ),
        );
        let db = &state.db();
        timed(s, "persist: session file write", || {
            storage::save_session(db, &session).unwrap();
        });
        timed(
            s,
            "persist_session total (what WindowCloseRequested runs)",
            || {
                crate::app::session::persist_session(&mut state);
            },
        );
        state.session_dirty = false;
        let task = timed(s, "update(WindowCloseRequested) total", || {
            send(
                &mut state,
                Message::App(AppMsg::WindowCloseRequested(iced::window::Id::unique())),
            )
        });
        drop(task);
        note(
            s,
            &format!("dirty after the close handler: {}", state.session_dirty),
        );
        let tabs = std::mem::replace(
            &mut state.tabs,
            TabManager {
                tabs: Vec::new(),
                active: 0,
                closed: Vec::new(),
            },
        );
        timed(s, "teardown: drop tabs", || drop(tabs));
        let store = state.store.take();
        timed(s, "teardown: stop the store thread", || drop(store));
        timed(s, "teardown: drop the rest of the state", || drop(state));
    }
    let s = "shutdown/runtime";
    let runtime = <iced::executor::Default as iced::Executor>::new().unwrap();
    let body = json_array(LARGE_RESPONSE, false);
    runtime.spawn(async move {
        let _ = tokio::task::spawn_blocking(move || {
            let value: serde_json::Value = serde_json::from_str(&body).unwrap();
            nyawit_core::text::pretty_value(&value, false)
        })
        .await;
    });
    std::thread::sleep(Duration::from_millis(5));
    timed(
        s,
        "drop the tokio runtime with a 10 MB pretty-print in flight",
        || drop(runtime),
    );
    let runtime = <iced::executor::Default as iced::Executor>::new().unwrap();
    timed(s, "drop an idle tokio runtime", || drop(runtime));
}

// â”€â”€ Everyday actions â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// Update plus the frame iced draws after it, on a 50-tab, 2,000-request profile.
#[test]
#[ignore = "bench: everyday actions on a copy of NYAWIT_BENCH_DATA"]
#[allow(clippy::too_many_lines)]
fn bench_everyday() {
    let (false, Some(data)) = (is_child(), bench_data()) else {
        return;
    };
    load_fonts();
    let scratch = Scratch::copy_of(&data, "everyday");
    let dir = scratch.path();
    let synth_id = make_synthetic(&dir);
    let mut state = super::load(dir.clone());
    let mut frames = Frames::new();
    frames.frame("warm-up", "first frame", &state);

    let s = "switch tab";
    for (label, i) in [
        ("to a small tab", 10),
        ("to another small tab", 11),
        ("to the 5 MB-body tab", 0),
        ("back to a small tab", 12),
    ] {
        let _ = timed(s, &format!("{label}: update"), || {
            send(&mut state, Message::Request(RequestMsg::SwitchTab(i)))
        });
        frames.frame(s, &format!("{label}: frame"), &state);
        frames.frame(s, &format!("{label}: next frame"), &state);
    }
    timed(s, "of which persist_session (50 tabs, 5 MB body)", || {
        crate::app::session::persist_session(&mut state);
    });

    let s = "type in URL bar";
    let _ = send(&mut state, Message::Request(RequestMsg::SwitchTab(10)));
    frames.frame(s, "settle", &state);
    for c in ['/', 'x', 'y'] {
        let action =
            iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Insert(c));
        let _ = timed(s, &format!("'{c}': update"), || {
            send(&mut state, Message::Request(RequestMsg::UrlEdited(action)))
        });
        frames.frame(s, &format!("'{c}': frame"), &state);
    }

    let s = "type in 5 MB body";
    let _ = send(&mut state, Message::Request(RequestMsg::SwitchTab(0)));
    frames.frame(s, "open the body (first wrap pass)", &state);
    frames.frame(s, "settle", &state);
    for c in ['a', 'b', 'c'] {
        let _ = timed(s, &format!("'{c}': update"), || {
            send(
                &mut state,
                Message::Request(RequestMsg::BodyEdited(
                    crate::ui::widgets::nyawit_editor::Msg::Action(
                        nyawit_editor::Action::InsertChar(c),
                    ),
                )),
            )
        });
        frames.frame(s, &format!("'{c}': frame"), &state);
    }
    note(
        s,
        &format!(
            "dirty after typing: {} (only a manual save runs persist_session)",
            state.session_dirty
        ),
    );

    let s = "format 5 MB body";
    round_trip(
        s,
        "FormatBody",
        &mut state,
        Message::Request(RequestMsg::FormatBody),
    );
    frames.frame(s, "frame", &state);

    let s = "send + 10 MB response";
    let _ = send(&mut state, Message::Request(RequestMsg::SwitchTab(10)));
    frames.frame(s, "settle", &state);
    let task = timed(s, "Send: update (until the request leaves)", || {
        send(&mut state, Message::Request(RequestMsg::Send))
    });
    drop(task);
    let tab = state.tabs.active_tab_mut();
    let (generation, _) = tab.jobs.start(JobKind::Request);
    tab.is_loading = true;
    let request = tab.to_request();
    let tab_id = tab.id.clone();
    frames.frame(s, "loading frame", &state);
    let body = json_array(LARGE_RESPONSE, false);
    let response = HttpResponse {
        status: 200,
        status_text: "OK".to_owned(),
        headers: [("content-type".to_owned(), "application/json".to_owned())].into(),
        body_size: body.len(),
        body,
        duration_ms: 120,
        ..HttpResponse::default()
    };
    let result = crate::services::http::HttpResult {
        tab_id,
        env_id: None,
        request,
        response,
    };
    round_trip(
        s,
        "HttpResponse",
        &mut state,
        Message::App(AppMsg::HttpResponse {
            generation,
            result: Box::new(result),
        }),
    );
    frames.frame(s, "viewer first page: frame", &state);
    frames.frame(s, "viewer first page: next frame", &state);
    let _ = timed(s, "page 2: update", || {
        send(&mut state, Message::Response(ResponseMsg::ViewerPageNext))
    });
    frames.frame(s, "page 2: frame", &state);

    let s = "search in 10 MB response";
    let _ = send(&mut state, Message::Response(ResponseMsg::SearchOpen));
    for query in ["u", "user-9", "user-99999"] {
        let _ = timed(s, &format!("'{query}': update"), || {
            send(
                &mut state,
                Message::Response(ResponseMsg::SearchQueryChanged(query.to_owned())),
            )
        });
        let tab = state.tabs.active_tab();
        if let Some(edit) = tab.viewer_search.unscanned {
            let settled = Message::Response(ResponseMsg::SearchSettled {
                tab_id: tab.id.clone(),
                edit,
            });
            let _ = timed(s, &format!("'{query}': scan once typing pauses"), || {
                send(&mut state, settled)
            });
        }
        frames.frame(s, &format!("'{query}': frame"), &state);
    }
    let _ = send(&mut state, Message::Response(ResponseMsg::SearchClose));

    let s = "palette";
    let _ = timed(s, "open: update", || {
        send(&mut state, Message::Palette(PaletteMsg::Open))
    });
    frames.frame(s, "open: frame", &state);
    for query in ["r", "re", "req", "request 19"] {
        let _ = timed(s, &format!("'{query}': update"), || {
            send(
                &mut state,
                Message::Palette(PaletteMsg::QueryChanged(query.to_owned())),
            )
        });
        frames.frame(s, &format!("'{query}': frame"), &state);
    }
    let _ = send(&mut state, Message::Palette(PaletteMsg::Close));

    let s = "settings";
    let _ = timed(s, "open: update", || {
        send(
            &mut state,
            Message::Settings(SettingsMsg::PageSelected(
                crate::ui::settings::Page::General,
            )),
        )
    });
    frames.frame(s, "open: frame", &state);
    frames.frame(s, "open: next frame", &state);
    let _ = timed(s, "close: update", || {
        send(&mut state, Message::Settings(SettingsMsg::Closed))
    });
    frames.frame(s, "close: frame", &state);

    let s = "sidebar tree";
    let click = |state: &mut AppState, id: &str| {
        let _ = send(
            state,
            Message::Sidebar(SidebarMsg::ItemPressed(id.to_owned())),
        );
        let _ = send(state, Message::Sidebar(SidebarMsg::ItemDragEnd));
    };
    state.sidebar.expanded.remove(&synth_id);
    frames.frame(s, "settle", &state);
    timed(s, "expand the 30-folder collection: update", || {
        click(&mut state, &synth_id);
    });
    frames.frame(s, "expand the 30-folder collection: frame", &state);
    timed(s, "expand all 30 folders (2,000 rows): update", || {
        for f in 0..SYNTH_FOLDERS {
            click(&mut state, &format!("folder-{f}"));
        }
    });
    frames.frame(s, "2,000 rows visible: frame", &state);
    frames.frame(s, "2,000 rows visible: next frame", &state);
    let scrolled = Message::Sidebar(SidebarMsg::TreeScrolled(
        1_000.0 * crate::ui::theme::ROW_HEIGHT,
    ));
    let _ = timed(s, "scroll to row 1,000: update", || {
        send(&mut state, scrolled)
    });
    frames.frame(s, "scrolled to row 1,000: frame", &state);
    timed(s, "collapse the collection: update", || {
        click(&mut state, &synth_id);
    });
    frames.frame(s, "collapse the collection: frame", &state);

    let s = "import Postman (2,000 requests)";
    let postman = postman_collection();
    note(s, &format!("file {} bytes", postman.len()));
    let outcome = timed(s, "parse (off the UI thread)", || {
        crate::services::import::import_collection(&postman).unwrap()
    });
    let _ = timed(
        s,
        "CollectionsImported: update (DB writes on the UI thread)",
        || {
            send(
                &mut state,
                Message::Import(ImportMsg::CollectionsImported(outcome)),
            )
        },
    );
    frames.frame(s, "frame", &state);

    let s = "idle";
    crate::app::session::persist_session(&mut state);
    note(
        s,
        &format!(
            "after the manual save: dirty {}, tabs loading {}, ws subscriptions {}",
            state.session_dirty,
            state.tabs.tabs.iter().filter(|t| t.is_loading).count(),
            state
                .tabs
                .tabs
                .iter()
                .filter(|t| t.ws.connecting || t.ws.connected)
                .count()
        ),
    );
}

// â”€â”€ 10,000 requests â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// The 10,000-request scale benchmark: generation, a cold `boot::load`, the
/// listing queries and the sidebar frame with all 10k rows visible.
///
/// Kept separate from the 2,000-request tests so their numbers stay
/// comparable. `#[ignore]`d because generating and decoding 10k rows is slow
/// in debug builds (prefer `--release`); `NYAWIT_BENCH_REQUESTS=N` lowers the
/// scale for a quicker debug smoke test and affects only this test.
#[test]
#[ignore = "bench: 10k requests; slow in debug builds, prefer --release"]
fn bench_10k() {
    let count = bench_request_count();
    let s = "10k";

    // Self-contained: make_synthetic_with creates workspace files here, and the
    // default workspace of boot::load is that same directory, so no
    // NYAWIT_BENCH_DATA copy is needed.
    let scratch = Scratch::fresh(&format!("10k-{count}"));
    let dir = scratch.path();

    // Generation is reported on its own: in debug builds the per-row
    // `create_request` calls dominate it and would swamp the startup number.
    let col = timed(
        s,
        &format!("generate {count} requests (debug is slow)"),
        || make_synthetic_with(&dir, count),
    );

    let manifest = storage::bruno_workspace::read_manifest(&dir).unwrap();
    let collections = timed(s, "read collections", || {
        manifest
            .collections
            .iter()
            .map(|reference| {
                storage::collection_folder::read(&reference.path)
                    .unwrap()
                    .collections
                    .into_iter()
                    .next()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    });
    let listed = timed(s, &format!("count requests ({count} rows)"), || {
        collections
            .iter()
            .map(|c| c.all_requests().len())
            .sum::<usize>()
    });
    note(
        s,
        &format!(
            "listed {listed} requests across {} collections",
            collections.len()
        ),
    );
    let state = timed(s, "boot::load (cold)", || super::load(dir.clone()));
    note(s, &format!("restored {} tabs", state.tabs.tabs.len()));

    load_fonts();
    let mut frames = Frames::new();
    frames.frame(s, "first frame", &state);

    let mut state = state;
    let click = |state: &mut AppState, id: &str| {
        let _ = send(
            state,
            Message::Sidebar(SidebarMsg::ItemPressed(id.to_owned())),
        );
        let _ = send(state, Message::Sidebar(SidebarMsg::ItemDragEnd));
    };
    state.sidebar.expanded.remove(&col);
    frames.frame(s, "settle", &state);
    timed(s, "expand collection: update", || click(&mut state, &col));
    frames.frame(s, "expand collection: frame", &state);
    timed(
        s,
        &format!("expand all {SYNTH_FOLDERS} folders: update"),
        || {
            for f in 0..SYNTH_FOLDERS {
                click(&mut state, &format!("folder-{f}"));
            }
        },
    );
    frames.frame(s, &format!("{count} rows visible: frame"), &state);
    frames.frame(s, &format!("{count} rows visible: next frame"), &state);
    let scrolled = Message::Sidebar(SidebarMsg::TreeScrolled(
        500.0 * crate::ui::theme::ROW_HEIGHT,
    ));
    let _ = timed(s, "scroll 500 rows: update", || send(&mut state, scrolled));
    frames.frame(s, "scrolled 500 rows: frame", &state);
}

fn postman_collection() -> String {
    let folders: Vec<serde_json::Value> = (0..SYNTH_FOLDERS)
        .map(|f| {
            let items: Vec<serde_json::Value> = (f..SYNTH_REQUESTS)
                .step_by(SYNTH_FOLDERS)
                .map(|i| {
                    serde_json::json!({
                        "name": format!("Request {i}"),
                        "request": {
                            "method": "POST",
                            "header": [{"key": "Content-Type", "value": "application/json"}],
                            "url": {"raw": format!("https://api.example.com/v1/items/{i}?page=1"), "host": ["api", "example", "com"]},
                            "body": {"mode": "raw", "raw": format!("{{\"id\": {i}, \"name\": \"item-{i}\"}}")}
                        }
                    })
                })
                .collect();
            serde_json::json!({"name": format!("Folder {f}"), "item": items})
        })
        .collect();
    serde_json::json!({
        "info": {"name": "Big import", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
        "item": folders
    })
    .to_string()
}

// â”€â”€ Visual regression â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// Window size the visual baselines are shot at. Fixed on purpose: a resize
/// changes layout, so it must fail loudly (size mismatch against the
/// baseline) rather than drift a pixel at a time.
const VIS_W: u32 = 1280;
const VIS_H: u32 = 800;
/// A pixel counts as different when any RGBA channel moves by more than
/// this: anti-aliasing shimmer stays under it, real color/layout changes do
/// not.
const VIS_CHANNEL_TOL: u8 = 16;
/// A shot fails when more than this share of its pixels differs.
const VIS_MAX_DIFF_PCT: f64 = 0.5;
const VIS_BLESS_ENV: &str = "NYAWIT_VISUAL_BLESS";
/// CI sets this so a skip can never pass the gate silently: no renderer,
/// an empty frame or a missing second theme all fail instead of skipping.
const VIS_STRICT_ENV: &str = "NYAWIT_VISUAL_STRICT";
/// Where a failing shot's actual PNG lands, for the CI artifact upload.
const VIS_ACTUAL_ENV: &str = "NYAWIT_VISUAL_ACTUAL_DIR";

fn visual_strict() -> bool {
    std::env::var_os(VIS_STRICT_ENV).is_some_and(|v| v == "1")
}

fn visual_bless() -> bool {
    let bless = std::env::var_os(VIS_BLESS_ENV).is_some_and(|v| v == "1");
    assert!(
        !(bless && std::env::var_os("CI").is_some()),
        "{VIS_BLESS_ENV} is refused in CI: bless locally and commit the reviewed baseline"
    );
    bless
}

fn visual_fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/visual")
}

/// `(differing pixels, differing share %, mean |channel diff|)` between two
/// RGBA buffers of the same length. A pixel differs when any channel moves
/// by more than [`VIS_CHANNEL_TOL`].
fn visual_diff(actual: &[u8], baseline: &[u8]) -> (usize, f64, f64) {
    let pixels = actual.len() / 4;
    let mut differing = 0usize;
    let mut total = 0u64;
    for (a, b) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(baseline.as_chunks::<4>().0.iter())
    {
        let mut differs = false;
        for i in 0..4 {
            let diff = a[i].abs_diff(b[i]);
            total += u64::from(diff);
            differs |= diff > VIS_CHANNEL_TOL;
        }
        if differs {
            differing += 1;
        }
    }
    if pixels == 0 {
        return (0, 0.0, 0.0);
    }
    let pct = differing as f64 * 100.0 / pixels as f64;
    let mean = total as f64 / (pixels * 4) as f64;
    (differing, pct, mean)
}

fn load_baseline(path: &Path) -> Result<image::DynamicImage, String> {
    let reader = image::ImageReader::open(path).map_err(|e| e.to_string())?;
    reader.decode().map_err(|e| e.to_string())
}

#[test]
fn visual_diff_counts_pixels_over_tolerance() {
    // Pixel 1 moves by 10 (under the tolerance), pixel 2 by 50 (over it).
    let actual = [0u8, 0, 0, 255, 100, 100, 100, 255];
    let baseline = [10u8, 0, 0, 255, 150, 100, 100, 255];
    let (differing, pct, mean) = visual_diff(&actual, &baseline);
    assert_eq!(differing, 1);
    assert!((pct - 50.0).abs() < f64::EPSILON, "pct {pct}");
    assert!((mean - 7.5).abs() < f64::EPSILON, "mean {mean}");
}

/// Screenshot-compare the app at a fixed window size for the default theme
/// and one other dark theme (the first dark `THEMES` entry after the
/// default), against PNG baselines in `tests/fixtures/visual/`.
///
/// Ignored by default, like the benchmarks in this module. Compare:
///
/// `cargo test --bin nyawit app::boot::bench::visual_regression -- --ignored --nocapture --test-threads=1`
///
/// Bless (write/overwrite the baselines) with `NYAWIT_VISUAL_BLESS=1` on
/// the same command; blessing is refused when `CI` is set, mirroring
/// `NYAWIT_BLESS` for the golden tests. A missing baseline fails with the
/// bless instructions (no panic); an empty/short screenshot skips that case
/// with a `VISUAL SKIP` note instead of failing it — unless
/// `NYAWIT_VISUAL_STRICT=1` (the CI gate), where every skip and a missing
/// renderer fail, so the gate can never pass without comparing. A failing
/// shot's actual PNG is written under `NYAWIT_VISUAL_ACTUAL_DIR` when set.
///
/// Baselines are bound to the fonts, OS, iced version and rasterizer that
/// produced them (here: the bundled fonts on tiny-skia). Pixel-identical
/// output across machines is not promised, so only bless on the same kind
/// of machine that will run the comparison — the CI runner — and review
/// the PNG diff before committing it. A shot fails when more than
/// [`VIS_MAX_DIFF_PCT`]% of pixels move any channel by more than
/// [`VIS_CHANNEL_TOL`].
#[test]
#[ignore = "visual regression: opt-in screenshot compare against tests/fixtures/visual baselines"]
#[allow(clippy::too_many_lines)]
fn visual_regression() {
    let bless = visual_bless();
    let strict = visual_strict();
    load_fonts();
    let Some(renderer) = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        UI_FONT,
        Pixels(16.0),
        Some("tiny-skia"),
    )) else {
        assert!(
            !strict,
            "VISUAL FAIL no software renderer (tiny-skia headless unavailable) \
             and {VIS_STRICT_ENV}=1: the gate must compare, not skip"
        );
        eprintln!(
            "VISUAL SKIP no software renderer (tiny-skia headless unavailable on this machine)"
        );
        return;
    };
    let mut frames = Frames {
        renderer,
        cache: None,
        render: false,
    };
    // A fresh, empty profile: the shot shows the new-request window, with no
    // dependence on a real profile (`NYAWIT_BENCH_DATA`) or on wall-clock
    // content.
    let scratch = Scratch::fresh("visual");
    let mut state = super::load(scratch.path());
    let original_idx = state.theme_idx;
    let default_idx = 0usize;
    let mut cases: Vec<(usize, &str)> = vec![(default_idx, "default")];
    match crate::ui::theme::THEMES
        .iter()
        .enumerate()
        .find(|(i, spec)| *i != default_idx && spec.dark)
    {
        Some((idx, _)) => cases.push((idx, "dark")),
        None => {
            assert!(
                !strict,
                "VISUAL FAIL no second dark theme in THEMES and {VIS_STRICT_ENV}=1"
            );
            eprintln!("VISUAL SKIP no second dark theme in THEMES");
        }
    }

    // A light theme too: the top chrome once painted pure black behind
    // the tab strip and URL row in every theme, and only a light canvas
    // makes that class of bug impossible to miss in a baseline.
    if let Some((idx, _)) = crate::ui::theme::THEMES
        .iter()
        .enumerate()
        .find(|(_, spec)| !spec.dark)
    {
        cases.push((idx, "light"));
    }

    let mut failures: Vec<String> = Vec::new();
    let mut compared = 0usize;
    let mut blessed = 0usize;
    let mut skipped = 0usize;
    for (idx, kind) in cases {
        state.theme_idx = idx;
        crate::ui::theme::Palette::set_theme_idx(idx);
        // One settle frame (first-frame wrap/cache effects), then the shot.
        let _ = frames.screenshot_frame(&state);
        let pixels = frames.screenshot_frame(&state);

        let slug: String = crate::ui::theme::THEMES[idx]
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let name = format!("{slug}-{kind}.png");
        let expected = (VIS_W * VIS_H * 4) as usize;
        if pixels.len() != expected {
            skipped += 1;
            if strict {
                failures.push(format!(
                    "visual strict {name}: screenshot returned {} bytes, expected {expected} \
                     ({VIS_W}x{VIS_H} RGBA); {VIS_STRICT_ENV}=1 turns this skip into a failure",
                    pixels.len()
                ));
            } else {
                eprintln!(
                    "VISUAL SKIP {name}: screenshot returned {} bytes, expected {expected} ({VIS_W}x{VIS_H} RGBA); \
                     the renderer returned no usable frame, so this case is skipped, not failed",
                    pixels.len()
                );
            }
            continue;
        }

        let dir = visual_fixture_dir();
        let path = dir.join(&name);
        if bless {
            let written = std::fs::create_dir_all(&dir)
                .map_err(|e| e.to_string())
                .and_then(|()| {
                    image::save_buffer(&path, &pixels, VIS_W, VIS_H, image::ColorType::Rgba8)
                        .map_err(|e| e.to_string())
                });
            match written {
                Ok(()) => {
                    blessed += 1;
                    eprintln!("VISUAL BLESSED {name} -> {}", path.display());
                }
                Err(e) => failures.push(format!(
                    "blessing {name} failed: {e} (path {})",
                    path.display()
                )),
            }
            continue;
        }

        if !path.exists() {
            failures.push(format!(
                "baseline missing: {} — run with {VIS_BLESS_ENV}=1 to create it \
                 (on the same OS/fonts/iced version that will compare against it), then review and commit the PNG",
                path.display()
            ));
            continue;
        }
        let baseline_img = match load_baseline(&path) {
            Ok(img) => img,
            Err(e) => {
                failures.push(format!(
                    "baseline {name} is unreadable ({e}) at {}; re-bless with {VIS_BLESS_ENV}=1 if the change is intentional",
                    path.display()
                ));
                continue;
            }
        };
        let (bw, bh) = (baseline_img.width(), baseline_img.height());
        if bw != VIS_W || bh != VIS_H {
            failures.push(format!(
                "size mismatch for {name}: baseline is {bw}x{bh}, this shot is {VIS_W}x{VIS_H}; \
                 re-bless with {VIS_BLESS_ENV}=1 if the window size change is intentional"
            ));
            continue;
        }
        let baseline = baseline_img.to_rgba8();
        let (differing, pct, mean) = visual_diff(&pixels, baseline.as_raw());
        compared += 1;
        if pct > VIS_MAX_DIFF_PCT {
            if let Some(dir) = std::env::var_os(VIS_ACTUAL_ENV) {
                let actual = Path::new(&dir).join(&name);
                let saved = std::fs::create_dir_all(&dir).and_then(|()| {
                    image::save_buffer(&actual, &pixels, VIS_W, VIS_H, image::ColorType::Rgba8)
                        .map_err(std::io::Error::other)
                });
                match saved {
                    Ok(()) => eprintln!("VISUAL ACTUAL {name} -> {}", actual.display()),
                    Err(e) => eprintln!("VISUAL ACTUAL {name} could not be saved: {e}"),
                }
            }
            failures.push(format!(
                "visual diff {name}: {differing} pixels differ ({pct:.3}%, tolerance {VIS_MAX_DIFF_PCT}%, \
                 per-channel >{VIS_CHANNEL_TOL}, mean |channel diff| {mean:.2}) against {}; \
                 inspect the change, or re-bless with {VIS_BLESS_ENV}=1 if it is intentional",
                path.display()
            ));
        } else {
            eprintln!(
                "VISUAL OK {name}: {differing} pixels differ ({pct:.3}%, mean |channel diff| {mean:.2})"
            );
        }
    }

    state.theme_idx = original_idx;
    crate::ui::theme::Palette::set_theme_idx(original_idx);
    if strict && !bless && (compared == 0 || skipped > 0) {
        failures.push(format!(
            "visual strict: compared {compared}, skipped {skipped}; \
             {VIS_STRICT_ENV}=1 requires every case compared"
        ));
    }
    eprintln!(
        "VISUAL summary: compared {compared}, blessed {blessed}, skipped {skipped}, failed {}",
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "visual regression failures:\n{}",
        failures.join("\n")
    );
}

/// Feature screenshots for review: the global search dialog, the
/// cookie jar page and a request's network settings, written to
/// `NYAWIT_SHOT_DIR` (ignored unless run explicitly).
#[test]
#[ignore = "screenshots: NYAWIT_SHOT_DIR=<dir> cargo test --bin nyawit feature_screenshots -- --ignored --nocapture"]
fn feature_screenshots() {
    let dir = PathBuf::from(
        std::env::var("NYAWIT_SHOT_DIR").expect("NYAWIT_SHOT_DIR names the output directory"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    load_fonts();
    let mut frames = Frames::new();
    let scratch = Scratch::fresh("feature-shots");
    let mut state = super::load(scratch.path());
    state.boot_loading = false;
    // Two collections with requests the search can find.
    for (cid, name, url) in [
        ("c1", "Storefront API", "https://api.example.com/users"),
        ("c2", "Billing API", "https://billing.example.com/invoices"),
    ] {
        state.collections.push(Collection {
            id: cid.into(),
            name: name.into(),
            created_at: 0,
            source: None,
            variables: Default::default(),
            variable_descriptions: Default::default(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        });
        let mut request = SavedRequest::new_in(cid.into(), format!("List {name}"));
        request.url = url.into();
        request.docs = "Reads example.com data.".into();
        request.network.follow_redirects = false;
        request.network.max_redirects = 3;
        request.network.verify_tls = Some(false);
        request.network.proxy = Some("http://proxy.corp:8080".into());
        state.requests.insert(cid.into(), vec![request]);
    }
    let mut jar = nyawit_core::cookies::CookieJar::default();
    jar.set_from_header(
        "https://api.example.com/login",
        "session=abc123; Path=/; Secure; HttpOnly; Max-Age=86400",
        1_700_000_000,
    );
    jar.set_from_header(
        "https://billing.example.com/",
        "theme=dark; Domain=example.com",
        1_700_000_000,
    );
    state.cookie_jar.replace(jar);
    let shoot = |frames: &mut Frames, state: &AppState, name: &str| {
        let _ = frames.screenshot_frame(state);
        let pixels = frames.screenshot_frame(state);
        assert_eq!(pixels.len(), (VIS_W * VIS_H * 4) as usize, "{name} frame");
        image::save_buffer(
            dir.join(name),
            &pixels,
            VIS_W,
            VIS_H,
            image::ColorType::Rgba8,
        )
        .unwrap();
        eprintln!("SHOT {name}");
    };
    // 1. Global search with hits.
    let _ = crate::app::update::update(
        &mut state,
        Message::GlobalSearch(crate::message::GlobalSearchMsg::Open),
    );
    let _ = crate::app::update::update(
        &mut state,
        Message::GlobalSearch(crate::message::GlobalSearchMsg::QueryChanged(
            "example.com".into(),
        )),
    );
    let _ = crate::app::update::update(
        &mut state,
        Message::GlobalSearch(crate::message::GlobalSearchMsg::ReplacementChanged(
            "api.nyawit.dev".into(),
        )),
    );
    shoot(&mut frames, &state, "global-search.png");
    let _ = crate::app::update::update(
        &mut state,
        Message::GlobalSearch(crate::message::GlobalSearchMsg::Close),
    );
    // 2. Settings → Cookies.
    state.settings_page = Some(crate::ui::settings::Page::Cookies);
    shoot(&mut frames, &state, "cookie-jar.png");
    state.settings_page = None;
    // 3. Request Settings tab with the network section.
    let request = state.requests["c1"][0].clone();
    let mut tab = crate::state::tabs::RequestTabState::from_saved(&request);
    tab.active_request_tab = crate::message::RequestTab::Settings;
    state.tabs.tabs = vec![tab];
    state.tabs.active = 0;
    shoot(&mut frames, &state, "request-network-settings.png");
}

/// Screenshot the GraphQL subscription pane (idle and live feed) into
/// `NYAWIT_GQL_SHOT_DIR`, for reviewing the feature's UI without a window:
/// `NYAWIT_GQL_SHOT_DIR=<dir> cargo test --bin nyawit graphql_subscription_screenshots -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore = "screenshot: writes GraphQL subscription PNGs to NYAWIT_GQL_SHOT_DIR"]
fn graphql_subscription_screenshots() {
    use crate::state::tabs::{GqlFeedKind, GqlSubStatus, make_nyawit_editor};
    let Some(dir) = std::env::var_os("NYAWIT_GQL_SHOT_DIR").map(PathBuf::from) else {
        eprintln!("GQL SHOT SKIP NYAWIT_GQL_SHOT_DIR not set");
        return;
    };
    load_fonts();
    let Some(renderer) = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        UI_FONT,
        Pixels(16.0),
        Some("tiny-skia"),
    )) else {
        eprintln!("GQL SHOT SKIP no software renderer");
        return;
    };
    let mut frames = Frames {
        renderer,
        cache: None,
        render: false,
    };
    let scratch = Scratch::fresh("gql-shot");
    let mut state = super::load(scratch.path());
    {
        let tab = state.tabs.active_tab_mut();
        tab.title = "Price subscription".to_owned();
        tab.set_url("http://127.0.0.1:8791/graphql".to_owned());
        tab.body_type = BodyType::GraphQL;
        tab.active_request_tab = RequestTab::Body;
        let _ = tab.replace_body_text(
            "subscription OnPrice($symbol: String!) {\n  priceUpdated(symbol: $symbol) {\n    symbol\n    price\n    tick\n  }\n}"
                .to_owned(),
        );
        tab.graphql_variables_editor = make_nyawit_editor("{\n  \"symbol\": \"PALM\"\n}", "json");
    }
    std::fs::create_dir_all(&dir).unwrap();
    let shoot = |frames: &mut Frames, state: &AppState, name: &str| {
        let _ = frames.screenshot_frame(state);
        let pixels = frames.screenshot_frame(state);
        assert_eq!(pixels.len(), (VIS_W * VIS_H * 4) as usize, "empty frame");
        let path = dir.join(name);
        image::save_buffer(&path, &pixels, VIS_W, VIS_H, image::ColorType::Rgba8).unwrap();
        eprintln!("GQL SHOT {}", path.display());
    };
    shoot(&mut frames, &state, "01-graphql-subscription-idle.png");
    {
        let tab = state.tabs.active_tab_mut();
        tab.gql_sub.active = true;
        tab.gql_sub.status = GqlSubStatus::Connected;
        tab.gql_sub.received = 3;
        tab.gql_sub
            .feed
            .push(GqlFeedKind::Info, "Connecting (graphql-transport-ws)…");
        tab.gql_sub
            .feed
            .push(GqlFeedKind::Info, "Connected — subscribed.");
        for tick in 1..=3 {
            tab.gql_sub.feed.push(
                GqlFeedKind::Next,
                &format!(
                    "{{\n  \"data\": {{\n    \"priceUpdated\": {{\n      \"symbol\": \"PALM\",\n      \"price\": {},\n      \"tick\": {tick}\n    }}\n  }}\n}}",
                    1000 + tick * 25
                ),
            );
        }
    }
    shoot(&mut frames, &state, "02-graphql-subscription-feed.png");
    {
        let tab = state.tabs.active_tab_mut();
        tab.gql_sub.status = GqlSubStatus::Reconnecting { attempt: 2 };
        tab.gql_sub.feed.push(
            GqlFeedKind::Info,
            "Connection dropped (socket closed by the server). Reconnecting in 2s (attempt 2)…",
        );
    }
    shoot(
        &mut frames,
        &state,
        "03-graphql-subscription-reconnecting.png",
    );
}
/// Screenshot the `OAuth2` auth panel (authorization-code and device-code
/// grants, the latter with its user-code prompt up) into
/// `$NYAWIT_OAUTH_SHOT_DIR`, for reviewing the panel without a display:
///
/// `NYAWIT_OAUTH_SHOT_DIR=<dir> cargo test --bin nyawit app::boot::bench::oauth_screenshot -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore = "oauth screenshot: opt-in, writes PNGs to NYAWIT_OAUTH_SHOT_DIR"]
fn oauth_screenshot() {
    let Some(dir) = std::env::var_os("NYAWIT_OAUTH_SHOT_DIR").map(PathBuf::from) else {
        eprintln!("OAUTH SHOT SKIP NYAWIT_OAUTH_SHOT_DIR not set");
        return;
    };
    load_fonts();
    let Some(renderer) = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        UI_FONT,
        Pixels(16.0),
        Some("tiny-skia"),
    )) else {
        eprintln!("OAUTH SHOT SKIP no software renderer");
        return;
    };
    let mut frames = Frames {
        renderer,
        cache: None,
        render: false,
    };
    let scratch = Scratch::fresh("oauth-shot");
    let mut state = super::load(scratch.path());
    std::fs::create_dir_all(&dir).unwrap();
    for (name, grant, prompt) in [
        ("oauth-authorization-code.png", "", false),
        ("oauth-device-code.png", "device_code", true),
    ] {
        {
            let tab = state.tabs.active_tab_mut();
            tab.revealed = true;
            tab.active_request_tab = RequestTab::Auth;
            tab.auth_type = crate::domain::request::AuthType::OAuth2;
            tab.oauth_grant = grant.to_owned();
            tab.oauth_auth_url = "https://provider.example/authorize".to_owned();
            tab.oauth_device_url = "https://provider.example/device_authorization".to_owned();
            tab.oauth_token_url = "https://provider.example/token".to_owned();
            tab.oauth_revoke_url = "https://provider.example/revoke".to_owned();
            tab.oauth_client_id = "nyawit-client".to_owned();
            tab.oauth_scopes = "read write".to_owned();
            tab.oauth_access_token = "access-token-example".to_owned();
            tab.oauth_refresh_token = "refresh-token-example".to_owned();
            tab.oauth_expires_at = Some(nyawit_core::time::now_epoch_seconds() + 3600);
            tab.oauth_in_flight = prompt;
            tab.oauth_device_prompt = prompt.then(|| crate::state::tabs::OAuthDevicePrompt {
                user_code: "WDJB-MJHT".to_owned(),
                verification_uri: "https://provider.example/device".to_owned(),
                verification_uri_complete: Some(
                    "https://provider.example/device?user_code=WDJB-MJHT".to_owned(),
                ),
            });
        }
        let _ = frames.screenshot_frame(&state);
        let pixels = frames.screenshot_frame(&state);
        assert_eq!(pixels.len(), (VIS_W * VIS_H * 4) as usize);
        let path = dir.join(name);
        image::save_buffer(&path, &pixels, VIS_W, VIS_H, image::ColorType::Rgba8).unwrap();
        eprintln!("OAUTH SHOT {} -> {}", name, path.display());
    }
}
/// Screenshots of the advanced response views (table, JSONPath, diff) and
/// the custom-method + binary-body request surface, written as PNGs to
/// `NYAWIT_SHOTS_DIR` (default `~/workspace/proactivity/nyawit-plan-response2/shots`).
///
/// `cargo test --bin nyawit app::boot::bench::response_tools_shots -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore = "screenshot capture: writes PNGs for review"]
fn response_tools_shots() {
    use crate::domain::collection::{ExampleRequest, ExampleResponse, RequestExample};
    use crate::domain::request::{BinaryBody, HttpMethod};
    use crate::state::response_tools::{BodyViewMode, DiffSource};

    load_fonts();
    let Some(renderer) = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        UI_FONT,
        Pixels(16.0),
        Some("tiny-skia"),
    )) else {
        eprintln!("SHOTS SKIP no software renderer");
        return;
    };
    let mut frames = Frames {
        renderer,
        cache: None,
        render: false,
    };
    let scratch = Scratch::fresh("response-tools-shots");
    let mut state = super::load(scratch.path());

    let current = r#"{
  "data": [
    {"id": 1, "name": "Golden Palm", "price": 8.95, "stock": 120, "active": true},
    {"id": 2, "name": "Coal", "price": 12.99, "stock": 45, "active": true},
    {"id": 3, "name": "Natural Rubber", "price": 8.99, "stock": 0, "active": false},
    {"id": 4, "name": "Robusta Coffee", "price": 21.50, "stock": 78, "active": true}
  ],
  "total": 4
}"#;
    let example_body = r#"{
  "data": [
    {"id": 1, "name": "Golden Palm", "price": 7.95, "stock": 140, "active": true},
    {"id": 2, "name": "Coal", "price": 12.99, "stock": 45, "active": true},
    {"id": 3, "name": "Natural Rubber", "price": 8.99, "stock": 12, "active": true}
  ],
  "total": 3
}"#;
    {
        let tab = state.tabs.active_tab_mut();
        tab.title = "Products".into();
        tab.method = HttpMethod::Custom("PROPFIND".into());
        tab.custom_method_input = "PROPFIND".into();
        tab.custom_method_open = true;
        tab.set_url("https://api.example.com/v1/products".into());
        tab.revealed = true;
        tab.body_type = BodyType::Binary;
        tab.binary_body = BinaryBody {
            file_name: Some("catalog.pdf".into()),
            data: Some("JVBERi0xLjQ=".into()),
            mime_type: Some("application/pdf".into()),
        };
        tab.active_request_tab = RequestTab::Body;
        tab.examples = vec![RequestExample {
            name: "Success".into(),
            description: String::new(),
            request: ExampleRequest {
                method: HttpMethod::Get,
                url: "https://api.example.com/v1/products".into(),
                ..ExampleRequest::default()
            },
            response: ExampleResponse {
                status: 200,
                status_text: "OK".into(),
                body_type: "json".into(),
                body: example_body.into(),
                ..ExampleResponse::default()
            },
        }];
        tab.previous_response = Some(HttpResponse {
            status: 200,
            status_text: "OK".into(),
            body: example_body.into(),
            ..HttpResponse::default()
        });
        tab.set_response(
            HttpResponse {
                status: 200,
                status_text: "OK".into(),
                body: current.into(),
                body_size: current.len(),
                duration_ms: 42,
                headers: [("content-type".into(), "application/json".into())]
                    .into_iter()
                    .collect(),
                ..HttpResponse::default()
            },
            30_000,
        );
        tab.set_viewer_content(current.into(), true);
        tab.viewer_processing = false;
    }
    state.history = vec![nyawit_core::domain::history::HistorySummary {
        id: "shot-history".into(),
        timestamp: 0,
        method: "GET".into(),
        url: "https://api.example.com/v1/products".into(),
        status: 200,
        duration_ms: 40,
    }];

    let dir = std::env::var_os("NYAWIT_SHOTS_DIR").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("workspace/proactivity/nyawit-plan-response2/shots")
        },
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir).unwrap();
    let mut shoot = |state: &AppState, name: &str| {
        let _ = frames.screenshot_frame(state);
        let pixels = frames.screenshot_frame(state);
        assert_eq!(
            pixels.len(),
            (VIS_W * VIS_H * 4) as usize,
            "screenshot for {name} returned {} bytes",
            pixels.len()
        );
        let path = dir.join(name);
        image::save_buffer(&path, &pixels, VIS_W, VIS_H, image::ColorType::Rgba8).unwrap();
        eprintln!("SHOT {name} -> {}", path.display());
    };

    // 1. Custom method + binary body (request pane), plain response body.
    shoot(&state, "01-custom-method-binary-body.png");

    // 2. Table view.
    {
        let tab = state.tabs.active_tab_mut();
        tab.response_tools.mode = BodyViewMode::Table;
        tab.response_tools.refresh(current);
    }
    shoot(&state, "02-response-table.png");

    // 3. JSONPath filter view.
    {
        let tab = state.tabs.active_tab_mut();
        tab.response_tools.mode = BodyViewMode::Query;
        tab.response_tools.query = "$.data[?(@.price < 10)].name".into();
        tab.response_tools.refresh(current);
    }
    shoot(&state, "03-response-jsonpath.png");

    // 4. Diff against the saved example.
    {
        let tab = state.tabs.active_tab_mut();
        tab.response_tools.mode = BodyViewMode::Diff;
        tab.response_tools.diff_source = Some(DiffSource::Example(0));
        tab.response_tools.diff_base =
            Some(("Example · Success · 200 OK".into(), example_body.into()));
        tab.response_tools.refresh(current);
    }
    shoot(&state, "04-response-diff-example.png");
}

/// Narrow-window response pane shot (930x800, side-by-side split): the
/// response tabs, status and body toolbar must sit at the top of the
/// pane with no empty band above the body.
#[test]
#[ignore = "screenshot capture: writes PNGs for review"]
fn response_pane_narrow_shot() {
    load_fonts();
    let Some(renderer) = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        UI_FONT,
        Pixels(16.0),
        Some("tiny-skia"),
    )) else {
        eprintln!("SHOTS SKIP no software renderer");
        return;
    };
    let mut frames = Frames {
        renderer,
        cache: None,
        render: false,
    };
    let scratch = Scratch::fresh("response-pane-narrow");
    let mut state = super::load(scratch.path());
    state.horizontal_layout = true;
    let body = "{\n  \"id\": 1,\n  \"name\": \"Nyawit Demo\",\n  \"items\": [\n    {\"id\": 1, \"title\": \"Item 1\", \"price\": 1000},\n    {\"id\": 2, \"title\": \"Item 2\", \"price\": 2000}\n  ]\n}";
    {
        let tab = state.tabs.active_tab_mut();
        tab.title = "Get Items".into();
        tab.set_url("{{base}}/items".into());
        tab.set_response(
            HttpResponse {
                status: 200,
                status_text: "OK".into(),
                body: body.into(),
                body_size: body.len(),
                duration_ms: 10,
                headers: [("content-type".into(), "application/json".into())]
                    .into_iter()
                    .collect(),
                ..HttpResponse::default()
            },
            30_000,
        );
        tab.set_viewer_content(body.into(), true);
        tab.viewer_processing = false;
        if std::env::var_os("NYAWIT_SHOT_OAUTH").is_some() {
            tab.auth_type = crate::domain::request::AuthType::OAuth2;
            tab.active_request_tab = crate::message::RequestTab::Auth;
            tab.oauth_auth_url = "https://provider.example/authorize".into();
            tab.oauth_token_url = "https://provider.example/token".into();
            tab.oauth_client_id = "nyawit-client".into();
            tab.oauth_scopes = "read write".into();
            tab.oauth_advanced_open = std::env::var_os("NYAWIT_SHOT_OAUTH_ADVANCED").is_some();
        }
    }
    let dir = std::env::var_os("NYAWIT_SHOTS_DIR").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("workspace/proactivity/nyawit-response-pane/shots")
        },
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir).unwrap();
    let name =
        std::env::var("NYAWIT_SHOT_NAME").unwrap_or_else(|_| "response-pane-narrow.png".into());
    let _ = frames.screenshot_frame_size(&state, 930, 800);
    let pixels = frames.screenshot_frame_size(&state, 930, 800);
    assert_eq!(pixels.len(), (930 * 800 * 4) as usize);
    let path = dir.join(&name);
    image::save_buffer(&path, &pixels, 930, 800, image::ColorType::Rgba8).unwrap();
    eprintln!("SHOT {name} -> {}", path.display());
}

/// Screenshot every body type pane (and the tab bar above it) into
/// `NYAWIT_BODY_SHOT_DIR`, for reviewing the body UI without a window:
/// `NYAWIT_BODY_SHOT_DIR=<dir> cargo test --bin nyawit body_screenshots -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore = "screenshot: writes body-type PNGs to NYAWIT_BODY_SHOT_DIR"]
#[allow(clippy::too_many_lines)] // one shot per body type, set up in order
fn body_screenshots() {
    use crate::domain::request::{BinaryBody, FormField, FormFieldType};
    use crate::state::tabs::make_nyawit_editor;
    let Some(dir) = std::env::var_os("NYAWIT_BODY_SHOT_DIR").map(PathBuf::from) else {
        eprintln!("BODY SHOT SKIP NYAWIT_BODY_SHOT_DIR not set");
        return;
    };
    load_fonts();
    let Some(renderer) = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        UI_FONT,
        Pixels(16.0),
        Some("tiny-skia"),
    )) else {
        eprintln!("BODY SHOT SKIP no software renderer");
        return;
    };
    let mut frames = Frames {
        renderer,
        cache: None,
        render: false,
    };
    let scratch = Scratch::fresh("body-shot");
    let mut state = super::load(scratch.path());
    state.boot_loading = false;
    // A second tab so the strip shows both chevrons in context.
    let mut second = RequestTabState::new();
    second.title = "List users".to_owned();
    second.set_url("https://api.example.com/users".to_owned());
    state.tabs.tabs.push(second);
    {
        let tab = state.tabs.active_tab_mut();
        tab.title = "Create booking".to_owned();
        tab.set_url("https://api.example.com/bookings".to_owned());
        tab.active_request_tab = RequestTab::Body;
        let field =
            |id: &str, key: &str, value: &str, kind: FormFieldType, enabled: bool| FormField {
                id: id.to_owned(),
                key: key.to_owned(),
                value: value.to_owned(),
                field_type: kind,
                enabled,
                file_name: None,
                file_data: None,
                file_path: None,
                file_size: None,
                mime_type: None,
            };
        let mut photo = field("f3", "photo", "", FormFieldType::File, true);
        photo.file_name = Some("palm.jpg".to_owned());
        photo.file_path = Some("/home/user/Pictures/palm.jpg".to_owned());
        photo.file_size = Some(248_120);
        photo.mime_type = Some("image/jpeg".to_owned());
        let mut receipt = field("f4", "receipt", "", FormFieldType::File, true);
        receipt.file_name = Some("receipt.pdf".to_owned());
        receipt.file_path = Some("/home/user/Documents/receipt.pdf".to_owned());
        receipt.file_size = Some(91_004);
        receipt.mime_type = Some("application/pdf".to_owned());
        tab.form_fields = vec![
            field("f1", "name", "Ringga", FormFieldType::Text, true),
            field("f2", "promo", "PALM10", FormFieldType::Text, false),
            photo,
            receipt,
        ];
        tab.body_file_path = "/home/user/Downloads/movie.bin".to_owned();
        tab.body_file_name = "movie.bin".to_owned();
        tab.body_file_size = Some(6 * 1024 * 1024);
        tab.body_file_mime = "application/octet-stream".to_owned();
        tab.binary_body = BinaryBody {
            file_name: Some("movie.bin".to_owned()),
            data: Some("AAEC".to_owned()),
            mime_type: Some("application/octet-stream".to_owned()),
        };
    }
    std::fs::create_dir_all(&dir).unwrap();
    let shoot = |frames: &mut Frames, state: &AppState, name: &str| {
        let _ = frames.screenshot_frame(state);
        let pixels = frames.screenshot_frame(state);
        assert_eq!(pixels.len(), (VIS_W * VIS_H * 4) as usize, "empty frame");
        let path = dir.join(name);
        image::save_buffer(&path, &pixels, VIS_W, VIS_H, image::ColorType::Rgba8).unwrap();
        eprintln!("BODY SHOT {}", path.display());
    };
    let shoot_narrow = |frames: &mut Frames, state: &AppState, name: &str| {
        let _ = frames.screenshot_frame_size(state, 930, 800);
        let pixels = frames.screenshot_frame_size(state, 930, 800);
        assert_eq!(pixels.len(), (930 * 800 * 4) as usize, "empty frame");
        let path = dir.join(name);
        image::save_buffer(&path, &pixels, 930, 800, image::ColorType::Rgba8).unwrap();
        eprintln!("BODY SHOT {}", path.display());
    };
    crate::ui::layout::sync_strip_labels(&mut state.tabs);
    for (kind, name, text) in [
        (BodyType::None, "01-none.png", ""),
        (BodyType::FormData, "02-form-data.png", ""),
        (BodyType::UrlEncoded, "03-urlencoded.png", ""),
        (
            BodyType::Raw(RawBodyType::Json),
            "04-raw-json.png",
            "{\n  // promo from the campaign\n  \"promoCode\": \"PALM10\",\n  \"note\": \"see https://example.com/a//b\"\n}",
        ),
        (
            BodyType::Raw(RawBodyType::Xml),
            "05-raw-xml.png",
            "<booking><promoCode>PALM10</promoCode></booking>",
        ),
        (BodyType::Binary, "06-binary.png", ""),
        (
            BodyType::GraphQL,
            "07-graphql.png",
            "query Booking($promoCode: String, $bookingId: ID!) {\n  booking(id: $bookingId) {\n    id\n    total(promoCode: $promoCode)\n  }\n}",
        ),
    ] {
        {
            let tab = state.tabs.active_tab_mut();
            tab.body_type = kind;
            if !text.is_empty() {
                let _ = tab.replace_body_text(text.to_owned());
            }
            tab.graphql_variables_editor = make_nyawit_editor(
                "{\n  \"promoCode\": \"PALM10\",\n  \"bookingId\": \"bk_123\"\n}",
                "json",
            );
        }
        shoot(&mut frames, &state, name);
        if name.starts_with("02") || name.starts_with("07") {
            shoot_narrow(&mut frames, &state, &name.replace(".png", "-narrow.png"));
        }
    }
    // The body-type menu open, over the tab bar.
    state.chrome.open_menu = Some(crate::message::MenuId::BodyType);
    shoot(&mut frames, &state, "08-body-type-menu.png");
    state.chrome.open_menu = Some(crate::message::MenuId::OpenTabs);
    shoot(&mut frames, &state, "09-tab-bar-menu.png");
    state.chrome.open_menu = None;
    shoot(&mut frames, &state, "10-tab-bar.png");
}

/// Narrow-window tab overflow + pane collapse shots: hidden request
/// tabs listed in the overflow menu, response pane folded fully away
/// (no floating divider buttons), then reopened.
#[test]
#[ignore = "screenshot capture: writes PNGs for review"]
fn tab_overflow_collapse_shots() {
    load_fonts();
    let Some(renderer) = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        UI_FONT,
        Pixels(16.0),
        Some("tiny-skia"),
    )) else {
        eprintln!("SHOTS SKIP no software renderer");
        return;
    };
    let mut frames = Frames {
        renderer,
        cache: None,
        render: false,
    };
    let scratch = Scratch::fresh("tab-overflow-collapse");
    let mut state = super::load(scratch.path());
    state.horizontal_layout = true;
    {
        let tab = state.tabs.active_tab_mut();
        tab.title = "Get Items".into();
        tab.set_url("{{base}}/items".into());
        let body = "{\n  \"id\": 1,\n  \"name\": \"Nyawit Demo\"\n}";
        tab.set_response(
            HttpResponse {
                status: 200,
                status_text: "OK".into(),
                body: body.into(),
                body_size: body.len(),
                duration_ms: 10,
                headers: [("content-type".into(), "application/json".into())]
                    .into_iter()
                    .collect(),
                ..HttpResponse::default()
            },
            30_000,
        );
        tab.set_viewer_content(body.into(), true);
        tab.viewer_processing = false;
    }
    let dir = std::env::var_os("NYAWIT_SHOTS_DIR").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("workspace/proactivity/nyawit-tab-overflow/shots")
        },
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir).unwrap();
    let shoot = |frames: &mut Frames, state: &AppState, name: &str| {
        let _ = frames.screenshot_frame_size(state, 930, 800);
        let pixels = frames.screenshot_frame_size(state, 930, 800);
        assert_eq!(pixels.len(), (930 * 800 * 4) as usize);
        let path = dir.join(name);
        image::save_buffer(&path, &pixels, 930, 800, image::ColorType::Rgba8).unwrap();
        eprintln!("SHOT {name} -> {}", path.display());
    };
    shoot(&mut frames, &state, "01-narrow-tab-overflow.png");
    state.chrome.open_menu = Some(crate::message::MenuId::RequestTabsOverflow);
    shoot(&mut frames, &state, "02-menu-overflow-open.png");
    state.chrome.open_menu = None;
    state.window_prefs.response_collapsed = true;
    shoot(&mut frames, &state, "03-response-closed-full.png");
    state.window_prefs.response_collapsed = false;
    state.window_prefs.request_collapsed = true;
    shoot(&mut frames, &state, "04-request-closed-full.png");
    state.window_prefs.request_collapsed = false;
    shoot(&mut frames, &state, "05-reopened.png");
}

/// Extensions manage screenshots for review: Installed (defaults
/// enabled), one detail, Daylight theme active, and the Test Script
/// snippet insert row. Payloads are copied from the registry repo
/// checkout (`NYAWIT_EXT_REGISTRY_DIR`, default
/// `~/workspace/nyawit-extensions/apps/nyawit-api/extensions`).
/// `NYAWIT_EXT_SHOT_DIR=<dir> cargo test --bin nyawit
/// extension_manage_screenshots -- --ignored --nocapture
/// --test-threads=1`
#[test]
#[ignore = "screenshots: NYAWIT_EXT_SHOT_DIR=<dir> cargo test --bin nyawit extension_manage_screenshots -- --ignored --nocapture"]
fn extension_manage_screenshots() {
    let dir = PathBuf::from(
        std::env::var("NYAWIT_EXT_SHOT_DIR")
            .expect("NYAWIT_EXT_SHOT_DIR names the output directory"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    load_fonts();
    let mut frames = Frames::new();
    let scratch = Scratch::fresh("ext-shots");
    let mut state = super::load(scratch.path());
    state.boot_loading = false;

    // Payloads on disk, as a completed default download leaves them.
    let registry = std::env::var_os("NYAWIT_EXT_REGISTRY_DIR").map_or_else(
        || {
            PathBuf::from(std::env::var("HOME").unwrap_or_default())
                .join("workspace/nyawit-extensions/apps/nyawit-api/extensions")
        },
        PathBuf::from,
    );
    let ext_dir = state.data_dir.join("extensions");
    for id in nyawit_extensions::DEFAULT_EXTENSION_IDS {
        let from = registry.join(id);
        let to = ext_dir.join(id);
        std::fs::create_dir_all(&to).unwrap();
        if let Ok(entries) = std::fs::read_dir(&from) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_string_lossy().ends_with(".nyawit-ext") {
                    continue;
                }
                let _ = std::fs::copy(entry.path(), to.join(name));
            }
        }
    }
    // Catalog + installed records, defaults enabled (Daylight off:
    // Forest is the one active theme until the user switches).
    let entry = |id: &str, name: &str, kind: &str, desc: &str, perms: &str| {
        format!(
            r#"{{"id":"{id}","name":"{name}","kind":"{kind}","description":"{desc}","publisher":{{"name":"Nyawit Dev","verified":true}},"license":"GPL-3.0-or-later","installs":0,"versions":[{{"version":"0.1.0","api-version":"0.1.0","released-at":"2026-12-24","yanked":false,"permissions":{perms},"download":{{"url":"https://example.com/{id}.nyawit-ext","sha256":"{}","size":10,"signature":{{"key-id":"k1","value":"{}"}}}}}}]}}"#,
            "a".repeat(64),
            "b".repeat(128)
        )
    };
    let catalog_json = format!(
        r#"{{"extensions":[{},{},{},{},{}]}}"#,
        entry(
            "dev.nyawit.theme-forest",
            "Forest",
            "theme",
            &t!("extensions.sample.forest_theme_desc"),
            "[]"
        ),
        entry(
            "dev.nyawit.theme-daylight",
            "Daylight",
            "theme",
            &t!("extensions.sample.daylight_theme_desc"),
            "[]"
        ),
        entry(
            "dev.nyawit.icons-basic",
            "Basic Icons",
            "icons",
            &t!("extensions.sample.basic_icons_desc"),
            "[]"
        ),
        entry(
            "dev.nyawit.snippets-basic",
            "Basic Snippets",
            "snippets",
            &t!("extensions.sample.basic_snippets_desc"),
            "[]"
        ),
        entry(
            "nyawit.example-auth",
            "Example Auth",
            "auth",
            &t!("extensions.sample.example_auth_desc"),
            r#"["auth.sign","variables.read"]"#
        ),
    );
    let catalog = nyawit_extensions::parse_registry_catalog(catalog_json.as_bytes())
        .expect("shot catalog parses");
    for ext in &catalog.extensions {
        let enabled = ext.id != nyawit_extensions::THEME_DAYLIGHT_ID;
        state
            .extension_ui
            .installed
            .register(nyawit_extensions::InstalledExtension {
                id: ext.id.clone(),
                name: ext.name.clone(),
                kind: ext.kind,
                version: nyawit_extensions::Version::new(0, 1, 0),
                source: nyawit_extensions::InstallSource::Store {
                    store_id: nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
                    store_kind: nyawit_extensions::StoreKind::Official,
                },
                enabled,
                granted_permissions: ext.versions[0].permissions.clone(),
                granted_capabilities: ext.versions[0].all_capabilities(ext.kind),
                pinned_version: None,
                previous_version: None,
                checksum_sha256: None,
                installed_at_unix: None,
            })
            .expect("register default");
    }
    state.extension_ui.catalogs.put(catalog);
    state.extension_ui.catalog_status = crate::ui::sidebar::extensions::CatalogStatus::Loaded;
    if let Ok((manifest, payload)) =
        nyawit_extensions::load_theme(&ext_dir, nyawit_extensions::THEME_FOREST_ID)
    {
        crate::ui::theme::Palette::set_extension_theme(
            nyawit_extensions::THEME_FOREST_ID,
            &manifest.name,
            &payload,
        );
    }
    if let Ok((_manifest, pack)) =
        nyawit_extensions::load_icons(&ext_dir, nyawit_extensions::ICONS_BASIC_ID)
    {
        crate::ui::icons::set_extension_icons(nyawit_extensions::ICONS_BASIC_ID, pack);
    }
    state.sidebar.panel = crate::message::SidebarPanel::Extensions;
    state.sidebar.extension_tab = crate::ui::sidebar::extensions::ExtTab::Installed;

    let shoot = |frames: &mut Frames, state: &AppState, name: &str| {
        let _ = frames.screenshot_frame(state);
        let pixels = frames.screenshot_frame(state);
        assert_eq!(pixels.len(), (VIS_W * VIS_H * 4) as usize, "{name} frame");
        image::save_buffer(
            dir.join(name),
            &pixels,
            VIS_W,
            VIS_H,
            image::ColorType::Rgba8,
        )
        .unwrap();
        eprintln!("SHOT {name}");
    };

    // 1. Installed, defaults enabled, compact rows.
    shoot(&mut frames, &state, "20a-extensions-installed.png");
    // 2. Detail of the auth extension (header, action bar, permissions).
    state.sidebar.extension_selected = Some(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned());
    shoot(&mut frames, &state, "20b-extension-detail.png");
    // 3. Daylight switched on: it replaces Forest as the active theme.
    let _ = crate::app::update::update(
        &mut state,
        Message::Sidebar(SidebarMsg::ExtensionToggled(
            nyawit_extensions::THEME_DAYLIGHT_ID.to_owned(),
        )),
    );
    state.sidebar.extension_selected = Some(nyawit_extensions::THEME_DAYLIGHT_ID.to_owned());
    shoot(&mut frames, &state, "20c-extensions-daylight-active.png");
    // 4. Test Script with the snippet insert row; insert one.
    state.sidebar.panel = crate::message::SidebarPanel::Collections;
    state.collections.push(Collection {
        id: "c1".into(),
        name: "Storefront API".into(),
        created_at: 0,
        source: None,
        variables: Default::default(),
        variable_descriptions: Default::default(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    });
    let mut request = SavedRequest::new_in("c1".into(), "List users".into());
    request.url = "https://api.example.com/users".into();
    state.requests.insert("c1".into(), vec![request.clone()]);
    let mut tab = crate::state::tabs::RequestTabState::from_saved(&request);
    tab.active_request_tab = RequestTab::Scripts;
    state.tabs.tabs = vec![tab];
    state.tabs.active = 0;
    let _ = crate::app::update::update(
        &mut state,
        Message::Request(RequestMsg::TestScriptEdited(
            crate::ui::widgets::nyawit_editor::Msg::Paste(
                "test(\"status is 200\", response.status == 200);".to_owned(),
            ),
        )),
    );
    shoot(&mut frames, &state, "20d-test-script-snippet-insert.png");
    crate::ui::theme::Palette::clear_extension_theme();
    crate::ui::icons::clear_extension_icons();
}

/// Extensions gap screenshots for review: Installed with a corrupt
/// payload and the dev/local install section, Marketplace, Stores
/// (official + one custom), the corrupt detail, the repair
/// confirmation, the dev/local install confirmation overriding a
/// store copy, and the detail after that local install lands.
/// `NYAWIT_EXT_SHOT_DIR=<dir> cargo test --bin nyawit
/// extension_gap_screenshots -- --ignored --nocapture
/// --test-threads=1`
#[test]
#[ignore = "screenshots: NYAWIT_EXT_SHOT_DIR=<dir> cargo test --bin nyawit extension_gap_screenshots -- --ignored --nocapture"]
fn extension_gap_screenshots() {
    use crate::ui::sidebar::extensions::{CatalogStatus, ExtConfirm, ExtTab};

    let dir = PathBuf::from(
        std::env::var("NYAWIT_EXT_SHOT_DIR")
            .expect("NYAWIT_EXT_SHOT_DIR names the output directory"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    load_fonts();
    let mut frames = Frames::new();
    let scratch = Scratch::fresh("ext-gap-shots");
    let mut state = super::load(scratch.path());
    state.boot_loading = false;

    let importer = "acme.importer-postman-plus";
    state
        .extension_ui
        .catalogs
        .put(crate::ui::sidebar::extensions::fixture_catalog());
    state.extension_ui.catalog_status = CatalogStatus::Loaded;
    let plan = state
        .extension_ui
        .prepare_install(importer, Some(nyawit_extensions::Version::new(1, 4, 0)))
        .expect("prepare importer install");
    state
        .extension_ui
        .apply_confirmed(&plan, false, None)
        .expect("install importer");
    state
        .extension_ui
        .add_store(
            &t!("extensions.sample.community_store_name"),
            "https://example.com/store",
        )
        .expect("add custom store");
    state.extension_ui.corrupt.insert(
        importer.to_owned(),
        "its entry file importer.wasm is missing".to_owned(),
    );

    // A dev/local folder overriding the same id, as a developer
    // iterating on the extension would point the panel at.
    let source = scratch.path().join("dev-importer");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(
        source.join("extension.toml"),
        format!(
            "id = \"{importer}\"\nname = \"Importer Dev\"\nversion = \"2.1.0\"\napi-version = \"0.1.0\"\nkind = \"importer\"\ndescription = \"{desc}\"\nauthor = \"{author}\"\nlicense = \"MIT\"\npermissions = [\"collections.write\", \"variables.read\"]\nentry = \"importer.wasm\"\n",
            desc = t!("extensions.sample.dev_importer_desc"),
            author = t!("extensions.sample.dev_importer_author"),
        ),
    )
    .unwrap();
    std::fs::write(source.join("importer.wasm"), b"\0asm\x01\0\0\0").unwrap();
    state.sidebar.extension_local_path = source.display().to_string();

    state.sidebar.panel = crate::message::SidebarPanel::Extensions;

    let shoot = |frames: &mut Frames, state: &AppState, name: &str| {
        let _ = frames.screenshot_frame(state);
        let pixels = frames.screenshot_frame(state);
        assert_eq!(pixels.len(), (VIS_W * VIS_H * 4) as usize, "{name} frame");
        image::save_buffer(
            dir.join(name),
            &pixels,
            VIS_W,
            VIS_H,
            image::ColorType::Rgba8,
        )
        .unwrap();
        eprintln!("SHOT {name}");
    };

    // 1. Installed: corrupt row, update available, local section.
    state.sidebar.extension_tab = ExtTab::Installed;
    state.sidebar.extension_selected = None;
    shoot(&mut frames, &state, "22a-extensions-installed.png");
    // 2. Marketplace over the loaded catalog.
    state.sidebar.extension_tab = ExtTab::Marketplace;
    shoot(&mut frames, &state, "22b-extensions-marketplace.png");
    // 3. Stores: official plus the custom store, Add Store form.
    state.sidebar.extension_tab = ExtTab::Stores;
    shoot(&mut frames, &state, "22c-extensions-stores.png");
    // 4. Detail of the corrupt install: warning + repair action.
    state.sidebar.extension_tab = ExtTab::Installed;
    state.sidebar.extension_selected = Some(importer.to_owned());
    shoot(&mut frames, &state, "22d-extension-detail-corrupt.png");
    // 5. Repair confirmation for exactly the installed version.
    let repair = state
        .extension_ui
        .prepare_repair(importer)
        .expect("prepare repair");
    state.sidebar.extension_confirm = Some(ExtConfirm::Plan {
        plan: Box::new(repair),
        rollback: false,
        shown_record: state
            .extension_ui
            .installed(importer)
            .cloned()
            .map(Box::new),
    });
    shoot(&mut frames, &state, "22e-extension-repair-confirm.png");
    // 6. Dev/local install confirmation overriding the store copy.
    let manifest =
        nyawit_extensions::inspect_local_extension(&source).expect("inspect local folder");
    let local_plan = state
        .extension_ui
        .prepare_local(&manifest)
        .expect("prepare local install");
    state.sidebar.extension_confirm = Some(ExtConfirm::Local {
        plan: Box::new(local_plan),
        source_dir: source.clone(),
        shown_record: state
            .extension_ui
            .installed(importer)
            .cloned()
            .map(Box::new),
    });
    shoot(
        &mut frames,
        &state,
        "22f-extension-local-install-confirm.png",
    );
    // 7. After confirming: files copied, record is Local, the
    // corrupt flag is gone with the replaced payload.
    let manifest =
        nyawit_extensions::inspect_local_extension(&source).expect("re-inspect local folder");
    let local_plan = state
        .extension_ui
        .prepare_local(&manifest)
        .expect("re-prepare local install");
    nyawit_extensions::install_local_extension(&state.data_dir.join("extensions"), &source)
        .expect("copy local extension");
    state
        .extension_ui
        .apply_local(local_plan)
        .expect("record local install");
    state.extension_ui.corrupt.remove(importer);
    state.sidebar.extension_confirm = None;
    shoot(&mut frames, &state, "22g-extension-detail-local.png");
    // 8. Minimum sidebar width (224): the row text, tabs and
    // actions must stay inside the panel with nothing painting
    // over a neighbour — the 21-series shots showed descriptions
    // running underneath Install/Disable and the installed name
    // squeezed out by its own status chips.
    state.sidebar_width = crate::state::session::MIN_SIDEBAR_WIDTH;
    state.sidebar.extension_tab = ExtTab::Installed;
    state.sidebar.extension_selected = None;
    shoot(
        &mut frames,
        &state,
        "22h-extensions-installed-min-width.png",
    );
    state.sidebar.extension_tab = ExtTab::Marketplace;
    shoot(
        &mut frames,
        &state,
        "22i-extensions-marketplace-min-width.png",
    );
    state.sidebar.extension_tab = ExtTab::Stores;
    shoot(&mut frames, &state, "22j-extensions-stores-min-width.png");
}

#[test]
fn settings_icons_and_styles_cards_are_visible_and_clickable() {
    use iced::Event;
    use iced::mouse;

    load_fonts();
    let scratch = Scratch::fresh("settings-cards");
    let mut state = super::load(scratch.path());
    state.boot_loading = false;
    state.chrome.window = Some(Size::new(VIS_W as f32, VIS_H as f32));

    let pack_a = nyawit_extensions::parse_icons(
        br#"{"name":"Pack A","view_box":"0 0 24 24","icons":[{"name":"folder","path":"M3 5h18v14H3z"},{"name":"send","path":"M2 2l20 10L2 22z"}]}"#,
    )
    .expect("pack a");
    let pack_b = nyawit_extensions::parse_icons(
        br#"{"name":"Pack B","view_box":"0 0 24 24","icons":[{"name":"folder","path":"M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12H4z"},{"name":"send","path":"M3 12l18-9-6 18-3-7z"}]}"#,
    )
    .expect("pack b");
    state.extension_ui.available_icons = vec![
        (
            "dev.test.icons".into(),
            "icons/a.json".into(),
            "Pack A".into(),
            pack_a.clone(),
        ),
        (
            "dev.test.icons".into(),
            "icons/b.json".into(),
            "Pack B".into(),
            pack_b,
        ),
    ];
    state.extension_ui.active_icons = Some(("dev.test.icons".into(), "icons/a.json".into()));
    crate::ui::icons::set_extension_icons("dev.test.icons", pack_a);

    let mut frames = Frames::new();
    let click = |frames: &mut Frames, state: &AppState, x: f32, y: f32| -> Vec<Message> {
        let mut ui = UserInterface::build(
            crate::ui::layout::view(state),
            Size::new(VIS_W as f32, VIS_H as f32),
            frames.cache.take().unwrap_or_default(),
            &mut frames.renderer,
        );
        let mut msgs = Vec::new();
        let pos = iced::Point::new(x, y);
        let _ = ui.update(
            &[
                Event::Mouse(mouse::Event::CursorMoved { position: pos }),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(pos),
            &mut frames.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut msgs,
        );
        frames.cache = Some(ui.into_cache());
        msgs
    };

    // Icons page: Built-in card (row 1, col 1) and Pack A/B cards (row 2, col 1 & 2)
    // must all have non-zero height and emit ExtensionIconsSelected.
    state.settings_page = Some(crate::ui::settings::Page::Icons);
    let builtin_msgs = click(&mut frames, &state, 470.0, 270.0);
    assert!(
        builtin_msgs.iter().any(|m| matches!(
            m,
            Message::Settings(crate::message::SettingsMsg::ExtensionIconsSelected(None))
        )),
        "Built-in icon card must be clickable: {builtin_msgs:?}"
    );
    let pack_a_msgs = click(&mut frames, &state, 470.0, 420.0);
    assert!(
        pack_a_msgs.iter().any(|m| matches!(
            m,
            Message::Settings(crate::message::SettingsMsg::ExtensionIconsSelected(Some((id, p))))
                if id == "dev.test.icons" && p == "icons/a.json"
        )),
        "Pack A icon card must be clickable: {pack_a_msgs:?}"
    );
    let pack_b_msgs = click(&mut frames, &state, 645.0, 420.0);
    assert!(
        pack_b_msgs.iter().any(|m| matches!(
            m,
            Message::Settings(crate::message::SettingsMsg::ExtensionIconsSelected(Some((id, p))))
                if id == "dev.test.icons" && p == "icons/b.json"
        )),
        "Pack B icon card must be clickable: {pack_b_msgs:?}"
    );

    // Styles page: Built-in style card must also have non-zero height and be clickable.
    state.settings_page = Some(crate::ui::settings::Page::Styles);
    let style_msgs = click(&mut frames, &state, 470.0, 270.0);
    assert!(
        style_msgs.iter().any(|m| matches!(
            m,
            Message::Settings(crate::message::SettingsMsg::ExtensionComponentStyleSelected(None))
        )),
        "Built-in style card must be clickable: {style_msgs:?}"
    );

    crate::ui::icons::clear_extension_icons();
}

/// The scenario tester tab, rendered headlessly in Indonesian (the
/// redesign mockup's language): empty state, Flow editor, step
/// picker, Performance panel, and a finished load report. Writes
/// PNGs to `NYAWIT_SCENARIO_SHOT_DIR` (default: the temp dir) so a
/// human can judge the surface against the mockup; the assertions
/// only prove it renders and the editor messages work.
#[test]
#[ignore = "scenario tab screenshots: opt-in headless render"]
fn scenario_dialog_screenshot() {
    use nyawit_core::scenario::{
        RequestOutcome, RunControl, RunOverrides, Scenario, ScenarioMode, StepExecutor,
        run_scenario,
    };

    struct FakeApi;
    impl StepExecutor for FakeApi {
        fn execute(
            &self,
            vu: u32,
            reference: &str,
            _vars: &std::collections::BTreeMap<String, String>,
        ) -> RequestOutcome {
            // A little latency so a load run spans seconds and its
            // series has a shape, like a real server's would. The
            // body keys on the request, not the variables: variables
            // persist across a user's rounds.
            std::thread::sleep(Duration::from_millis(5));
            let is_err = reference.contains("arrival-list") && vu % 5 == 0;
            let status = if is_err {
                if vu % 10 == 0 { 500 } else { 401 }
            } else {
                201
            };
            let body = if is_err {
                format!("{{\"error\":\"simulated failure\",\"vu\":{vu}}}")
            } else if reference.contains("login") {
                format!("{{\"data\":{{\"token\":\"tok-{vu}\",\"user\":{{\"id\":{vu}}}}}}}")
            } else if reference.contains("booking") && !reference.contains("cari") {
                format!("{{\"data\":{{\"id\":{vu},\"status\":\"confirmed\"}}}}")
            } else {
                format!("{{\"data\":{{\"id\":{vu}}}}}")
            };
            RequestOutcome {
                status,
                body,
                duration: Duration::from_millis(3),
                ..RequestOutcome::default()
            }
        }
        fn run_script(
            &self,
            _vu: u32,
            _source: &str,
            _vars: &std::collections::BTreeMap<String, String>,
            _last: Option<&nyawit_core::scenario::LastResponse>,
        ) -> Result<Vec<(String, String)>, String> {
            Ok(Vec::new())
        }
    }

    load_fonts();
    crate::i18n::set_locale("id");
    let Some(renderer) = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        UI_FONT,
        Pixels(16.0),
        Some("tiny-skia"),
    )) else {
        eprintln!("VISUAL SKIP no software renderer");
        crate::i18n::set_locale("en");
        return;
    };
    let mut frames = Frames {
        renderer,
        cache: None,
        render: false,
    };
    let scratch = Scratch::fresh("scenario-tab");
    let root = scratch.path().join("collection");
    std::fs::create_dir_all(root.join("scenarios")).unwrap();

    let mut state = super::load(scratch.path());
    state.boot_loading = false;
    state.collections.push(Collection {
        id: "collection-1".into(),
        name: "Booking API".into(),
        created_at: 0,
        source: None,
        variables: Default::default(),
        variable_descriptions: Default::default(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    });
    state
        .folder_collections
        .insert("collection-1".into(), root.clone());
    state.sidebar.expanded.insert("collection-1".into());
    for (name, method, url) in [
        (
            "register",
            nyawit_core::domain::request::HttpMethod::Post,
            "https://api.contoh.test/auth/register",
        ),
        (
            "login",
            nyawit_core::domain::request::HttpMethod::Post,
            "https://api.contoh.test/auth/login",
        ),
        (
            "cari-jadwal",
            nyawit_core::domain::request::HttpMethod::Get,
            "https://api.contoh.test/booking/jadwal",
        ),
        (
            "buat-booking",
            nyawit_core::domain::request::HttpMethod::Post,
            "https://api.contoh.test/booking",
        ),
        (
            "checkout",
            nyawit_core::domain::request::HttpMethod::Post,
            "https://api.contoh.test/checkout",
        ),
    ] {
        let mut request = SavedRequest::new_in("collection-1".into(), name.into());
        request.method = method;
        request.url = url.into();
        state
            .requests
            .entry("collection-1".into())
            .or_default()
            .push(request);
    }
    let choices: Vec<crate::state::scenario::ScenarioRequestChoice> = [
        ("CX.API/AffiliatePayment/affiliate-payments", "affiliate-payments", "GET", "{{cx_api_base_url}}/api/v1/affiliate-payments?AffiliateNo=string&CustomerId=0"),
        ("CX.API/AgeGroup/list", "age-group-list", "GET", "/api/v1/age-groups"),
        ("CX.API/ApprovalLog/list", "approval-log-list", "GET", "/api/v1/approval-logs"),
        ("CX.API/Arrival/arrival-list", "arrival-list", "POST", "/api/v1/arrival-list"),
        ("CX.API/Arrival/actual-time-arrival", "actual-time-arrival", "PUT", "/api/v1/actual-time-arrival"),
        ("CX.API/Arrival/arrival-detail/{TripId}", "arrival-detail/{TripId}", "GET", "/api/v1/arrival-detail/{TripId}"),
        ("CX.API/Auth/register", "Register", "POST", "/auth/register"),
        ("CX.API/Auth/login", "Login", "POST", "/auth/login"),
        ("CX.API/Booking/cari-jadwal", "Cari jadwal", "GET", "/booking/jadwal"),
        ("CX.API/Booking/buat-booking", "Buat booking", "POST", "/booking"),
        ("CX.API/Booking/CheckCustomerCreditLimitWarning", "CheckCustomerCreditLimitWarning", "POST", "/api/v1/check-customer-credit-limit-warning"),
    ]
    .into_iter()
    .map(
        |(path, name, method, url)| crate::state::scenario::ScenarioRequestChoice {
            path: path.into(),
            name: name.into(),
            method: method.into(),
            url: url.into(),
        },
    )
    .collect();
    let paths: Vec<String> = choices.iter().map(|choice| choice.path.clone()).collect();
    let open_tab = |state: &mut AppState| {
        let mut dialog = crate::state::scenario::ScenarioDialogState::new(
            "collection-1".into(),
            "Booking API".into(),
            root.clone(),
            paths.clone(),
        );
        dialog.request_choices = choices.clone();
        dialog.target_label = "staging \u{b7} api.contoh.test".into();
        dialog.target_is_local = false;
        dialog.load_expanded_folders.insert("CX.API".into());
        dialog.load_expanded_folders.insert("CX.API/Arrival".into());
        dialog.revalidate();
        state.scenario_dialog = Some(dialog);
    };
    let out_dir =
        std::env::var_os("NYAWIT_SCENARIO_SHOT_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    std::fs::create_dir_all(&out_dir).unwrap();
    let shoot = |frames: &mut Frames, state: &AppState, name: &str| {
        let _ = frames.screenshot_frame(state);
        let pixels = frames.screenshot_frame(state);
        assert_eq!(pixels.len(), (VIS_W * VIS_H * 4) as usize, "{name} frame");
        image::save_buffer(
            out_dir.join(name),
            &pixels,
            VIS_W,
            VIS_H,
            image::ColorType::Rgba8,
        )
        .unwrap();
        eprintln!("SHOT {name}");
    };

    // 1. Dedicated Flows left rail menu + clean empty state (no sample bloat!).
    state.sidebar.panel = crate::message::SidebarPanel::Flows;
    open_tab(&mut state);
    assert!(state.scenario_dialog.as_ref().unwrap().selected.is_none());
    shoot(&mut frames, &state, "01-flows-empty.png");

    // The mockup Flow scenario, on disk where the sidebar reads it.
    let scenario = Scenario::from_yaml(
        "info:\n  name: Register \u{2192} Booking\n  type: nyawit-scenario\n  version: 1\nmode: flow\nsimulation:\n  users: 1\n  iterations_per_user: 1\n  thresholds:\n    error_rate_max: 1%\n    p95_max: 800ms\nsteps:\n  - name: Prepare unique account\n    set:\n      email: \"tester-{{run_id}}-{{vu}}@example.test\"\n      password: \"Secret-{{run_id}}-{{vu}}\"\n  - name: Register\n    request: CX.API/Auth/register\n    extract:\n      - { var: user_id, from: \"$.data.id\" }\n  - name: Login\n    request: CX.API/Auth/login\n    extract:\n      - { var: token, from: \"$.data.token\" }\n  - name: Cari jadwal\n    request: CX.API/Booking/cari-jadwal\n    extract:\n      - { var: jadwal_id, from: \"$.data.id\" }\n  - name: affiliate-payments\n    request: CX.API/AffiliatePayment/affiliate-payments\n",
    )
    .unwrap();
    nyawit_store::scenario_files::write_scenario(&root, "register-booking", &scenario).unwrap();

    // 2. Clean Flow canvas + single sticky Run Flow button (no duplicate header button, no multi_tab_bar!).
    open_tab(&mut state);
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::Selected(
            "register-booking".into(),
        )),
    );
    {
        let dialog = state.scenario_dialog.as_mut().unwrap();
        dialog.users_text = "1".into();
        dialog.iterations_text = "1".into();
        dialog.target_label = "staging \u{b7} api.contoh.test".into();
        dialog.target_is_local = false;
        dialog.load_expanded_folders.insert("CX.API".into());
        dialog.load_expanded_folders.insert("CX.API/Arrival".into());
        dialog.env_var_names = vec![
            "cx_agent_api_base_url".into(),
            "cx_agent_api_token".into(),
            "cx_api_base_url".into(),
            "cx_api_token".into(),
            "cx_public_api_base_url".into(),
            "cx_public_api_token".into(),
        ];
        dialog.revalidate();
        assert!(dialog.validation.is_empty(), "{:?}", dialog.validation);
    }
    shoot(&mut frames, &state, "02-flows-editor.png");

    // 3. Exact Screenshot 4 stress test: inline picker at #3 + Set step Inspector + Advanced expanded!
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::PickerInsertAt(2)),
    );
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::StepSelected(0)),
    );
    {
        let dialog = state.scenario_dialog.as_mut().unwrap();
        dialog.inspector_advanced_open = true;
        dialog.picker_expanded_folders.insert("CX.API".into());
        dialog.picker_expanded_folders.insert("CX.API/Arrival".into());
    }
    shoot(&mut frames, &state, "03-flows-inline-picker-inspector-set.png");

    // 4. In-place Flow result (long URL must not overlap status!) + Response JSON click-to-extract tab!
    let flow_report = run_scenario(
        &scenario,
        &std::collections::HashMap::new(),
        &RunOverrides {
            mode: Some(ScenarioMode::Flow),
            users: Some(1),
            iterations_per_user: Some(1),
            ..RunOverrides::default()
        },
        Vec::new(),
        &FakeApi,
        &RunControl::new(),
        None,
    )
    .unwrap();
    {
        let dialog = state.scenario_dialog.as_mut().unwrap();
        dialog.picker_open = false;
        dialog.picker_insert_at = None;
        dialog.inspector_advanced_open = false;
        dialog.report = Some(flow_report);
        dialog.selected_step = Some(2);
        dialog.inspector_open = true;
        dialog.inspector_tab = crate::message::InspectorTab::Response;
    }
    shoot(&mut frames, &state, "04-flows-result-response-json.png");

    // Editor messages sanity check: add & remove a delay step.
    let steps_before = state.scenario_dialog.as_ref().unwrap().draft.steps.len();
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::StepAdded("delay")),
    );
    assert_eq!(
        state.scenario_dialog.as_ref().unwrap().draft.steps.len(),
        steps_before + 1
    );
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::StepRemoved(steps_before)),
    );

    // 5. Dedicated Load Test menu: empty dashboard + searchable request checklist!
    state.sidebar.panel = crate::message::SidebarPanel::LoadTest;
    open_tab(&mut state);
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::ModeSelected(
            ScenarioMode::Load,
        )),
    );
    {
        let dialog = state.scenario_dialog.as_mut().unwrap();
        dialog.selected = None;
        dialog.draft.steps.clear();
        dialog.report = None;
        dialog.users_text = "10".into();
        dialog.ramp_text = "30s".into();
        dialog.duration_text = "1m".into();
        dialog.preset_text = "ramp-up".into();
        dialog.load_expanded_folders.insert("CX.API".into());
        dialog.load_expanded_folders.insert("CX.API/Arrival".into());
        dialog.revalidate();
    }
    // Guard: switching to Load Test must never rewrite `register-booking.yml`!
    let (_, rb_check) = nyawit_store::scenario_files::read_scenario(&root, "register-booking").unwrap();
    assert_eq!(rb_check.mode, ScenarioMode::Flow, "Flow file must stay mode: flow");
    shoot(&mut frames, &state, "05-load-empty-checklist.png");

    // 5b. Modal dialog for adding existing collection requests one by one.
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::LoadAddDialogToggled(true)),
    );
    shoot(&mut frames, &state, "05b-load-add-request-dialog.png");
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::LoadAddDialogToggled(false)),
    );

    // 6. Create a Load Test file (separate mode on disk!), select 2 existing requests, show full dashboard!
    let mut load_scenario = Scenario::from_yaml(
        "info:\n  name: API Load Test\n  type: nyawit-scenario\n  version: 1\nmode: load\nsimulation:\n  users: 20\n  ramp_up: 10s\n  duration: 30s\n  thresholds:\n    error_rate_max: 1%\n    p95_max: 800ms\nsteps:\n  - name: Login\n    request: CX.API/Auth/login\n  - name: arrival-list\n    request: CX.API/Arrival/arrival-list\n",
    )
    .unwrap();
    load_scenario.mode = ScenarioMode::Load;
    nyawit_store::scenario_files::write_scenario(&root, "api-load-test", &load_scenario).unwrap();
    open_tab(&mut state);
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::Selected(
            "api-load-test".into(),
        )),
    );
    let report = run_scenario(
        &load_scenario,
        &std::collections::HashMap::new(),
        &RunOverrides {
            mode: Some(ScenarioMode::Load),
            users: Some(20),
            iterations_per_user: Some(50),
            duration: Some(Duration::from_secs(2)),
            ramp_up: Some(Duration::from_secs(1)),
            ..RunOverrides::default()
        },
        Vec::new(),
        &FakeApi,
        &RunControl::new(),
        None,
    )
    .unwrap();
    assert!(!report.results.is_empty(), "{report:?}");
    let h1 = nyawit_core::scenario::HistoryEntry::from(&report);
    let mut h2 = h1.clone();
    h2.run_id = "run-prev".into();
    h2.error_rate = 1.5;
    h2.p95_ms = 240.0;
    nyawit_store::scenario_files::record_history(&root, h2.clone()).unwrap();
    nyawit_store::scenario_files::record_history(&root, h1.clone()).unwrap();
    {
        let dialog = state.scenario_dialog.as_mut().unwrap();
        dialog.mode = ScenarioMode::Load;
        dialog.report = Some(report);
        dialog.history = vec![h1, h2];
        dialog.chart_focus = None;
        dialog.load_advanced_open = false;
        dialog.target_label = "staging \u{b7} api.contoh.test".into();
        dialog.target_is_local = false;
        dialog.load_expanded_folders.insert("CX.API".into());
        dialog.load_expanded_folders.insert("CX.API/Arrival".into());
    }
    shoot(&mut frames, &state, "06-load-dashboard-all.png");

    // 7. Step Detail Modal Dialog: clean saved-request view + separated HTTP status & Success/Failed tabs!
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::LoadStepDialogChanged(Some(
            "arrival-list".into(),
        ))),
    );
    shoot(&mut frames, &state, "07-load-step-detail-dialog.png");
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::LoadStepDialogChanged(None)),
    );

    // 8. History comparison view.
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::HistoryToggled),
    );
    shoot(&mut frames, &state, "08-history-compare.png");

    // 9. Narrow viewport (1024x768) Flow editor stack check.
    state.sidebar.panel = crate::message::SidebarPanel::Flows;
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::HistoryToggled),
    );
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::Selected(
            "register-booking".into(),
        )),
    );
    {
        let dialog = state.scenario_dialog.as_mut().unwrap();
        dialog.mode = ScenarioMode::Flow;
        dialog.report = None;
        dialog.users_text = "1".into();
        dialog.iterations_text = "1".into();
        dialog.inspector_open = false;
        dialog.revalidate();
    }
    state.chrome.window = Some(iced::Size::new(1024.0, 768.0));
    let _ = frames.screenshot_frame_size(&state, 1024, 768);
    let narrow_px = frames.screenshot_frame_size(&state, 1024, 768);
    image::save_buffer(
        out_dir.join("09-flows-narrow-1024.png"),
        &narrow_px,
        1024,
        768,
        image::ColorType::Rgba8,
    )
    .unwrap();
    eprintln!("SHOT 09-flows-narrow-1024.png");

    // 10. Light theme check (Flows).
    state.chrome.window = Some(iced::Size::new(VIS_W as f32, VIS_H as f32));
    state.theme_idx = 7;
    crate::ui::theme::Palette::set_theme_idx(7);
    shoot(&mut frames, &state, "10-flows-light.png");

    // 11. Light theme check (Load Test dashboard).
    state.sidebar.panel = crate::message::SidebarPanel::LoadTest;
    let _ = send(
        &mut state,
        Message::Scenario(crate::message::ScenarioMsg::Selected(
            "api-load-test".into(),
        )),
    );
    {
        let dialog = state.scenario_dialog.as_mut().unwrap();
        dialog.mode = ScenarioMode::Load;
        dialog.chart_focus = Some(2);
    }
    shoot(&mut frames, &state, "11-load-light.png");
    state.theme_idx = 0;
    crate::ui::theme::Palette::set_theme_idx(0);

    crate::i18n::set_locale("en");
    eprintln!("scenario screenshots in {}", out_dir.display());
}
