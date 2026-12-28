// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod art_color;
mod artwork;
mod audio;
mod config;
mod downloads;
mod echo;
mod fm;
mod jellyfin;
mod medu;
mod orbits;
mod party;
mod places;
mod playback;
mod radios;
mod remote;
mod show;
#[cfg(target_os = "linux")]
mod single_instance;
mod tuner;

// The UI (ui/*.slint), compiled in crates/medu-ui.
use medu_ui::*;

use app::{with_app, App, Route, APP};
use audio::dsp::EqSettings;
use jellyfin::{Client, Quality, Track};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

const EQ_PRESETS: [[f32; 10]; 5] = [
    [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 4.0, 5.0, 6.0],
    [-2.0, -2.0, -1.0, 1.0, 3.0, 4.0, 3.0, 1.0, 0.0, -1.0],
    [5.0, 4.0, 1.0, 0.0, -1.0, 0.0, 1.0, 3.0, 4.0, 5.0],
];

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(target_os = "linux")]
    let instance = match single_instance::start() {
        Ok(Some(instance)) => Some(instance),
        Ok(None) => return Ok(()),
        // Without a session bus, run anyway rather than refusing to start.
        Err(error) => {
            eprintln!("Cannot coordinate MĒDU instances: {error}");
            None
        }
    };
    let paths = config::Paths::new();
    let cfg = config::Config::load(&paths);
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    {
        // The CPU renderer is the default: the OpenGL one holds ~580 MiB of video
        // memory (cover textures, frame buffers, shadow layers) for a mostly static UI.
        let renderer = if cfg.gpu_rendering { "femtovg" } else { "software" };
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name(renderer.into())
            .select()?;
    }
    #[cfg(target_os = "linux")]
    // The app ID: Wayland matches it to pe.boniface.medu.desktop for the window's icon and name.
    slint::set_xdg_app_id("pe.boniface.medu")?;

    jellyfin::set_device_name(&cfg.device_name);
    config::trim_stream_cache(&paths, 600 * 1024 * 1024);

    let ui = AppWindow::new()?;
    let mini = MiniWindow::new()?;
    #[cfg(target_os = "macos")]
    {
        ui.set_app_font_family(".AppleSystemUIFont".into());
        mini.set_app_font_family(".AppleSystemUIFont".into());
        ui.set_app_font_weight(500);
        mini.set_app_font_weight(500);
        ui.global::<WindowChrome>().set_macos(true);
        mini.global::<WindowChrome>().set_macos(true);
    }
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    {
        ui.global::<WindowChrome>().set_enabled(true);
        mini.global::<WindowChrome>().set_enabled(true);
    }
    // Windows gets the same frameless window as Linux: controls on the left,
    // rounded corners, a drawn shadow and resize edges (the user wanted it to feel the same).
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        ui.global::<WindowChrome>().set_linux_style(true);
        mini.global::<WindowChrome>().set_linux_style(true);
    }
    let engine = audio::Engine::new(playback::forward_engine_event);
    engine.set_volume(cfg.volume);
    engine.set_eq(cfg.eq.clone());

    let app = App::new(ui, mini, paths, cfg, engine);
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    apply_settings_to_ui(&app);
    wire_navigation(&app);
    wire_library(app.ui.global::<Lib>());
    wire_library(app.mini.global::<Lib>());
    wire_player(app.ui.global::<Player>());
    wire_player(app.mini.global::<Player>());
    wire_party(app.ui.global::<Party>());
    app.ui.global::<Sort>().on_pick(|i| with_app(|app| app.sort_pick(i)));
    wire_party(app.mini.global::<Party>());
    wire_tuner(app.ui.global::<Tuner>());
    wire_tuner(app.mini.global::<Tuner>());
    wire_settings(&app);
    wire_windows(&app);
    show::wire(&app);
    echo::init(&app);
    setup_media_controls(&app);

    let weak = Rc::downgrade(&app);
    app.tick_timer.start(slint::TimerMode::Repeated, Duration::from_millis(500), move || {
        if let Some(app) = weak.upgrade() {
            app.tick();
        }
    });

    app.restore_queue();
    if app.client.borrow().is_some() {
        signed_in(&app);
    } else if let Some(s) = std::env::var("MEDU_SERVER").ok().filter(|s| !s.is_empty()) {
        app.ui.global::<Auth>().set_server(s.into());
    }

    app.ui.show()?;
    #[cfg(target_os = "linux")]
    if let Some(instance) = &instance {
        instance.ready();
    }
    if let Ok(script) = std::env::var("MEDU_SCRIPT") {
        run_script(&app, script);
    }
    slint::run_event_loop_until_quit()?;
    echo::shutdown(&app);

    app.persist_queue();
    APP.with(|a| *a.borrow_mut() = None);
    Ok(())
}

fn apply_settings_to_ui(app: &Rc<App>) {
    let cfg = app.cfg.borrow();
    let prefs = app.ui.global::<Prefs>();
    prefs.set_theme(cfg.theme);
    prefs.set_quality(cfg.quality.index());
    prefs.set_normalize(cfg.normalize);
    prefs.set_crossfade(cfg.crossfade.min(audio::crossfade::MOST) as i32);
    prefs.set_eq_enabled(cfg.eq.enabled);
    prefs.set_preamp(cfg.eq.preamp_db);
    prefs.set_eq_gains(ModelRc::from(Rc::new(VecModel::from(cfg.eq.gains_db.to_vec()))));
    prefs.set_close_to_tray(cfg.close_to_tray);
    prefs.set_gpu_rendering(cfg.gpu_rendering);
    prefs.set_sidebar_controls(cfg.sidebar_controls);
    prefs.set_sidebar_art(cfg.sidebar_art);
    prefs.set_cover_tap(cfg.cover_tap);
    let o = &cfg.orbits;
    prefs.set_orbits_mode(o.mode.clamp(0, 1));
    prefs.set_orbits_idle(o.idle.clamp(0, 1));
    prefs.set_orbits_colors(o.colors.clamp(0, 2));
    prefs.set_orbits_color(o.color.clamp(0, 10));
    prefs.set_orbits_reaction(o.reaction.clamp(0.25, 2.0));
    prefs.set_orbits_brightness(o.brightness.clamp(0.5, 1.5));
    prefs.set_orbits_speed(o.speed.clamp(0.25, 3.0));
    prefs.set_orbits_rotation(o.rotation.clamp(0.0, 5.0));
    prefs.set_orbits_glow(o.glow);
    prefs.set_orbits_detail(o.detail.clamp(0, 2));
    prefs.set_orbits_frame_rate(o.frame_rate.clamp(0, 2));
    prefs.set_downloads_info(format!("Downloads are stored in {}", app.paths.downloads.display()).into());
    app.ui.global::<Player>().set_panel(cfg.panel.clamp(0, 1));
    app.mini.global::<Player>().set_panel(1);
    prefs.set_offline(cfg.offline);
    prefs.set_device_name(cfg.device_name.as_str().into());
    prefs.set_default_device_name(jellyfin::default_device_name().into());
    prefs.set_remote_control(cfg.remote_control);
    prefs.set_version(env!("CARGO_PKG_VERSION").into());
    app.ui.global::<Theme>().set_accent_index(cfg.accent);
    app.mini.global::<Theme>().set_accent_index(cfg.accent);
    app.mini.set_theme(cfg.theme);
    app.ui.invoke_apply_theme();
    app.mini.invoke_apply_theme();
    app.each_player(|p| p.set_volume(cfg.volume));
    if let Some(s) = &cfg.session {
        let auth = app.ui.global::<Auth>();
        auth.set_server(s.server.as_str().into());
        auth.set_user(s.user_name.as_str().into());
    }
    drop(cfg);
    app.sync_dashboard();
}

/// Everything that happens once we hold a valid session.
fn signed_in(app: &Rc<App>) {
    let session = app.client.borrow().as_ref().map(|c| c.session.clone());
    let Some(s) = session else { return };
    let prefs = app.ui.global::<Prefs>();
    prefs.set_server(s.server.as_str().into());
    prefs.set_server_name(s.server_name.as_str().into());
    prefs.set_user(s.user_name.as_str().into());
    let host = s.server.trim_start_matches("https://").trim_start_matches("http://");
    prefs.set_server_host(host.into());
    let auth = app.ui.global::<Auth>();
    auth.set_signed_in(true);
    auth.set_error("".into());
    prefs.set_medu_server(false);
    app.sync_dashboard();
    app.probe_medu();
    app.remote_start();
    app.reset_library();
    app.refresh_downloads();
    load_libraries(app);
    if app.offline() {
        app.reset_history(Route::Page(7));
    } else {
        app.reset_history(Route::Page(0));
        app.load_playlists();
    }
    app.show();
}

fn wire_navigation(app: &Rc<App>) {
    let nav = app.ui.global::<Nav>();
    nav.on_go(|p| with_app(|app| app.navigate(Route::Page(p))));
    nav.on_go_sorted(|p, sort| with_app(|app| app.go_sorted(p, &sort)));
    nav.on_refresh(|| with_app(|app| app.refresh()));
    nav.on_back(|| with_app(|app| app.go_back()));
    nav.on_forward(|| with_app(|app| app.go_forward()));
    nav.on_open(|card| {
        with_app(|app| {
            let id = card.id.to_string();
            app.navigate(match card.kind {
                1 => Route::Artist(id),
                2 => Route::Playlist(id),
                _ => Route::Album(id),
            })
        })
    });
    nav.on_open_id(|kind, id| {
        with_app(|app| {
            let mut id = id.to_string();
            if id.is_empty() && kind == 1 {
                // "the artist of whatever the detail page shows"
                id = app.detail.borrow().artist_id.clone();
            }
            if id.is_empty() {
                return;
            }
            app.navigate(match kind {
                1 => Route::Artist(id),
                2 => Route::Playlist(id),
                _ => Route::Album(id),
            })
        })
    });
    nav.on_search(|text| {
        with_app(|app| {
            let text = text.to_string();
            let weak = Rc::downgrade(app);
            // Debounce typing.
            app.search_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(280), move || {
                if let Some(app) = weak.upgrade() {
                    if text.trim().is_empty() && !matches!(app.route(), Route::Search(_)) {
                        return;
                    }
                    app.navigate(Route::Search(text.clone()));
                }
            });
        })
    });
}

