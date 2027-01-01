//! The workbench uses ScarletUI controls; the window menu is the app menu.
#[path = "editor_events.rs"]
mod editor_events;
#[path = "indent.rs"]
mod indent;

use super::controls::{icon_button, option_button, platform_keys};
use super::*;
use kureha_code::{file_icons, git::Change, syntax};
use scarlet_ui::views::containers::ViewTuple;
use scarlet_ui::{
    element::ComponentElement,
    event::{MouseButton, MouseEvent, TouchGesture},
};
use std::{any::Any, rc::Rc};

// State belongs to the workbench navigation model, not transient View values.
// Each list prunes keys when its model changes, including virtualized rows.
#[derive(Clone, Default)]
pub(super) struct RowInputs(Arc<Mutex<BTreeMap<String, RowInput>>>);

impl RowInputs {
    pub(super) fn retain(&self, prefix: &str, keys: impl Iterator<Item = String>) {
        let keys: BTreeSet<_> = keys.map(|key| format!("{prefix}{key}")).collect();
        self.0
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(prefix) || keys.contains(key));
    }

    pub(super) fn get(&self, key: String) -> RowInput {
        self.0
            .lock()
            .unwrap()
            .entry(key)
            .or_insert_with(|| RowInput {
                focused: State::new(generate_state_id(), false),
                pressed: State::new(generate_state_id(), false),
                key: State::new(generate_state_id(), None),
            })
            .clone()
    }
}

#[derive(Clone)]
pub(super) struct RowInput {
    focused: State<bool>,
    pressed: State<bool>,
    key: State<Option<KeyCode>>,
}

/// Flat, full-width list interaction. Keep focus and pending presses in the
/// mounted row so ordinary workbench rebuilds do not interrupt an activation.
pub(super) fn list_row<V: View + Clone>(
    content: V,
    input: RowInput,
    selected: bool,
    enabled: bool,
    colors: kureha_code::theme::WorkbenchColors,
    activate: impl Fn() + 'static,
) -> impl View + Clone {
    ListRow {
        content,
        selected,
        enabled,
        colors,
        activate: Rc::new(activate),
        input,
    }
}

#[derive(Clone)]
struct ListRow<V: View + Clone> {
    content: V,
    selected: bool,
    enabled: bool,
    colors: kureha_code::theme::WorkbenchColors,
    activate: Rc<dyn Fn()>,
    input: RowInput,
}

impl<V: View + Clone> View for ListRow<V> {
    fn create_element(&self) -> Box<dyn Element> {
        Box::new(ComponentElement::new_with_builder(
            self.clone(),
            build_list_row::<V>,
        ))
    }

