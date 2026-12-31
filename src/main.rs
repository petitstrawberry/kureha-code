use kureha_code::{
    explorer::{self, Explorer, Listing, Row},
    files, search,
    workspace::{Bindings, DocumentId, TabId, Workspace},
};
use scarlet_ui::{
    Event, KeyCode, MenuBarModel, MenuEntry, MenuItemModel, PlatformWindow, WindowContext,
    WindowId,
    clipboard::{ClipboardHandle, TextClipboard},
    file_dialog::{FileDialog, FileDialogHandle, FileDialogMode, FileDialogOutcome},
    generate_state_id, hstack, if_view,
    prelude::*,
    scenes, vstack,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};
mod controls;
mod editing_ui;
mod environment_ui;
mod extension_ui;
mod external_files;
mod git_diff_view;
mod git_ui;
mod groups;
mod hover;
mod language;
mod location_history;
mod markdown_ui;
mod markdown_view;
mod messages;
mod navigation_ui;
mod popup;
mod preferences;
mod preview;
mod project_ui;
mod settings_ui;
mod sidebar_ui;
mod tab_drag;
mod terminal_ui;
mod theme_settings;
mod ui;
mod window_chrome;

#[derive(Clone, Copy)]
enum DialogPurpose {
    Open,
    OpenFolder,
    Save(DocumentId),
}

#[derive(Clone)]
enum FileOperation {
    Open { group: usize },
    Save { id: DocumentId, revision: u64 },
}

enum Completion {
    Open(PathBuf, String),
    Image(PathBuf, kureha_code::media::ImageAsset),
    Save(PathBuf, Arc<str>),
}

type JobResult = std::result::Result<Completion, String>;

struct FileJob {
    operation: FileOperation,
    receiver: mpsc::Receiver<JobResult>,
}

struct TreeJob {
    generation: u64,
    root: bool,
    path: PathBuf,
    receiver: mpsc::Receiver<std::result::Result<(PathBuf, Listing), String>>,
}

#[derive(Default)]
struct CloseRequest {
    tab: Option<TabId>,
    target: Option<DocumentId>,
    discarded: BTreeSet<DocumentId>,
}

#[derive(Clone, Copy)]
struct ClipboardTarget {
    id: DocumentId,
    generation: u64,
    navigation: u64,
    selection: TextSelection,
}

enum ClipboardJob {
    TextCopy {
        handle: ClipboardHandle<()>,
    },
    TerminalCopy {
        handle: ClipboardHandle<()>,
    },
    TerminalPaste {
        handle: ClipboardHandle<Option<String>>,
        target: terminal_ui::PasteTarget,
    },
    Copy {
        handle: ClipboardHandle<()>,
        cut: bool,
        range: std::ops::Range<usize>,
        target: ClipboardTarget,
    },
    Paste {
        handle: ClipboardHandle<Option<String>>,
        target: ClipboardTarget,
    },
}

#[derive(Default)]
struct Runtime {
    extensions: extension_ui::State,
    external_files: external_files::Watcher,
    environment: environment_ui::State,
    git: git_ui::State,
    window_drag_requested: bool,
    pace: kureha_code::pulse::Pace,
    /// The timer of the next look, and when it is due.
    next_look: Option<(Instant, TimerHandle)>,
    terminal_return_focus: Option<u64>,
    history: location_history::History,
    markdown: markdown_ui::Previews,
    image_zoom: BTreeMap<(DocumentId, usize), f32>,
    workspace: Workspace,
    explorer: Explorer,
    owner: Option<WindowId>,
    dialog: Option<(DialogPurpose, FileDialogHandle)>,
    job: Option<FileJob>,
    tree_jobs: Vec<TreeJob>,
    close: Option<CloseRequest>,
    title: String,
    clipboard: Option<TextClipboard>,
    clipboard_error: Option<String>,
    clipboard_job: Option<ClipboardJob>,
    menu_actions: Vec<fn(&App)>,
    language: language::Service,
    minimap: kureha_code::minimap::MinimapCache,
    pane_bindings: BTreeMap<(DocumentId, usize), Bindings>,
    group_tabs: Vec<Vec<TabId>>,
    settings_tab: Option<TabId>,
    deferred_preferences: Option<(kureha_code::theme::Theme, preferences::Preferences)>,
    save_all: Vec<DocumentId>,
    /// Files and folders dropped on the window, and whether each is a folder.
    dropped: std::collections::VecDeque<(PathBuf, bool)>,
}

#[derive(Clone)]
struct App {
    tab_drag: tab_drag::DragState,
    nav: navigation_ui::Navigation,
    project: project_ui::ProjectSearch,
    git_panel: git_ui::Panel,
    messages: messages::Messages,
    /// Which view the sidebar shows (search, when open, is shown over it).
    sidebar: State<sidebar_ui::Sidebar>,
    extensions_view: sidebar_ui::ExtensionsView,
    editor_font: Option<FontStack>,
    theme: State<kureha_code::theme::Theme>,
    theme_settings: Arc<Mutex<Option<theme_settings::Watcher>>>,
    preferences: State<preferences::Preferences>,
    settings_ui: settings_ui::Settings,
    workbench_focus: State<bool>,
    minimap_visible: State<bool>,
    panel_visible: State<bool>,
    panel_fraction: State<f32>,
    terminal: terminal_ui::Panel,
    panes: State<Vec<Option<TabId>>>,
    pane_layout: State<groups::PaneLayout>,
    focused_group: State<usize>,
    chrome: State<u64>,
    syntax_revision: State<u64>,
    markdown_revision: State<u64>,
    status: State<String>,
    position: State<String>,
    language_status: State<String>,
    /// The branch and change count of the open folder's repository.
    git_status: State<String>,
    language_anchor: State<Point>,
    caret_rect: State<Rect>,
    inactive_caret_rect: State<Rect>,
    tree_rows: State<Vec<Row>>,
    tree_selected: State<Option<usize>>,
    /// The document that closing asks about.
    confirming: State<Option<String>>,
    find_open: State<bool>,
    query: State<String>,
    replacement: State<String>,
    search_status: State<String>,
    find_options: State<search::Options>,
    runtime: Arc<Mutex<Runtime>>,
    navigation: Arc<AtomicU64>,
}

impl App {
    #[cfg(test)]
    fn with_document() -> Self {
        let app = Self::new();
        app.new_document();
        app
    }

    #[cfg(test)]
    fn document_id(&self) -> DocumentId {
        self.active_id().expect("test requires an open document")
    }

    fn close_active(&self) {
        if let Some(tab) = self.group_id(self.focused_group.get()) {
            self.request_close(Some(tab));
        }
    }

    fn save_as(&self) {
        if let Some(id) = self.active_id() {
            self.picker(DialogPurpose::Save(id));
        }
    }

