use crate::log::log_error;
use crate::settings::{self, LocalModel, Settings, SharedSettings};
use tauri::{Emitter, Manager};

/// Tells every window (the app's settings pages, the tray flyout) that the
/// saved settings changed, so none of them saves a stale copy over them.
fn announce(app: &tauri::AppHandle) {
    let _ = app.emit("settings://changed", ());
}

#[tauri::command]
pub async fn get_settings(app: tauri::AppHandle) -> Result<Settings, String> {
    // Keep settings access off the main thread, including future disk work.
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<SharedSettings>()
            .read()
            .map(|s| s.clone())
            .map_err(|_| "Settings lock poisoned".into())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The Settings card's inline check of a command hotkey against the dictation
/// hotkey, as typed or recorded and before saving: the reason it would be
/// rejected, or null. Pure parsing, so it runs inline.
#[tauri::command]
pub fn check_command_hotkey(command: String, dictation: String) -> Option<String> {
    crate::hotkey::parse_command_hotkey(&command, &dictation).err()
}

/// Serializes saves without holding SharedSettings across disk or main-thread IO.
#[derive(Default)]
pub struct SaveLock(std::sync::Mutex<()>);

/// Writes the current settings if there is no settings file yet (the setup
/// wizard closing on a new install, PARLA-100); an existing file is never
/// touched.
pub(crate) fn save_if_absent(app: &tauri::AppHandle) {
    let Ok(path) = settings::path(app) else {
        return;
    };
    let serial = app.state::<SaveLock>();
    let _save = serial.0.lock().unwrap_or_else(|e| e.into_inner());
    // Only the settings file matters here: it is what the wizard exists to create.
    if path.exists() {
        return;
    }
    let Ok(current) = snapshot(&app.state::<SharedSettings>()) else {
        return;
    };
    if let Err(error) = settings::save(&path, &current) {
        log_error!("Setup: could not write the settings file: {error}");
    }
}

/// PARLA-8 IPC result: { "warning": null | string }. Persistence failure rejects
/// the invoke. A hotkey failure resolves with a warning: requested settings are
/// saved, while the previous runtime binding remains until a successful rebind.
#[derive(Debug, serde::Serialize)]
pub struct SaveResult {
    pub warning: Option<String>,
}

#[tauri::command]
pub async fn save_settings(
    app: tauri::AppHandle,
    settings: Settings,
) -> Result<SaveResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let serial = app.state::<SaveLock>();
        let _save = serial.0.lock().map_err(|_| "Settings save lock poisoned")?;
        let shared = app.state::<SharedSettings>();
        let path = settings::path(&app)?;
        let previous = snapshot(&shared)?;
        let saved = save_form_with(
            &shared,
            settings,
            |settings| settings::save(&path, settings),
            |settings| settings::apply(&app, settings),
        )?;
        sync_model_residency(&shared, &previous);
        announce(&app);
        Ok(saved)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|result| crate::log::logged("save_settings", result))
}

// Caller holds SaveLock; the settings RwLock is held only to snapshot/commit.
#[tauri::command]
pub async fn select_provider(app: tauri::AppHandle, id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let serial = app.state::<SaveLock>();
        let _save = serial.0.lock().map_err(|_| "Settings save lock poisoned")?;
        let shared = app.state::<SharedSettings>();
        let path = settings::path(&app)?;
        let previous = snapshot(&shared)?;
        select_provider_with(&shared, &id, |value| settings::save(&path, value))?;
        sync_model_residency(&shared, &previous);
        announce(&app);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|result| crate::log::logged("select_provider", result))
}

/// The setup wizard's cloud choice: stores the provider's API key (when one is
/// given; a blank key keeps the saved one) and makes it the active provider,
/// as one save under SaveLock. Nothing else in the settings changes.
#[tauri::command]
pub async fn set_cloud_key(
    app: tauri::AppHandle,
    id: String,
    api_key: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let serial = app.state::<SaveLock>();
        let _save = serial.0.lock().map_err(|_| "Settings save lock poisoned")?;
        let shared = app.state::<SharedSettings>();
        let path = settings::path(&app)?;
        let previous = snapshot(&shared)?;
        set_cloud_key_with(&shared, &id, api_key.as_deref(), |value| {
            settings::save(&path, value)
        })?;
        sync_model_residency(&shared, &previous);
        announce(&app);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|result| crate::log::logged("set_cloud_key", result))
}

