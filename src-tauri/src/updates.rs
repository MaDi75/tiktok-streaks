// TrayHub client — by MaDi75
// Copyright (c) 2026 MaDi75. All rights reserved.
//
// Обновления через GitHub Releases — общий модуль программ MaDi75 (копируется как есть).
// Пакет проверяется подписью из tauri.conf.json — чужой файл не установится.
//
// Пункт меню «update» (и `--hub=update`): есть обновление — ставим, нет — проверяем.
// `--hub=update-check` — только проверить (так TrayHub проверяет все программы разом).

#![allow(dead_code)]

use std::sync::Mutex;
use std::time::Duration;
use tauri::AppHandle;
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Clone, PartialEq, Debug)]
pub enum State {
    Idle,
    Checking,
    Latest,
    Available(String),
    Installing,
    Failed(String),
}

static STATE: Mutex<State> = Mutex::new(State::Idle);
static PENDING: Mutex<Option<Update>> = Mutex::new(None);
static ON_CHANGE: Mutex<Option<fn(&AppHandle)>> = Mutex::new(None);

pub fn state() -> State {
    STATE.lock().unwrap().clone()
}

fn set(app: &AppHandle, s: State) {
    *STATE.lock().unwrap() = s;
    if let Some(f) = *ON_CHANGE.lock().unwrap() {
        let h = app.clone();
        let _ = app.run_on_main_thread(move || f(&h));
    }
}

/// Надпись и доступность пункта меню.
pub fn menu_label() -> (String, bool) {
    match state() {
        State::Idle => ("Проверить обновления".into(), true),
        State::Checking => ("Проверяю обновления…".into(), false),
        State::Latest => ("Установлена последняя версия ✓".into(), true),
        State::Available(v) => (format!("Обновить до {v}"), true),
        State::Installing => ("Устанавливаю обновление…".into(), false),
        State::Failed(_) => ("Проверить обновления (не удалось)".into(), true),
    }
}

/// Строка «требует внимания» для TrayHub.
pub fn attention() -> Option<String> {
    match state() {
        State::Available(v) => Some(format!("Доступно обновление {v}")),
        _ => None,
    }
}

/// Проверить обновления в фоне.
pub fn check(app: &AppHandle) {
    if matches!(state(), State::Checking | State::Installing) {
        return;
    }
    set(app, State::Checking);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let r = match app.updater() {
            Ok(u) => u.check().await.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match r {
            Ok(Some(upd)) => {
                let v = upd.version.clone();
                *PENDING.lock().unwrap() = Some(upd);
                set(&app, State::Available(v));
            }
            Ok(None) => {
                set(&app, State::Latest);
                // «Последняя версия ✓» висит минуту, потом пункт снова «Проверить обновления».
                tokio_sleep(Duration::from_secs(60)).await;
                if state() == State::Latest {
                    set(&app, State::Idle);
                }
            }
            Err(e) => set(&app, State::Failed(format!("Не удалось проверить обновления: {e}"))),
        }
    });
}

/// Скачать и поставить найденное обновление; программа перезапустится.
pub fn install(app: &AppHandle) {
    let Some(upd) = PENDING.lock().unwrap().take() else {
        check(app);
        return;
    };
    let v = upd.version.clone();
    set(app, State::Installing);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match upd.download_and_install(|_, _| {}, || {}).await {
            Ok(()) => app.restart(),
            Err(e) => {
                set(&app, State::Failed(format!("Не удалось установить обновление {v}: {e}")));
            }
        }
    });
}

/// Пункт меню «update»: есть обновление — ставим, нет — проверяем.
pub fn menu_action(app: &AppHandle) {
    match state() {
        State::Available(_) => install(app),
        _ => check(app),
    }
}

/// Обработать общие пункты меню. Возвращает true, если пункт был про обновления.
pub fn handle(app: &AppHandle, id: &str) -> bool {
    match id {
        "update" => menu_action(app),
        "update-check" => check(app),
        _ => return false,
    }
    true
}

/// Запуск: `on_change` вызывается в главном потоке, когда меняется состояние (обновить меню).
/// Проверка — через 30 секунд после запуска и дальше раз в 6 часов.
pub fn start(app: &AppHandle, on_change: fn(&AppHandle)) {
    *ON_CHANGE.lock().unwrap() = Some(on_change);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        loop {
            if matches!(state(), State::Idle | State::Latest | State::Failed(_)) {
                check(&app);
            }
            std::thread::sleep(Duration::from_secs(6 * 3600));
        }
    });
}

async fn tokio_sleep(d: Duration) {
    // Без прямой зависимости от tokio: ждём в пуле блокирующих задач.
    let _ = tauri::async_runtime::spawn_blocking(move || std::thread::sleep(d)).await;
}