    fn new() -> Self {
        let mut runtime = Runtime::default();
        runtime.group_tabs = vec![Vec::new()];
        let panes = State::new(generate_state_id(), vec![None]);
        let focused_group = State::new(generate_state_id(), 0);
        let navigation = Arc::new(AtomicU64::new(0));
        for state in [&panes as &dyn Listenable, &focused_group] {
            let changed = navigation.clone();
            state.subscribe_any(Arc::new(move || {
                changed.fetch_add(1, Ordering::Relaxed);
            }));
        }

        let app = Self {
            tab_drag: Default::default(),
            nav: navigation_ui::Navigation::new(),
            project: project_ui::ProjectSearch::new(),
            git_panel: git_ui::Panel::new(),
            messages: messages::Messages::new(),
            sidebar: State::new(generate_state_id(), Default::default()),
            extensions_view: sidebar_ui::ExtensionsView::new(),
            editor_font: kureha_code::fonts::editor_stack(),
            theme: State::new(generate_state_id(), kureha_code::theme::Theme::default()),
            theme_settings: Arc::new(Mutex::new(None)),
            preferences: State::new(generate_state_id(), Default::default()),
            settings_ui: settings_ui::Settings::new(),
            workbench_focus: State::new(generate_state_id(), true),
            minimap_visible: State::new(generate_state_id(), true),
            panel_visible: State::new(generate_state_id(), false),
            panel_fraction: State::new(generate_state_id(), 0.70),
            terminal: terminal_ui::Panel::new(),
            language_status: State::new(generate_state_id(), String::new()),
            git_status: State::new(generate_state_id(), String::new()),
            language_anchor: State::new(generate_state_id(), Point::new(60.0, 30.0)),
            caret_rect: State::new(generate_state_id(), Rect::from_xywh(60.0, 10.0, 1.0, 20.0)),
            inactive_caret_rect: State::new(generate_state_id(), Rect::zero()),
            panes,
            pane_layout: State::new(generate_state_id(), groups::PaneLayout::Leaf(0)),
            focused_group,
            navigation,
            chrome: State::new(generate_state_id(), 0),
            syntax_revision: State::new(generate_state_id(), 0),
            markdown_revision: State::new(generate_state_id(), 0),
            status: State::new(generate_state_id(), String::new()),
            position: State::new(generate_state_id(), String::new()),
            tree_rows: State::initial(generate_state_id()),
            tree_selected: State::initial(generate_state_id()),
            confirming: State::new(generate_state_id(), None),
            find_open: State::new(generate_state_id(), false),
            query: State::new(generate_state_id(), String::new()),
            replacement: State::new(generate_state_id(), String::new()),
            search_status: State::new(generate_state_id(), "Literal search · Match case".into()),
            find_options: State::new(generate_state_id(), search::Options::default()),
            runtime: Arc::new(Mutex::new(runtime)),
        };
        app.messages.follow(&app.status);
        app
    }

    fn set_theme(&self, theme: kureha_code::theme::Theme) {
        if self.nav.is_open() {
            self.close_navigation();
        }
        self.apply_theme(theme);
    }

    fn apply_theme(&self, theme: kureha_code::theme::Theme) {
        for session in self.terminal.sessions() {
            session.terminal.set_palette(theme.terminal_palette());
        }
        self.settings_ui.sync_font_size(theme.editor_font_size());
        self.theme.set(theme.clone());
        kureha_code::syntax::set_theme(theme);
        self.runtime.lock().unwrap().minimap.clear();
        self.changed();
    }

    fn document_font(&self) -> Option<FontStack> {
        self.theme
            .get()
            .editor_font()
            .or_else(|| self.editor_font.clone())
    }

    fn toggle_word_wrap(&self) {
        self.change_preferences(preferences::Change::WordWrap(
            !self.preferences.get().word_wrap,
        ));
    }

    fn toggle_minimap(&self) {
        self.minimap_visible.update(|shown| *shown = !*shown);
        self.change_preferences(preferences::Change::Minimap(self.minimap_visible.get()));
    }

    fn changed(&self) {
        self.chrome.update(|value| *value = value.wrapping_add(1));
    }

    fn invalidate_clipboard(&self) {
        self.navigation.fetch_add(1, Ordering::Relaxed);
    }

    fn active_id(&self) -> Option<DocumentId> {
        self.group_document(self.focused_group.get())
    }

    fn window_title(&self) -> String {
        let Some(id) = self.active_id() else {
            return env!("APP_NAME").into();
        };
        let rt = self.runtime.lock().unwrap();
        let doc = rt.workspace.get(id).unwrap();
        format!(
            "{}{} — {}",
            if doc.editor.dirty() { "● " } else { "" },
            doc.name(),
            env!("APP_NAME")
        )
    }

    fn bindings(&self, id: DocumentId) -> Option<Bindings> {
        self.bindings_for(id, self.focused_group.get())
    }

    fn blocked(&self) -> bool {
        let rt = self.runtime.lock().unwrap();
        rt.dialog.is_some() || rt.close.is_some()
    }

    fn editable(&self, id: DocumentId) -> bool {
        let rt = self.runtime.lock().unwrap();
        rt.dialog.is_none()
            && rt.close.is_none()
            && rt.workspace.get(id).is_some_and(|doc| doc.image.is_none())
            && !self
                .group_id(self.focused_group.get())
                .is_some_and(|tab| rt.markdown.tabs.contains_key(&tab))
            && !matches!(rt.job.as_ref().map(|job| &job.operation), Some(FileOperation::Save { id: saving, .. }) if *saving == id)
    }

    fn sync_editor(&self, id: DocumentId) {
        let snapshot = {
            let mut rt = self.runtime.lock().unwrap();
            rt.workspace.get_mut(id).map(|doc| {
                (
                    doc.editor.document.clone(),
                    doc.editor.selection,
                    doc.editor.take_view_delta(),
                )
            })
        };
        if let Some((document, selection, delta)) = snapshot {
            if let Some(delta) = delta {
                for group in self
                    .pane_order()
                    .into_iter()
                    .filter(|g| *g != self.focused_group.get())
                {
                    if let Some(other) = self.bindings_for(id, group) {
                        other
                            .selection
                            .set(kureha_code::editor::transform_selection(
                                &delta,
                                other.selection.get(),
                            ));
                    }
                }
            }
            let Some(bindings) = self.bindings(id) else {
                return;
            };
            bindings.document.set(document);
            bindings.selection.set(selection);
        }
    }

    fn edit(&self, id: DocumentId, delta: &EditDelta) {
        if !self.editable(id) {
            self.sync_editor(id);
            return;
        }
        let changed = {
            let mut rt = self.runtime.lock().unwrap();
            let Some(doc) = rt.workspace.get_mut(id) else {
                return;
            };
            let dirty = doc.editor.dirty();
            doc.editor.edit(delta);
            dirty != doc.editor.dirty()
        };
        self.sync_editor(id);
        if changed {
            self.changed();
        }
    }

