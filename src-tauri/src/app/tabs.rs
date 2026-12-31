//! In-window tabs (Windows custom title bar apps): the first tab is the
//! window's own webview, further tabs are child webviews of the same window
//! stacked below the tab strip, so switching tabs only shows/hides them.
//! The strip itself lives in the main webview (injected `tabs.js`), which
//! is why it stays visible above every child tab's content area.

use std::sync::Mutex;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow};

pub const TAB_STRIP_HEIGHT: f64 = 36.0;
const MAIN_TAB_LABEL: &str = "pake";
const DEFAULT_TAB_URL: &str = "https://github.com/";

#[derive(Clone, Debug, serde::Serialize)]
pub struct TabInfo {
    pub label: String,
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct TabsSnapshot {
    pub tabs: Vec<TabInfo>,
    pub active: usize,
}

struct TabsInner {
    tabs: Vec<TabInfo>,
    active: usize,
    /// Height of whatever sits above the tab strip (site header in merged
    /// mode); reported by the injected script, used for child layout.
    top_offset: f64,
    next_id: u64,
}

pub struct TabsState(Mutex<TabsInner>);

impl TabsState {
    pub fn new(url: String) -> Self {
        Self(Mutex::new(TabsInner {
            tabs: vec![TabInfo {
                label: MAIN_TAB_LABEL.to_string(),
                title: String::new(),
                url,
            }],
            active: 0,
            top_offset: 62.0,
            next_id: 1,
        }))
    }

    fn snapshot(&self) -> TabsSnapshot {
        let inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        TabsSnapshot {
            tabs: inner.tabs.clone(),
            active: inner.active,
        }
    }

    fn set_title(&self, label: &str, title: String) {
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tab) = inner.tabs.iter_mut().find(|t| t.label == label) {
            tab.title = title;
        }
    }
}

fn content_rect(
    window: &WebviewWindow,
    top_offset: f64,
) -> (tauri::LogicalPosition<f64>, tauri::LogicalSize<f64>) {
    let size = window.inner_size().unwrap_or_default();
    let scale = window.scale_factor().unwrap_or(1.0);
    let width = f64::from(size.width) / scale;
    let height = f64::from(size.height) / scale;
    let y = top_offset + TAB_STRIP_HEIGHT;
    (
        tauri::LogicalPosition::new(0.0, y),
        tauri::LogicalSize::new(width.max(1.0), (height - y).max(120.0)),
    )
}

/// Show the active child tab (or the main webview when the first tab is
/// active) and hide the rest, sized to the area below the tab strip.
pub fn layout_children(app: &AppHandle) {
    let Some(state) = app.try_state::<TabsState>() else {
        return;
    };
    let (labels, active, top_offset) = {
        let inner = state.0.lock().unwrap_or_else(|e| e.into_inner());
        (
            inner
                .tabs
                .iter()
                .map(|t| t.label.clone())
                .collect::<Vec<_>>(),
            inner.active,
            inner.top_offset,
        )
    };
    let Some(window) = app.get_webview_window(MAIN_TAB_LABEL) else {
        return;
    };
    let (position, size) = content_rect(&window, top_offset);
    for (index, label) in labels.iter().enumerate() {
        if label == MAIN_TAB_LABEL {
            continue;
        }
        let Some(child) = app.get_webview(label) else {
            continue;
        };
        if index == active {
            let _ = child.set_position(position);
            let _ = child.set_size(size);
            let _ = child.show();
        } else {
            let _ = child.hide();
        }
    }
}

#[tauri::command]
pub fn get_tabs(state: tauri::State<'_, TabsState>) -> TabsSnapshot {
    state.snapshot()
}

#[tauri::command]
pub fn tabs_set_offset(app: AppHandle, state: tauri::State<'_, TabsState>, top: f64) {
    let changed = {
        let mut inner = state.0.lock().unwrap_or_else(|e| e.into_inner());
        if (inner.top_offset - top).abs() > 0.5 && top > 0.0 {
            inner.top_offset = top;
            true
        } else {
            false
        }
    };
    if changed {
        layout_children(&app);
    }
}

#[tauri::command]
pub fn open_tab(
    app: AppHandle,
    state: tauri::State<'_, TabsState>,
    url: Option<String>,
) -> Result<TabsSnapshot, String> {
    let target = match url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => tauri::Url::parse(value).map_err(|e| e.to_string())?,
        None => tauri::Url::parse(DEFAULT_TAB_URL).map_err(|e| e.to_string())?,
    };
    let Some(window) = app.get_webview_window(MAIN_TAB_LABEL) else {
        return Err("main window not found".to_string());
    };
    let Some(raw_window) = app.get_window(MAIN_TAB_LABEL) else {
        return Err("main window handle not found".to_string());
    };
    let (label, top_offset) = {
        let mut inner = state.0.lock().unwrap_or_else(|e| e.into_inner());
        let label = format!("pake-tab-{}", inner.next_id);
        inner.next_id += 1;
        (label, inner.top_offset)
    };
    let (position, size) = content_rect(&window, top_offset);
    let app_for_title = app.clone();
    let label_for_title = label.clone();
    let builder = tauri::webview::WebviewBuilder::new(
        &label,
        WebviewUrl::External(target.clone()),
    )
    .initialization_script(crate::app::page_request::bridge_script())
    .on_document_title_changed(move |_webview, title| {
        if let Some(tracked) = app_for_title.try_state::<TabsState>() {
            tracked.set_title(&label_for_title, title);
        }
    });
    raw_window
        .add_child(builder, position, size)
        .map_err(|e| e.to_string())?;
    {
        let mut inner = state.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.tabs.push(TabInfo {
            label,
            title: "New Tab".to_string(),
            url: target.to_string(),
        });
        inner.active = inner.tabs.len() - 1;
    }
    layout_children(&app);
    Ok(state.snapshot())
}

#[tauri::command]
pub fn activate_tab(
    app: AppHandle,
    state: tauri::State<'_, TabsState>,
    index: usize,
) -> TabsSnapshot {
    {
        let mut inner = state.0.lock().unwrap_or_else(|e| e.into_inner());
        if index < inner.tabs.len() {
            inner.active = index;
        }
    }
    layout_children(&app);
    state.snapshot()
}

#[tauri::command]
pub fn close_tab(
    app: AppHandle,
    state: tauri::State<'_, TabsState>,
    index: usize,
) -> TabsSnapshot {
    // The first tab hosts the strip itself, so it cannot be closed; with
    // one tab left there is also nothing to close.
    let closed_label = {
        let mut inner = state.0.lock().unwrap_or_else(|e| e.into_inner());
        if index == 0 || index >= inner.tabs.len() || inner.tabs.len() <= 1 {
            None
        } else {
            let tab = inner.tabs.remove(index);
            if inner.active >= inner.tabs.len() {
                inner.active = inner.tabs.len() - 1;
            } else if index < inner.active {
                inner.active -= 1;
            }
            Some(tab.label)
        }
    };
    if let Some(label) = closed_label {
        if let Some(child) = app.get_webview(&label) {
            let _ = child.close();
        }
    }
    layout_children(&app);
    state.snapshot()
}