/// Picks the local model. A model that is not on disk is downloaded first
/// (with the usual progress events), so the provider never points at missing
/// files. Resolves with the model selected afterwards: a later selection made
/// during the download wins over this one.
#[tauri::command]
pub async fn select_model(app: tauri::AppHandle, id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let model = LocalModel::from_id(&id).ok_or("Unknown local model")?;
        let selection = crate::models::begin_selection();
        let shared = app.state::<SharedSettings>();
        let current = snapshot(&shared)?;
        if !crate::models::status(model.id(), &current)?.available {
            crate::models::download(&app, model.id(), &current, false)?;
        }
        // The download ran without SaveLock, so other saves were not blocked.
        let serial = app.state::<SaveLock>();
        let _save = serial.0.lock().map_err(|_| "Settings save lock poisoned")?;
        let previous = snapshot(&shared)?;
        if crate::models::selection_current(selection) {
            let path = settings::path(&app)?;
            select_model_with(&shared, model, |value| settings::save(&path, value))?;
            sync_model_residency(&shared, &previous);
            announce(&app);
        }
        Ok(snapshot(&shared)?.local_model.id().to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|result| crate::log::logged("select_model", result))
}

fn snapshot(shared: &SharedSettings) -> Result<Settings, String> {
    Ok(shared.read().map_err(|_| "Settings lock poisoned")?.clone())
}

/// Loads or frees the local model when the active provider changes, and
/// swaps it when the local model changes.
fn sync_model_residency(shared: &SharedSettings, previous: &Settings) {
    let Ok(current) = shared.read().map(|s| s.clone()) else {
        return;
    };
    if current.local_model != previous.local_model {
        crate::provider::parakeet::reload(&current);
    } else if current.active_provider != previous.active_provider {
        crate::provider::parakeet::sync_residency(&current);
        crate::dns::warm_provider(&current.active_provider);
    }
}

// Caller holds SaveLock. Like select_provider_with, only the model choice
// changes; unfinished settings-form edits never cross this boundary.
fn select_model_with(
    shared: &std::sync::RwLock<Settings>,
    model: LocalModel,
    persist: impl FnOnce(&Settings) -> Result<(), String>,
) -> Result<(), String> {
    let mut requested = shared.read().map_err(|_| "Settings lock poisoned")?.clone();
    requested.local_model = model;
    save_with(shared, requested, persist, |_| Ok(())).map(|_| ())
}

// Caller holds SaveLock. Update only the persisted provider choice; unfinished
// settings-form edits never cross this boundary.
fn select_provider_with(
    shared: &std::sync::RwLock<Settings>,
    id: &str,
    persist: impl FnOnce(&Settings) -> Result<(), String>,
) -> Result<(), String> {
    choose_provider(shared, id, |_| {}, persist)
}

// Caller holds SaveLock. `edit` changes the copy that is saved along with the
// provider choice.
fn choose_provider(
    shared: &std::sync::RwLock<Settings>,
    id: &str,
    edit: impl FnOnce(&mut Settings),
    persist: impl FnOnce(&Settings) -> Result<(), String>,
) -> Result<(), String> {
    if crate::provider::registry::get(id).is_none() {
        return Err("Unknown transcription provider".into());
    }
    let mut requested = shared.read().map_err(|_| "Settings lock poisoned")?.clone();
    edit(&mut requested);
    requested.active_provider = id.into();
    save_with(shared, requested, persist, |_| Ok(())).map(|_| ())
}

// Caller holds SaveLock. Only the key and the provider choice change; the rest
// of the provider's section and every other setting stay as saved.
fn set_cloud_key_with(
    shared: &std::sync::RwLock<Settings>,
    id: &str,
    api_key: Option<&str>,
    persist: impl FnOnce(&Settings) -> Result<(), String>,
) -> Result<(), String> {
    // "parakeet" is the local engine: it has no key.
    if id == "parakeet" {
        return Err("The local engine has no API key".into());
    }
    let key = api_key.map(str::trim).filter(|key| !key.is_empty());
    choose_provider(
        shared,
        id,
        |requested| {
            let Some(key) = key else { return };
            let section = requested
                .providers
                .entry(id.into())
                .or_insert_with(|| serde_json::json!({}));
            if !section.is_object() {
                *section = serde_json::json!({});
            }
            section["api_key"] = key.into();
        },
        persist,
    )
}