/// Resolve a card (album, artist or playlist) to its tracks.
async fn card_tracks(app: &Rc<App>, card: &Card) -> Option<Vec<Track>> {
    let c = app.online()?;
    let id = card.id.to_string();
    let kind = card.kind;
    let playlist_id = id.clone();
    let mut tracks = app.fetch(async move {
        match kind {
            1 => c.artist_all_tracks(&id).await,
            2 => c.playlist_tracks(&id).await,
            _ => c.album_tracks(&id).await,
        }
    })
    .await?;
    if kind == 2 {
        app.sort_playlist_tracks(&playlist_id, &mut tracks);
    }
    Some(tracks)
}

fn wire_library(lib: Lib) {
    lib.on_toggle_playlist_order(|| with_app(|app| app.toggle_playlist_order()));
    lib.on_need_image(|id| with_app(|app| app.need_image(id.to_string())));
    lib.on_matches(|name, query| name.to_lowercase().contains(&query.trim().to_lowercase()));

    lib.on_play_list(|list, index| {
        with_app(|app| {
            if list == app::L_QUEUE || list == app::L_QHISTORY {
                if app.remote_queue_jump(list == app::L_QHISTORY, index.max(0) as usize) {
                    return;
                }
                if let Some(pos) = app.queue_position(list, index.max(0) as usize) {
                    app.queue_action(pos, "q-jump");
                }
                return;
            }
            if list == app::L_RADIO {
                // Every song on the Radio page is a station.
                if let Some(track) = app.list_track(list, index) {
                    let title = track.title.clone();
                    start_mix(app, track.id.clone(), Some(track), title);
                }
                return;
            }
            let tracks = app.lists.borrow().get(list as usize).cloned().unwrap_or_default();
            if list == app::L_DETAIL && !tracks.is_empty() {
                if let Route::Playlist(id) = app.route() {
                    app.record_playlist_activity(&id, true);
                }
            }
            app.play_tracks(tracks, index.max(0) as usize, false);
        })
    });

    lib.on_queue_move(|from, to| {
        if from >= 0 && to >= 0 {
            with_app(|app| app.queue_move(from as usize, to as usize));
        }
    });

    lib.on_track_action(|list, index, action| {
        with_app(|app| {
            let Some(track) = app.list_track(list, index) else { return };
            let action = action.to_string();
            match action.as_str() {
                "next" => app.queue_insert_next(vec![track]),
                "queue" => app.queue_append(vec![track]),
                "q-remove" | "q-up" | "q-down" | "q-jump" => {
                    if let Some(pos) = app.queue_position(list, index.max(0) as usize) {
                        app.queue_action(pos, &action);
                    }
                }
                "album" => {
                    if !track.album_id.is_empty() {
                        app.navigate(Route::Album(track.album_id));
                    }
                }
                "artist" => {
                    if !track.artist_id.is_empty() {
                        app.navigate(Route::Artist(track.artist_id));
                    }
                }
                "favorite" => toggle_track_favorite(app, track),
                "download" => {
                    if app.downloads.borrow().state(&track.id) == 2 {
                        app.remove_download(&track.id);
                        app.toast("Download removed");
                    } else {
                        app.download_tracks(vec![track]);
                    }
                }
                "mix" => {
                    let title = track.title.clone();
                    start_mix(app, track.id.clone(), Some(track), title);
                }
                "not-for-me" => not_for_me(app, track),
                "play-on" => {
                    let ctx = app.ui.global::<Ctx>();
                    app.party_send_open(vec![track], ctx.get_x(), ctx.get_y());
                }
                "similar" => app.navigate(Route::Similar(track.id, track.title)),
                "new-playlist" => {
                    let name = format!("{} mix", track.title);
                    create_playlist(app, name, vec![track.id]);
                }
                "delete" => {
                    let Some(c) = app.online() else { return };
                    let id = track.id.clone();
                    app.task(|app| async move {
                        let deleted_id = id.clone();
                        if app.fetch(async move { c.delete_item(&id).await }).await.is_some() {
                            // Remove queued copies through the normal queue action so the
                            // playing index and saved queue remain consistent.
                            let positions: Vec<usize> = app.q.borrow().tracks.iter().enumerate()
                                .filter_map(|(index, track)| (track.id == deleted_id).then_some(index))
                                .collect();
                            for index in positions.into_iter().rev() {
                                app.queue_action(index, "q-remove");
                            }
                            app.loaded.borrow_mut().clear();
                            app.refresh();
                            app.toast("Deleted from Jellyfin");
                        }
                    });
                }
                "remove-from-playlist" => {
                    let Route::Playlist(pid) = app.route() else { return };
                    let Some(entry) = track.playlist_item_id else { return };
                    let Some(c) = app.online() else { return };
                    app.task(|app| async move {
                        let pid2 = pid.clone();
                        if app.fetch(async move { c.remove_from_playlist(&pid2, &[entry]).await }).await.is_some() {
                            app.record_playlist_activity(&pid, false);
                            app.toast("Removed from playlist");
                            app.load_detail(pid, true);
                        }
                    });
                }
                a if a.starts_with("playlist:") => {
                    let pid = a["playlist:".len()..].to_string();
                    let Some(c) = app.online() else { return };
                    app.task(|app| async move {
                        let playlist_id = pid.clone();
                        if app.fetch(async move { c.add_to_playlist(&pid, &[track.id]).await }).await.is_some() {
                            app.record_playlist_activity(&playlist_id, false);
                            app.toast("Added to playlist");
                            app.load_playlists();
                        }
                    });
                }
                _ => {}
            }
        })
    });

    lib.on_card_action(|card, action| {
        with_app(|app| {
            let action = action.to_string();
            match action.as_str() {
                "favorite" => {
                    let Some(c) = app.online() else { return };
                    let fav = !app.detail.borrow().favorite;
                    let id = card.id.to_string();
                    app.task(|app| async move {
                        if app.fetch(async move { c.set_favorite(&id, fav).await }).await.is_some() {
                            app.detail.borrow_mut().favorite = fav;
                            app.ui.global::<Lib>().set_detail_favorite(fav);
                        }
                    });
                }
                "delete" => {
                    if card.kind != 2 {
                        return;
                    }
                    let Some(c) = app.online() else { return };
                    let id = card.id.to_string();
                    app.task(|app| async move {
                        if app.fetch(async move { c.delete_item(&id).await }).await.is_some() {
                            app.toast("Playlist deleted");
                            if matches!(app.route(), Route::Playlist(_)) {
                                app.navigate(Route::Page(4));
                            }
                            app.load_playlists();
                        }
                    });
                }
                "mix" => start_mix(app, card.id.to_string(), None, card.title.to_string()),
                _ => {
                    let generation = app.library_gen.get();
                    app.task(|app| async move {
                        let Some(tracks) = card_tracks(&app, &card).await else { return };
                        // Another library was picked meanwhile: its queue stays as it is.
                        if action != "download" && app.library_gen.get() != generation {
                            return;
                        }
                        if card.kind == 2 && !tracks.is_empty() && matches!(action.as_str(), "play" | "shuffle") {
                            app.record_playlist_activity(card.id.as_str(), true);
                        }
                        match action.as_str() {
                            "play" => app.play_tracks(tracks, 0, false),
                            "shuffle" => app.play_tracks(tracks, 0, true),
                            "next" => app.queue_insert_next(tracks),
                            "queue" => app.queue_append(tracks),
                            "download" => app.download_tracks(tracks),
                            _ => {}
                        }
                    });
                }
            }
        })
    });

    lib.on_shuffle_all(|| {
        with_app(|app| {
            let Some(c) = app.online() else { return };
            let generation = app.library_gen.get();
            app.task(|app| async move {
                if let Some(tracks) = app.fetch(async move { c.random_tracks(300).await }).await {
                    if app.library_gen.get() != generation {
                        return;
                    }
                    app.play_tracks(tracks, 0, true);
                }
            });
        })
    });

    lib.on_play_all(|list, shuffle| {
        with_app(|app| {
            let tracks = app.lists.borrow().get(list as usize).cloned().unwrap_or_default();
            if list == app::L_DETAIL && !tracks.is_empty() {
                if let Route::Playlist(id) = app.route() {
                    app.record_playlist_activity(&id, true);
                }
            }
            app.play_tracks(tracks, 0, shuffle);
        })
    });

    lib.on_new_playlist(|name| with_app(|app| create_playlist(app, name.to_string(), Vec::new())));
    lib.on_play_station(|s| with_app(|app| app.play_station(&s.key)));
    lib.on_tune_fm(|id| with_app(|app| app.tune_fm(id.to_string())));
    lib.on_forget_station(|key| with_app(|app| app.forget_station(&key)));
}

