// SPDX-License-Identifier: MIT
//! One Rune application and one local profile per process.

mod adaptive;
mod chat;
pub mod data;
mod integrations;
mod library;
mod memory;
mod onboarding;
mod providers;
mod settings;
mod shell;
mod stage;
#[cfg(feature = "ui-test")]
mod stage_fixtures;
mod story;
pub mod theme;
mod voice;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anima_runtime::{OpenError, ProfilePaths};
use rune::{App, AppSpec, CloseResponse, QuitResponse};
pub use shell::{Screen, State};

#[derive(Clone)]
enum Location {
    Preview(PathBuf),
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    Desktop(PathBuf),
    #[cfg(any(target_os = "ios", target_os = "android"))]
    Sandbox(Option<ProfilePaths>),
}

impl Location {
    fn open(self) -> Result<anima_runtime::Runtime, OpenError> {
        use anima_runtime::Runtime;
        match self {
            Self::Preview(path) => Runtime::open(ProfilePaths::preview(&path)?),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            Self::Desktop(path) => {
                // Grant desktop integration only to an explicit native launch,
                // bound to the resolved profile rather than an alias in argv.
                let paths = ProfilePaths::preview(&path)?;
                let root = paths.data.parent().ok_or(OpenError::InvalidPath)?;
                let login = anima_runtime::login::LoginRegistration::desktop(root);
                Runtime::open_with_login(paths, login)
            }
            #[cfg(any(target_os = "ios", target_os = "android"))]
            Self::Sandbox(paths) => Runtime::open(paths.ok_or(OpenError::InvalidPath)?),
        }
    }
}

fn executor() -> Result<tokio::runtime::Runtime, &'static str> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("anima-services")
        .build()
        .map_err(|_| "Could not start local background workers.")
}

fn application(
    size: (f32, f32),
    location: Location,
    workers: tokio::runtime::Runtime,
    started: Instant,
    #[cfg(feature = "ui-test")] fixture: Option<Fixture>,
) -> App<State> {
    let mut spec = AppSpec::without_init("Anima", size, shell::view);
    spec.min_size = Some((320., 360.));
    spec.poll = Some(shell::poll);
    spec.on_key = Some(shell::key);
    #[cfg(feature = "ui-test")]
    {
        spec.scenes = SCENES;
    }
    let app = App::new(spec);
    let handle = app.handle();
    let launch = Arc::new(shell::Launch::new(started));
    let encoded = launch.clone();
    let presented = launch.clone();
    let ready = handle.clone();
    app.init(move || {
        let state = State::new(location, workers, handle, launch);
        #[cfg(feature = "ui-test")]
        if let Some(fixture) = fixture {
            return fixture.install(state);
        }
        state
    })
    .on_ready(move |window| {
        let window = window.clone();
        ready.update(move |s, _| s.open_window(window));
    })
    .on_frame_encoded(move |frame| encoded.encoded(frame.seq()))
    .on_frame_presented(move |frame| {
        if let Some(instant) = frame.presented_at() {
            presented.presented(frame.seq(), instant);
        }
    })
    .on_close_request(|s, _| {
        if s.close_primary() {
            CloseResponse::Close
        } else {
            CloseResponse::Defer
        }
    })
    .on_quit_request(|s, _| {
        if s.begin_shutdown() {
            QuitResponse::Quit
        } else {
            QuitResponse::Defer
        }
    })
    .on_focus(shell::focus)
    .on_visibility(|s, visible, _| s.visible(visible))
    .on_memory_warning(|s, _| s.trim())
    .on_back_gesture(|s, event, tx| {
        matches!(event, rune::BackGestureEvent::Committed) && shell::back(s, tx)
    })
}

/// Open the application on isolated storage without desktop login registration.
/// The UI first paints a loading view, then opens the profile off the UI thread.
pub fn preview_app(root: PathBuf) -> Result<App<State>, &'static str> {
    profile_app(Location::Preview(root))
}