/// `save_settings` (the Settings form and the tray flyout): also checks what
/// the save changes in the Traccia connection.
fn save_form_with(
    shared: &std::sync::RwLock<Settings>,
    mut requested: Settings,
    persist: impl FnOnce(&Settings) -> Result<(), String>,
    apply: impl FnOnce(&Settings) -> Result<(), String>,
) -> Result<SaveResult, String> {
    {
        let previous = shared.read().map_err(|_| "Settings lock poisoned")?;
        crate::command_mode::traccia::validate_settings(&mut requested, &previous)?;
    }
    save_with(shared, requested, persist, apply)
}

// Caller holds SaveLock; the settings RwLock is held only to snapshot/commit.
fn save_with(
    shared: &std::sync::RwLock<Settings>,
    requested: Settings,
    persist: impl FnOnce(&Settings) -> Result<(), String>,
    apply: impl FnOnce(&Settings) -> Result<(), String>,
) -> Result<SaveResult, String> {
    settings::validate_vocabulary(&requested.vocabulary)?;
    settings::validate_replacements(&requested.replacements)?;
    settings::validate_shot_copy_host(&requested.shot_copy_host)?;
    settings::command_chord(&requested)?;
    let previous = shared.read().map_err(|_| "Settings lock poisoned")?.clone();
    // Model and effort are read per command run; only the chord needs applying.
    let rebind = previous.hotkey != requested.hotkey
        || previous.draw_hotkey != requested.draw_hotkey
        || previous.command.enabled != requested.command.enabled
        || previous.command.hotkey != requested.command.hotkey;
    // Only a hotkey change can bring a Draw clash: one kept from before the
    // Draw default existed leaves Draw unbound but never blocks other saves.
    if rebind {
        settings::check_draw_hotkey(&requested)?;
    }
    persist(&requested)?;
    let warning = if rebind {
        apply(&requested).err().map(|error| {
            crate::provider::redact_secrets(&format!(
                "Settings saved, but hotkey was not applied: {error}"
            ))
        })
    } else {
        None
    };
    *shared.write().map_err(|_| "Settings lock poisoned")? = requested;
    Ok(SaveResult { warning })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        RwLock,
    };

    #[test]
    fn invalid_vocabulary_does_not_persist_or_replace_settings() {
        let shared = RwLock::new(Settings::default());
        let requested = Settings {
            vocabulary: vec!["<unsafe>".into()],
            ..Default::default()
        };
        assert!(save_with(
            &shared,
            requested,
            |_| panic!("invalid hints persisted"),
            |_| Ok(())
        )
        .is_err());
        assert!(shared.read().unwrap().vocabulary.is_empty());
    }

    #[test]
    fn provider_selection_survives_reload_without_changing_other_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut initial = Settings {
            restore_delay_ms: 777,
            live_captions: false,
            ..Settings::default()
        };
        initial
            .providers
            .insert("future".into(), serde_json::json!({"model":"keep"}));
        let shared = RwLock::new(initial.clone());
        select_provider_with(&shared, "xai", |value| settings::save(&path, value)).unwrap();
        let reloaded = settings::load(&path).unwrap();
        assert_eq!(reloaded.active_provider, "xai");
        assert_eq!(shared.read().unwrap().active_provider, "xai");
        initial.active_provider = "xai".into();
        assert_eq!(
            serde_json::to_value(reloaded).unwrap(),
            serde_json::to_value(initial).unwrap()
        );
        assert!(select_provider_with(&shared, "openai", |_| Err("disk full".into())).is_err());
        assert_eq!(shared.read().unwrap().active_provider, "xai");
        assert!(select_provider_with(&shared, "unknown", |_| panic!(
            "must reject unknown providers"
        ))
        .is_err());
    }

    #[test]
    fn cloud_key_and_provider_are_saved_together_and_nothing_else_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut initial = Settings {
            active_provider: "parakeet".into(),
            restore_delay_ms: 777,
            ..Settings::default()
        };
        initial.providers.insert(
            "openai".into(),
            serde_json::json!({"model": "keep", "api_key": "old"}),
        );
        initial
            .providers
            .insert("future".into(), serde_json::json!({"x": 1}));
        let shared = RwLock::new(initial.clone());

        set_cloud_key_with(&shared, "openai", Some("  new-key \n"), |value| {
            settings::save(&path, value)
        })
        .unwrap();
        let reloaded = settings::load(&path).unwrap();
        assert_eq!(reloaded.active_provider, "openai");
        assert_eq!(
            reloaded.providers["openai"],
            serde_json::json!({"model": "keep", "api_key": "new-key"})
        );
        assert_eq!(shared.read().unwrap().active_provider, "openai");
        let mut expected = initial.clone();
        expected.active_provider = "openai".into();
        expected.providers.insert(
            "openai".into(),
            serde_json::json!({"model": "keep", "api_key": "new-key"}),
        );
        assert_eq!(
            serde_json::to_value(reloaded).unwrap(),
            serde_json::to_value(expected).unwrap()
        );

        // A blank key only selects the provider and keeps the saved key.
        set_cloud_key_with(&shared, "openai", Some("   "), |_| Ok(())).unwrap();
        set_cloud_key_with(&shared, "xai", None, |_| Ok(())).unwrap();
        let after = shared.read().unwrap().clone();
        assert_eq!(after.active_provider, "xai");
        assert_eq!(after.providers["openai"]["api_key"], "new-key");
        assert!(!after.providers.contains_key("xai"));
    }

    #[test]
    fn cloud_key_failures_change_nothing() {
        let initial = Settings {
            active_provider: "parakeet".into(),
            ..Settings::default()
        };
        let shared = RwLock::new(initial.clone());
        assert!(
            set_cloud_key_with(&shared, "openai", Some("k"), |_| Err("disk full".into())).is_err()
        );
        for id in ["parakeet", "unknown"] {
            assert!(
                set_cloud_key_with(&shared, id, Some("k"), |_| panic!("must reject {id}")).is_err()
            );
        }
        assert_eq!(
            serde_json::to_value(&*shared.read().unwrap()).unwrap(),
            serde_json::to_value(initial).unwrap()
        );
    }

    #[test]
    fn model_selection_persists_only_the_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let initial = Settings {
            active_provider: "parakeet".into(),
            vocabulary: vec!["Traccia".into()],
            ..Settings::default()
        };
        let shared = RwLock::new(initial.clone());
        select_model_with(&shared, LocalModel::ParakeetUltra, |value| {
            settings::save(&path, value)
        })
        .unwrap();
        let reloaded = settings::load(&path).unwrap();
        assert_eq!(reloaded.local_model, LocalModel::ParakeetUltra);
        assert_eq!(
            shared.read().unwrap().local_model,
            LocalModel::ParakeetUltra
        );
        let expected = Settings {
            local_model: LocalModel::ParakeetUltra,
            ..initial
        };
        assert_eq!(
            serde_json::to_value(reloaded).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        assert!(
            select_model_with(&shared, LocalModel::ParakeetV3, |_| Err("disk full".into()))
                .is_err()
        );
        assert_eq!(
            shared.read().unwrap().local_model,
            LocalModel::ParakeetUltra
        );
    }

    #[test]
    fn a_draw_clash_from_before_the_upgrade_blocks_only_hotkey_changes() {
        // An existing user whose dictation hotkey is the new Draw default.
        let upgraded = Settings {
            hotkey: crate::hotkey::DEFAULT_DRAW_SHORTCUT.into(),
            ..Settings::default()
        };
        let shared = RwLock::new(upgraded.clone());
        let unrelated = Settings {
            auto_send: false,
            ..upgraded.clone()
        };
        save_with(
            &shared,
            unrelated,
            |_| Ok(()),
            |_| panic!("no hotkey changed"),
        )
        .unwrap();
        assert!(!shared.read().unwrap().auto_send);

        let clashing = Settings {
            draw_hotkey: "Win+Shift+E".into(),
            hotkey: "Win+Shift+E".into(),
            ..upgraded
        };
        assert!(save_with(
            &shared,
            clashing,
            |_| panic!("a new clash persisted"),
            |_| Ok(())
        )
        .is_err());
    }

    #[test]
    fn unchanged_hotkey_saves_without_needing_listener() {
        let shared = RwLock::new(Settings::default());
        let requested = Settings {
            active_provider: "xai".into(),
            ..Settings::default()
        };
        let result = save_with(
            &shared,
            requested,
            |_| Ok(()),
            |_| panic!("unchanged hotkey must not be applied"),
        )
        .unwrap();
        assert!(result.warning.is_none());
        assert_eq!(shared.read().unwrap().active_provider, "xai");
    }
    #[test]
    fn apply_failure_is_warning_and_holds_no_settings_lock() {
        let shared = RwLock::new(Settings::default());
        let persisted = AtomicBool::new(false);
        let requested = Settings {
            hotkey: "Ctrl+F9".into(),
            active_provider: "xai".into(),
            ..Settings::default()
        };
        let result = save_with(
            &shared,
            requested,
            |_| {
                assert!(shared.try_write().is_ok());
                persisted.store(true, Ordering::Relaxed);
                Ok(())
            },
            |_| {
                assert!(persisted.load(Ordering::Relaxed));
                assert!(shared.try_write().is_ok(), "apply must not hold the RwLock");
                Err("Shortcut taken".into())
            },
        )
        .unwrap();
        assert!(result.warning.unwrap().contains("Shortcut taken"));
        assert_eq!(shared.read().unwrap().active_provider, "xai");
        assert_eq!(shared.read().unwrap().hotkey, "Ctrl+F9");
    }
    #[test]
    fn persist_failure_does_not_apply_or_commit() {
        let shared = RwLock::new(Settings::default());
        let requested = Settings {
            hotkey: "Ctrl+F9".into(),
            ..Settings::default()
        };
        assert!(save_with(
            &shared,
            requested,
            |_| Err("disk full".into()),
            |_| panic!("must not apply after disk failure")
        )
        .is_err());
        assert_eq!(
            shared.read().unwrap().hotkey,
            crate::hotkey::DEFAULT_SHORTCUT
        );
    }
    fn command_mode(enabled: bool, hotkey: &str) -> Settings {
        Settings {
            command: settings::CommandSettings {
                enabled,
                hotkey: hotkey.into(),
                model: "gpt-6-luna-test".into(),
                reasoning_effort: "none".into(),
                reminders: false,
            },
            ..Settings::default()
        }
    }

    #[test]
    fn command_mode_saves_reloads_and_applies_when_only_command_mode_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let shared = RwLock::new(Settings::default());
        for requested in [
            command_mode(true, "LCtrl+Shift"),
            command_mode(true, "Ctrl+Win"),
            command_mode(false, "Ctrl+Win"),
        ] {
            let applied = AtomicBool::new(false);
            save_with(
                &shared,
                requested.clone(),
                |value| settings::save(&path, value),
                |value| {
                    assert_eq!(value.command, requested.command);
                    applied.store(true, Ordering::Relaxed);
                    Ok(())
                },
            )
            .unwrap();
            assert!(applied.load(Ordering::Relaxed), "{:?}", requested.command);
            assert_eq!(settings::load(&path).unwrap().command, requested.command);
            assert_eq!(shared.read().unwrap().command, requested.command);
        }
    }

    #[test]
    fn the_default_command_hotkey_is_written_back_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let shared = RwLock::new(Settings::default());
        save_with(
            &shared,
            command_mode(true, "LCtrl+Shift"),
            |value| settings::save(&path, value),
            |_| Ok(()),
        )
        .unwrap();
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(file.contains(r#""hotkey": "LCtrl+Shift""#), "{file}");
    }

    #[test]
    fn an_enabled_command_hotkey_that_collides_is_rejected_and_not_saved() {
        let shared = RwLock::new(Settings::default());
        for hotkey in ["Ctrl+Alt", "Ctrl+V", "LCtrl"] {
            let error = save_with(
                &shared,
                command_mode(true, hotkey),
                |_| panic!("a colliding command hotkey persisted"),
                |_| panic!("a colliding command hotkey applied"),
            )
            .unwrap_err();
            assert!(
                error.contains("command hotkey") || error.contains("Ctrl+V"),
                "{error}"
            );
        }
        assert_eq!(shared.read().unwrap().command, Default::default());
        // Off, it cannot collide with anything, so it never blocks a save.
        save_with(
            &shared,
            command_mode(false, "Ctrl+Alt"),
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(shared.read().unwrap().command.hotkey, "Ctrl+Alt");
    }

    fn reminders(base_url: &str, token: &str) -> Settings {
        let mut settings = command_mode(true, "LCtrl+Shift");
        settings.command.reminders = true;
        settings.providers.insert(
            "traccia".into(),
            serde_json::json!({"base_url": base_url, "token": token}),
        );
        settings
    }

    #[test]
    fn reminders_on_without_a_traccia_url_and_token_is_refused_and_not_saved() {
        let shared = RwLock::new(Settings::default());
        let mut no_section = command_mode(true, "LCtrl+Shift");
        no_section.command.reminders = true;
        for requested in [
            no_section,
            reminders("", "test-token"),
            reminders("https://traccia.example.ts.net", " "),
        ] {
            let error = save_form_with(
                &shared,
                requested,
                |_| panic!("reminders without a connection persisted"),
                |_| panic!("reminders without a connection applied"),
            )
            .unwrap_err();
            assert!(error.contains("Traccia URL and token"), "{error}");
        }
        assert!(!shared.read().unwrap().command.reminders);
        save_form_with(
            &shared,
            reminders("https://traccia.example.ts.net", "test-token"),
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap();
        assert!(shared.read().unwrap().command.reminders);
    }

    #[test]
    fn the_traccia_url_is_saved_trimmed_without_a_trailing_slash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let shared = RwLock::new(Settings::default());
        save_form_with(
            &shared,
            reminders("  https://traccia.example.ts.net/  ", "test-token"),
            |value| settings::save(&path, value),
            |_| Ok(()),
        )
        .unwrap();
        let saved = settings::load(&path).unwrap();
        assert_eq!(
            saved.providers["traccia"]["base_url"],
            "https://traccia.example.ts.net"
        );
        assert_eq!(saved.providers["traccia"]["token"], "test-token");
        assert_eq!(
            shared.read().unwrap().providers["traccia"]["base_url"],
            "https://traccia.example.ts.net"
        );
        // Not http(s): refused even with reminders off, so it is never stored.
        let mut bad = reminders("traccia.example.ts.net", "test-token");
        bad.command.reminders = false;
        let error = save_form_with(&shared, bad, |_| panic!("a bad URL persisted"), |_| Ok(()))
            .unwrap_err();
        assert!(error.contains("http:// or https://"), "{error}");
    }

    #[test]
    fn only_a_save_that_changes_the_traccia_settings_checks_them() {
        // Hand-edited or written by another tool, and already on disk.
        let stored = reminders("traccia.example.ts.net", "");
        let shared = RwLock::new(stored.clone());
        select_provider_with(&shared, "xai", |_| Ok(())).unwrap();
        // The tray flyout saves the whole settings with one toggle changed.
        let mut flyout = shared.read().unwrap().clone();
        flyout.auto_send = !flyout.auto_send;
        save_form_with(&shared, flyout, |_| Ok(()), |_| Ok(())).unwrap();
        let mut edited = shared.read().unwrap().clone();
        edited.providers.insert(
            "traccia".into(),
            serde_json::json!({"base_url": "ftp://traccia.example.ts.net", "token": "test-token"}),
        );
        assert!(save_form_with(&shared, edited, |_| panic!("persisted"), |_| Ok(())).is_err());
        let mut off = shared.read().unwrap().clone();
        off.command.reminders = false;
        save_form_with(&shared, off, |_| Ok(()), |_| Ok(())).unwrap();
        let mut on = shared.read().unwrap().clone();
        on.command.reminders = true;
        assert!(save_form_with(&shared, on, |_| panic!("persisted"), |_| Ok(())).is_err());
    }

    #[test]
    fn warning_shape_is_documented_json() {
        assert_eq!(
            serde_json::to_value(SaveResult { warning: None }).unwrap(),
            serde_json::json!({"warning": null})
        );
    }
}