    fn listenables(&self) -> Vec<&dyn Listenable> {
        let mut states = self.content.listenables();
        states.push(&self.input.focused);
        states
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A flat, full-width row of a `ListView` with `keyboard_selection`. The list
/// has the focus and the keys; the row only answers clicks.
pub(super) fn list_item<V: View + Clone>(
    content: V,
    selected: bool,
    enabled: bool,
    colors: kureha_code::theme::WorkbenchColors,
    activate: impl Fn() + 'static,
) -> impl View + Clone {
    let activate: Rc<dyn Fn()> = Rc::new(activate);
    row_surface(content, selected, enabled, false, colors).on_click(move || {
        if enabled {
            activate();
        }
    })
}

/// Selected rows use the theme's UI selection colors independently of syntax accents.
fn row_surface<V: View + Clone>(
    content: V,
    selected: bool,
    enabled: bool,
    focused: bool,
    colors: kureha_code::theme::WorkbenchColors,
) -> impl View + Clone {
    Surface::section(
        content
            .background(Color::TRANSPARENT)
            .hover_color(if selected {
                colors.highlight()
            } else if enabled {
                colors.current_line
            } else {
                Color::TRANSPARENT
            }),
    )
    .fill(if selected {
        colors.highlight()
    } else if enabled && focused {
        colors.current_line
    } else {
        Color::TRANSPARENT
    })
    .corner_radius(7.0)
    .clip_content(true)
    .padding_insets(EdgeInsets::new(4.0, 0.0, 4.0, 0.0))
}

fn build_list_row<V: View + Clone>(row: &ListRow<V>) -> Box<dyn View> {
    let content = row_surface(
        row.content.clone(),
        row.selected,
        row.enabled,
        row.input.focused.get(),
        row.colors,
    );
    if !row.enabled {
        row.input.focused.set(false);
        row.input.pressed.set(false);
        row.input.key.set(None);
        return Box::new(content);
    }
    if !row.input.focused.get() {
        row.input.key.set(None);
    }
    let pressed = row.input.pressed.clone();
    let key = row.input.key.clone();
    let activate = row.activate.clone();
    Box::new(
        content
            .focusable(row.input.focused.clone())
            .on_event(move |event| {
                let fire = match event {
                    Event::Mouse(MouseEvent::ButtonPressed {
                        button: MouseButton::Left,
                        ..
                    }) => {
                        pressed.set(true);
                        return true;
                    }
                    Event::Mouse(
                        MouseEvent::Exited { .. } | MouseEvent::ButtonCancelled { .. },
                    ) => {
                        pressed.set(false);
                        return false;
                    }
                    Event::Mouse(MouseEvent::ButtonReleased {
                        button: MouseButton::Left,
                        ..
                    }) => {
                        let was_pressed = pressed.get();
                        pressed.set(false);
                        was_pressed
                    }
                    Event::TouchGesture(TouchGesture::Tap { .. }) => true,
                    Event::Keyboard(KeyEvent::Pressed {
                        keycode: k @ (KeyCode::Enter | KeyCode::Space),
                        modifiers,
                    }) if !modifiers.control && !modifiers.alt && !modifiers.super_key => {
                        if key.get().is_none() {
                            key.set(Some(*k));
                        }
                        return true;
                    }
                    Event::Keyboard(KeyEvent::Released {
                        keycode: k @ (KeyCode::Enter | KeyCode::Space),
                        ..
                    }) => {
                        let matches = key.get() == Some(*k);
                        if matches {
                            key.set(None);
                        }
                        matches
                    }
                    Event::Keyboard(KeyEvent::Char {
                        c: ' ' | '\r' | '\n',
                    }) => return true,
                    _ => return false,
                };
                if fire {
                    activate();
                }
                true
            }),
    )
}

#[cfg(test)]
mod row_tests {
    use super::*;
    use scarlet_ui::{
        event::KeyModifiers, pipeline::RenderingPipeline, views::modifiers::OnClickRenderObject,
    };

    fn first_row(e: &dyn Element, origin: Point) -> Option<Rect> {
        let p = Point::new(origin.x + e.position().x, origin.y + e.position().y);
        if e.render_object()
            .is_some_and(|r| r.as_any().is::<OnClickRenderObject>())
            && e.bounds().size.width > 100.0
        {
            return Some(Rect::new(p, e.bounds().size));
        }
        e.children()
            .iter()
            .find_map(|child| first_row(child.as_ref(), p))
    }

    #[test]
    fn explorer_selected_row_clicks_blank_space_cancels_outside_and_retains_keyboard_focus() {
        for theme in kureha_code::theme::Theme::ALL {
            for offset in [35.0, 280.0] {
                let app = App::with_document();
                app.set_theme(theme.clone());
                assert!(app.runtime.lock().unwrap().explorer.set_root(
                    0,
                    PathBuf::from("/project/artifacts"),
                    Listing {
                        entries: vec![],
                        truncated: false
                    }
                ));
                app.refresh_tree();
                app.tree_selected.set(Some(0));
                let window = || {
                    Window::new("Explorer row", app.explorer_view())
                        .decorated(false)
                        .size(Size::new(320.0, 250.0))
                };
                let mut pipeline = RenderingPipeline::new();
                pipeline.set_paint_enabled(false);
                pipeline.set_root(window().create_element());
                pipeline.layout_initial();
                pipeline.render();
                let bounds =
                    first_row(pipeline.element_tree().root().unwrap(), Point::ZERO).unwrap();
                assert!(bounds.size.width > 280.0);
                let x = bounds.origin.x + offset;
                let y = bounds.origin.y + bounds.size.height / 2.0;
                for event in [
                    MouseEvent::Moved { x, y },
                    MouseEvent::ButtonPressed {
                        button: MouseButton::Left,
                        x,
                        y,
                        click_count: 1,
                    },
                    MouseEvent::Moved { x: 340.0, y },
                    MouseEvent::ButtonReleased {
                        button: MouseButton::Left,
                        x: 340.0,
                        y,
                        click_count: 1,
                    },
                ] {
                    pipeline.handle_event(&Event::Mouse(event));
                    pipeline.render();
                }
                assert!(
                    app.tree_rows.get()[0].expanded,
                    "outside release toggled the folder"
                );
                for event in [
                    MouseEvent::Moved { x, y },
                    MouseEvent::ButtonPressed {
                        button: MouseButton::Left,
                        x,
                        y,
                        click_count: 1,
                    },
                    MouseEvent::ButtonReleased {
                        button: MouseButton::Left,
                        x,
                        y,
                        click_count: 1,
                    },
                ] {
                    pipeline.handle_event(&Event::Mouse(event));
                    pipeline.render();
                }
                assert!(
                    !app.tree_rows.get()[0].expanded,
                    "full-row click did not collapse folder"
                );
                assert_eq!(app.tree_selected.get(), Some(0));
                pipeline
                    .element_tree_mut()
                    .root_mut()
                    .unwrap()
                    .update(&window());
                pipeline.layout_initial();
                pipeline.render();
                // The click gave the list the focus, which a rebuild keeps.
                let expanded = app.tree_rows.get()[0].expanded;
                for keycode in [KeyCode::Down, KeyCode::Up, KeyCode::Enter] {
                    pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
                        keycode,
                        modifiers: KeyModifiers::empty(),
                    }));
                    pipeline.render();
                }
                assert_eq!(app.tree_selected.get(), Some(0));
                assert_eq!(
                    app.tree_rows.get()[0].expanded,
                    !expanded,
                    "row lost keyboard activation after rebuilding"
                );
                pipeline.teardown();
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct ViewCollection<V: View + Clone>(pub(super) Vec<V>);

impl<V: View + Clone> ViewTuple for ViewCollection<V> {
    fn create_elements(&self) -> Vec<Box<dyn Element>> {
        self.0.iter().map(|view| view.create_element()).collect()
    }

    fn clone_views(&self) -> Vec<Box<dyn View>> {
        self.0.iter().map(|view| view.clone_view()).collect()
    }

    fn collect_listenables<'a>(&'a self, target: &mut Vec<&'a dyn Listenable>) {
        for view in &self.0 {
            target.extend(view.listenables());
        }
    }
}

impl App {
    pub(super) fn content(&self) -> impl View + Clone + use<> {
        let theme = self.theme.get();
        let keys = self.clone();
        let content = ZStack::new((vstack! {
            self.window_header(),
            SplitView::new(
                Surface::section(vstack! {
                    self.sidebar_switcher(),
                    self.sidebar_view(),
                }.spacing(0.0).frame(f32::INFINITY, f32::INFINITY))
                    .surface_style(theme.chrome_style()).corner_radius(16.0).clip_content(true),
                self.editor_area(),
            )
                .fraction(0.22).min_first(190.0).min_second(420.0)
                .divider_thickness(10.0).divider_hit_slop(0.0)
                .divider_colors(Color::TRANSPARENT,theme.colors().accent.with_opacity(0.12))
                .frame(f32::INFINITY, f32::INFINITY)
                .padding_insets(EdgeInsets::new(10.0, 10.0, 10.0, 0.0)),
            hstack! {
                self.status_bar_left(),
                Spacer::new(),
                if_view!(!self.terminal_focused(), Text::from_state(self.language_status.clone()).font_size(11.0).color(theme.colors().muted), VStack::new(())),
                Text::from_state(self.position.clone()).font_size(11.0).color(theme.colors().muted),
            }.spacing(12.0).padding_insets(EdgeInsets::new(18.0, 8.0, 18.0, 8.0)),
        }
        .spacing(0.0)
        .frame(f32::INFINITY, f32::INFINITY)
        .background(theme.workspace_background()), self.prompt_overlay(), self.navigation_overlay(), self.alerts())).alignment(Alignment::TopLeading)
        .frame(f32::INFINITY,f32::INFINITY)
        .focusable(self.workbench_focus.clone())
        .on_event_capture(move |event| {
            keys.runtime.lock().unwrap().pace.stir();
            keys.definition_modifiers(event);
            if keys.tab_drag_event(event) { return true; }
            if keys.nav.capture_shortcut_text(event) { return true; }
            let Event::Keyboard(KeyEvent::Pressed { keycode, modifiers }) = event else {
                return false;
            };
            if modifiers.primary() && *keycode == KeyCode::Char(',') {
                keys.open_settings(); return true;
            }
            if keys.navigation_key(*keycode,*modifiers) { return true; }
            if keys.nav.is_open() { return false; }
            if modifiers.primary() && modifiers.shift && matches!(keycode, KeyCode::Char('f'|'F')) {
                keys.show_project_search(); return true;
            }
            if modifiers.control && matches!(keycode, KeyCode::Char('`')) {
                if modifiers.shift { keys.new_terminal(); } else { keys.toggle_panel(); }
                return true;
            }
            if keys.terminal_focused() {
                if modifiers.primary() && matches!(keycode,KeyCode::Char('v'|'V')) && (cfg!(target_os="macos") || modifiers.shift) {keys.paste_terminal();return true;}
                if modifiers.primary() && !modifiers.shift && matches!(keycode, KeyCode::Char('w' | 'W')) {
                    if let Some(tab) = keys.terminal.focused_session().and_then(|s| s.tab) { keys.close_terminal_tab(tab); }
                    else { keys.hide_panel(); }
                    return true;
                }
                if *keycode == KeyCode::Tab && modifiers.control {
                    if keys.terminal.focused_session().is_some_and(|s| s.tab.is_some()) { keys.next_tab(modifiers.shift); }
                    else { keys.terminal.next(modifiers.shift); }
                    return true;
                }
                if modifiers.primary() && matches!(keycode, KeyCode::Char('j' | 'J')) {
                    keys.toggle_panel();
                    return true;
                }
                if !(modifiers.primary() && matches!(keycode, KeyCode::Char('w' | 'W' | 'n' | 'N' | 'o' | 'O' | '1'..='9' | '\\' | '|') | KeyCode::Tab) || modifiers.control && *keycode == KeyCode::Tab) { return false; }
            }
            if modifiers.primary() && modifiers.shift && !modifiers.alt && matches!(keycode, KeyCode::Char('v'|'V')) {
                keys.open_markdown_preview(); return true;
            }
            if keys.language_key(*keycode, *modifiers) {
                return true;
            }
            if keys.language_rename_open() {return false;}
            if *keycode == KeyCode::Escape && keys.dismiss_language_panel() {
                return true;
            }
            if *keycode == KeyCode::F(12) {
                keys.language_request("textDocument/definition");
                return true;
            }
            if *keycode == KeyCode::Space && modifiers.control {
                keys.language_request("textDocument/completion");
                return true;
            }
            if *keycode == KeyCode::F(3) {
                keys.find(modifiers.shift);
                return true;
            }
            if *keycode == KeyCode::Escape && keys.find_open.get() {
                keys.find_open.set(false);
                return true;
            }
            if *keycode == KeyCode::Tab && modifiers.control && !modifiers.alt {
                keys.next_tab(modifiers.shift);
                return true;
            }
            if !modifiers.primary() {
                return false;
            }
            match keycode {
                KeyCode::Char('\\' | '|') => keys.split_editor(modifiers.shift),
                KeyCode::Char('1'..='9') => { if let KeyCode::Char(n) = keycode { keys.focus_pane_number(*n as usize - '1' as usize); } },
                KeyCode::Char('j' | 'J') => keys.toggle_panel(),
                KeyCode::Char('n' | 'N') => keys.new_document(),
                KeyCode::Char('o' | 'O') if modifiers.shift => keys.show_folder(),
                KeyCode::Char('o' | 'O') => keys.picker(DialogPurpose::Open),
                KeyCode::Char('s' | 'S') if modifiers.shift => {
                    keys.save_as()
                }
                KeyCode::Char('s' | 'S') if modifiers.alt => keys.save_all(),
                KeyCode::Char('s' | 'S') => keys.save(),
                KeyCode::Char('w' | 'W') if modifiers.shift => keys.request_close(None),
                KeyCode::Char('w' | 'W') => keys.close_active(),
                KeyCode::Char('f' | 'F') => keys.show_find(),
                KeyCode::Char('h' | 'H') if !cfg!(target_os = "macos") => keys.show_find(),
                KeyCode::Char('g' | 'G') => keys.find(modifiers.shift),
                KeyCode::Tab => keys.next_tab(modifiers.shift),
                _ => return false,
            }
            true
        });
        let dropped = self.clone();
        self.tab_region(content, tab_drag::RegionId::Root)
            .drop_destination(move |files: DroppedFiles, _| {
                let paths = files.files().iter().filter_map(|file| file.path());
                dropped.open_dropped(paths.map(Path::to_path_buf).collect());
            })
            .palette(theme.palette())
            .panel_style(theme.popup_style())
    }

    fn editor_area(&self) -> impl View + Clone + use<> {
        let visible = self.panel_visible.get();
        vstack! {
            SplitView::new(self.editor_groups(), if_view!(visible, self.terminal_panel(), VStack::new(())))
                .axis(scarlet_ui::views::SplitAxis::Vertical)
                .fraction(if visible { self.panel_fraction.get() } else { 1.0 })
                .min_first(100.0).min_second(if visible { 100.0 } else { 0.0 })
                .divider_thickness(if visible { 10.0 } else { 1.0 }).divider_hit_slop(0.0)
                .divider_colors(Color::TRANSPARENT, self.theme.get().colors().accent.with_opacity(0.12))
                .frame(f32::INFINITY, f32::INFINITY),
            self.language_panel(),
        }.spacing(0.0).frame(f32::INFINITY, f32::INFINITY)
    }

    fn editor_groups(&self) -> impl View + Clone + use<> {
        self.tab_region(
            PaneStack {
                app: self.clone(),
                layout: self
                    .pane_layout
                    .get()
                    .retain(&|g| self.group_exists(g))
                    .unwrap(),
            },
            tab_drag::RegionId::EditorArea,
        )
    }

    fn editor_group(&self, group: usize) -> impl View + Clone + use<> {
        self.tab_region(
            TabPane::new(
                self.tabs_view(group),
                if self
                    .group_id(group)
                    .is_some_and(|id| self.is_settings_tab(id))
                {
                    Either::A(self.settings_view(group))
                } else if let Some(tab) =
                    self.group_id(group).filter(|id| self.is_git_diff_tab(*id))
                {
                    Either::B(Either::A(self.git_diff_view(tab)))
                } else {
                    Either::B(Either::B(
                        match self
                            .group_id(group)
                            .filter(|tab| self.terminal.for_tab(*tab).is_some())
                        {
                            Some(tab) => Either::A(self.terminal_tab_view(tab, group)),
                            None => Either::B(match self.group_document(group) {
                                Some(id) => Either::A(self.document_view(id, group)),
                                None => Either::B(
                                    VStack::new(())
                                        .frame(f32::INFINITY, f32::INFINITY)
                                        .background(self.theme.get().editor_colors().background),
                                ),
                            }),
                        },
                    ))
                },
            )
            .surface_style(self.theme.get().chrome_style())
            .border_color(self.theme.get().colors().border)
            .key(format!("editor-group-{group}")),
            tab_drag::RegionId::Group(group),
        )
    }

    fn tabs_view(&self, group: usize) -> impl View + Clone + use<> {
        let theme = self.theme.get();
        let active = self.group_id(group);
        let summaries = {
            let rt = self.runtime.lock().unwrap();
            rt.group_tabs[group].iter().filter_map(|tab| {
                if let Some(doc) = rt.document_for_tab(*tab).and_then(|id| rt.workspace.get(id)) {
                    let saving = matches!(rt.job.as_ref().map(|job| &job.operation), Some(FileOperation::Save { id, .. }) if *id == doc.id);
                    Some((*tab, doc.path.clone(), format!("{}{}{}{}", if doc.editor.dirty() { "● " } else { "" }, doc.name(), if rt.markdown.tabs.contains_key(tab) { " · Preview" } else { "" }, if saving { " …" } else { "" }), false))
                } else if rt.settings_tab == Some(*tab) {
                    Some((*tab, None, "Settings".into(), false))
                } else if let Some(diff) = rt.git.diffs.get(tab) {
                    let (path, label) = git_ui::diff_tab_label(diff);
                    Some((*tab, Some(path), label, false))
                } else {
                    self.terminal.for_tab(*tab).map(|session| (*tab, None, terminal_ui::session_label(session.id), true))
                }
            }).collect::<Vec<_>>()
        };
        let mut left = 0.0;
        let mut selected_range = (0.0, 0.0);
        let tabs = summaries.into_iter().map(|(id, path, label, terminal)| {
            let width = (label.chars().count() as f32 * 7.0 + 70.0).clamp(120.0, 240.0);
            if Some(id) == active { selected_range = (left, left + width); }
            left += width + 4.0;
            let select = self.clone();
            let close = self.clone();
            let icon = if self.is_settings_tab(id) { file_icons::FileIcon { icon: Icon::Settings, color: theme.colors().foreground } } else if terminal { file_icons::FileIcon { icon: Icon::Terminal, color: theme.colors().foreground } } else { file_icons::for_path(path.as_deref()) };
            // The active tab follows the theme's selection colors.
            // Its icon keeps its own colour.
            let chosen = Some(id) == active;
            let colors = theme.colors();
            let label_color = if chosen { colors.emphasis(colors.elevated) } else { colors.foreground };
            let content = hstack! {
                Button::new(label).header_style().text_color(label_color).font_size(13.0).padding(7.0)
                    .icon(icon.icon).icon_color(icon.color).icon_size(IconSize::Pixels(18)).icon_style(icon.style())
                    .on_click(move || {select.focus_group(group); select.activate(id);}).frame(width - 28.0, 32.0),
                icon_button(Icon::X, "Close Tab", "Ctrl+W", true,
                    move || {close.focus_group(group); close.request_close(Some(id));}).frame(28.0, 32.0),
            }.spacing(0.0).frame(width, 32.0);
            let surface = Surface::section(content)
                .corner_radius(10.0).clip_content(true)
                .fill(if chosen { colors.highlight() } else { Color::TRANSPARENT });
            self.tab_region(surface.context_menu(self.tab_menu(group, id)), tab_drag::RegionId::Tab(group, id)).key(id)
        }).collect::<Vec<_>>();
        let back = self.clone();
        let forward = self.clone();
        hstack! {
            icon_button(Icon::ArrowLeft, "Go Back", "", self.can_go_back(), move || back.go_back()).frame(28.0, 30.0),
            icon_button(Icon::ArrowRight, "Go Forward", "", self.can_go_forward(), move || forward.go_forward()).frame(28.0, 30.0),
            ScrollView::new(HStack::new(ViewCollection(tabs)).spacing(4.0))
                .horizontal().content_size(left, 32.0)
                .scroll_to_horizontal_range(selected_range.0, selected_range.1)
                .frame(f32::INFINITY, 34.0),
        }.spacing(2.0).padding_insets(EdgeInsets::new(8.0, 8.0, 8.0, 6.0))
    }

    pub(super) fn editor_view(&self, id: DocumentId, group: usize) -> impl View + Clone + use<> {
        LiveEditor {
            app: self.clone(),
            id,
            group,
            document: self.bindings_for(id, group).unwrap().document,
        }
    }

    fn editor_content(&self, id: DocumentId, group: usize) -> impl View + Clone + use<> {
        let bindings = self.bindings_for(id, group).unwrap();
        let edited = self.clone();
        let edit_actions = self.clone();
        let keys = self.clone();
        let selection = bindings.selection.clone();
        let hovering = self.clone();
        let definition = self.clone();
        let theme = self.theme.get();
        let font = self.document_font();
        let (styles, fallback, minimap) = {
            let rt = self.runtime.lock().unwrap();
            let doc = rt.workspace.get(id).unwrap();
            let revision = doc.editor.revision();
            // Materialize the immutable document only when its revision/path
            // changes; TextDocument caches as_str for subsequent paints.
            let styles = syntax::spans(
                id,
                revision,
                doc.path.as_deref(),
                &doc.editor.document.as_str(),
            );
            (
                styles,
                syntax::fallback_reason(id, revision, doc.path.as_deref()),
                (doc.editor.document.clone(), doc.path.clone(), revision),
            )
        };
        let snapshot = if self.minimap_visible.get() {
            self.runtime.lock().unwrap().minimap.snapshot(
                id,
                minimap.2,
                minimap.1.as_deref(),
                &minimap.0,
            )
        } else {
            Arc::new(kureha_code::minimap::Snapshot::empty(theme.clone()))
        };
        let show_minimap = self.minimap_visible.get() && snapshot.source_len > 0;
        let minimap_scroll = bindings.scroll.clone();
        let editor = TextView::with_document(bindings.document, bindings.selection)
            .on_edit_action(move |action| {
                if edit_actions.group_id(group) != Some(id) || edit_actions.blocked() {
                    return;
                }
                edit_actions.focus_group(group);
                use scarlet_ui::clipboard::TextEditAction;
                match action {
                    TextEditAction::Copy => edit_actions.copy(false),
                    TextEditAction::Cut => edit_actions.copy(true),
                    TextEditAction::Paste => edit_actions.paste(),
                    TextEditAction::SelectAll => edit_actions.select_all(),
                }
            })
            .inlay_hints(self.language_inlay_hints(id))
            .text_spans(styles.clone())
            .diagnostic_spans(self.language_diagnostics(id))
            .caret_rect_state(if self.focused_group.get() == group {
                self.caret_rect.clone()
            } else {
                self.inactive_caret_rect.clone()
            })
            .on_hover(move |hit| {
                if hovering.focused_group.get() == group {
                    hovering.pointer_hover(id, hit.map(|hit| (hit.byte_offset, hit.position)))
                }
            })
            .on_modified_click(move |hit| {
                definition.focus_group(group);
                definition.definition_at(id, hit.byte_offset);
            })
            .autofocus(
                self.focused_group.get() == group
                    && !self.find_open.get()
                    && !self.nav.is_open()
                    && !self.project.wants_focus()
                    && !self.git_wants_focus()
                    && !self.language_rename_open(),
            )
            .scroll_state(bindings.scroll)
            .wrap_mode(self.preferences.get().wrap_mode())
            .line_numbers(true)
            .current_line_highlight(true)
            .tab_mode(if self.preferences.get().insert_spaces {
                TabMode::Spaces(self.preferences.get().tab_size as u8)
            } else {
                TabMode::Tab
            })
            .font_size(theme.editor_font_size())
            .padding(10.0)
            .reveal_selection_on_change(true)
            .border_color(Color::TRANSPARENT)
            .focused_border_color(Color::TRANSPARENT)
            .on_text_change(move |delta| {
                edited.edit(id, delta);
                edited.schedule_completion(id, delta);
                // Document state rebuilds only this editor's decorations.
                // Workbench chrome changes only when the dirty flag changes.
            });
        let editor = theme
            .style_text_view(editor)
            .borderless()
            .border_color(Color::TRANSPARENT)
            .focused_border_color(Color::TRANSPARENT);
        let editor = if let Some(stack) = &font {
            editor.font_stack(stack.clone())
        } else {
            editor
        };
        let preferences = self.preferences.get();
        let modifiers = self.clone();
        let editor = indent::DecoratedEditor::new(
            editor,
            minimap.2,
            preferences.indent_depth_background,
            preferences.active_block_guide && self.focused_group.get() == group,
            theme.editor_colors(),
        )
        .indent_size(preferences.tab_size)
        .decorations(
            &minimap.0.as_str(),
            &if preferences.active_block_guide {
                syntax::bracket_spans(id, minimap.2, minimap.1.as_deref())
            } else {
                Vec::new()
            },
            self.definition_link(id),
        )
        .link_style(&styles)
        .observe(move |event| modifiers.definition_modifiers(event));
        let editor = editor
            .frame(f32::INFINITY, f32::INFINITY)
            .on_event_capture(move |event| {
                if keys.nav.capture_editor_input(event) {
                    return true;
                }
                if matches!(
                    event,
                    Event::Mouse(scarlet_ui::event::MouseEvent::ButtonPressed { .. })
                ) {
                    keys.focus_group(group);
                }
                if let Event::Mouse(MouseEvent::Wheel {
                    delta_x, delta_y, ..
                }) = event
                {
                    if (*delta_x != 0.0 || *delta_y != 0.0) && keys.focused_group.get() == group {
                        keys.dismiss_hover_for_scroll();
                    }
                }
                if !keys.editable(id)
                    && matches!(
                        event,
                        Event::Keyboard(_)
                            | Event::TextInputPreedit { .. }
                            | Event::TextInputCommit { .. }
                            | Event::TextInputDeleteSurroundingText { .. }
                    )
                {
                    return true;
                }
                if let Some(doc) = keys.runtime.lock().unwrap().workspace.get_mut(id) {
                    doc.editor.moved(selection.get());
                }
                if let Event::Keyboard(KeyEvent::Pressed { keycode, modifiers }) = event {
                    if keys.code_edit_key(*keycode, *modifiers) {
                        return true;
                    }
                    // Only while the code editor has focus, after built-in keys.
                    if keys.extension_key(*keycode, *modifiers) {
                        return true;
                    }
                    if modifiers.primary() {
                        match keycode {
                            KeyCode::Char('z' | 'Z') => keys.undo(modifiers.shift),
                            KeyCode::Char('y' | 'Y') => keys.undo(true),
                            KeyCode::Char('x' | 'X') => keys.copy(true),
                            KeyCode::Char('c' | 'C') => keys.copy(false),
                            KeyCode::Char('v' | 'V') => keys.paste(),
                            KeyCode::Char('a' | 'A') => keys.select_all(),
                            _ => return false,
                        }
                        return true;
                    }
                }
                false
            })
            .key(id);
        Surface::section(vstack! {
            if_view!(fallback.is_some(),
                Text::new(fallback.unwrap_or("")).font_size(11.0)
                    .color(theme.colors().muted).padding(6.0),
                VStack::new(())),
            kureha_code::minimap::Minimap::new(snapshot,minimap_scroll,theme.clone())
                .width(if self.pane_order().len() > 1 {54.0} else {100.0})
                .enabled(show_minimap)
                .with_editor(
                    ZStack::new((editor,if_view!(self.focused_group.get()==group,self.language_popup(),VStack::new(())),if_view!(self.find_open.get() && self.focused_group.get()==group,super::popup::Anchored::top_right(self.find_view()),VStack::new(())))).alignment(Alignment::TopLeading)
                        .frame(f32::INFINITY,f32::INFINITY),
                    self.preferences.get().word_wrap,
                ).frame(f32::INFINITY,f32::INFINITY),
        }
        .spacing(0.0)
        .frame(f32::INFINITY, f32::INFINITY))
        .fill(theme.editor_colors().background).corner_radius(12.0).clip_content(true)
        .padding_insets(EdgeInsets::new(4.0, 0.0, 4.0, 4.0))
    }

    pub(super) fn explorer_view(&self) -> impl View + Clone + use<> {
        let theme = self.theme.get();
        let open = self.clone();
        let refresh = self.clone();
        let empty_open = self.clone();
        let rows = self.clone();
        let has_root = self.runtime.lock().unwrap().explorer.root.is_some();
        let activate = self.clone();
        vstack! {
            hstack! {
                Text::new("Explorer").font_size(13.0).color(theme.colors().foreground),
                Spacer::new(),
                icon_button(Icon::FolderOpen, "Open Folder", "Ctrl+Shift+O", true, move || open.show_folder()),
                icon_button(Icon::Refresh, "Refresh Explorer", "", has_root, move || {
                    let root = refresh.runtime.lock().unwrap().explorer.root.clone();
                    if let Some(root) = root { refresh.open_folder(root); }
                }),
            }.spacing(2.0).padding_insets(EdgeInsets::new(14.0, 4.0, 8.0, 8.0)),
            if_view!(has_root,
                ListView::new(self.tree_rows.clone(), self.tree_selected.clone(), 27.0, move |index, row: Row, selected| {
                    let app = rows.clone();
                    let enabled = row.path.is_some();
                    let menu = app.tree_menu(&row);
                    let icon = if row.directory { file_icons::folder(row.expanded) }
                        else { file_icons::for_path(row.path.as_deref()) };
                    let chosen = selected == Some(index);
                    // Git: tint changed entries; a letter for files, a dot for folders.
                    let change_color = row.git.map(|change| match change {
                        Change::Conflicted => theme.colors().error,
                        Change::Modified | Change::Deleted => theme.colors().warning,
                        Change::Untracked | Change::Added | Change::Renamed => theme.colors().accent,
                    });
                    let mark = match row.git {
                        Some(_) if row.directory => "•",
                        Some(change) => change.letter(),
                        None => "",
                    };
                    // One flat row, so a long name shortens before the mark.
                    list_item(hstack! {
                        Spacer::new().frame(row.depth as f32 * 14.0 + 4.0, 1.0),
                        icon.view(),
                        Spacer::new().frame(6.0, 1.0),
                        Text::new(row.label.clone()).font_size(13.0).color(if !enabled { theme.colors().muted } else if chosen { theme.colors().emphasis(theme.colors().elevated) } else { change_color.unwrap_or(theme.colors().foreground) }),
                        Spacer::new(),
                        Text::new(mark).font_size(11.0).color(change_color.unwrap_or(theme.colors().muted)).padding_insets(EdgeInsets::new(0.0, 0.0, 8.0, 0.0)),
                    }.spacing(0.0).frame(f32::INFINITY, 27.0)
                        .clip(), chosen, enabled, theme.colors(),
                        move || app.open_tree_row(row.clone(), index)).context_menu(menu)
                }).item_key(|row| row.key.clone().into())
                  .keyboard_selection(true)
                  .on_activate(move |index| if let Some(row) = activate.tree_rows.get().get(index) {
                      activate.open_tree_row(row.clone(), index);
                  })
                  .frame(f32::INFINITY, f32::INFINITY),
                vstack! {
                    IconView::new(Icon::Folder).size(IconSize::Large).color(theme.colors().muted),
                    Text::new("No folder open").font_size(13.0).color(theme.colors().foreground),
                    Text::new("Explore your project files").font_size(11.0).color(theme.colors().muted),
                    Button::new("Open Folder").icon(Icon::Plus).icon_size(IconSize::Small)
                        .font_size(13.0).padding(12.0).material(theme.input_material())
                        .on_click(move || empty_open.show_folder()),
                    Spacer::new(),
                }.spacing(12.0).padding_insets(EdgeInsets::new(12.0, 28.0, 12.0, 12.0))
                    .frame(f32::INFINITY, f32::INFINITY)
            ),
        }.spacing(0.0).frame(f32::INFINITY, f32::INFINITY)
    }

    /// The commands for one tab.
    fn tab_menu(&self, group: usize, id: TabId) -> scarlet_ui::views::Menu {
        use scarlet_ui::views::{Menu, MenuItemContent};
        let run = |action: fn(&App, TabId)| {
            let app = self.clone();
            move || {
                app.focus_group(group);
                action(&app, id);
            }
        };
        Menu::new(vec![
            MenuItemContent::new("Close Tab")
                .shortcut(platform_keys("Ctrl+W"))
                .callback(run(|app, id| app.request_close(Some(id)))),
            MenuItemContent::separator(),
            MenuItemContent::new("Split Right").callback(run(|app, id| {
                app.activate(id);
                app.split_editor(false);
            })),
            MenuItemContent::new("Split Down").callback(run(|app, id| {
                app.activate(id);
                app.split_editor(true);
            })),
        ])
    }

    /// The commands for one entry of the explorer.
    fn tree_menu(&self, row: &Row) -> scarlet_ui::views::Menu {
        use scarlet_ui::views::{Menu, MenuItemContent};
        let path = row.path.clone().unwrap_or_default();
        let known = row.path.is_some();
        let relative = {
            let rt = self.runtime.lock().unwrap();
            rt.explorer
                .root
                .as_ref()
                .and_then(|root| path.strip_prefix(root).ok())
                .filter(|path| !path.as_os_str().is_empty())
                .map(Path::to_path_buf)
        };
        let copy = |path: PathBuf| {
            let app = self.clone();
            move || app.copy_text(path.display().to_string())
        };
        let open = self.clone();
        let target = path.clone();
        let mut items = Vec::new();
        if !row.directory {
            items.push(
                MenuItemContent::new("Open")
                    .enabled(known)
                    .callback(move || open.open(target.clone())),
            );
            items.push(MenuItemContent::separator());
        }
        items.push(
            MenuItemContent::new("Copy Path")
                .enabled(known)
                .callback(copy(path)),
        );
        items.push(
            MenuItemContent::new("Copy Relative Path")
                .enabled(relative.is_some())
                .callback(copy(relative.unwrap_or_default())),
        );
        Menu::new(items)
    }

    fn find_view(&self) -> impl View + Clone + use<> {
        let theme = self.theme.get();
        let submit = self.clone();
        let previous = self.clone();
        let next = self.clone();
        let replace = self.clone();
        let all = self.clone();
        let close = self.clone();
        let case = self.clone();
        let word = self.clone();
        let regex = self.clone();
        let options = self.find_options.get();
        vstack! {
            hstack! {
                super::controls::text_field(self.query.clone(), &theme).placeholder("Find").autofocus(true)
                    .on_submit(move || submit.find(false)).frame_width(f32::INFINITY),
                icon_button(Icon::ChevronUp, "Previous Match", "Shift+F3", true, move || previous.find(true)),
                icon_button(Icon::ChevronDown, "Next Match", "F3", true, move || next.find(false)),
                icon_button(Icon::X, "Close", "Esc", true, move || close.find_open.set(false)),
            }.spacing(6.0),
            hstack! {
                super::controls::text_field(self.replacement.clone(), &theme).placeholder("Replace with").frame_width(f32::INFINITY),
                Button::new("Replace").header_style().on_click(move || replace.replace_match()),
                Button::new("Replace All").header_style().on_click(move || all.replace_all()),
            }.spacing(6.0),
            hstack! {
                option_button("Aa", "Match Case", options.match_case, theme.colors().selection, move || case.find_options.update(|o| o.match_case = !o.match_case)),
                option_button("Whole Word", "Match Whole Word", options.whole_word, theme.colors().selection, move || word.find_options.update(|o| o.whole_word = !o.whole_word)),
                option_button(".*", "Use Regular Expression", options.regex, theme.colors().selection, move || regex.find_options.update(|o| o.regex = !o.regex)),
                Spacer::new(),
            }.spacing(4.0),
            Text::from_state(self.search_status.clone()).font_size(11.0).color(theme.colors().muted),
        }.alignment(Alignment::Leading).spacing(6.0).padding(10.0).surface_style(theme.popup_style()).corner_radius(10.0).clip_content(true)
    }

    /// Presents the questions that block the workbench; empty by itself.
    fn alerts(&self) -> impl View + Clone + use<> {
        let closing = self.clone();
        let discarding = self.clone();
        VStack::new(())
            .alert_item(self.confirming.clone(), move |name| {
                closing.confirm_close(name)
            })
            .alert_item(self.git_discard(), move |target| {
                discarding.confirm_discard(target)
            })
            .palette(self.theme.get().alert_palette())
    }

    /// Asked over the workbench when closing would lose edits.
    fn confirm_close(&self, name: String) -> Alert {
        let save = self.clone();
        let discard = self.clone();
        let cancel = self.clone();
        Alert::new(format!("Save changes to {name}?"))
            .message("Your changes will be lost if you discard them.")
            .button(AlertButton::new("Save", move || save.save_close()).default_action())
            .button(AlertButton::destructive("Discard", move || {
                discard.discard_close()
            }))
            .button(AlertButton::cancel("Cancel").on_choose(move || cancel.cancel_close()))
    }

    pub(super) fn item(
        &self,
        id: &str,
        label: &str,
        shortcut: &str,
        action: fn(&App),
    ) -> MenuEntry {
        let app = self.clone();
        let shortcut = if matches!(id, "completion" | "go-to-line") {
            shortcut.into()
        } else {
            platform_keys(shortcut)
        };
        MenuEntry::Item(
            MenuItemModel::new(id, label)
                .shortcut(shortcut)
                .on_activate(Arc::new(move || {
                    app.runtime.lock().unwrap().menu_actions.push(action);
                    kureha_code::pulse::wake();
                })),
        )
    }

    pub(super) fn menu(&self) -> MenuBarModel {
        MenuBarModel::new(vec![
            MenuItemModel::app().children(vec![self.item(
                "settings",
                "Settings…",
                "Ctrl+,",
                App::open_settings,
            )]),
            MenuItemModel::new("file", "File").children(vec![
                self.item("new", "New File", "Ctrl+N", App::new_document),
                self.item("open", "Open File…", "Ctrl+O", |a| {
                    a.picker(DialogPurpose::Open)
                }),
                self.item(
                    "open-folder",
                    "Open Folder…",
                    "Ctrl+Shift+O",
                    App::show_folder,
                ),
                MenuEntry::Separator,
                self.item("save", "Save", "Ctrl+S", App::save),
                self.item("save-all", "Save All", "Ctrl+Alt+S", App::save_all),
                self.item("save-as", "Save As…", "Ctrl+Shift+S", |a| a.save_as()),
                MenuEntry::Separator,
                self.item("close", "Close Tab", "Ctrl+W", |a| a.close_active()),
                self.item("close-window", "Close Window", "Ctrl+Shift+W", |a| {
                    a.request_close(None)
                }),
            ]),
            MenuItemModel::new("edit", "Edit").children(vec![
                self.item("undo", "Undo", "Ctrl+Z", |a| a.undo(false)),
                self.item("redo", "Redo", "Ctrl+Shift+Z", |a| a.undo(true)),
                MenuEntry::Separator,
                self.item("cut", "Cut", "Ctrl+X", |a| a.copy(true)),
                self.item("copy", "Copy", "Ctrl+C", |a| a.copy(false)),
                self.item("paste", "Paste", "Ctrl+V", App::paste),
                self.item("select-all", "Select All", "Ctrl+A", App::select_all),
                MenuEntry::Separator,
                self.item("toggle-comment", "Toggle Line Comment", "Ctrl+/", |a| {
                    a.edit_command(super::editing_ui::Command::Comment)
                }),
                self.item("indent", "Indent Line", "Ctrl+]", |a| {
                    a.edit_command(super::editing_ui::Command::Indent)
                }),
                self.item("outdent", "Outdent Line", "Ctrl+[", |a| {
                    a.edit_command(super::editing_ui::Command::Outdent)
                }),
                self.item("move-line-up", "Move Line Up", "Alt+Up", |a| {
                    a.edit_command(super::editing_ui::Command::MoveUp)
                }),
                self.item("move-line-down", "Move Line Down", "Alt+Down", |a| {
                    a.edit_command(super::editing_ui::Command::MoveDown)
                }),
                self.item("duplicate-line-up", "Copy Line Up", "Alt+Shift+Up", |a| {
                    a.edit_command(super::editing_ui::Command::DuplicateUp)
                }),
                self.item(
                    "duplicate-line-down",
                    "Copy Line Down",
                    "Alt+Shift+Down",
                    |a| a.edit_command(super::editing_ui::Command::DuplicateDown),
                ),
                MenuEntry::Separator,
                self.item("find", "Find…", "Ctrl+F", App::show_find),
                self.item(
                    "search-project",
                    "Find in Files…",
                    "Ctrl+Shift+F",
                    App::show_project_search,
                ),
                self.item(
                    "replace",
                    "Replace…",
                    if cfg!(target_os = "macos") {
                        "Cmd+Alt+F"
                    } else {
                        "Ctrl+H"
                    },
                    App::show_find,
                ),
                self.item("find-next", "Find Next", "F3", |a| a.find(false)),
                self.item("find-previous", "Find Previous", "Shift+F3", |a| {
                    a.find(true)
                }),
            ]),
            MenuItemModel::new("view", "View").children(vec![
                self.item("quick-open", "Quick Open…", "Ctrl+P", App::show_quick_open),
                self.item(
                    "command-palette",
                    "Command Palette…",
                    "Ctrl+Shift+P",
                    App::show_commands,
                ),
                self.item("go-to-line", "Go to Line…", "Ctrl+G", App::show_go_to_line),
                MenuEntry::Separator,
                self.item(
                    "markdown-preview",
                    "Open Markdown Preview",
                    "Ctrl+Shift+V",
                    App::open_markdown_preview,
                ),
                self.item(
                    "markdown-preview-side",
                    "Open Markdown Preview to Side",
                    "",
                    App::markdown_preview_to_side,
                ),
                self.item(
                    "markdown-source",
                    "Show Markdown Source",
                    "",
                    App::markdown_source,
                ),
                self.item(
                    "markdown-file-sync",
                    "Toggle Markdown File Sync",
                    "",
                    App::markdown_follow_toggle,
                ),
                self.item(
                    "markdown-scroll-sync",
                    "Toggle Markdown Scroll Sync",
                    "",
                    App::markdown_scroll_toggle,
                ),
                MenuEntry::Separator,
                self.item("split-right", "Split Editor Right", "Ctrl+\\", |a| {
                    a.split_editor(false)
                }),
                self.item("split-down", "Split Editor Down", "Ctrl+Shift+\\", |a| {
                    a.split_editor(true)
                }),
                self.item(
                    "focus-other-group",
                    "Focus Other Editor Group",
                    "",
                    App::focus_other_group,
                ),
                self.item("close-group", "Close Editor Group", "", App::close_split),
                MenuEntry::Separator,
                self.item(
                    "go-back",
                    "Go Back",
                    if cfg!(target_os = "macos") {
                        "Ctrl+-"
                    } else {
                        "Alt+Left"
                    },
                    App::go_back,
                ),
                self.item(
                    "go-forward",
                    "Go Forward",
                    if cfg!(target_os = "macos") {
                        "Ctrl+Shift+-"
                    } else {
                        "Alt+Right"
                    },
                    App::go_forward,
                ),
                MenuEntry::Separator,
                self.item(
                    "theme-edit",
                    "Customize Theme…",
                    "",
                    App::open_theme_settings,
                ),
                self.item(
                    "theme-reload",
                    "Reload Custom Theme",
                    "",
                    App::reload_theme_settings,
                ),
                self.item("select-color-theme", "Select Color Theme…", "", |a| {
                    a.show_theme_picker(false)
                }),
                self.item("select-code-theme", "Select Code Color Theme…", "", |a| {
                    a.show_theme_picker(true)
                }),
                MenuEntry::Separator,
                self.item(
                    "word-wrap",
                    "Toggle Word Wrap",
                    "Alt+Z",
                    App::toggle_word_wrap,
                ),
                self.item(
                    "minimap",
                    if self.minimap_visible.get() {
                        "Hide Minimap"
                    } else {
                        "Show Minimap"
                    },
                    "",
                    App::toggle_minimap,
                ),
                self.item(
                    "new-terminal",
                    "New Terminal",
                    "Ctrl+Shift+`",
                    App::new_terminal,
                ),
                self.item("panel", "Toggle Panel", "Ctrl+J", App::toggle_panel),
            ]),
            MenuItemModel::new("code", "Code").children(vec![
                self.item(
                    "format",
                    "Format Document",
                    "Alt+Shift+F",
                    App::format_document,
                ),
                self.item(
                    "rename",
                    "Rename Symbol in Current File…",
                    "F2",
                    App::show_rename,
                ),
                self.item(
                    "references",
                    "Find References",
                    "Shift+F12",
                    App::find_references,
                ),
                MenuEntry::Separator,
                self.item("completion", "Completion", "Ctrl+Space", |a| {
                    a.language_request("textDocument/completion")
                }),
                self.item("definition", "Go to Definition", "F12", |a| {
                    a.language_request("textDocument/definition")
                }),
                self.item("hover", "Show Hover", "", |a| {
                    a.language_request("textDocument/hover")
                }),
                self.item("problems", "Problems", "", App::show_problems),
                MenuEntry::Separator,
                self.item(
                    "restart-language-server",
                    "Restart Language Server",
                    "",
                    App::restart_language_server,
                ),
            ]),
        ])
    }
}

/// Keep document/decorations updates out of the workbench's subscription list.
#[derive(Clone)]
struct LiveEditor {
    app: App,
    id: DocumentId,
    group: usize,
    document: State<TextDocument>,
}

impl View for LiveEditor {
    fn create_element(&self) -> Box<dyn Element> {
        Box::new(ComponentElement::new_with_builder(self.clone(), |view| {
            Box::new(view.app.editor_content(view.id, view.group))
        }))
    }

    fn listenables(&self) -> Vec<&dyn Listenable> {
        vec![
            &self.document,
            &self.app.syntax_revision,
            &self.app.preferences,
        ]
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A split belongs to its subtree; adding a right pane never rotates a bottom pane.
#[derive(Clone)]
struct PaneStack {
    app: App,
    layout: groups::PaneLayout,
}

impl View for PaneStack {
    fn create_element(&self) -> Box<dyn Element> {
        Box::new(scarlet_ui::element::ComponentElement::new_with_builder(
            self.clone(),
            build_panes,
        ))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn build_panes(stack: &PaneStack) -> Box<dyn View> {
    match &stack.layout {
        groups::PaneLayout::Leaf(group) => Box::new(stack.app.editor_group(*group)),
        groups::PaneLayout::Split {
            id,
            down,
            fraction,
            first,
            second,
        } => {
            let min = if *down { 80.0 } else { 100.0 };
            Box::new(
                SplitView::new(
                    PaneStack {
                        app: stack.app.clone(),
                        layout: *first.clone(),
                    },
                    PaneStack {
                        app: stack.app.clone(),
                        layout: *second.clone(),
                    },
                )
                .axis(if *down {
                    scarlet_ui::views::SplitAxis::Vertical
                } else {
                    scarlet_ui::views::SplitAxis::Horizontal
                })
                .fraction(*fraction)
                .min_first(min)
                .min_second(min)
                .divider_thickness(10.0)
                .divider_hit_slop(0.0)
                .divider_colors(
                    Color::TRANSPARENT,
                    stack.app.theme.get().colors().accent.with_opacity(0.12),
                )
                .frame(f32::INFINITY, f32::INFINITY)
                .key(format!("pane-split-{id}")),
            )
        }
    }
}