    fn undo(&self, redo: bool) {
        let Some(id) = self.active_id() else {
            return;
        };
        if !self.editable(id) {
            return;
        }
        let selection = self.bindings(id).unwrap().selection.get();
        {
            let mut rt = self.runtime.lock().unwrap();
            let doc = rt.workspace.get_mut(id).unwrap();
            doc.editor.moved(selection);
            doc.editor.undo(redo);
        }
        self.sync_editor(id);
        self.changed();
    }

    fn select_all(&self) {
        if self.terminal_focused() {
            return;
        }
        let Some(id) = self.active_id() else {
            return;
        };
        if !self.editable(id) {
            return;
        }
        let bindings = self.bindings(id).unwrap();
        let selection = {
            let mut rt = self.runtime.lock().unwrap();
            let doc = rt.workspace.get_mut(id).unwrap();
            let selection = TextSelection {
                anchor: TextPosition::new(0),
                caret: TextPosition::new(doc.editor.document.len()),
            };
            doc.editor.moved(selection);
            selection
        };
        bindings.selection.set(selection);
    }

    fn activate(&self, id: TabId) {
        if self.blocked() {
            return;
        }
        if self.active_id() != Some(id)
            && self.runtime.lock().unwrap().document_for_tab(id).is_some()
        {
            self.remember_location();
        }
        self.activate_unchecked(id);
    }

    fn activate_unchecked(&self, id: TabId) {
        let group = self.focused_group.get();
        let exists = {
            let mut rt = self.runtime.lock().unwrap();
            let exists = rt.settings_tab == Some(id)
                || rt.git.diffs.contains_key(&id)
                || rt.document_for_tab(id).is_some()
                || self.terminal.for_tab(id).is_some();
            if exists && !rt.group_tabs[group].contains(&id) {
                rt.group_tabs[group].push(id);
            }
            exists
        };
        if exists {
            self.set_group_id(group, id);
            self.focus_group_terminal(group);
        }
    }

    fn next_tab(&self, backwards: bool) {
        if self.blocked() {
            return;
        }
        let Some(id) = self.group_id(self.focused_group.get()) else {
            return;
        };
        let next = {
            let rt = self.runtime.lock().unwrap();
            let tabs = &rt.group_tabs[self.focused_group.get()];
            let count = tabs.len();
            if count == 0 {
                return;
            }
            tabs[(tabs.iter().position(|tab| *tab == id).unwrap_or(0)
                + if backwards { count - 1 } else { 1 })
                % count]
        };
        self.activate(next);
    }

    fn new_document(&self) {
        if self.blocked() {
            return;
        }
        self.remember_location();
        let id = self.runtime.lock().unwrap().workspace.new_document();
        self.activate_unchecked(id);
        self.changed();
    }

    fn remove_document(&self, id: DocumentId) {
        let mut panes = self.panes.get();
        {
            let mut rt = self.runtime.lock().unwrap();
            let remove: BTreeSet<_> = rt
                .markdown
                .tabs
                .iter()
                .filter_map(|(tab, p)| (p.document == id).then_some(*tab))
                .chain(std::iter::once(id))
                .collect();
            rt.workspace.remove(id);
            rt.history.remove(id);
            rt.image_zoom.retain(|(document, _), _| *document != id);
            rt.markdown.remove(id);
            rt.pane_bindings.retain(|(document, _), _| *document != id);
            for (group, tabs) in rt.group_tabs.iter_mut().enumerate() {
                let index = tabs
                    .iter()
                    .position(|tab| remove.contains(tab))
                    .unwrap_or(0);
                tabs.retain(|tab| !remove.contains(tab));
                if panes[group].is_some_and(|tab| remove.contains(&tab)) {
                    panes[group] = tabs.get(index.min(tabs.len().saturating_sub(1))).copied();
                }
            }
        }
        self.panes.set(panes.clone());
        let editors = self.pane_order();
        let keep_empty = editors
            .iter()
            .all(|g| panes[*g].is_none())
            .then(|| editors.first().copied())
            .flatten();
        let layout = self
            .pane_layout
            .get()
            .retain(&|g| panes[g].is_some() || Some(g) == keep_empty)
            .unwrap_or(groups::PaneLayout::Leaf(self.focused_group.get()));
        self.pane_layout.set(layout);
        if !self.group_exists(self.focused_group.get()) {
            self.focus_group(self.pane_order()[0]);
        }
        self.focus_group_terminal(self.focused_group.get());
        self.invalidate_clipboard();
        self.dismiss_language_panel();
        self.update_position();
        self.changed();
    }

    fn request_close(&self, tab: Option<TabId>) {
        if let Some(id) = tab {
            if self.close_settings_tab(id) {
                return;
            }
            if self.close_git_diff_tab(id) {
                return;
            }
            if self.close_terminal_tab(id) {
                return;
            }
            if self.close_shared_tab(id) {
                return;
            }
        }
        {
            let mut rt = self.runtime.lock().unwrap();
            if rt.close.is_some() {
                return;
            }
            if rt.job.is_some() || rt.dialog.is_some() {
                drop(rt);
                self.status
                    .set("Finish the file operation before closing".into());
                return;
            }
            rt.close = Some(CloseRequest {
                tab,
                ..CloseRequest::default()
            });
        }
        self.invalidate_clipboard();
        self.advance_close();
    }

    fn advance_close(&self) {
        let decision = {
            let mut rt = self.runtime.lock().unwrap();
            let Some(close) = &rt.close else {
                return;
            };
            let target = rt
                .workspace
                .documents
                .iter()
                .find(|doc| {
                    close
                        .tab
                        .is_none_or(|tab| rt.document_for_tab(tab) == Some(doc.id))
                        && doc.editor.dirty()
                        && !close.discarded.contains(&doc.id)
                })
                .map(|doc| (doc.id, doc.name()));
            if let Some((id, _)) = &target {
                rt.close.as_mut().unwrap().target = Some(*id);
            }
            target
        };
        if let Some((id, name)) = decision {
            if self.preview_tab(self.focused_group.get()).is_none() {
                self.activate_unchecked(id);
            }
            self.confirming.set(Some(name));
        } else {
            let close = self.runtime.lock().unwrap().close.take().unwrap();
            self.confirming.set(None);
            if let Some(tab) = close.tab {
                let id = self.runtime.lock().unwrap().document_for_tab(tab);
                if let Some(id) = id {
                    self.remove_document(id);
                }
                if self.group_id(self.focused_group.get()).is_none() {
                    // No editor is left to take the keys.
                    self.workbench_focus.set(true);
                }
            } else {
                dismiss_window("main");
            }
        }
    }