fn profile_app(location: Location) -> Result<App<State>, &'static str> {
    let started = Instant::now();
    Ok(application(
        (450., 600.),
        location,
        executor()?,
        started,
        #[cfg(feature = "ui-test")]
        None,
    ))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn launch() -> Result<App<State>, &'static str> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    #[cfg(feature = "ui-test")]
    if first
        .as_deref()
        .is_some_and(|arg| arg == "--scene" || arg == "--list-scenes")
    {
        let argv: Vec<_> = first
            .into_iter()
            .chain(args)
            .map(|s| s.into_string().map_err(|_| "Scene options must be UTF-8."))
            .collect::<Result<_, _>>()?;
        if argv.iter().any(|arg| {
            arg.starts_with("--")
                && !matches!(
                    arg.as_str(),
                    "--list-scenes"
                        | "--scene"
                        | "--size"
                        | "--settle"
                        | "--snap"
                        | "--tree"
                        | "--scale"
                        | "--theme"
                        | "--prefer"
                        | "--text-scale"
                )
        }) {
            return Err("Unsupported offscreen option.");
        }
        if argv[0] == "--scene"
            && !argv
                .iter()
                .any(|a| matches!(a.as_str(), "--snap" | "--tree"))
        {
            return Err("Preview scenes require an offscreen output.");
        }
        let scene = if argv[0] == "--scene" {
            argv.get(1).ok_or("A scene name is required.")?.as_str()
        } else {
            "stage"
        };
        let mut app = scene::build(scene, (450., 600.), None, true);
        let ready: Option<fn(&State, &str) -> bool> = match scene {
            "stage" | "contacts" | "drawer" | "model-error" | "model-ready" => {
                Some(stage::capture_ready)
            }
            // The first view samples the host scale. Don't capture a ready stage
            // before the mutable pass has applied it to the conversation.
            "phone" | "tablet" => Some(|s, scene| {
                s.conversation_scale_ready()
                    && chat::provider_hint::capture_ready(s)
                    && stage::capture_ready(s, scene)
            }),
            "chat-markdown" => Some(|s, scene| {
                s.conversation_scale_ready()
                    && s.studio_ready(scene)
                    && (!s.stage_visible() || stage::capture_ready(s, scene))
            }),
            "caption-stage"
            | "caption-settings"
            | "strip-settings"
            | "model-customizer"
            | "stickers"
            | "sticker-stage"
            | "user-profile"
            | "voice-profiles"
            | "about-notices"
            | "settings-search"
            | "story-rooftop"
            | "display-settings"
            | "discover-avatars"
            | "emotion-settings"
            | "signal-settings"
            | "vision-settings"
            | "local-health"
            | "chat-preferences"
            | "local-inference"
            | "local-inference-phone"
            | "login"
            | "login-conflict"
            | "render-options"
            | "discord"
            | "mcp-peers"
            | "mcp-test-review"
            | "mcp-registry-initial"
            | "mcp-registry-results"
            | "voice-devices"
            | "providers"
            | "provider-accounts"
            | "provider-hint"
            | "provider-hint-phone"
            | "session-library"
            | "session-export" => Some(State::studio_ready),
            name if stage_fixtures::setup_step(name).is_some() => Some(State::studio_ready),
            _ => None,
        };
        if let Some(ready) = ready {
            let scene = scene.to_owned();
            app = app.settle_ready(std::time::Duration::from_secs(5), move |state| {
                ready(state, &scene)
            });
        }
        return Ok(app.args(argv));
    }
    const USAGE: &str = "Use anima --profile <absolute preview directory>. No installed profile is opened by default.";
    if first.as_deref() != Some(std::ffi::OsStr::new("--profile")) {
        return Err(USAGE);
    }
    let root = PathBuf::from(args.next().ok_or(USAGE)?);
    if !root.is_absolute() || args.next().is_some() {
        return Err(USAGE);
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|s| s.is_empty()) {
        return Err("Anima requires a native Wayland session.");
    }
    Ok(profile_app(Location::Desktop(root))?.args([]))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn launch() -> Result<App<State>, &'static str> {
    let started = Instant::now();
    #[cfg(target_os = "android")]
    let roots = rune::android::files_dir().zip(rune::android::cache_dir());
    #[cfg(target_os = "ios")]
    let roots = dirs::home_dir().map(|home| {
        (
            home.join("Library/Application Support"),
            home.join("Library/Caches"),
        )
    });
    // Keep preview data and support as disjoint siblings. Only disposable
    // assets belong in the OS-managed cache, never SQLite or unsent drafts.
    let paths = roots.map(|(files, cache)| ProfilePaths {
        data: files.join("anima-preview/data"),
        support: files.join("anima-preview/support"),
        cache: cache.join("anima-preview"),
    });
    Ok(application(
        (390., 844.),
        Location::Sandbox(paths),
        executor()?,
        started,
        #[cfg(feature = "ui-test")]
        None,
    )
    .args([]))
}