fn create_playlist(app: &Rc<App>, name: String, ids: Vec<String>) {
    let Some(c) = app.online() else { return };
    app.task(|app| async move {
        let n = name.clone();
        let c2 = c.clone();
        if let Some(id) = app.fetch(async move { c.create_playlist(&n, &ids).await }).await {
            // It belongs to the library it was made in (the first claim wins on the server).
            if c2.medu() && !id.is_empty() {
                let id = id.clone();
                app.rt.spawn(async move {
                    if let Err(e) = c2.claim_playlist_library(&id).await {
                        eprintln!("MĒDU Server: playlist library failed: {e:#}");
                    }
                });
            }
            app.record_playlist_activity(&id, false);
            app.toast(format!("Created playlist “{name}”"));
            app.load_playlists();
        }
    });
}

/// "Rainy evening" → "Rainy evening mix"; a title already ending in "mix" (or a station
/// name ending in "radio") stays.
fn mix_name(title: &str) -> String {
    let t = title.trim();
    let lower = t.to_lowercase();
    if lower.ends_with("mix") || lower.ends_with("radio") { t.to_string() } else { format!("{t} mix") }
}

/// "Play Station": an endless radio on a MĒDU Server, else Jellyfin's Instant Mix.
/// `seed` is the track it started from, played first (cards have none).
fn start_mix(app: &Rc<App>, id: String, seed: Option<Track>, title: String) {
    let Some(c) = app.online() else { return };
    start_mix_in(app, c, id, seed, title);
}

/// As `start_mix`, with `c` limited to the library the radio plays from.
fn start_mix_in(app: &Rc<App>, c: Client, id: String, seed: Option<Track>, title: String) {
    let name = mix_name(&title);
    app.toast_busy("Starting mix…", name.clone());
    let generation = app.library_gen.get();
    app.task(|app| async move {
        // Another library was picked while it started: drop it, that library's queue stays.
        let switched = |app: &Rc<App>| {
            let switched = app.library_gen.get() != generation;
            if switched {
                app.toast_clear_busy();
            }
            switched
        };
        let shuffle_off = |app: &Rc<App>| {
            if app.q.borrow().shuffle {
                app.toggle_shuffle();
            }
        };
        if c.medu() {
            let (c2, id2) = (c.clone(), id.clone());
            let radio = app
                .bg(async move {
                    let session = c2.radio_start(&id2).await?;
                    let picks = c2.radio_next(&session, 20).await?;
                    anyhow::Ok((session, picks))
                })
                .await;
            if switched(&app) {
                return;
            }
            match radio {
                Some(Ok((session, picks))) if !picks.tracks.is_empty() => {
                    let seed_id = seed.as_ref().map(|t| t.id.clone());
                    let picks_tracks: Vec<Track> = picks.tracks.into_iter().filter(|t| Some(&t.id) != seed_id.as_ref()).collect();
                    shuffle_off(&app);
                    // This computer's own queue only counts while it plays here; following another
                    // device, the radio goes there (its queue is the one shown).
                    let playing_seed = app.target.borrow().is_none() && {
                        let q = app.q.borrow();
                        q.loaded && seed_id.is_some() && q.current().map(|t| t.id.clone()) == seed_id
                    };
                    if playing_seed {
                        // The seed is already playing: keep it going and swap what follows.
                        app.stop_radio();
                        {
                            let mut q = app.q.borrow_mut();
                            if let Some(i) = q.index {
                                q.tracks.truncate(i + 1);
                            }
                            q.tracks.extend(picks_tracks);
                            q.original = None;
                        }
                        app.send_next();
                        app.refresh_queue();
                        app.update_remaining();
                        app.persist_queue();
                    } else {
                        let tracks: Vec<Track> = seed.into_iter().chain(picks_tracks).collect();
                        app.play_tracks(tracks, 0, false);
                    }
                    app.toast(name);
                    // Radio top-ups run here; another device just gets this first batch.
                    if app.target.borrow().is_none() {
                        app.start_radio(session, title, picks.exhausted, c.library.clone());
                    }
                    return;
                }
                Some(Err(e)) => eprintln!("MĒDU Server: radio failed, using Instant Mix: {e:#}"),
                _ => {}
            }
        }
        let mix = app.fetch(async move { c.instant_mix(&id).await }).await;
        if switched(&app) {
            return;
        }
        match mix {
            Some(tracks) if !tracks.is_empty() => {
                shuffle_off(&app);
                app.play_tracks(tracks, 0, false);
                app.toast(name);
            }
            Some(_) => app.toast("Couldn't start the mix"),
            // `fetch` already said why.
            None => app.toast_clear_busy(),
        }
    });
}

/// Start a radio: an artist's goes through `start_mix`; a sound's plays its vibe matches
/// (shuffled, so each start differs), then carries on from the best match, endlessly.
fn start_station(app: &Rc<App>, station: config::SavedStation) {
    let Some(mut c) = app.online() else { return };
    // A radio plays from the library it was made in ("" = All Libraries), whatever is selected.
    if let Some(library) = &station.library_id {
        c.library = Some(library.clone()).filter(|l| !l.is_empty());
    }
    if station.kind == "artist" {
        return start_mix_in(app, c, station.query.clone(), None, station.title.clone());
    }
    let name = mix_name(&station.title);
    let library = c.library.clone();
    app.toast_busy("Starting mix…", name.clone());
    let generation = app.library_gen.get();
    app.task(|app| async move {
        let (query, steering) = (station.query.clone(), station.steering.clone());
        let found = app
            .bg(async move {
                let picks = c.vibe_steered(&query, &steering, 60).await?;
                let best = picks.tracks.first().map(|t| t.id.clone());
                // No session yet is fine: the radio starts one when the matches run out.
                let session = match &best {
                    Some(id) => c.radio_start(id).await.unwrap_or_default(),
                    None => String::new(),
                };
                anyhow::Ok((picks.tracks, session))
            })
            .await;
        if app.library_gen.get() != generation {
            // Another library was picked meanwhile: its queue stays as it is.
            return app.toast_clear_busy();
        }
        match found {
            Some(Ok((mut tracks, session))) if !tracks.is_empty() => {
                use rand::seq::SliceRandom;
                tracks.shuffle(&mut rand::thread_rng());
                let backlog = tracks.split_off(tracks.len().min(20));
                app.set_station_cover(&station, &tracks[0].image_id);
                if app.q.borrow().shuffle {
                    app.toggle_shuffle();
                }
                app.play_tracks(tracks, 0, false);
                if app.target.borrow().is_none() {
                    app.start_radio_with(session, station.title.clone(), false, backlog, library.clone());
                }
                app.toast(name);
            }
            Some(Ok(_)) => app.toast(format!("Nothing sounds like “{}” yet", station.title)),
            Some(Err(e)) => {
                eprintln!("MĒDU Server: radio failed: {e:#}");
                app.toast("Couldn't start the mix");
            }
            None => app.toast_clear_busy(),
        }
    });
}

/// Tell a MĒDU Server to play less like this track, and drop it from the picks.
fn not_for_me(app: &Rc<App>, track: Track) {
    let Some(c) = app.online() else { return };
    if !c.medu() {
        return;
    }
    app.task(|app| async move {
        let id = track.id.clone();
        if app.fetch(async move { c.feedback(&id, medu::Rating::Dislike).await }).await.is_none() {
            return;
        }
        app.remove_from_list(app::L_RECENT, &track.id);
        app.remove_from_list(app::L_TOP, &track.id);
        if app.radio_active() {
            let (current, upcoming) = {
                let q = app.q.borrow();
                let from = q.index.map(|i| i + 1).unwrap_or(0);
                let upcoming: Vec<usize> = (from..q.tracks.len()).filter(|&i| q.tracks[i].id == track.id).collect();
                (q.current().map(|t| t.id == track.id).unwrap_or(false), upcoming)
            };
            for index in upcoming.into_iter().rev() {
                app.queue_action(index, "q-remove");
            }
            if current {
                app.next();
            }
        }
        app.toast("Got it — fewer like this");
    });
}

fn toggle_track_favorite(app: &Rc<App>, track: Track) {
    let Some(c) = app.online() else { return };
    let fav = !track.favorite;
    app.task(|app| async move {
        let id = track.id.clone();
        let c2 = c.clone();
        if app.fetch(async move { c.set_favorite(&id, fav).await }).await.is_some() {
            if c2.medu() {
                // The heart doubles as a "like" for MĒDU Server recommendations.
                let id = track.id.clone();
                let rating = if fav { medu::Rating::Like } else { medu::Rating::Neutral };
                let _ = app.bg(async move {
                    if let Err(e) = c2.feedback(&id, rating).await {
                        eprintln!("MĒDU Server: feedback failed: {e:#}");
                    }
                });
            }
            app.update_track_everywhere(&track.id, |t| t.favorite = fav);
            if let Some(t) = app.remote_tracks.borrow_mut().get_mut(&track.id) {
                t.favorite = fav;
            }
            if app.shown_track().map(|t| t.id == track.id).unwrap_or(false) {
                app.each_player(|p| p.set_favorite(fav));
            }
        }
    });
}

/// The FM tuner's dial, in whichever window shows it.
fn wire_tuner(t: Tuner) {
    t.on_open(|| with_app(|app| app.tuner_open()));
    t.on_moved(|mhz| with_app(|app| app.tuner_move(mhz)));
    t.on_released(|mhz| with_app(|app| app.tuner_drop(mhz)));
    t.on_step(|n| with_app(|app| app.tuner_step(n)));
}