    fn cancel_close(&self) {
        {
            let mut rt = self.runtime.lock().unwrap();
            rt.close = None;
            rt.save_all.clear();
        }
        self.confirming.set(None);
    }

    /// Saves the document that closing asked about. The question comes back if
    /// it still has unsaved edits; a save that fails ends the closing.
    fn save_close(&self) {
        self.save();
        let started = {
            let rt = self.runtime.lock().unwrap();
            rt.job.is_some() || rt.dialog.is_some()
        };
        if !started {
            self.cancel_close();
        }
    }

    fn discard_close(&self) {
        let mut rt = self.runtime.lock().unwrap();
        if rt.job.is_some() || rt.dialog.is_some() {
            return;
        }
        if let Some(close) = rt.close.as_mut() {
            if let Some(id) = close.target {
                close.discarded.insert(id);
            }
        }
        drop(rt);
        self.advance_close();
    }

    fn picker(&self, purpose: DialogPurpose) {
        if let DialogPurpose::Save(id) = purpose {
            if self.is_image(id) {
                self.status
                    .set("This tab does not contain an editable text file".into());
                return;
            }
        }
        let (owner, path, name, root) = {
            let rt = self.runtime.lock().unwrap();
            if rt.job.is_some() || rt.dialog.is_some() {
                return;
            }
            if matches!(purpose, DialogPurpose::Open | DialogPurpose::OpenFolder)
                && rt.close.is_some()
            {
                return;
            }
            let Some(owner) = rt.owner else {
                return;
            };
            let doc = match purpose {
                DialogPurpose::Save(id) => rt.workspace.get(id),
                _ => None,
            };
            (
                owner,
                doc.and_then(|d| d.path.clone()),
                doc.map(|d| d.name()),
                rt.explorer.root.clone(),
            )
        };
        self.invalidate_clipboard();
        let mut dialog = FileDialog::new(match purpose {
            DialogPurpose::Open => FileDialogMode::Open,
            DialogPurpose::OpenFolder => FileDialogMode::OpenFolder,
            DialogPurpose::Save(_) => FileDialogMode::Save,
        });
        dialog.title = match purpose {
            DialogPurpose::Open => "Open File",
            DialogPurpose::OpenFolder => "Open Folder",
            DialogPurpose::Save(_) => "Save File",
        }
        .into();
        dialog.initial_directory = path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or(root)
            .filter(|p| p.is_absolute())
            .map(Into::into);
        if matches!(purpose, DialogPurpose::Save(_)) {
            dialog.default_name = Some(name.unwrap_or_else(|| "Untitled.txt".into()));
        }
        let handle = dialog.show(owner);
        self.runtime.lock().unwrap().dialog = Some((purpose, handle));
    }