/// Run the native shell. No control server, activation bridge or background daemon.
#[cfg(not(target_os = "android"))]
pub fn start() -> Result<(), &'static str> {
    rune::set_app_id("com.example.anima_control.preview");
    launch()?
        .try_run()
        .map_err(|_| "The native window could not be opened.")
}

/// Entry called from the single Rune Android activity.
#[cfg(target_os = "android")]
pub fn start() {
    match launch() {
        Ok(app) => app.run(),
        Err(message) => eprintln!("Anima: {message}"),
    }
}

#[cfg(feature = "ui-test")]
use scene::{Fixture, SCENES};
#[cfg(feature = "ui-test")]
pub use scene::{test_app, test_app_with_runtime};

#[cfg(feature = "ui-test")]
mod scene {
    use super::*;
    use anima_core::settings::CardsSettings;
    use anima_runtime::{Runtime, RuntimeHandle};
    use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};

    const DRAFT: &str = "What can we see tonight?";
    const WORK_MODEL: &str = "gpt-4o-mini";
    const ACCOUNTS: [(&str, &str, &str, i64); 2] = [
        ("home", "Home", "gpt-4o", 1_736_942_400_000),
        ("work", "Work", WORK_MODEL, 1_737_028_800_000),
    ];

    // Both the displayed edit dates and the row order depend on updated_at.
    // Seed only the fresh temporary database, before the runtime takes ownership.
    fn accounts(paths: &ProfilePaths) {
        let repo = ProviderRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
        for (instance, label, model, updated_at) in ACCOUNTS {
            repo.upsert(&StoredProvider {
                id: "openai".into(),
                kind: ProviderKind::OpenAiCompatible,
                instance_id: instance.into(),
                label: label.into(),
                config: serde_json::json!({"model": model}),
                enabled: true,
                is_primary: instance == "home",
                updated_at,
            })
            .unwrap();
        }
    }

    // Import through the production JSONL reader for a stable row key and a
    // nonempty history to export, independent of the temporary profile path.
    async fn conversation(h: &RuntimeHandle) {
        let header = serde_json::json!({"type":"session", "session":{
            "id":"observatory", "title":"Observatory", "created_at":1, "updated_at":2,
            "metadata":{}
        }});
        let message = serde_json::json!({"type":"message", "message":{
            "id":"stargazing", "session_id":"observatory", "role":"user",
            "content":"Let's look for Orion.", "created_at":2, "metadata":{}
        }});
        h.import_session(format!("{header}\n{message}\n").into_bytes())
            .await
            .unwrap();
    }

    pub(super) fn selection_ready(s: &State, scene: &str) -> bool {
        match scene {
            "providers" | "provider-accounts" => {
                let rows = providers::accounts(s);
                s.screen == Screen::Providers
                    && s.providers.capture_ready()
                    && if scene == "providers" {
                        rows.is_empty()
                    } else {
                        ACCOUNTS.into_iter().all(|(instance, _, model, _)| {
                            rows.iter().any(|row| {
                                row.id == "openai"
                                    && row.instance_id.as_deref() == Some(instance)
                                    && row.model == model
                                    && row.enabled
                            })
                        })
                    }
            }
            "provider-hint" | "provider-hint-phone" => {
                s.screen == Screen::Chat
                    && s.mobile == (scene == "provider-hint-phone")
                    && !s.chat_card_id.is_empty()
                    && s.chat.input.text == DRAFT
                    && s.conversation_scale_ready()
                    && chat::provider_hint::capture_ready(s)
                    && stage::capture_ready(s, scene)
            }
            "session-library" => s.screen == Screen::Sessions && s.library.capture_ready(),
            "session-export" => {
                s.screen == Screen::Data
                    && s.data.capture_ready()
                    && s.sessions.iter().any(|row| row.id == "observatory")
            }
            _ => false,
        }
    }

    pub(super) struct Fixture {
        scene: String,
        capture: bool,
        temp: Option<tempfile::TempDir>,
        profile: Runtime,
        snapshot: shell::Snapshot,
        events: tokio::sync::broadcast::Receiver<anima_runtime::AppEvent>,
    }

    impl Fixture {
        pub(super) fn install(self, mut state: State) -> State {
            state.fixture(
                self.scene.as_str(),
                self.capture,
                self.temp,
                self.profile,
                self.snapshot,
                self.events,
            );
            state
        }
    }

    // Profiles are provisioned before constructing the headless driver. No
    // async executor is ever nested in a Rune frame or another Tokio runtime.
    pub(super) fn build(
        scene: &str,
        size: (f32, f32),
        existing: Option<Runtime>,
        capture: bool,
    ) -> App<State> {
        let scene = scene.to_owned();
        let (workers, fixture) = std::thread::spawn(move || {
            let workers = executor().unwrap();
            let fixture = workers.block_on(async move {
                let (temp, profile) = if let Some(runtime) = existing {
                    (None, runtime)
                } else {
                    let root = tempfile::tempdir().unwrap();
                    let paths = ProfilePaths::preview(root.path()).unwrap();
                    if scene == "provider-accounts" {
                        accounts(&paths);
                    }
                    let runtime = stage_fixtures::open(paths, &scene);
                    let h = runtime.handle();
                    if stage_fixtures::setup_step(&scene).is_none() {
                        h.skip_onboarding().await.unwrap();
                    }
                    if matches!(
                        scene.as_str(),
                        "stage"
                            | "phone"
                            | "contacts"
                            | "drawer"
                            | "tablet"
                            | "story"
                            | "model-error"
                            | "model-ready"
                            | "missing-provider"
                            | "provider-hint"
                            | "provider-hint-phone"
                            | "chat-markdown"
                            | "legacy"
                            | "floating"
                    ) {
                        let first = h
                            .create_card(
                                "Aria",
                                r#"{"name":"Aria","description":"An observatory companion."}"#
                                    .into(),
                            )
                            .await
                            .unwrap();
                        // Seed the authoritative card before subscribing. A late settings
                        // invalidation must resolve the same asset as the initial read.
                        let model = match scene.as_str() {
                            "model-error" => Some(root.path().join("missing.vrm")),
                            "model-ready" => Some(PathBuf::from(stage_fixtures::SAMPLE_VRM)),
                            _ => None,
                        };
                        if let Some(path) = model {
                            h.set_card_model(&first.id, "vrm", path.to_str().unwrap())
                                .await
                                .unwrap();
                        }
                        h.create_card(
                            "Lupin",
                            r#"{"name":"Lupin","description":"A quiet companion."}"#.into(),
                        )
                        .await
                        .unwrap();
                        let session = h
                            .create_session_with_metadata(
                                "Observatory",
                                serde_json::json!({"characterId":first.id}),
                            )
                            .await
                            .unwrap();
                        h.activate_session(Some(&session.id)).await.unwrap();
                        if matches!(scene.as_str(), "provider-hint" | "provider-hint-phone") {
                            h.set_draft(&session.id, DRAFT.into()).await.unwrap();
                        }
                        h.update::<CardsSettings>(move |s| s.active_card_id = first.id)
                            .await
                            .unwrap();
                    } else {
                        match scene.as_str() {
                            "provider-accounts" => {
                                h.select_provider("openai:work", WORK_MODEL).await.unwrap();
                            }
                            "session-library" | "session-export" => conversation(&h).await,
                            "mcp-peers"
                            | "mcp-test-review"
                            | "mcp-registry-initial"
                            | "mcp-registry-results" => {
                                h.save_mcp(anima_runtime::integrations::McpEdit {
                                    name: "Local tools".into(),
                                    enabled: false,
                                    command: anima_runtime::integrations::SecretUpdate::Set(
                                        "anima-fixture-never-executed".into(),
                                    ),
                                    ..Default::default()
                                })
                                .await
                                .unwrap();
                            }
                            _ => stage_fixtures::seed(&h, &scene).await,
                        }
                    }
                    (Some(root), runtime)
                };
                let h = profile.handle();
                let events = h.subscribe();
                let snapshot = shell::Snapshot::read(&h).await.unwrap();
                Fixture {
                    scene,
                    capture,
                    temp,
                    profile,
                    snapshot,
                    events,
                }
            });
            (workers, fixture)
        })
        .join()
        .expect("prepare temporary scene");
        application(
            size,
            Location::Preview(PathBuf::new()),
            workers,
            Instant::now(),
            Some(fixture),
        )
    }

    /// An isolated headless application using the same rendering and mutation paths as the host.
    pub fn test_app(scene: &str, size: (f32, f32)) -> App<State> {
        build(scene, size, None, false)
    }

    /// Use a test-owned profile, including any injected providers and persisted choices.
    pub fn test_app_with_runtime(scene: &str, size: (f32, f32), runtime: Runtime) -> App<State> {
        build(scene, size, Some(runtime), false)
    }

    // Each named scene is already installed, including the real database and
    // any renderer fixture, before Rune applies its selected CLI state.
    macro_rules! scenes {
        ($($name:literal),+ $(,)?) => { &[$(($name, |s: &mut State| s.present_scene($name))),+] };
    }
    type FixtureScene = (&'static str, fn(&mut State));
    pub(super) const SCENES: &[FixtureScene] = scenes!(
        "stage",
        "model-ready",
        "caption-stage",
        "caption-settings",
        "strip-settings",
        "model-customizer",
        "stickers",
        "sticker-stage",
        "user-profile",
        "floating",
        "legacy",
        "settings",
        "settings-search",
        "display-settings",
        "discover-avatars",
        "emotion-settings",
        "signal-settings",
        "vision-settings",
        "chat-preferences",
        "local-inference",
        "local-inference-phone",
        "login",
        "login-conflict",
        "render-options",
        "local-health",
        "onboarding",
        "onboarding-experience",
        "onboarding-vessel",
        "onboarding-vessel-library",
        "onboarding-persona",
        "onboarding-reasoning",
        "onboarding-hearing",
        "onboarding-hearing-phone",
        "onboarding-hearing-review",
        "onboarding-hearing-recovery",
        "onboarding-analysis",
        "onboarding-analysis-phone",
        "onboarding-screen-consent",
        "onboarding-screen-consent-phone",
        "onboarding-screen-sources",
        "onboarding-screen-sources-phone",
        "onboarding-screen-active",
        "onboarding-screen-active-phone",
        "onboarding-screen-paused",
        "onboarding-screen-paused-phone",
        "onboarding-speech",
        "onboarding-tools",
        "onboarding-tools-check",
        "onboarding-vision",
        "onboarding-review",
        "onboarding-quick-review",
        "chat-markdown",
        "phone",
        "contacts",
        "drawer",
        "tablet",
        "missing-provider",
        "provider-hint",
        "provider-hint-phone",
        "model-error",
        "providers",
        "provider-accounts",
        "cards",
        "sessions",
        "session-library",
        "session-export",
        "appearance",
        "about",
        "about-notices",
        "memory",
        "story",
        "story-rooftop",
        "integrations",
        "mcp-peers",
        "mcp-test-review",
        "mcp-registry-initial",
        "mcp-registry-results",
        "discord",
        "data",
        "voice",
        "voice-devices",
        "voice-profiles"
    );
}