fn wire_player(p: Player) {
    p.on_toggle(|| with_app(|app| app.toggle()));
    p.on_next(|| with_app(|app| app.next()));
    p.on_previous(|| with_app(|app| app.previous()));
    p.on_seek(|s| with_app(|app| app.seek(s as f64)));
    p.on_set_volume(|v| with_app(|app| app.set_volume(v)));
    p.on_toggle_shuffle(|| with_app(|app| app.toggle_shuffle()));
    p.on_cycle_repeat(|| with_app(|app| app.cycle_repeat()));
    p.on_toggle_favorite(|| with_app(toggle_current_favorite));
    // Right-click on the now-playing cover or title: the same menu as a track row.
    p.on_track_menu(|x, y| {
        with_app(|app| {
            // The menu is for what the player shows, which may be another device's track. A
            // station's item is not a library song: no song menu for it.
            if app.shown_station().is_some() {
                return;
            }
            let Some(track) = app.shown_track() else { return };
            app.set_list(app::L_NOW, vec![track], false);
            if let Some(row) = app.list_models[app::L_NOW as usize].row_data(0) {
                app.ui.global::<Ctx>().invoke_at_pointer();
                app.ui.global::<Ctx>().invoke_open_track(app::L_NOW, 0, row, false, x, y);
            }
        })
    });
    p.on_open_artist(|| {
        with_app(|app| {
            let id = if app.target.borrow().is_some() {
                app.remote_artist_id()
            } else {
                app.q.borrow().current().map(|t| t.artist_id.clone())
            };
            let Some(id) = id.filter(|id| !id.is_empty() && app.shown_station().is_none()) else { return };
            // Also reachable from the separate player window and mini mode.
            app.hide_player_window();
            set_mini_mode(app, false);
            app.show_main();
            app.navigate(Route::Artist(id));
        })
    });
    p.on_clear_queue(|| with_app(|app| app.clear_queue()));
    p.on_clear_upcoming(|| with_app(|app| app.clear_upcoming()));
    p.on_sleep(|m| with_app(|app| app.set_sleep(m)));
    p.on_show_mini(|| with_app(|app| app.show_player_window()));
    // The toolbar button opens and closes the mini player window on its own;
    // the main window stays exactly as it is.
    p.on_switch_mini(|| {
        with_app(|app| {
            if app.mini.window().is_visible() && !app.mini.window().is_minimized() && !app.mini_in_front.get() {
                // Open, but perhaps behind another app's window: bring it to the front
                // first (shown afresh, a window lands on top). The next press closes it.
                let _ = app.mini.hide();
                app.show_player_window();
            } else if app.mini.window().is_visible() {
                app.hide_player_window();
            } else {
                app.show_player_window();
            }
        })
    });
    p.on_switch_full(|| {
        with_app(|app| {
            // Also reachable from the separate player window.
            app.hide_player_window();
            app.show_main();
            set_mini_mode(app, false);
        })
    });
    p.on_switch_show(|| with_app(|app| app.open_show()));
    p.on_show_main(|| with_app(|app| app.show_main()));
}

fn wire_party(p: Party) {
    p.on_opened(|| with_app(|app| app.party_opened(None)));
    p.on_closed(|| with_app(|app| app.party_closed()));
    p.on_pick(|id| with_app(|app| app.party_pick(id.to_string())));
    p.on_continue_here(|id| with_app(|app| app.party_continue_here(id.to_string())));
}

fn toggle_current_favorite(app: &Rc<App>) {
    // The heart acts on what the player shows, which may be another device's track. On a
    // station it would like a song, not the station: nothing to like.
    if app.shown_station().is_some() {
        app.toast("A station's songs can't be liked");
        return;
    }
    let current = app.shown_track();
    if let Some(t) = current {
        toggle_track_favorite(app, t);
    }
}