    fn worker(&self, operation: FileOperation, job: impl FnOnce() -> JobResult + Send + 'static) {
        self.invalidate_clipboard();
        let (sender, receiver) = mpsc::channel();
        match thread::Builder::new()
            .name("kureha-file".into())
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let _wake = kureha_code::pulse::WakeOnDrop;
                let _ = sender.send(job());
            }) {
            Ok(_) => {
                self.runtime.lock().unwrap().job = Some(FileJob {
                    operation,
                    receiver,
                })
            }
            Err(error) => {
                self.runtime.lock().unwrap().save_all.clear();
                self.status
                    .set(format!("Could not start file operation: {error}"));
            }
        }
        self.changed();
    }

    fn open(&self, path: PathBuf) {
        if self.blocked() || self.runtime.lock().unwrap().job.is_some() {
            return;
        }
        self.status.set("Opening…".into());
        let group = self.focused_group.get();
        self.focus_group(group);
        self.worker(FileOperation::Open { group }, move || {
            let path = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
            if kureha_code::media::is_image(&path) {
                return kureha_code::media::read(&path).map(|image| Completion::Image(path, image));
            }
            files::read(&path)
                .map(|text| Completion::Open(path, text))
                .map_err(|e| e.to_string())
        });
    }

    fn save(&self) {
        let id = {
            let rt = self.runtime.lock().unwrap();
            rt.close.as_ref().and_then(|close| close.target)
        }
        .or_else(|| self.active_id());
        let Some(id) = id else {
            return;
        };
        let path = self
            .runtime
            .lock()
            .unwrap()
            .workspace
            .get(id)
            .and_then(|doc| doc.path.clone());
        if let Some(path) = path {
            // The close prompt saves through here too; it must not wait.
            let closing = self.runtime.lock().unwrap().close.is_some();
            if !closing && self.format_before_save(id, &path) {
                return;
            }
            self.save_to(id, path);
        } else {
            self.picker(DialogPurpose::Save(id));
        }
    }

    fn save_all(&self) {
        if self.blocked() || self.runtime.lock().unwrap().job.is_some() {
            return;
        }
        let ids = self
            .runtime
            .lock()
            .unwrap()
            .workspace
            .documents
            .iter()
            .rev()
            .filter(|doc| doc.editor.dirty())
            .map(|doc| doc.id)
            .collect();
        self.runtime.lock().unwrap().save_all = ids;
        self.save_next();
    }

    fn save_next(&self) {
        loop {
            let next = {
                let mut rt = self.runtime.lock().unwrap();
                let Some(id) = rt.save_all.pop() else {
                    return;
                };
                rt.workspace
                    .get(id)
                    .filter(|doc| doc.editor.dirty())
                    .map(|doc| (id, doc.path.clone()))
            };
            if let Some((id, path)) = next {
                if let Some(path) = path {
                    self.save_to(id, path);
                } else {
                    self.picker(DialogPurpose::Save(id));
                }
                break;
            }
        }
    }

    fn save_to(&self, id: DocumentId, path: PathBuf) {
        if self.is_image(id) {
            self.status
                .set("This tab does not contain an editable text file".into());
            return;
        }
        let (document, revision, crlf, original_path, disk_text) = {
            let rt = self.runtime.lock().unwrap();
            if rt.job.is_some() || rt.dialog.is_some() {
                return;
            }
            let Some(doc) = rt.workspace.get(id) else {
                return;
            };
            (
                doc.editor.document.clone(),
                doc.editor.revision(),
                doc.crlf,
                doc.path.clone(),
                doc.disk_text.clone(),
            )
        };
        self.status.set("Saving…".into());
        let runtime = self.runtime.clone();
        self.worker(FileOperation::Save { id, revision }, move || {
            let path = resolve_save_path(&path).map_err(|e| e.to_string())?;
            {
                let rt = runtime.lock().unwrap();
                if rt
                    .workspace
                    .find_path(&path)
                    .is_some_and(|other| other != id)
                {
                    return Err("That file is open in another tab; save to a different path".into());
                }
            }
            let same_destination = original_path.as_ref().is_some_and(|original| {
                original == &path
                    || resolve_save_path(original).is_ok_and(|resolved| resolved == path)
            });
            let expected = if same_destination {
                disk_text
            } else {
                match files::read(&path) {
                    Ok(text) => Some(Arc::from(text)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(e) => return Err(e.to_string()),
                }
            };
            let text = document.as_str();
            let saved: Arc<str> = if crlf {
                text.replace('\n', "\r\n").into()
            } else {
                Arc::from(text.as_ref())
            };
            files::save_checked(&path, &text, crlf, expected.as_deref())
                .map(|_| Completion::Save(path, saved))
                .map_err(|e| e.to_string())
        });
    }

    /// Opens what was dropped on the window, one after the other.
    fn open_dropped(&self, paths: Vec<PathBuf>) {
        let runtime = self.runtime.clone();
        thread::spawn(move || {
            let _wake = kureha_code::pulse::WakeOnDrop;
            let found: Vec<_> = paths
                .into_iter()
                .map(|path| {
                    let folder = path.is_dir();
                    (path, folder)
                })
                .collect();
            runtime.lock().unwrap().dropped.extend(found);
        });
    }

    fn poll_dropped(&self) {
        if self.blocked() {
            return;
        }
        let next = {
            let mut rt = self.runtime.lock().unwrap();
            if rt.job.is_some() {
                return;
            }
            rt.dropped.pop_front()
        };
        match next {
            Some((path, true)) => self.open_folder(path),
            Some((path, false)) => self.open(path),
            None => {}
        }
    }

    /// Puts `text` on the clipboard, whichever tab is active.
    fn copy_text(&self, text: String) {
        let mut rt = self.runtime.lock().unwrap();
        if rt.clipboard_job.is_some() {
            return;
        }
        if let Some(service) = rt.clipboard.clone() {
            rt.clipboard_job = Some(ClipboardJob::TextCopy {
                handle: service.write_text(text),
            });
        }
    }

    fn show_folder(&self) {
        self.picker(DialogPurpose::OpenFolder);
    }

    fn open_folder(&self, path: PathBuf) {
        if self.blocked() {
            return;
        }
        let generation = {
            let mut rt = self.runtime.lock().unwrap();
            if rt.tree_jobs.len() >= 4 {
                drop(rt);
                self.status
                    .set("Folder reads are pending; try again shortly".into());
                return;
            }
            rt.explorer.begin_root_request()
        };
        self.refresh_tree();
        self.status.set("Opening folder…".into());
        self.start_tree_job(path, generation, true);
    }

    fn start_tree_job(&self, path: PathBuf, generation: u64, root: bool) {
        let (sender, receiver) = mpsc::channel();
        let requested = path.clone();
        let started = thread::Builder::new()
            .name("kureha-explorer".into())
            .spawn(move || {
                let _wake = kureha_code::pulse::WakeOnDrop;
                let result = (|| {
                    let path = if root {
                        std::fs::canonicalize(requested)?
                    } else {
                        requested
                    };
                    explorer::scan(&path).map(|listing| (path, listing))
                })()
                .map_err(|error: std::io::Error| error.to_string());
                let _ = sender.send(result);
            });
        match started {
            Ok(_) => self.runtime.lock().unwrap().tree_jobs.push(TreeJob {
                path,
                generation,
                root,
                receiver,
            }),
            Err(error) => {
                self.runtime.lock().unwrap().explorer.complete(
                    generation,
                    &path,
                    Err(error.to_string()),
                );
                self.status.set(format!("Could not read folder: {error}"));
            }
        }
        self.refresh_tree();
    }

    fn open_tree_row(&self, row: Row, index: usize) {
        if self.blocked() {
            return;
        }
        let Some(path) = row.path else {
            return;
        };
        self.tree_selected.set(Some(index));
        if !row.directory {
            self.open(path);
            return;
        }
        let request = {
            let mut rt = self.runtime.lock().unwrap();
            if rt.tree_jobs.len() >= 4 {
                drop(rt);
                self.status
                    .set("Folder reads are pending; try again shortly".into());
                return;
            }
            let generation = rt.explorer.generation;
            rt.explorer
                .toggle(&path, row.depth)
                .map(|load| (load, generation))
        };
        if let Ok((true, generation)) = request {
            self.start_tree_job(path, generation, false);
        }
        self.refresh_tree();
    }

    fn refresh_tree(&self) {
        let mut rows = self.runtime.lock().unwrap().explorer.rows();
        self.apply_git_marks(&mut rows);
        self.tree_rows.set(rows);
        self.changed();
    }

    fn show_find(&self) {
        if self.blocked() {
            return;
        }
        if let Some(bindings) = self.active_id().and_then(|id| self.bindings(id)) {
            let document = bindings.document.get();
            if let Some(range) = bindings.selection.get().normalized_range() {
                if let Some(text) = document.as_str().get(range) {
                    if !text.contains('\n') && text.len() <= 1024 {
                        self.query.set(text.into());
                    }
                }
            }
        }
        self.find_open.set(true);
    }

    fn find(&self, backwards: bool) {
        if self.blocked() {
            return;
        }
        let Some(bindings) = self.active_id().and_then(|id| self.bindings(id)) else {
            return;
        };
        let selection = bindings.selection.get();
        let start = if backwards {
            selection.start().byte
        } else {
            selection.end().byte
        };
        let document = bindings.document.get();
        let pattern = match search::Pattern::new(&self.query.get(), self.find_options.get()) {
            Ok(pattern) => pattern,
            Err(error) => {
                self.search_status.set(error);
                return;
            }
        };
        match pattern.next(
            &document.as_str(),
            start,
            backwards,
            Some(selection.start().byte..selection.end().byte),
        ) {
            Some(range) => {
                bindings.selection.set(TextSelection {
                    anchor: TextPosition::new(range.start),
                    caret: TextPosition::new(range.end),
                });
                self.search_status.set("Match selected".into());
            }
            None => self.search_status.set(
                if self.query.get().is_empty() {
                    "Enter text to find"
                } else {
                    "No matches"
                }
                .into(),
            ),
        }
    }

    fn replace_match(&self) {
        let Some(target) = self.clipboard_target() else {
            return;
        };
        let Some(bindings) = self.bindings(target.id) else {
            return;
        };
        let query = self.query.get();
        let options = self.find_options.get();
        if !query.is_empty() {
            if let Ok(pattern) = search::Pattern::new(&query, options) {
                let range = target.selection.start().byte..target.selection.end().byte;
                if let Some(replacement) = pattern.replacement(
                    &bindings.document.get().as_str(),
                    range,
                    &self.replacement.get(),
                    options.regex,
                ) {
                    self.apply_clipboard(target, &replacement);
                }
            }
        }
        self.find(false);
    }

    fn replace_all(&self) {
        let Some(id) = self.active_id() else {
            return;
        };
        if !self.editable(id) {
            return;
        }
        let Some(bindings) = self.bindings(id) else {
            return;
        };
        let document = bindings.document.get();
        let replacement = self
            .replacement
            .get()
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        if self.query.get().is_empty() {
            self.search_status.set("Enter text to find".into());
            return;
        }
        let options = self.find_options.get();
        let result = search::Pattern::new(&self.query.get(), options).and_then(|pattern| {
            pattern.replacement_plan(
                &document.as_str(),
                &replacement,
                options.regex,
                files::MAX_BYTES as usize,
            )
        });
        match result {
            Ok(Some((text, parts))) => {
                let count = parts.len();
                {
                    let mut rt = self.runtime.lock().unwrap();
                    let doc = rt.workspace.get_mut(id).unwrap();
                    doc.editor.moved(bindings.selection.get());
                    doc.editor
                        .edit_parts(&parts, TextSelection::collapsed(text.len()));
                }
                self.sync_editor(id);
                self.changed();
                self.search_status
                    .set(format!("Replaced {count} matches · Undo restores all"));
            }
            Ok(None) => self
                .search_status
                .set("No matches; document unchanged".into()),
            Err(error) => self.search_status.set(error),
        }
    }

    fn clipboard_service(&self) -> Option<TextClipboard> {
        if !self.terminal_focused() {
            let id = self.active_id()?;
            if !self.editable(id) {
                return None;
            }
        }
        let service = {
            let rt = self.runtime.lock().unwrap();
            if rt.clipboard_job.is_some() {
                Err("A clipboard operation is pending".into())
            } else {
                rt.clipboard.clone().ok_or_else(|| {
                    rt.clipboard_error
                        .clone()
                        .unwrap_or_else(|| "Desktop clipboard unavailable".into())
                })
            }
        };
        match service {
            Ok(service) => Some(service),
            Err(error) => {
                self.status.set(error);
                None
            }
        }
    }

    fn clipboard_target(&self) -> Option<ClipboardTarget> {
        let id = self.active_id()?;
        let bindings = self.bindings(id).unwrap();
        Some(ClipboardTarget {
            id,
            generation: bindings.generation(),
            navigation: self.navigation.load(Ordering::Relaxed),
            selection: bindings.selection.get(),
        })
    }

    fn copy(&self, cut: bool) {
        if self.terminal_focused() {
            return;
        }
        let Some(target) = self.clipboard_target() else {
            return;
        };
        let Some(service) = self.clipboard_service() else {
            return;
        };
        let bindings = self.bindings(target.id).unwrap();
        let document = bindings.document.get();
        let text = document.as_str();
        let (range, copied) = if let Some(range) = target.selection.normalized_range() {
            let Some(selected) = text.get(range.clone()) else {
                return;
            };
            (range, selected.to_owned())
        } else {
            let caret = target.selection.caret.byte;
            if text.is_empty() || !text.is_char_boundary(caret) {
                return;
            }
            let start = text[..caret].rfind('\n').map_or(0, |byte| byte + 1);
            if let Some(newline) = text[caret..].find('\n') {
                let end = caret + newline + 1;
                (start..end, text[start..end].to_owned())
            } else {
                // Copy a whole line even without a trailing newline. Cutting the
                // last line also removes its preceding separator, not a blank row.
                (
                    start.saturating_sub(1)..text.len(),
                    format!("{}\n", &text[start..]),
                )
            }
        };
        let handle = service.write_text(copied);
        self.runtime.lock().unwrap().clipboard_job = Some(ClipboardJob::Copy {
            handle,
            cut,
            range,
            target,
        });
        self.status.set("Copying to desktop clipboard…".into());
    }

    fn paste(&self) {
        if self.terminal_focused() {
            self.paste_terminal();
            return;
        }
        let Some(service) = self.clipboard_service() else {
            return;
        };
        let Some(target) = self.clipboard_target() else {
            return;
        };
        let handle = service.read_text();
        self.runtime.lock().unwrap().clipboard_job = Some(ClipboardJob::Paste { handle, target });
        self.status.set("Reading desktop clipboard…".into());
    }

    fn paste_terminal(&self) {
        let Some(target) = self.terminal_paste_target() else {
            return;
        };
        let Some(service) = self.clipboard_service() else {
            return;
        };
        let handle = service.read_text();
        self.runtime.lock().unwrap().clipboard_job =
            Some(ClipboardJob::TerminalPaste { handle, target });
    }

    fn apply_clipboard(&self, target: ClipboardTarget, text: &str) -> bool {
        let range = target.selection.start().byte..target.selection.end().byte;
        self.apply_clipboard_range(target, range, text)
    }

    fn apply_clipboard_range(
        &self,
        target: ClipboardTarget,
        range: std::ops::Range<usize>,
        text: &str,
    ) -> bool {
        if self.active_id() != Some(target.id)
            || !self.editable(target.id)
            || self.navigation.load(Ordering::Relaxed) != target.navigation
        {
            return false;
        }
        let Some(bindings) = self.bindings(target.id) else {
            return false;
        };
        let mut rt = self.runtime.lock().unwrap();
        let Some(doc) = rt.workspace.get_mut(target.id) else {
            return false;
        };
        if bindings.generation() != target.generation
            || bindings.selection.get() != target.selection
        {
            return false;
        }
        if doc.editor.document.as_str().get(range.clone()).is_none() {
            return false;
        }
        let inserted = text.replace("\r\n", "\n").replace('\r', "\n");
        doc.editor.moved(target.selection);
        doc.editor.edit_transaction(&EditDelta {
            replaced_range: range,
            inserted,
        });
        drop(rt);
        self.sync_editor(target.id);
        self.changed();
        true
    }

    fn poll_clipboard(&self) {
        let completion = {
            let mut rt = self.runtime.lock().unwrap();
            let result = match rt.clipboard_job.as_ref() {
                Some(
                    ClipboardJob::Copy { handle, .. }
                    | ClipboardJob::TerminalCopy { handle }
                    | ClipboardJob::TextCopy { handle },
                ) => handle.try_take().map(|r| r.map(|()| None)),
                Some(ClipboardJob::Paste { handle, .. })
                | Some(ClipboardJob::TerminalPaste { handle, .. }) => handle.try_take(),
                None => None,
            };
            result.map(|r| (rt.clipboard_job.take().unwrap(), r))
        };
        let Some((job, result)) = completion else {
            return;
        };
        let message = match (job, result) {
            (ClipboardJob::TextCopy { .. }, Ok(_)) => "Copied to desktop clipboard",
            (ClipboardJob::TerminalCopy { .. }, Ok(_)) => "Copied terminal output",
            (ClipboardJob::Copy { cut: false, .. }, Ok(_)) => "Copied to desktop clipboard",
            (ClipboardJob::Copy { target, range, .. }, Ok(_)) => {
                if self.apply_clipboard_range(target, range, "") {
                    "Cut to desktop clipboard"
                } else {
                    "Copied; Cut cancelled because the tab, document, selection, or file operation changed"
                }
            }
            (ClipboardJob::Paste { target, .. }, Ok(Some(text))) if !text.is_empty() => {
                if self.apply_clipboard(target, &text) {
                    "Pasted from desktop clipboard"
                } else {
                    "Paste cancelled because the tab, document, selection, or file operation changed"
                }
            }
            (ClipboardJob::Paste { .. }, Ok(_)) => "Desktop clipboard is empty",
            (ClipboardJob::TerminalPaste { target, .. }, Ok(Some(text))) if !text.is_empty() => {
                if self.apply_terminal_paste(target, &text) {
                    "Pasted into terminal"
                } else {
                    "Terminal paste cancelled"
                }
            }
            (ClipboardJob::TerminalPaste { .. }, Ok(_)) => "Desktop clipboard is empty",
            (_, Err(error)) => {
                self.status.set(error.to_string());
                return;
            }
        };
        self.status.set(message.into());
    }

    fn poll_menu(&self) {
        let actions = std::mem::take(&mut self.runtime.lock().unwrap().menu_actions);
        for action in actions {
            action(self);
        }
    }

    fn poll(&self) {
        self.poll_markdown();
        let dialog = {
            let mut rt = self.runtime.lock().unwrap();
            let result = rt
                .dialog
                .as_ref()
                .and_then(|(purpose, handle)| handle.take_result().map(|r| (*purpose, r)));
            if result.is_some() {
                rt.dialog = None;
            }
            result
        };
        if let Some((purpose, result)) = dialog {
            match result {
                Ok(FileDialogOutcome::Selected(paths)) if !paths.is_empty() => {
                    let path = paths[0].as_path().to_path_buf();
                    match purpose {
                        DialogPurpose::Open => self.open(path),
                        DialogPurpose::OpenFolder => self.open_folder(path),
                        DialogPurpose::Save(id) => self.save_to(id, path),
                    }
                }
                Ok(_) => self.cancel_close(),
                Err(error) => {
                    self.status.set(error.to_string());
                    self.cancel_close();
                }
            }
        }
        let result = {
            let mut rt = self.runtime.lock().unwrap();
            let ready = rt
                .job
                .as_ref()
                .and_then(|job| match job.receiver.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Some(Err("File worker stopped before completion".into()))
                    }
                });
            ready.map(|result| (rt.job.take().unwrap().operation, result))
        };
        if let Some((operation, result)) = result {
            self.complete_file(operation, result);
        }
        let tree_results = {
            let mut rt = self.runtime.lock().unwrap();
            let mut results = Vec::new();
            let mut index = 0;
            while index < rt.tree_jobs.len() {
                let ready = match rt.tree_jobs[index].receiver.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Some(Err("Folder worker stopped before completion".into()))
                    }
                };
                if let Some(result) = ready {
                    results.push((rt.tree_jobs.remove(index), result));
                } else {
                    index += 1;
                }
            }
            results
        };
        for (job, result) in tree_results {
            let mut rt = self.runtime.lock().unwrap();
            if job.generation != rt.explorer.generation {
                continue;
            }
            if job.root {
                match result {
                    Ok((path, listing)) => {
                        rt.explorer.set_root(job.generation, path, listing);
                        drop(rt);
                        self.status.set("Folder opened".into());
                    }
                    Err(error) => {
                        drop(rt);
                        self.status.set(error);
                    }
                }
            } else {
                rt.explorer.complete(
                    job.generation,
                    &job.path,
                    result.map(|(_, listing)| listing),
                );
                drop(rt);
            }
            self.refresh_tree();
        }
        self.update_position();
    }

    fn complete_file(&self, operation: FileOperation, result: JobResult) {
        match (operation, result) {
            (FileOperation::Open { group }, Ok(Completion::Open(path, text))) => {
                self.complete_open(group, path, text, None)
            }
            (FileOperation::Open { group }, Ok(Completion::Image(path, image))) => {
                self.complete_open(group, path, String::new(), Some(image))
            }
            (FileOperation::Save { id, revision }, Ok(Completion::Save(path, disk_text))) => {
                // Saving `.envrc` or `flake.nix` asks for the environment again.
                self.environment_file_saved(&path);
                let (exists, clean, name) = {
                    let mut rt = self.runtime.lock().unwrap();
                    let exists = rt.workspace.saved(id, revision, path);
                    if let Some(doc) = rt.workspace.get_mut(id) {
                        doc.disk_text = Some(disk_text);
                    }
                    let doc = rt.workspace.get(id);
                    (
                        exists,
                        doc.is_some_and(|doc| !doc.editor.dirty()),
                        doc.map(|doc| doc.name()).unwrap_or_default(),
                    )
                };
                if exists {
                    // The saved file's Git mark may have changed.
                    self.refresh_git();
                    let note = self
                        .take_save_note(id)
                        .map(|note| format!(" · {note}"))
                        .unwrap_or_default();
                    self.status.set(format!(
                        "Saved {name}{}{note}",
                        if clean {
                            ""
                        } else {
                            " · newer edits remain unsaved"
                        }
                    ));
                }
                if self.runtime.lock().unwrap().close.is_some() {
                    self.advance_close();
                }
                self.save_next();
            }
            (_, Err(error)) => {
                self.cancel_close();
                self.status.set(error);
            }
            _ => self.status.set("Unexpected file operation result".into()),
        }
        self.changed();
    }

    fn complete_open(
        &self,
        group: usize,
        path: PathBuf,
        text: String,
        image: Option<kureha_code::media::ImageAsset>,
    ) {
        let group_closed = !self.group_exists(group);
        let destination = if group_closed {
            self.pane_order()[0]
        } else {
            group
        };
        let existing = self.runtime.lock().unwrap().workspace.find_path(&path);
        if !group_closed && existing != self.group_id(destination) {
            self.remember_location_in(destination);
        }
        let id = {
            let mut rt = self.runtime.lock().unwrap();
            let id = if let Some(image) = image {
                rt.workspace.open_image(path.clone(), image)
            } else {
                rt.workspace.open(path.clone(), &text)
            };
            if !rt.group_tabs[destination].contains(&id) {
                rt.group_tabs[destination].push(id);
            }
            id
        };
        self.language_opened(&path, id);
        // Completing an open updates its originating pane, without
        // taking focus from another pane or reopening a closed split.
        if !group_closed {
            self.set_group_id(destination, id);
            if destination == self.focused_group.get() {
                self.blur_terminals();
            }
        }
        // Opening clears an earlier message.
        self.status.set(String::new());
    }

    fn update_position(&self) {
        let Some(id) = self.active_id() else {
            if !self.position.get().is_empty() {
                self.position.set(String::new());
            }
            if !self.language_status.get().is_empty() {
                self.language_status.set(String::new());
            }
            return;
        };
        let selection = self.bindings(id).unwrap().selection.get();
        let rt = self.runtime.lock().unwrap();
        let doc = rt.workspace.get(id).unwrap();
        if let Some(image) = &doc.image {
            let label = format!(
                "{} × {} · {} · {:.1} KiB",
                image.bitmap.width(),
                image.bitmap.height(),
                image.format,
                image.bytes as f32 / 1024.0
            );
            drop(rt);
            if self.position.get() != label {
                self.position.set(label);
            }
            return;
        }
        let byte = selection.caret.byte.min(doc.editor.document.len());
        let line = doc.editor.document.line_index_at_byte(byte);
        let start = doc.editor.document.line_range(line).map_or(0, |r| r.start);
        let column = doc.editor.document.line_text(line).map_or(1, |text| {
            text.get(..byte.saturating_sub(start))
                .map_or(1, |text| text.chars().count() + 1)
        });
        let label = format!(
            "Ln {}, Col {} · UTF-8 · {}",
            line + 1,
            column,
            if doc.crlf { "CRLF" } else { "LF" }
        );
        drop(rt);
        if self.position.get() != label {
            self.position.set(label);
        }
    }
}

