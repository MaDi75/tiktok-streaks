// TrayHub client — by MaDi75
// Copyright (c) 2026 MaDi75. All rights reserved.
//
// Связь с TrayHub — общим значком в трее для всех программ MaDi75.
// Этот файл одинаковый во всех программах: копируется как есть (см. TrayHub/docs/CONNECT.md).
//
// Протокол v1:
//   %APPDATA%\TrayHub\alive           — хаб жив (обновляется каждые 2 с) → свой значок прячем
//   %APPDATA%\TrayHub\apps\<id>.json  — наше меню и статус, хаб показывает их у себя
//   %APPDATA%\TrayHub\apps\<id>.png   — наша иконка для меню хаба
//   поле "attention" в JSON           — «требует внимания»: точка на значке хаба и строка в его меню
//   <exe> --hub=<пункт>               — в хабе нажали пункт нашего меню
//                                       (приходит в single-instance; если программа не запущена — в args)

#![allow(dead_code)]

use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tauri::AppHandle;

pub const PROTOCOL: u32 = 1;
/// Хаб обновляет `alive` каждые 2 с; дольше 6 с тишины — хаба нет.
const ALIVE_FOR: Duration = Duration::from_secs(6);
/// После своего запуска ждём хаб столько, пока он сам стартует вместе с Windows.
const STARTUP_GRACE: Duration = Duration::from_secs(20);

/// Пункт меню. Сериализуется в JSON, который читает хаб.
#[derive(Serialize, Clone, PartialEq, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Item {
    Action { id: String, label: String, enabled: bool },
    Check { id: String, label: String, checked: bool, enabled: bool },
    Info { label: String },
    Sep,
    Sub { label: String, items: Vec<Item> },
}

impl Item {
    pub fn action(id: &str, label: impl Into<String>) -> Self {
        Item::Action { id: id.into(), label: label.into(), enabled: true }
    }
    pub fn check(id: &str, label: impl Into<String>, checked: bool) -> Self {
        Item::Check { id: id.into(), label: label.into(), checked, enabled: true }
    }
    pub fn info(label: impl Into<String>) -> Self {
        Item::Info { label: label.into() }
    }
    pub fn sub(label: impl Into<String>, items: Vec<Item>) -> Self {
        Item::Sub { label: label.into(), items }
    }
    /// Сделать пункт неактивным (или активным).
    pub fn enabled(mut self, on: bool) -> Self {
        match &mut self {
            Item::Action { enabled, .. } | Item::Check { enabled, .. } => *enabled = on,
            _ => {}
        }
        self
    }
}

#[derive(Serialize)]
struct Entry<'a> {
    protocol: u32,
    id: &'a str,
    name: &'a str,
    exe: String,
    pid: u32,
    status: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    attention: Option<&'a str>,
    items: &'a [Item],
}

static LAST: Mutex<String> = Mutex::new(String::new());
static HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("TrayHub")
}

fn apps_dir() -> PathBuf {
    dir().join("apps")
}

fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Опубликовать (или обновить) своё меню в хабе. Пишет на диск, только если что-то поменялось.
pub fn publish(id: &str, name: &str, status: &str, items: &[Item]) {
    publish_full(id, name, status, None, items);
}

/// То же, плюс «требует внимания» (например, «Доступно обновление 1.2.0» или «нет связи»):
/// на значке хаба появится точка, а в его меню — строка с этим текстом.
pub fn publish_full(id: &str, name: &str, status: &str, attention: Option<&str>, items: &[Item]) {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let attention = attention.map(str::trim).filter(|s| !s.is_empty());
    let entry = Entry { protocol: PROTOCOL, id, name, exe, pid: std::process::id(), status, attention, items };
    let Ok(json) = serde_json::to_string_pretty(&entry) else { return };
    let mut last = LAST.lock().unwrap();
    if *last == json {
        return;
    }
    if write_atomic(&apps_dir().join(format!("{id}.json")), json.as_bytes()).is_ok() {
        *last = json;
    }
}

/// Убрать себя из хаба (например, в скрытом режиме).
pub fn withdraw(id: &str) {
    let _ = std::fs::remove_file(apps_dir().join(format!("{id}.json")));
    LAST.lock().unwrap().clear();
}

/// Положить свою иконку (PNG) для меню хаба.
pub fn put_icon(id: &str, png: &[u8]) {
    let path = apps_dir().join(format!("{id}.png"));
    if std::fs::read(&path).map(|b| b == png).unwrap_or(false) {
        return;
    }
    let _ = write_atomic(&path, png);
}

/// Хаб сейчас запущен и просит прятать значки.
pub fn alive() -> bool {
    std::fs::metadata(dir().join("alive"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < ALIVE_FOR)
}

/// Хаб работал до выключения ПК — скорее всего, сейчас стартует вместе с Windows.
fn expected() -> bool {
    dir().join("alive").exists()
}

/// Пункт меню, который нажали в хабе: аргумент `--hub=<id>`.
pub fn action<S: AsRef<str>>(args: &[S]) -> Option<String> {
    args.iter().find_map(|a| a.as_ref().strip_prefix("--hub=").map(str::to_string)).filter(|s| !s.is_empty())
}

/// Прятать ли сейчас свой значок в трее.
pub fn tray_hidden() -> bool {
    HIDDEN.load(Ordering::SeqCst)
}

/// Начать следить за хабом. `apply(app, hidden)` вызывается в главном потоке,
/// когда значок нужно спрятать или вернуть. Вызывать до создания значка в трее.
pub fn watch(app: &AppHandle, apply: fn(&AppHandle, bool)) {
    let started = Instant::now();
    let want = |started: Instant| alive() || (started.elapsed() < STARTUP_GRACE && expected());
    HIDDEN.store(want(started), Ordering::SeqCst);
    let app = app.clone();
    let mut last = SystemTime::now();
    let mut resumed_at: Option<Instant> = None;
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        // После сна ПК «пульс» хаба устарел, но сам хаб сейчас проснётся — не мигаем значком.
        let now = SystemTime::now();
        if now.duration_since(last).map_or(true, |gap| gap > Duration::from_secs(5)) {
            resumed_at = Some(Instant::now());
        }
        last = now;
        let waking = resumed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
        let hidden = want(started) || (waking && HIDDEN.load(Ordering::SeqCst));
        if HIDDEN.swap(hidden, Ordering::SeqCst) != hidden {
            let h = app.clone();
            if app.run_on_main_thread(move || apply(&h, hidden)).is_err() {
                return;
            }
        }
    });
}