fn wire_settings(app: &Rc<App>) {
    let dashboard = app.ui.global::<Prefs>();
    dashboard.on_dashboard_toggle(|index| with_app(|app| app.change_dashboard(index, None)));
    dashboard.on_dashboard_move(|index, direction| with_app(|app| app.change_dashboard(index, Some(direction))));
    dashboard.on_dashboard_reset(|| with_app(|app| {
        app.cfg.borrow_mut().dashboard_sections = config::default_dashboard();
        app.sync_dashboard();
        app.save();
    }));
    let prefs = app.ui.global::<Prefs>();
    prefs.on_changed(|| with_app(settings_changed));
    prefs.on_set_band(|i, v| {
        with_app(|app| {
            if let Some(g) = app.cfg.borrow_mut().eq.gains_db.get_mut(i as usize) {
                *g = v.clamp(-12.0, 12.0);
            }
            push_eq(app);
        })
    });
    prefs.on_eq_preset(|i| {
        with_app(|app| {
            {
                let mut cfg = app.cfg.borrow_mut();
                cfg.eq.gains_db = EQ_PRESETS[(i.max(0) as usize).min(EQ_PRESETS.len() - 1)];
                cfg.eq.preamp_db = if i == 0 { 0.0 } else { -4.0 };
                cfg.eq.enabled = true;
            }
            let prefs = app.ui.global::<Prefs>();
            prefs.set_eq_enabled(true);
            prefs.set_preamp(app.cfg.borrow().eq.preamp_db);
            push_eq(app);
        })
    });
    prefs.on_logout(|| {
        with_app(|app| {
            app.clear_queue();
            app.remote_stop();
            app.release_target();
            *app.client.borrow_mut() = None;
            app.party_schedule();
            app.ui.global::<Prefs>().set_medu_server(false);
            app.sync_dashboard();
            app.cfg.borrow_mut().session = None;
            app.cfg.borrow_mut().library = None;
            app.cfg.borrow_mut().library_name.clear();
            // The other libraries' queues were this account's, like the one just cleared.
            app.cfg.borrow_mut().library_queues.clear();
            app.save();
            app.reset_library();
            app.ui.global::<Auth>().set_signed_in(false);
        })
    });
    prefs.on_library_selected(|index| {
        with_app(|app| {
            let id = if index <= 0 {
                None
            } else {
                // A library the list (being reloaded) doesn't have: not a choice of All Libraries.
                let Some((id, name)) = LIBRARY_IDS.with(|l| l.borrow().get(index as usize - 1).cloned()) else { return };
                app.cfg.borrow_mut().library_name = name;
                Some(id)
            };
            if id.is_none() {
                app.cfg.borrow_mut().library_name.clear();
            }
            select_library(app, id);
        })
    });
    prefs.on_clear_cache(|| {
        with_app(|app| {
            for dir in [&app.paths.images, &app.paths.streams] {
                if let Ok(rd) = std::fs::read_dir(dir) {
                    for e in rd.flatten() {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
            app.refresh_cache_info();
            app.toast("Cache cleared");
        })
    });

    app.ui.global::<Auth>().on_login(|server, user, password| {
        with_app(|app| {
            let auth = app.ui.global::<Auth>();
            if server.trim().is_empty() || user.trim().is_empty() {
                auth.set_error("Enter your server address and username".into());
                return;
            }
            auth.set_busy(true);
            auth.set_error("".into());
            let device_id = app.cfg.borrow().device_id.clone();
            let (server, user, password) = (server.to_string(), user.to_string(), password.to_string());
            app.task(|app| async move {
                let result = app
                    .bg(async move { Client::login(&server, user.trim(), &password, &device_id).await })
                    .await;
                let auth = app.ui.global::<Auth>();
                auth.set_busy(false);
                match result {
                    Some(Ok(session)) => {
                        {
                            let mut cfg = app.cfg.borrow_mut();
                            cfg.session = Some(session.clone());
                            cfg.offline = false;
                            cfg.library = None;
                            cfg.library_name.clear();
                        }
                        app.ui.global::<Prefs>().set_offline(false);
                        app.save();
                        *app.client.borrow_mut() = Some(Client::new(session));
                        signed_in(&app);
                    }
                    Some(Err(e)) => auth.set_error(app::root_cause(&e).into()),
                    None => auth.set_error("Sign-in was interrupted".into()),
                }
            });
        })
    });
}

fn push_eq(app: &Rc<App>) {
    let eq: EqSettings = app.cfg.borrow().eq.clone();
    app.ui
        .global::<Prefs>()
        .set_eq_gains(ModelRc::from(Rc::new(VecModel::from(eq.gains_db.to_vec()))));
    app.engine.set_eq(eq);
    app.save();
}

/// A switch or picker in Settings changed: copy the UI state into the config.
fn settings_changed(app: &Rc<App>) {
    let prefs = app.ui.global::<Prefs>();
    let (was_offline, old_quality, old_normalize, old_crossfade, old_name, old_remote) = {
        let c = app.cfg.borrow();
        (c.offline, c.quality, c.normalize, c.crossfade, c.device_name.clone(), c.remote_control)
    };
    {
        let mut cfg = app.cfg.borrow_mut();
        cfg.theme = prefs.get_theme();
        cfg.accent = app.ui.global::<Theme>().get_accent_index();
        cfg.quality = Quality::from_index(prefs.get_quality());
        cfg.normalize = prefs.get_normalize();
        cfg.crossfade = prefs.get_crossfade().clamp(0, audio::crossfade::MOST as i32) as u32;
        cfg.eq.enabled = prefs.get_eq_enabled();
        cfg.eq.preamp_db = prefs.get_preamp().clamp(-12.0, 12.0);
        cfg.close_to_tray = prefs.get_close_to_tray();
        cfg.gpu_rendering = prefs.get_gpu_rendering();
        cfg.sidebar_controls = prefs.get_sidebar_controls();
        cfg.sidebar_art = prefs.get_sidebar_art();
        cfg.cover_tap = prefs.get_cover_tap();
        cfg.orbits = config::OrbitsPrefs {
            mode: prefs.get_orbits_mode(),
            idle: prefs.get_orbits_idle(),
            colors: prefs.get_orbits_colors(),
            color: prefs.get_orbits_color(),
            reaction: prefs.get_orbits_reaction(),
            brightness: prefs.get_orbits_brightness(),
            speed: prefs.get_orbits_speed(),
            rotation: prefs.get_orbits_rotation(),
            glow: prefs.get_orbits_glow(),
            detail: prefs.get_orbits_detail(),
            frame_rate: prefs.get_orbits_frame_rate(),
        };
        cfg.offline = prefs.get_offline();
        cfg.device_name = prefs.get_device_name().trim().to_string();
        cfg.remote_control = prefs.get_remote_control();
    }
    let cfg = app.cfg.borrow().clone();
    app.mini.global::<Theme>().set_accent_index(cfg.accent);
    app.mini.set_theme(cfg.theme);
    app.mini.invoke_apply_theme();
    app.engine.set_eq(cfg.eq.clone());
    orbits::apply(app);
    if cfg.quality != old_quality || cfg.normalize != old_normalize || cfg.crossfade != old_crossfade {
        // Takes effect from the next track.
        app.send_next();
    }
    if cfg.device_name != old_name || cfg.remote_control != old_remote {
        jellyfin::set_device_name(&cfg.device_name);
        if cfg.device_name != old_name {
            app.toast(format!("This computer is now called {}", jellyfin::device_name()));
        }
        // A new name or setting only reaches the server with a new session.
        if !cfg.offline {
            app.remote_start();
        }
    }
    if cfg.offline != was_offline {
        if cfg.offline {
            app.toast("Offline mode on");
            app.remote_stop();
            app.release_target();
            app.party_schedule();
            app.navigate(Route::Page(7));
        } else {
            app.toast("Back online");
            app.probe_medu();
            app.remote_start();
            app.reset_library();
            app.load_playlists();
            app.show();
        }
    }
    app.save();
}

fn wire_windows(app: &Rc<App>) {
    app.ui.global::<WindowChrome>().on_quit(|| with_app(|app| app.quit()));
    app.mini.global::<WindowChrome>().on_quit(|| with_app(|app| app.quit()));
    #[cfg(target_os = "linux")]
    {
        use slint::winit_030::{winit::{event::{ElementState, MouseButton, WindowEvent}, keyboard::{Key, NamedKey}}, EventResult, WinitWindowAccessor};
        let weak = app.ui.as_weak();
        let mut cursor = None;
        app.mini.window().on_winit_window_event(|_, event| {
            if let WindowEvent::Focused(has) = event {
                let has = *has;
                with_app(|app| app.window_focus(true, has));
            }
            EventResult::Propagate
        });
        app.ui.window().on_winit_window_event(move |window, event| {
            match event {
                WindowEvent::Focused(has) => {
                    let has = *has;
                    with_app(|app| app.window_focus(false, has));
                }
                WindowEvent::CursorMoved { position, .. } => cursor = Some(*position),
                WindowEvent::CursorLeft { .. } => cursor = None,
                WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed && !event.repeat => {
                    let direction = match event.logical_key {
                        Key::Named(NamedKey::BrowserBack) => Some(false),
                        Key::Named(NamedKey::BrowserForward) => Some(true),
                        _ => None,
                    };
                    if let (Some(forward), Some(ui)) = (direction, weak.upgrade()) {
                        let nav = ui.global::<Nav>();
                        if forward { nav.invoke_forward(); } else { nav.invoke_back(); }
                        return EventResult::PreventDefault;
                    }
                }
                WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Back | MouseButton::Forward, .. } => {
                    if let Some(ui) = weak.upgrade() {
                        let nav = ui.global::<Nav>();
                        if matches!(event, WindowEvent::MouseInput { button: MouseButton::Forward, .. }) {
                            nav.invoke_forward();
                        } else {
                            nav.invoke_back();
                        }
                        return EventResult::PreventDefault;
                    }
                }
                WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                    if let (Some(position), Some(ui)) = (cursor, weak.upgrade()) {
                        let scale = window.scale_factor() as f64;
                        ui.invoke_release_search_on_click((position.x / scale) as f32, (position.y / scale) as f32);
                    }
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    {
        app.ui.global::<WindowChrome>().on_action(|action| {
            with_app(|app| handle_window_action(app, false, action.as_str()));
        });
        app.mini.global::<WindowChrome>().on_action(|action| {
            with_app(|app| handle_window_action(app, true, action.as_str()));
        });
    }
    #[cfg(target_os = "macos")]
    {
        app.ui.global::<ScrollInput>().set_native(true);
        app.mini.global::<ScrollInput>().set_native(true);
        let weak = app.ui.as_weak();
        observe_native_scroll(app.ui.window(), move |x, y, delta, released| {
            if let Some(ui) = weak.upgrade() {
                publish_scroll(ui.global::<ScrollInput>(), x, y, delta, released);
            }
        });
        let weak = app.mini.as_weak();
        observe_native_scroll(app.mini.window(), move |x, y, delta, released| {
            if let Some(ui) = weak.upgrade() {
                publish_scroll(ui.global::<ScrollInput>(), x, y, delta, released);
            }
        });
    }
    app.ui.window().on_close_requested(|| {
        let mut keep = false;
        with_app(|app| {
            keep = app.cfg.borrow().close_to_tray && app.tray.borrow().is_some();
            if !keep {
                app.quit();
            }
        });
        slint::CloseRequestResponse::HideWindow
    });
    app.mini.window().on_close_requested(|| {
        with_app(|app| app.close_show());
        with_app(|app| app.ui.global::<Player>().set_mini_open(false));
        slint::CloseRequestResponse::HideWindow
    });

    match Tray::new() {
        Ok(tray) => {
            tray.set_named(!cfg!(target_os = "macos"));
            tray.on_show_window(|| with_app(|app| app.show_main()));
            tray.on_show_player(|| with_app(|app| app.show_player_window()));
            tray.on_favorite(|| with_app(toggle_current_favorite));
            tray.on_toggle(|| with_app(|app| app.toggle()));
            tray.on_next(|| with_app(|app| app.next()));
            tray.on_previous(|| with_app(|app| app.previous()));
            tray.on_quit(|| with_app(|app| app.quit()));
            *app.tray.borrow_mut() = Some(tray);
        }
        Err(e) => eprintln!("no system tray: {e}"),
    }
}

#[cfg(target_os = "macos")]
fn publish_scroll(input: ScrollInput, x: f32, y: f32, delta: f32, released: bool) {
    input.set_pointer_x(x);
    input.set_pointer_y(y);
    input.set_delta_y(delta);
    input.set_released(released);
    input.set_sequence(input.get_sequence().wrapping_add(1));
}

#[cfg(target_os = "macos")]
fn observe_native_scroll(
    window: &slint::Window,
    mut publish: impl FnMut(f32, f32, f32, bool) + 'static,
) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEventPhase};
    use slint::winit_030::{
        winit::{
            event::{ElementState, MouseScrollDelta, TouchPhase, WindowEvent},
            keyboard::{Key, ModifiersState},
        },
        EventResult, WinitWindowAccessor,
    };

    let mut cursor = None;
    let mut modifiers = ModifiersState::empty();
    window.on_winit_window_event(move |window, event| {
        match event {
            WindowEvent::ModifiersChanged(changed) => modifiers = changed.state(),
            WindowEvent::Focused(false) => modifiers = ModifiersState::empty(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat
                    && modifiers == ModifiersState::SUPER
                    && matches!(&event.logical_key, Key::Character(key) if key.eq_ignore_ascii_case("m")) =>
            {
                window.set_minimized(true);
                return EventResult::PreventDefault;
            }
            WindowEvent::CursorMoved { position, .. } => cursor = Some(*position),
            WindowEvent::CursorLeft { .. } => cursor = None,
            WindowEvent::MouseWheel { delta, phase, .. } => {
                if let Some(cursor) = cursor {
                    let scale = window.scale_factor() as f64;
                    let delta_y = match delta {
                        MouseScrollDelta::PixelDelta(position) => (position.y / scale) as f32,
                        MouseScrollDelta::LineDelta(_, y) => y * 40.0,
                    };
                    // AppKit delivers momentum after finger-up as more wheel events.
                    // It must keep normal scrolling, but must not pull an edge open again.
                    let momentum = MainThreadMarker::new()
                        .and_then(|mtm| NSApplication::sharedApplication(mtm).currentEvent())
                        .is_some_and(|event| event.momentumPhase() != NSEventPhase::None);
                    publish(
                        (cursor.x / scale) as f32,
                        (cursor.y / scale) as f32,
                        delta_y,
                        momentum || matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled),
                    );
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn handle_window_action(app: &App, mini: bool, action: &str) {
    use slint::winit_030::WinitWindowAccessor;

    let window = if mini { app.mini.window() } else { app.ui.window() };
    if action == "close" {
        if mini {
            // Through the app, so the main window knows (its Adaptive artwork comes back).
            app.hide_player_window();
        } else if app.cfg.borrow().close_to_tray && app.tray.borrow().is_some() {
            let _ = window.hide();
        } else {
            app.quit();
        }
        return;
    }
    window.with_winit_window(|window| match action {
        // "drag-release": from a plain touch area, which must be told the press is over.
        "drag" | "drag-release" => { let _ = window.drag_window(); }
        "minimize" => window.set_minimized(true),
        "maximize" => window.set_maximized(!window.is_maximized()),
        resize => {
            use slint::winit_030::winit::window::ResizeDirection::*;
            let direction = match resize.strip_prefix("resize-") {
                Some("n") => North, Some("s") => South, Some("e") => East, Some("w") => West,
                Some("ne") => NorthEast, Some("nw") => NorthWest, Some("se") => SouthEast, Some("sw") => SouthWest,
                _ => return,
            };
            let _ = window.drag_resize_window(direction);
        }
    });
    if action.starts_with("resize-") || action == "drag-release" {
        // The compositor now owns the pointer, so Slint never sees the button
        // release and the grip would keep the mouse grab: every later click
        // would start another resize (or move). End the press ourselves once this
        // event has finished dispatching.
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            with_app(|app| {
                use slint::platform::{PointerEventButton, WindowEvent};
                let window = if mini { app.mini.window() } else { app.ui.window() };
                let position = slint::LogicalPosition::new(0., 0.);
                window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
                window.dispatch_event(WindowEvent::PointerExited);
            });
        });
    }
}

fn setup_media_controls(app: &Rc<App>) {
    #[cfg(not(windows))]
    let hwnd = None;
    #[cfg(windows)]
    let hwnd = {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let _ = app.ui.show();
        match app.ui.window().window_handle().window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => Some(h.hwnd.get() as *mut std::ffi::c_void),
            _ => None,
        }
    };
    #[cfg(windows)]
    if hwnd.is_none() {
        return;
    }
    let config = souvlaki::PlatformConfig { dbus_name: "medu", display_name: jellyfin::CLIENT_NAME, hwnd };
    match souvlaki::MediaControls::new(config) {
        Ok(mut controls) => {
            let attached = controls.attach(|ev| {
                let _ = slint::invoke_from_event_loop(move || with_app(|app| app.on_media_key(ev)));
            });
            if attached.is_ok() {
                *app.media.borrow_mut() = Some(controls);
            }
        }
        Err(e) => eprintln!("media keys unavailable: {e:?}"),
    }
}

/// Tiny automation hook used for testing: `MEDU_SCRIPT="wait:2;page:1;shot:/tmp/a.png;quit"`.
fn run_script(app: &Rc<App>, script: String) {
    app.task(|app| async move {
        let mut steps: std::collections::VecDeque<String> = script.split(';').map(str::to_string).collect();
        // "listen:<file>": once the steps run out, take more from lines added to that file.
        let mut listen: Option<(std::path::PathBuf, usize)> = None;
        loop {
            let Some(step) = steps.pop_front() else {
                let Some((path, seen)) = listen.as_mut() else { break };
                app.bg(async { tokio::time::sleep(Duration::from_millis(100)).await }).await;
                let text = std::fs::read_to_string(&*path).unwrap_or_default();
                let complete = text.rfind('\n').map_or(0, |i| i + 1);
                if complete > *seen {
                    steps.extend(text[*seen..complete].split([';', '\n']).filter(|s| !s.trim().is_empty()).map(str::to_string));
                    *seen = complete;
                }
                continue;
            };
            let step = step.as_str();
            let (cmd, arg) = step.split_once(':').unwrap_or((step, ""));
            match cmd.trim() {
                "listen" => listen = Some((arg.into(), 0)),
                // "mark:<text>" prints the text with the time, to line steps up with other logs.
                "mark" => {
                    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
                    println!("MARK {t:.1} {arg}");
                }
                "wait" => {
                    let secs: f64 = arg.parse().unwrap_or(1.0);
                    app.bg(async move { tokio::time::sleep(Duration::from_secs_f64(secs)).await }).await;
                }
                "login" => {
                    let mut p = arg.splitn(3, '|');
                    let (s, u, pw) = (p.next().unwrap_or(""), p.next().unwrap_or(""), p.next().unwrap_or(""));
                    app.ui.global::<Auth>().invoke_login(s.into(), u.into(), pw.into());
                }
                "page" => app.navigate(Route::Page(arg.parse().unwrap_or(0))),
                "panel" => app.ui.global::<Player>().set_panel(arg.parse().unwrap_or(0)),
                "minipanel" => app.mini.global::<Player>().set_panel(arg.parse().unwrap_or(1)),
                "search" => app.navigate(Route::Search(arg.to_string())),
                "open-first" => {
                    // Open the first card of the named shelf: albums, artists or playlists.
                    let model = match arg {
                        "artists" => &app.cards.artists,
                        "playlists" => &app.cards.playlists,
                        "latest" => &app.cards.home_latest,
                        _ => &app.cards.albums,
                    };
                    if let Some(card) = model.row_data(0) {
                        app.ui.global::<Nav>().invoke_open(card);
                    }
                }
                "play" => app.ui.global::<Lib>().invoke_play_list(arg.parse().unwrap_or(1), 0),
                "download" => {
                    let tracks = app.lists.borrow().get(arg.parse::<usize>().unwrap_or(1)).cloned().unwrap_or_default();
                    app.download_tracks(tracks);
                }
                "size" => {
                    if let Some((w, h)) = arg.split_once('x') {
                        app.ui.window().set_size(slint::LogicalSize::new(w.parse().unwrap_or(1280.0), h.parse().unwrap_or(800.0)));
                    }
                }
                "eq" => app.ui.global::<Prefs>().invoke_eq_preset(arg.parse().unwrap_or(1)),
                "mini" => app.ui.global::<Player>().invoke_show_mini(),
                // minisize:WxH resizes the mini player.
                "minisize" => {
                    if let Some((w, h)) = arg.split_once('x') {
                        app.mini.window().set_size(slint::LogicalSize::new(w.parse().unwrap_or(380.0), h.parse().unwrap_or(600.0)));
                    }
                }
                // MĒDU Party: pick a device in the picker by its id ("" = this computer), as a click does.
                "party-pick" => app.party_pick(arg.to_string()),
                // MĒDU Party: what the player shows and controls now.
                "party-state" => {
                    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
                    println!("{t:.1} {}", app.party_state());
                }
                // Play on this computer: stop following another device, without moving its music.
                "here" => {
                    app.party_hold.set(Some(std::time::Instant::now() + Duration::from_secs(30)));
                    app.release_target();
                }
                // Layout checks without a server: the signed-in window with a made-up track.
                "fake-track" => {
                    app.ui.global::<Auth>().set_signed_in(true);
                    let p = app.ui.global::<Player>();
                    p.set_has_track(true);
                    p.set_title("Time To Reboot".into());
                    p.set_artist("Lazer Boomerang".into());
                }
                "sidebar-art" => app.ui.global::<Prefs>().set_sidebar_art(arg.parse().unwrap_or(1)),
                "sidebar-controls" => app.ui.global::<Prefs>().set_sidebar_controls(arg == "1"),
                // The mini player's own title-bar button: "mini-chrome:close".
                "mini-chrome" => app.mini.global::<WindowChrome>().invoke_action(arg.into()),
                "mini-open" => println!("MINI-OPEN {} visible={}", app.ui.global::<Player>().get_mini_open(), app.mini.window().is_visible()),
                "switchmini" => app.ui.global::<Player>().invoke_switch_mini(),
                "switchfull" => app.ui.global::<Player>().invoke_switch_full(),
                "minishot" => {
                    if let Ok(buf) = app.mini.window().take_snapshot() {
                        if let Some(img) = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec()) {
                            let _ = img.save(arg);
                        }
                    }
                }
                "menu" => {
                    // menu:<kind>,<x>,<y>[,<page>[,<at pointer>]]  (1 = first track of the detail list, 2 = detail card)
                    let v: Vec<f32> = arg.split(',').filter_map(|x| x.parse().ok()).collect();
                    if v.len() >= 3 {
                        let ctx = app.ui.global::<Ctx>();
                        // A fifth value of 1: as a right click opens it, at the pointer.
                        if v.get(4) == Some(&1.0) {
                            ctx.invoke_at_pointer();
                        }
                        match v[0] as i32 {
                            1 => {
                                if let Some(row) = app.list_models[app::L_DETAIL as usize].row_data(0) {
                                    ctx.invoke_open_track(app::L_DETAIL, 0, row, true, v[1], v[2]);
                                }
                            }
                            2 => ctx.invoke_open_card(app.ui.global::<Lib>().get_detail(), v[1], v[2]),
                            k => ctx.invoke_show(k, v[1], v[2]),
                        }
                        if let Some(page) = v.get(3) {
                            ctx.set_page(*page as i32);
                        }
                    }
                }
                "filter" => app.ui.global::<Ctx>().set_filter(arg.into()),
                "sort-pick" => app.sort_pick(arg.parse().unwrap_or(0)),
                // go-sorted:<page>,<sort>, e.g. go-sorted:4,played (a Home shelf heading)
                "go-sorted" => {
                    if let Some((page, sort)) = arg.split_once(',') {
                        app.go_sorted(page.parse().unwrap_or(0), sort);
                    }
                }
                "ctx-page" => app.ui.global::<Ctx>().set_page(arg.parse().unwrap_or(0)),
                // track-action:<list>,<index>,<action>, e.g. track-action:9,0,mix
                "track-action" => {
                    let v: Vec<&str> = arg.splitn(3, ',').collect();
                    if v.len() == 3 {
                        app.ui.global::<Lib>().invoke_track_action(v[0].parse().unwrap_or(0), v[1].parse().unwrap_or(0), v[2].into());
                    }
                }
                "similar" => {
                    if let Some(t) = app.list_track(app::L_RECENT, 0) {
                        app.navigate(Route::Similar(t.id, t.title));
                    }
                }
                "radio-page" => {
                    let ids: Vec<String> = app.lists.borrow()[app::L_RADIO as usize].iter().take(3).map(|t| t.title.clone()).collect();
                    let heads: Vec<String> = app.list_models[app::L_RADIO as usize].iter().filter(|r| !r.header.is_empty()).map(|r| r.header.to_string()).collect();
                    println!("RADIO n={} heads={heads:?} first={ids:?}", app.lists.borrow()[app::L_RADIO as usize].len());
                }
                "refresh" => app.refresh(),
                "medu-state" => {
                    let lists = app.lists.borrow();
                    let heads = |l: i32| -> Vec<String> {
                        app.list_models[l as usize].iter().filter(|r| !r.header.is_empty()).map(|r| r.header.to_string()).collect()
                    };
                    let q = app.q.borrow();
                    println!(
                        "MEDU server={} suggestions={:?}({}) similar={} {:?} search={} {:?} queue={} index={:?} radio={:?}",
                        app.ui.global::<Prefs>().get_medu_server(),
                        app.ui.global::<Lib>().get_suggestions_title(),
                        lists[app::L_RECENT as usize].len(),
                        lists[app::L_TOP as usize].len(),
                        heads(app::L_TOP),
                        lists[app::L_SEARCH as usize].len(),
                        heads(app::L_SEARCH),
                        q.tracks.len(),
                        q.index,
                        app.radio.borrow().as_ref().map(|r| (r.title.clone(), r.exhausted)),
                    );
                }
                // now-menu:<x>,<y> right-clicks the now-playing title there.
                "now-menu" => {
                    let v: Vec<f32> = arg.split(',').filter_map(|x| x.parse().ok()).collect();
                    if v.len() == 2 {
                        app.ui.global::<Player>().invoke_track_menu(v[0], v[1]);
                    }
                }
                "next" => app.next(),
                // Play a radio: "search" (the current search's), "taste:N", "mine:N" or a key.
                "station" => {
                    let lib = app.ui.global::<Lib>();
                    let pick = |m: slint::ModelRc<Station>, i: &str| m.row_data(i.parse().unwrap_or(0)).map(|s| s.key.to_string());
                    let key = match arg.split_once(':') {
                        _ if arg == "search" => pick(lib.get_search_radio(), "0"),
                        Some(("taste", i)) => pick(lib.get_taste_radios(), i),
                        Some(("mine", i)) => pick(lib.get_my_radios(), i),
                        _ => Some(arg.to_string()),
                    };
                    println!("STATION {key:?}");
                    if let Some(k) = key {
                        app.play_station(&k);
                    }
                }
                // "busy-toast:Starting mix|Rainy evening mix" shows the mix's spinner toast.
                "busy-toast" => {
                    let (t, d) = arg.split_once('|').unwrap_or((arg, ""));
                    app.toast_busy(t.to_string(), d.to_string());
                }
                "radio-state" => {
                    let r = app.radio.borrow();
                    println!("RADIO {:?}", r.as_ref().map(|r| (r.title.clone(), r.session.len(), r.backlog.len(), r.exhausted, r.dry)));
                }
                "prev" => app.previous(),
                "toggle" => app.toggle(),
                "history" => app.ui.global::<Player>().set_show_history(arg == "1"),
                // wheel:<x>,<y>,<dy> scrolls whatever is under that point.
                "wheel" => {
                    let v: Vec<f32> = arg.split(',').filter_map(|x| x.parse().ok()).collect();
                    if v.len() == 3 {
                        let position = slint::LogicalPosition::new(v[0], v[1]);
                        let w = app.ui.window();
                        w.dispatch_event(slint::platform::WindowEvent::PointerMoved { position });
                        w.dispatch_event(slint::platform::WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: v[2] });
                    }
                }
                // shotn:<count>,<every ms>,<path prefix> saves <prefix>00.png, <prefix>01.png, …
                "shotn" => {
                    let mut p = arg.splitn(3, ',');
                    let count: usize = p.next().and_then(|x| x.parse().ok()).unwrap_or(10);
                    let every: u64 = p.next().and_then(|x| x.parse().ok()).unwrap_or(40);
                    let prefix = p.next().unwrap_or("/tmp/shot").to_string();
                    let start = std::time::Instant::now();
                    for i in 0..count {
                        if let Ok(buf) = app.ui.window().take_snapshot() {
                            if let Some(img) = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec()) {
                                let _ = img.save(format!("{prefix}{i:02}.png"));
                            }
                        }
                        println!("SHOTN {i} at {}ms", start.elapsed().as_millis());
                        let due = start + Duration::from_millis(every * (i as u64 + 1));
                        let left = due.saturating_duration_since(std::time::Instant::now());
                        app.bg(async move { tokio::time::sleep(left).await }).await;
                    }
                }
                "seek" => app.seek(arg.parse().unwrap_or(0.0)),
                // Play these tracks by id, comma-separated ("play-ids:a,b").
                "play-ids" => {
                    let ids: Vec<String> = arg.split(',').map(str::to_string).collect();
                    if let Some(c) = app.online() {
                        if let Some(Ok(tracks)) = app.bg(async move { c.tracks_by_ids(&ids).await }).await {
                            app.play_tracks(tracks, 0, false);
                        }
                    }
                }
                // chrome:macos|linux previews another platform's title bar.
                "chrome" => {
                    for chrome in [app.ui.global::<WindowChrome>(), app.mini.global::<WindowChrome>()] {
                        chrome.set_macos(arg == "macos");
                        chrome.set_linux_style(arg == "linux");
                    }
                }
                "theme" => {
                    app.ui.global::<Prefs>().set_theme(arg.parse().unwrap_or(0));
                    app.ui.invoke_apply_theme();
                }
                "state" => {
                    let q = app.q.borrow();
                    println!(
                        "STATE index={:?} playing={} loaded={} pos={:.2} title={:?} queue={} buffering={}",
                        q.index,
                        q.playing,
                        q.loaded,
                        q.position,
                        q.current().map(|t| t.title.clone()),
                        q.tracks.len(),
                        app.ui.global::<Player>().get_buffering()
                    );
                    let libs: Vec<String> = app.ui.global::<Prefs>().get_library_names().iter().map(|s| s.to_string()).collect();
                    println!("LIBRARIES {libs:?} selected={}", app.ui.global::<Prefs>().get_library_index());
                }
                // MĒDU FM: tune in to the station at this place on the FM page ("fm:0").
                "fm" => {
                    let id = app.fm_stations.borrow().get(arg.parse::<usize>().unwrap_or(0)).map(|s| s.id.clone());
                    match id {
                        Some(id) => app.tune_fm(id),
                        None => println!("FM no station {arg}"),
                    }
                }
                // The FM page's Tuner: "tuner:1" shows it ("tuner:0" the tiles), "dial:98.3" drags
                // the needle there and holds it, "dial-drop:98.3" lets go there, "dial-step:-2"
                // tunes two tenths down, "dial-seek:up" jumps to the next station.
                "tuner" => app.tuner_open(),
                "dial" => app.tuner_move(arg.parse().unwrap_or(98.0)),
                "dial-drop" => app.tuner_drop(arg.parse().unwrap_or(98.0)),
                "dial-step" => app.tuner_step(arg.parse().unwrap_or(1)),
                "dial-seek" => app.fm_scan(arg != "down"),
                "tuner-state" => println!("{}", app.tuner_state()),
                // sweep:<x1>,<y>,<x2>,<moves>,<ms between> presses at x1, drags to x2 and lets go.
                "sweep" => {
                    use slint::platform::{PointerEventButton, WindowEvent};
                    let v: Vec<f32> = arg.split(',').filter_map(|x| x.parse().ok()).collect();
                    if v.len() == 5 {
                        let at = |x: f32| slint::LogicalPosition::new(x, v[1]);
                        let (moves, every) = (v[3].max(1.0) as usize, Duration::from_millis(v[4] as u64));
                        app.ui.window().dispatch_event(WindowEvent::PointerMoved { position: at(v[0]) });
                        app.ui.window().dispatch_event(WindowEvent::PointerPressed { position: at(v[0]), button: PointerEventButton::Left });
                        for i in 1..=moves {
                            app.bg(async move { tokio::time::sleep(every).await }).await;
                            let position = at(v[0] + (v[2] - v[0]) * i as f32 / moves as f32);
                            app.ui.window().dispatch_event(WindowEvent::PointerMoved { position });
                        }
                        app.ui.window().dispatch_event(WindowEvent::PointerReleased { position: at(v[2]), button: PointerEventButton::Left });
                    }
                }
                // "arrow:left" / "arrow:right": the key, as the window gets it.
                "arrow" => {
                    use slint::platform::{Key, WindowEvent};
                    let text: slint::SharedString = if arg == "left" { Key::LeftArrow } else { Key::RightArrow }.into();
                    app.ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                    app.ui.window().dispatch_event(WindowEvent::KeyReleased { text });
                }
                // The player's own buttons, to see what a station does with them.
                "press" => match arg {
                    "next" => app.next(),
                    "previous" => app.previous(),
                    "seek" => app.seek(5.0),
                    "shuffle" => app.toggle_shuffle(),
                    "pause" => app.set_playing(false),
                    "toggle" => app.toggle(),
                    _ => {}
                },
                "fm-state" => {
                    let q = app.q.borrow();
                    let live = app.fm.borrow().as_ref().map(|l| l.name.clone());
                    println!(
                        "FM-STATE live={live:?} playing={} index={:?} of {} position={:.1} title={:?} label={:?} needle={} reported={:?}",
                        q.playing,
                        q.index,
                        q.tracks.len(),
                        q.position,
                        q.current().map(|t| t.title.clone()),
                        app.ui.global::<Player>().get_radio(),
                        app.ui.global::<Player>().get_live_mhz(),
                        app.fm_reported().map(|s| (s.name, s.frequency))
                    );
                }
                "shot" => match app.ui.window().take_snapshot() {
                    Ok(buf) => {
                        let img = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec());
                        if let Some(img) = img {
                            let _ = img.save(arg);
                        }
                    }
                    Err(e) => eprintln!("snapshot failed: {e}"),
                },
                "devices" => app.party_opened(None),
                "pick" => {
                    // A device by (part of) its name; "here" is this computer.
                    let id = if arg == "here" {
                        Some(String::new())
                    } else {
                        app.devices.borrow().iter().find(|d| d.name.contains(arg)).map(|d| d.id.clone())
                    };
                    match id {
                        Some(id) => app.party_pick(id),
                        None => println!("PICK no device named {arg:?}"),
                    }
                }
                "volume" => app.set_volume(arg.parse().unwrap_or(0.0)),
                "pstate" => {
                    let p = app.ui.global::<Player>();
                    let party = app.ui.global::<Party>();
                    let rows: Vec<String> = party.get_devices().iter().map(|d| format!("{}{} [{}]", if d.selected { "*" } else { "" }, d.name, d.status)).collect();
                    let q = app.q.borrow();
                    println!(
                        "PSTATE art={:?} has_art={} target={:?} bar=({:?} pos={:.1} playing={} vol={:.2}) local=({:?} loaded={} playing={}) rows={rows:?}",
                        app.remote_image_id(),
                        p.get_has_art(),
                        party.get_target_name(),
                        p.get_title(),
                        p.get_position(),
                        p.get_playing(),
                        p.get_volume(),
                        q.current().map(|t| t.title.clone()),
                        q.loaded,
                        q.playing
                    );
                }
                // radios: the keys of My radios and Home's Recent radios, as shown.
                "radios" => {
                    let lib = app.ui.global::<Lib>();
                    let keys = |m: slint::ModelRc<Station>| m.iter().map(|s| s.title.to_string()).collect::<Vec<_>>();
                    println!("RADIOS {arg} mine={:?} recent={:?}", keys(lib.get_my_radios()), keys(lib.get_recent_radios()));
                }
                // station-played:mine:N records My radios' Nth as just played, as playing it does,
                // without playing it or telling the server (a test copy must not change the account).
                "station-played" => {
                    let lib = app.ui.global::<Lib>();
                    let m = if let Some(i) = arg.strip_prefix("recent:") { (lib.get_recent_radios(), i) } else { (lib.get_my_radios(), arg.trim_start_matches("mine:")) };
                    if let Some(key) = m.0.row_data(m.1.parse().unwrap_or(0)).map(|s| s.key.to_string()) {
                        if let Some(st) = app.saved_radios().into_iter().find(|s| s.key == key) {
                            app.remember_station(&st);
                        }
                    }
                }
                // tracks: the Tracks page's sort, count and first rows.
                "tracks" => {
                    let cfg = app.cfg.borrow();
                    let lists = app.lists.borrow();
                    let t = &lists[app::L_TRACKS as usize];
                    println!(
                        "TRACKS {arg} sort={}{} n={} y={} first={:?}",
                        cfg.tracks_sort,
                        if cfg.tracks_sort_desc { "↓" } else { "↑" },
                        t.len(),
                        app.ui.global::<Nav>().get_scroll_y(),
                        t.iter().take(4).map(|x| x.id.clone()).collect::<Vec<_>>()
                    );
                }
                "back" => app.go_back(),
                "forward" => app.go_forward(),
                // click:<x>,<y> left-clicks there (opens the card under it, say).
                "click" => {
                    let v: Vec<f32> = arg.split(',').filter_map(|x| x.parse().ok()).collect();
                    if v.len() == 2 {
                        use slint::platform::{PointerEventButton, WindowEvent};
                        let position = slint::LogicalPosition::new(v[0], v[1]);
                        let w = app.ui.window();
                        w.dispatch_event(WindowEvent::PointerMoved { position });
                        w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
                        w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
                    }
                }
                // The page on screen and the scroll it would keep when left.
                "nav" => {
                    let nav = app.ui.global::<Nav>();
                    println!(
                        "NAV {} route={:?} y={} y2={} row={} within={} shelf0={:?} tab={}",
                        arg,
                        app.route(),
                        nav.get_scroll_y(),
                        nav.get_scroll_y2(),
                        nav.get_scroll_row(),
                        nav.get_scroll_within(),
                        nav.get_shelf_x().iter().take(4).collect::<Vec<_>>(),
                        nav.get_fav_tab()
                    );
                }
                "quit" => app.quit(),
                c if c.starts_with("echo-") => echo::script(&app, c, arg),
                c if c.starts_with("show") => show::script(&app, c, arg),
                _ => {}
            }
        }
    });
}

thread_local! {
    /// Window sizes to return to: (full size, was maximized, mini size).
    static SIZES: std::cell::Cell<(Option<slint::LogicalSize>, bool, slint::LogicalSize)> =
        const { std::cell::Cell::new((None, false, slint::LogicalSize { width: 360.0, height: 600.0 })) };
}

/// Turn the main window into the compact player and back. The window is resized in
/// place rather than swapped for another one, so it keeps its position on screen
/// (Wayland does not let an app choose where a new window appears).
fn set_mini_mode(app: &Rc<App>, mini: bool) {
    if app.ui.get_mini_mode() == mini {
        return;
    }
    let win = app.ui.window();
    let scale = win.scale_factor();
    let (mut full, mut maximized, mut mini_size) = SIZES.with(|s| s.get());
    let target = if mini {
        maximized = win.is_maximized();
        if !maximized && !win.is_fullscreen() {
            full = Some(win.size().to_logical(scale));
        }
        win.set_fullscreen(false);
        win.set_maximized(false);
        mini_size
    } else {
        mini_size = win.size().to_logical(scale);
        full.unwrap_or(slint::LogicalSize { width: 1180.0, height: 760.0 })
    };
    SIZES.with(|s| s.set((full, maximized, mini_size)));
    app.ui.set_mini_mode(mini);
    // Give the new size limits a moment to reach the window system before resizing.
    slint::Timer::single_shot(Duration::from_millis(60), move || {
        with_app(|app| {
            let win = app.ui.window();
            win.set_size(target);
            if !mini && maximized {
                win.set_maximized(true);
            }
        })
    });
}

/// Show music library `id` (`None` = All Libraries): its queue and radio come back, the old
/// one's are kept for later, and the pages load anew.
fn select_library(app: &Rc<App>, id: Option<String>) {
    if config::library_key(app.cfg.borrow().library.as_deref()) == config::library_key(id.as_deref()) {
        app.save();
        return;
    }
    app.switch_library(id);
    // Everything on screen came from the old selection.
    app.reset_library();
    app.load_playlists();
    app.show();
}

thread_local! {
    /// (id, name) of the music libraries listed in Settings, in the order shown (after "All Libraries").
    static LIBRARY_IDS: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// Fill the music-library picker in Settings from the server.
fn load_libraries(app: &Rc<App>) {
    let prefs = app.ui.global::<Prefs>();
    // Until the server's list is here (or while offline), the selection is shown by its saved name.
    let mut names = vec![SharedString::from("All Libraries")];
    if app.cfg.borrow().library.is_some() {
        let name = app.cfg.borrow().library_name.clone();
        names.push(if name.is_empty() { "Selected library".into() } else { name.into() });
    }
    let index = names.len() as i32 - 1;
    prefs.set_library_names(ModelRc::from(Rc::new(VecModel::from(names))));
    prefs.set_library_index(index);
    // Until the list is here, picking a library is ignored (never taken as All Libraries).
    LIBRARY_IDS.with(|l| l.borrow_mut().clear());
    let Some(c) = app.client.borrow().clone() else { return };
    app.task(|app| async move {
        let Some(Ok(libs)) = app.bg(async move { c.music_libraries().await }).await else { return };
        let chosen = app.cfg.borrow().library.clone();
        let mut names = vec![SharedString::from("All Libraries")];
        names.extend(libs.iter().map(|(_, n)| SharedString::from(n.as_str())));
        let found = chosen.as_deref().and_then(|id| libs.iter().position(|(i, _)| config::norm_library(i) == config::norm_library(id)));
        let index = found.map(|i| i + 1).unwrap_or(0);
        if chosen.is_some() && found.is_none() {
            // That library is gone from the server: back to All Libraries (its queue is kept).
            app.cfg.borrow_mut().library_name.clear();
            select_library(&app, None);
        }
        if let Some(i) = found {
            // Renamed on the server, or saved before names were.
            if app.cfg.borrow().library_name != libs[i].1 {
                app.cfg.borrow_mut().library_name = libs[i].1.clone();
                app.save();
            }
        }
        LIBRARY_IDS.with(|l| *l.borrow_mut() = libs);
        let prefs = app.ui.global::<Prefs>();
        prefs.set_library_names(ModelRc::from(Rc::new(VecModel::from(names))));
        prefs.set_library_index(index as i32);
    });
}

#[cfg(test)]
mod mix_name_tests {
    #[test]
    fn a_mix_is_named_after_what_it_started_from() {
        assert_eq!(super::mix_name(" Rainy evening "), "Rainy evening mix");
        assert_eq!(super::mix_name("Party Mix"), "Party Mix");
        // A saved station's own name, from the server, is left as it is.
        assert_eq!(super::mix_name("Jazz Radio"), "Jazz Radio");
    }
}