fn resolve_save_path(path: &Path) -> std::io::Result<PathBuf> {
    match std::fs::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let name = path
                .file_name()
                .ok_or_else(|| std::io::Error::other("Choose a file name"))?;
            Ok(std::fs::canonicalize(parent)?.join(name))
        }
        Err(error) => Err(error),
    }
}

impl View for App {
    fn create_element(&self) -> Box<dyn Element> {
        self.content().create_element()
    }

    fn listenables(&self) -> Vec<&dyn Listenable> {
        let mut listenables: Vec<&dyn Listenable> = vec![
            &self.chrome,
            &self.preferences,
            &self.panes,
            &self.pane_layout,
            &self.focused_group,
            &self.find_options,
            &self.find_open,
            &self.theme,
            &self.minimap_visible,
            &self.panel_visible,
            &self.panel_fraction,
            &self.terminal.revision,
            // The status bar's Git items are built from the latest read.
            &self.git_status,
        ];
        listenables.extend(self.settings_ui.listenables());
        listenables.extend(self.nav.listenables());
        listenables.extend(self.project.listenables());
        listenables.extend(self.git_panel.listenables());
        listenables.extend(self.messages.listenables());
        listenables.push(&self.sidebar);
        listenables.extend(self.extensions_view.listenables());
        listenables
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl Application for App {
    fn scenes(&self) -> impl Scene {
        scenes! {
            Window::new(self.window_title(), self.content()).scene_key("main").remember_frame("main")
                .palette(self.theme.get().palette()).panel_style(self.theme.get().popup_style())
                .decoration(if cfg!(target_os = "macos") { scarlet_ui::platform::WindowDecoration::SYSTEM_OVERLAY } else { scarlet_ui::platform::WindowDecoration::DEFAULT })
                .app_id(env!("APP_ID")).background_color(self.theme.get().workspace_background()).menu_bar(self.menu()).size(Size::new(1100.0, 760.0)).min_size(Size::new(720.0, 400.0)),
        }
    }

    fn on_window_created(&mut self, ctx: &WindowContext, window: &mut dyn PlatformWindow) {
        if ctx.scene_key.as_str() == "main" {
            let clipboard = window.text_clipboard();
            let mut rt = self.runtime.lock().unwrap();
            rt.owner = Some(ctx.window_id);
            match clipboard {
                Ok(service) => rt.clipboard = Some(service),
                Err(error) => rt.clipboard_error = Some(error.to_string()),
            }
        }
    }

    fn on_window_sync(&mut self, ctx: &WindowContext, window: &mut dyn PlatformWindow) {
        if ctx.scene_key.as_str() != "main" {
            return;
        }
        self.look();
        let title = self.window_title();
        let mut rt = self.runtime.lock().unwrap();
        if title != rt.title {
            window.set_title(&title);
            rt.title = title;
        }
        let move_requested = std::mem::take(&mut rt.window_drag_requested);
        drop(rt);
        if move_requested {
            let _ = window.request_move();
        }
    }

    fn on_window_close_requested(&mut self, ctx: &WindowContext) -> bool {
        if ctx.scene_key.as_str() != "main" {
            return true;
        }
        self.request_close(None);
        false
    }

    fn on_clipboard_error(
        &mut self,
        _ctx: &WindowContext,
        error: scarlet_ui::clipboard::ClipboardError,
    ) {
        self.status.set(error.to_string());
    }
}

impl App {
    /// Collects what workers finished and starts what is due. Runs in every
    /// cycle; the application sleeps between them.
    fn look(&self) {
        self.poll_terminals();
        self.poll_theme_settings();
        if self.runtime.lock().unwrap().settings_tab.is_some() {
            self.settings_ui.refresh_license_list();
        }
        self.poll_menu();
        self.poll();
        self.poll_dropped();
        self.poll_navigation();
        self.poll_project_search();
        self.poll_clipboard();
        self.poll_external_files();
        self.poll_language();
        self.poll_language_interactions();
        if let Some(report) = kureha_code::extensions::take_load_report() {
            self.status.set(report);
        }
        self.poll_extensions();
        self.poll_environment();
        self.poll_git();
        self.expire_messages();
        if kureha_code::syntax::poll() {
            self.syntax_revision
                .update(|revision| *revision = revision.wrapping_add(1));
        }
        self.schedule_look();
    }

    /// Comes back in time for hover delays, debounced requests and files
    /// changed on disk, which nothing else announces.
    fn schedule_look(&self) {
        let mut rt = self.runtime.lock().unwrap();
        let now = Instant::now();
        let wait = rt.pace.next();
        // Starting a timer asks for a cycle, so keep one that is soon enough.
        if rt
            .next_look
            .as_ref()
            .is_none_or(|(due, _)| *due <= now || *due > now + wait)
        {
            rt.next_look = Some((now + wait, after(wait, || {})));
        }
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    // From Finder or the Dock, PATH lacks Nix and Homebrew: read the login
    // shell's environment while the window opens.
    kureha_code::environment::read_login_shell_if_outside_terminal();
    kureha_code::extensions::preload();
    let mut app = App::new();
    app.apply_theme(app.theme.get());
    app.start_theme_settings();
    if let Some(path) = std::env::args_os().nth(1) {
        let path = PathBuf::from(path);
        // Startup runs before the event loop. All enumeration and file reads
        // still happen on workers; metadata here only chooses the operation.
        if path.is_dir() {
            app.open_folder(path);
        } else {
            app.open(path);
        }
    }
    app.run()
        .map_err(|e| std::io::Error::other(format!("{e:?}")))?;
    Ok(())
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;

#[cfg(test)]
mod workbench_preview;
