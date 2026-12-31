use kureha_code::editor::Editor;

use super::*;
use scarlet_ui::clipboard::{ClipboardError, ClipboardProvider};
use std::time::{Duration, Instant};

#[test]
fn word_wrap_toggle_preserves_document_and_expands_under_minimap() {
    use scarlet_ui::{pipeline::RenderingPipeline, views::TextViewRenderObject};

    fn editor(element: &dyn Element) -> Option<(ElementId, f32, usize)> {
        if let Some(text) = element
            .render_object()
            .and_then(|r| r.as_any().downcast_ref::<TextViewRenderObject>())
        {
            return Some((
                element.id(),
                text.size().width,
                text.text_layout().visual_lines.len(),
            ));
        }
        element
            .children()
            .iter()
            .find_map(|child| editor(child.as_ref()))
    }

    let source = format!(
        "    let value = \"{}\";\nend",
        "折り返し表示 long_source_code ".repeat(12)
    );
    let app = test_app(&source, None, false);
    let mut pipeline = RenderingPipeline::new();
    let window = || {
        Window::new("Wrap", app.content())
            .decorated(false)
            .size(Size::new(900.0, 500.0))
    };
    pipeline.set_root(window().create_element());
    pipeline.layout_initial();
    let (id, width, rows) = editor(pipeline.element_tree().root().unwrap()).unwrap();
    assert!(app.preferences.get().word_wrap);
    assert!(rows > 2);
    let mut modifiers = scarlet_ui::event::KeyModifiers::empty();
    modifiers.alt = true;
    for wrapped in [false, true] {
        pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
            keycode: KeyCode::Char('z'),
            modifiers,
        }));
        pipeline.handle_event(&Event::Keyboard(KeyEvent::Char { c: 'z' }));
        pipeline.handle_event(&Event::Keyboard(KeyEvent::Released {
            keycode: KeyCode::Char('z'),
            modifiers,
        }));
        assert_eq!(app.preferences.get().word_wrap, wrapped);
        pipeline
            .element_tree_mut()
            .root_mut()
            .unwrap()
            .update(&window());
        pipeline.layout_initial();
        let (next_id, next_width, next_rows) =
            editor(pipeline.element_tree().root().unwrap()).unwrap();
        assert_eq!(next_id, id, "switching wrap must retain the text view");
        assert_eq!(next_width, width + if wrapped { 0.0 } else { 100.0 });
        assert_eq!(next_rows > 2, wrapped);
        assert_eq!(
            app.runtime.lock().unwrap().workspace.documents[0]
                .editor
                .document
                .as_str()
                .as_ref(),
            source
        );
        if let Some(dir) = std::env::var_os("KUREHA_WRAP_PREVIEW") {
            let dir = PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let buffer = pipeline.render().unwrap();
            let rgb: Vec<_> = buffer
                .data()
                .chunks_exact(4)
                .flat_map(|p| [p[2], p[1], p[0]])
                .collect();
            image::save_buffer(
                dir.join(if wrapped {
                    "wrap-on.png"
                } else {
                    "wrap-off.png"
                }),
                &rgb,
                buffer.width(),
                buffer.height(),
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
    }
    pipeline.teardown();
}

#[test]
fn shifted_split_shortcut_accepts_logical_pipe_character() {
    use scarlet_ui::pipeline::RenderingPipeline;
    let app = test_app("first\nsecond", None, false);
    let mut pipeline = RenderingPipeline::new();
    pipeline.set_paint_enabled(false);
    pipeline.set_root(
        Window::new("Editor", app.content())
            .decorated(false)
            .size(Size::new(1100.0, 760.0))
            .create_element(),
    );
    pipeline.layout_initial();
    pipeline.render();
    let mut modifiers = scarlet_ui::event::KeyModifiers::empty();
    if cfg!(target_os = "macos") {
        modifiers.super_key = true;
    } else {
        modifiers.control = true;
    }
    modifiers.shift = true;
    pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
        keycode: KeyCode::Char('|'),
        modifiers,
    }));
    assert!(matches!(
        app.pane_layout.get(),
        groups::PaneLayout::Split { down: true, .. }
    ));
    assert_eq!(
        app.panes.get().get(1).copied().flatten(),
        Some(app.group_id(0).unwrap())
    );
    pipeline.teardown();
}

#[test]
fn split_editors_share_text_and_undo_but_keep_tabs_selection_and_scroll_independent() {
    let app = test_app("first\nsecond\nthird", Some("RIGHT"), false);
    let id = app.document_id();
    let left = app.bindings(id).unwrap();
    left.selection.set(TextSelection::collapsed(3));
    left.scroll.set(TextViewScroll { x: 10.0, y: 42.0 });
    app.split_editor(false);
    let right = app.bindings(id).unwrap();
    right.selection.set(TextSelection {
        anchor: TextPosition::new(6),
        caret: TextPosition::new(12),
    });
    right.scroll.set(TextViewScroll { x: 0.0, y: 90.0 });
    app.paste();
    finish_clipboard(&app);
    assert_eq!(left.document.get().as_str(), "first\nRIGHT\nthird");
    assert_eq!(left.selection.get(), TextSelection::collapsed(3));
    assert_eq!(left.scroll.get().y, 42.0);
    assert_eq!(right.scroll.get().y, 90.0);
    app.undo(false);
    assert_eq!(left.document.get().as_str(), "first\nsecond\nthird");
    assert_eq!(right.selection.get().normalized_range(), Some(6..12));
    app.new_document();
    let other = app.document_id();
    assert_ne!(other, id);
    assert_eq!(app.group_id(0).unwrap(), id);
    assert_eq!(app.group_id(1).unwrap(), other);
    app.activate(id);
    app.select_all();
    app.paste();
    finish_clipboard(&app);
    app.request_close(Some(id));
    assert!(app.runtime.lock().unwrap().close.is_none());
    assert!(
        app.runtime
            .lock()
            .unwrap()
            .workspace
            .get(id)
            .unwrap()
            .editor
            .dirty()
    );
    assert_eq!(app.group_id(0).unwrap(), id);
    app.close_split();
    assert!(app.panes.get().get(1).copied().flatten().is_none());
    assert!(app.runtime.lock().unwrap().group_tabs[0].contains(&other));
}

struct TestClipboard {
    text: Arc<Mutex<Option<String>>>,
    fail_write: bool,
}

#[test]
fn save_all_writes_dirty_buffers_and_stops_before_overwriting_external_edits() {
    let root = std::env::temp_dir().join(format!("kureha-save-all-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let app = App::with_document();
    let mut ids = Vec::new();
    for name in ["a.rs", "b.rs", "c.rs"] {
        let path = root.join(name);
        std::fs::write(&path, "before\n").unwrap();
        let id = app.runtime.lock().unwrap().workspace.open(path, "before\n");
        app.activate(id);
        let doc = app.bindings(id).unwrap();
        doc.selection.set(TextSelection::collapsed(0));
        app.edit_command(super::editing_ui::Command::Indent);
        ids.push(id);
    }
    std::fs::write(root.join("b.rs"), "external\n").unwrap();
    app.save_all();
    let until = Instant::now() + Duration::from_secs(5);
    while app.runtime.lock().unwrap().job.is_some() {
        app.poll();
        assert!(Instant::now() < until);
        thread::yield_now();
    }
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "    before\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("b.rs")).unwrap(),
        "external\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("c.rs")).unwrap(),
        "before\n"
    );
    assert!(app.status.get().contains("changed on disk"));
    assert!(app.runtime.lock().unwrap().save_all.is_empty());
    std::fs::write(root.join("b.rs"), "before\n").unwrap();
    app.save_all();
    while app.runtime.lock().unwrap().job.is_some() {
        app.poll();
        assert!(Instant::now() < until);
        thread::yield_now();
    }
    for id in ids {
        assert!(
            !app.runtime
                .lock()
                .unwrap()
                .workspace
                .get(id)
                .unwrap()
                .editor
                .dirty()
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.join("c.rs")).unwrap(),
        "    before\n"
    );
    std::fs::remove_dir_all(root).unwrap();
}

impl ClipboardProvider for TestClipboard {
    fn read_text(&self) -> std::result::Result<Option<String>, ClipboardError> {
        Ok(self.text.lock().unwrap().clone())
    }

    fn write_text(&self, text: &str) -> std::result::Result<(), ClipboardError> {
        if self.fail_write {
            return Err(ClipboardError::AccessDenied);
        }
        *self.text.lock().unwrap() = Some(text.into());
        Ok(())
    }
}

fn test_app(text: &str, clipboard_text: Option<&str>, fail_write: bool) -> App {
    let app = App::with_document();
    {
        let mut rt = app.runtime.lock().unwrap();
        rt.workspace.documents[0].editor = Editor::new(text);
        rt.clipboard = Some(TextClipboard::new(TestClipboard {
            text: Arc::new(Mutex::new(clipboard_text.map(str::to_owned))),
            fail_write,
        }));
    }
    app.sync_editor(app.document_id());
    app
}

fn finish_clipboard(app: &App) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        app.poll_clipboard();
        if app.runtime.lock().unwrap().clipboard_job.is_none() {
            return;
        }
        assert!(Instant::now() < deadline, "clipboard did not complete");
        thread::yield_now();
    }
}

fn clipboard_contents(app: &App) -> Option<String> {
    let handle = app
        .runtime
        .lock()
        .unwrap()
        .clipboard
        .as_ref()
        .unwrap()
        .read_text();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(result) = handle.try_take() {
            return result.unwrap();
        }
        assert!(Instant::now() < deadline, "clipboard read did not complete");
        thread::yield_now();
    }
}

#[test]
fn unselected_copy_and_cut_operate_on_complete_logical_lines() {
    for (source, caret, copied, remaining) in [
        ("first\nsecond\nlast", 2, "first\n", "second\nlast"),
        ("first\n  猫🍁\nlast", 11, "  猫🍁\n", "first\nlast"),
        ("first\n\nlast", 6, "\n", "first\nlast"),
        ("first\nlast", 8, "last\n", "first"),
        ("first\n", 6, "\n", "first"),
        ("only", 4, "only\n", ""),
        ("\n", 0, "\n", ""),
        ("first\nlast", 5, "first\n", "last"),
    ] {
        let app = test_app(source, None, false);
        let bindings = app.bindings(app.document_id()).unwrap();
        let selection = TextSelection::collapsed(caret);
        bindings.selection.set(selection);
        app.copy(false);
        finish_clipboard(&app);
        assert_eq!(clipboard_contents(&app).as_deref(), Some(copied));
        assert_eq!(bindings.document.get().as_str(), source);
        assert_eq!(bindings.selection.get(), selection);
        assert!(
            !app.runtime.lock().unwrap().workspace.documents[0]
                .editor
                .dirty()
        );
        app.copy(true);
        assert_eq!(
            bindings.document.get().as_str(),
            source,
            "wait for clipboard success"
        );
        finish_clipboard(&app);
        assert_eq!(clipboard_contents(&app).as_deref(), Some(copied));
        assert_eq!(bindings.document.get().as_str(), remaining);
        app.undo(false);
        assert_eq!(bindings.document.get().as_str(), source);
        assert_eq!(bindings.selection.get(), selection);
        app.undo(true);
        assert_eq!(bindings.document.get().as_str(), remaining);
    }
}

#[test]
fn unselected_cut_preserves_text_on_write_failure_or_caret_change() {
    for fail_write in [false, true] {
        let app = test_app("first\nsecond", Some("old"), fail_write);
        let bindings = app.bindings(app.document_id()).unwrap();
        bindings.selection.set(TextSelection::collapsed(8));
        app.copy(true);
        if !fail_write {
            bindings.selection.set(TextSelection::collapsed(0));
        }
        finish_clipboard(&app);
        assert_eq!(bindings.document.get().as_str(), "first\nsecond");
        assert!(
            !app.runtime.lock().unwrap().workspace.documents[0]
                .editor
                .dirty()
        );
        assert_eq!(
            clipboard_contents(&app).as_deref(),
            Some(if fail_write { "old" } else { "second\n" })
        );
    }
    let app = test_app("", Some("old"), false);
    for cut in [false, true] {
        app.copy(cut);
        assert!(app.runtime.lock().unwrap().clipboard_job.is_none());
        assert_eq!(clipboard_contents(&app).as_deref(), Some("old"));
    }
}

#[test]
fn primary_copy_and_cut_shortcuts_work_without_selection() {
    let app = test_app("first\nsecond", None, false);
    let mut pipeline = context_pipeline(&app);
    let bindings = app.bindings(app.document_id()).unwrap();
    bindings.selection.set(TextSelection::collapsed(2));
    let mut modifiers = scarlet_ui::event::KeyModifiers::empty();
    if cfg!(target_os = "macos") {
        modifiers.super_key = true;
    } else {
        modifiers.control = true;
    }
    for (key, remaining) in [('c', "first\nsecond"), ('x', "second")] {
        assert!(pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
            keycode: KeyCode::Char(key),
            modifiers,
        })));
        finish_clipboard(&app);
        assert_eq!(clipboard_contents(&app).as_deref(), Some("first\n"));
        assert_eq!(bindings.document.get().as_str(), remaining);
    }
    pipeline.teardown();
}

#[test]
fn copy_and_cut_preserve_unicode_and_cut_is_undoable() {
    let app = test_app("a猫🍁z", None, false);
    let selection = TextSelection {
        anchor: TextPosition::new(8),
        caret: TextPosition::new(1),
    };
    app.bindings(app.document_id())
        .unwrap()
        .selection
        .set(selection);
    app.copy(false);
    finish_clipboard(&app);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "a猫🍁z"
    );
    assert_eq!(
        app.bindings(app.document_id()).unwrap().selection.get(),
        selection
    );
    assert!(
        !app.runtime.lock().unwrap().workspace.documents[0]
            .editor
            .dirty()
    );
    app.copy(true);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "a猫🍁z"
    );
    finish_clipboard(&app);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "az"
    );
    assert_eq!(
        app.bindings(app.document_id()).unwrap().selection.get(),
        TextSelection::collapsed(1)
    );
    app.undo(false);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "a猫🍁z"
    );
    assert_eq!(
        app.bindings(app.document_id()).unwrap().selection.get(),
        selection
    );
    app.undo(true);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "az"
    );
    app.paste();
    finish_clipboard(&app);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "a猫🍁z"
    );
}

#[test]
fn failed_or_oversized_cut_never_deletes_text() {
    for text in [
        "猫 text".into(),
        "x".repeat(scarlet_ui::clipboard::MAX_TEXT_BYTES + 1),
    ] {
        let app = test_app(&text, Some("original clipboard"), true);
        app.select_all();
        let selection = app.bindings(app.document_id()).unwrap().selection.get();
        app.copy(true);
        finish_clipboard(&app);
        assert_eq!(
            app.bindings(app.document_id())
                .unwrap()
                .document
                .get()
                .as_str(),
            text
        );
        assert_eq!(
            app.bindings(app.document_id()).unwrap().selection.get(),
            selection
        );
        assert!(
            !app.runtime.lock().unwrap().workspace.documents[0]
                .editor
                .dirty()
        );
        assert!(app.status.get().contains("Focus") || app.status.get().contains("256 KiB"));
    }
}

#[test]
fn paste_normalizes_line_endings_and_restores_selection_on_undo() {
    let app = test_app("replace me", Some("猫\r\n🍁\rfin"), false);
    app.select_all();
    let selection = app.bindings(app.document_id()).unwrap().selection.get();
    app.paste();
    finish_clipboard(&app);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "猫\n🍁\nfin"
    );
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .selection
            .get()
            .caret
            .byte,
        "猫\n🍁\nfin".len()
    );
    app.undo(false);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "replace me"
    );
    assert_eq!(
        app.bindings(app.document_id()).unwrap().selection.get(),
        selection
    );
}

#[test]
fn clipboard_paste_undo_is_separate_from_adjacent_typing() {
    let app = test_app("", Some("猫🍁"), false);
    app.edit(
        app.document_id(),
        &EditDelta {
            replaced_range: 0..0,
            inserted: "before".into(),
        },
    );
    app.paste();
    finish_clipboard(&app);
    let byte = app
        .bindings(app.document_id())
        .unwrap()
        .selection
        .get()
        .caret
        .byte;
    app.edit(
        app.document_id(),
        &EditDelta {
            replaced_range: byte..byte,
            inserted: "after".into(),
        },
    );
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "before猫🍁after"
    );
    for text in ["before猫🍁", "before", ""] {
        app.undo(false);
        assert_eq!(
            app.bindings(app.document_id())
                .unwrap()
                .document
                .get()
                .as_str(),
            text
        );
        assert_eq!(
            app.bindings(app.document_id()).unwrap().selection.get(),
            TextSelection::collapsed(text.len())
        );
    }
    for text in ["before", "before猫🍁", "before猫🍁after"] {
        app.undo(true);
        assert_eq!(
            app.bindings(app.document_id())
                .unwrap()
                .document
                .get()
                .as_str(),
            text
        );
    }
}

#[test]
fn empty_clipboard_leaves_selection_and_history_alone() {
    for text in [None, Some("")] {
        let app = test_app("keep", text, false);
        app.select_all();
        let selection = app.bindings(app.document_id()).unwrap().selection.get();
        app.paste();
        finish_clipboard(&app);
        assert_eq!(
            app.bindings(app.document_id())
                .unwrap()
                .document
                .get()
                .as_str(),
            "keep"
        );
        assert_eq!(
            app.bindings(app.document_id()).unwrap().selection.get(),
            selection
        );
        assert!(
            !app.runtime.lock().unwrap().workspace.documents[0]
                .editor
                .dirty()
        );
        assert!(app.status.get().contains("empty"));
    }
}

#[test]
fn cut_and_paste_reject_changed_or_restored_targets() {
    let changes: [fn(&App); 4] = [
        |app| {
            app.bindings(app.document_id())
                .unwrap()
                .selection
                .set(TextSelection::collapsed(0))
        },
        |app| {
            let selection = app.bindings(app.document_id()).unwrap().selection.get();
            app.bindings(app.document_id())
                .unwrap()
                .selection
                .set(TextSelection::collapsed(0));
            app.bindings(app.document_id())
                .unwrap()
                .selection
                .set(selection);
        },
        |app| {
            app.edit(
                app.document_id(),
                &EditDelta {
                    replaced_range: 0..5,
                    inserted: "typed".into(),
                },
            );
            app.undo(false);
        },
        |app| {
            let mut rt = app.runtime.lock().unwrap();
            let revision = rt.workspace.documents[0].editor.revision();
            rt.workspace.documents[0].editor = Editor::new("other");
            assert_eq!(rt.workspace.documents[0].editor.revision(), revision);
            drop(rt);
            app.sync_editor(app.document_id());
            app.select_all();
        },
    ];
    for cut in [false, true] {
        for change in changes {
            let app = test_app("first", Some("replacement"), false);
            app.select_all();
            if cut {
                app.copy(true);
            } else {
                app.paste();
            }
            assert!(
                !!app.editable(app.document_id()),
                "clipboard must not freeze typing"
            );
            change(&app);
            let before = app.bindings(app.document_id()).unwrap().document.get();
            let selection = app.bindings(app.document_id()).unwrap().selection.get();
            finish_clipboard(&app);
            assert_eq!(
                app.bindings(app.document_id())
                    .unwrap()
                    .document
                    .get()
                    .as_str(),
                before.as_str()
            );
            assert_eq!(
                app.bindings(app.document_id()).unwrap().selection.get(),
                selection
            );
            assert!(app.status.get().contains("cancelled"));
        }
    }
}

#[test]
fn file_jobs_block_new_commands_and_drain_stale_clipboard_results() {
    for cut in [false, true] {
        let app = test_app("first", Some("replacement"), false);
        app.select_all();
        if cut {
            app.copy(true);
        } else {
            app.paste();
        }
        let (sender, receiver) = mpsc::channel();
        let id = app.document_id();
        app.runtime.lock().unwrap().job = Some(FileJob {
            operation: FileOperation::Save { id, revision: 0 },
            receiver,
        });
        finish_clipboard(&app);
        assert_eq!(
            app.bindings(app.document_id())
                .unwrap()
                .document
                .get()
                .as_str(),
            "first"
        );
        assert!(app.status.get().contains("cancelled"));
        app.copy(true);
        app.paste();
        assert!(app.runtime.lock().unwrap().clipboard_job.is_none());
        drop(sender);
    }

    // Even a file job that finishes before the clipboard must invalidate
    // its target; comparing only the current busy flag would miss this.
    let app = test_app("first", Some("replacement"), false);
    app.select_all();
    app.paste();
    let revision = app.runtime.lock().unwrap().workspace.documents[0]
        .editor
        .revision();
    app.worker(
        FileOperation::Save {
            id: app.document_id(),
            revision,
        },
        move || Ok(Completion::Save(PathBuf::from("saved.txt"), "first".into())),
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while !app.editable(app.document_id()) {
        app.poll();
        assert!(Instant::now() < deadline, "file job did not complete");
        thread::yield_now();
    }
    finish_clipboard(&app);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "first"
    );
    assert!(app.status.get().contains("cancelled"));
}

#[test]
fn menu_commands_are_queued_and_execute_on_poll() {
    use scarlet_ui::menu_model::{
        invoke_menu_callback, register_menu_callbacks, unregister_menu_callbacks,
    };
    let app = test_app("猫🍁", None, false);
    let window_id = u32::MAX;
    register_menu_callbacks(window_id, &app.menu());
    for id in ["select-all", "copy", "cut", "paste"] {
        let before = app.bindings(app.document_id()).unwrap().document.get();
        let selection = app.bindings(app.document_id()).unwrap().selection.get();
        assert!(invoke_menu_callback(window_id, id));
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.runtime.lock().unwrap().menu_actions.is_empty() {
            assert!(Instant::now() < deadline, "menu callback did not complete");
            thread::yield_now();
        }
        assert_eq!(
            app.bindings(app.document_id())
                .unwrap()
                .document
                .get()
                .as_str(),
            before.as_str()
        );
        assert_eq!(
            app.bindings(app.document_id()).unwrap().selection.get(),
            selection
        );
        assert!(app.runtime.lock().unwrap().clipboard_job.is_none());
        app.poll_menu();
        finish_clipboard(&app);
    }
    unregister_menu_callbacks(window_id);
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "猫🍁"
    );
}

#[test]
fn new_tabs_keep_unsaved_text_and_each_tabs_caret_scroll_and_undo() {
    let app = test_app("", None, false);
    let first = app.document_id();
    app.edit(
        first,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "first猫".into(),
        },
    );
    let bindings = app.bindings(first).unwrap();
    bindings.selection.set(TextSelection::collapsed(5));
    bindings.scroll.set(TextViewScroll { x: 12.0, y: 90.0 });
    app.new_document();
    let second = app.document_id();
    assert_ne!(first, second);
    app.edit(
        second,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "second".into(),
        },
    );
    app.activate(first);
    assert_eq!(bindings.document.get().as_str(), "first猫");
    assert_eq!(bindings.selection.get().caret.byte, 5);
    assert_eq!(bindings.scroll.get(), TextViewScroll { x: 12.0, y: 90.0 });
    app.undo(false);
    assert_eq!(bindings.document.get().as_str(), "");
    assert_eq!(
        app.bindings(second).unwrap().document.get().as_str(),
        "second"
    );
}

#[test]
fn clipboard_is_cancelled_after_switching_tabs_even_when_switching_back() {
    for cut in [false, true] {
        let app = test_app("first", Some("clipboard"), false);
        let first = app.document_id();
        app.select_all();
        if cut {
            app.copy(true);
        } else {
            app.paste();
        }
        app.new_document();
        let second = app.document_id();
        app.activate(first);
        finish_clipboard(&app);
        assert_eq!(
            app.bindings(first).unwrap().document.get().as_str(),
            "first"
        );
        assert_eq!(app.bindings(second).unwrap().document.get().as_str(), "");
        assert!(app.status.get().contains("cancelled"));
    }
}

#[test]
fn close_cancel_and_window_cancel_preserve_dirty_tabs_including_discard_decisions() {
    let app = test_app("", None, false);
    let first = app.document_id();
    app.edit(
        first,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "one".into(),
        },
    );
    app.new_document();
    let second = app.document_id();
    app.edit(
        second,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "two".into(),
        },
    );
    app.request_close(Some(first));
    assert_eq!(
        app.runtime.lock().unwrap().close.as_ref().unwrap().target,
        Some(first)
    );
    app.new_document();
    assert_eq!(app.runtime.lock().unwrap().workspace.documents.len(), 2);
    app.cancel_close();
    assert_eq!(app.bindings(first).unwrap().document.get().as_str(), "one");
    app.request_close(None);
    app.discard_close();
    assert_eq!(
        app.runtime.lock().unwrap().close.as_ref().unwrap().target,
        Some(second)
    );
    app.cancel_close();
    let rt = app.runtime.lock().unwrap();
    assert_eq!(rt.workspace.documents.len(), 2);
    assert!(rt.workspace.get(first).unwrap().editor.dirty());
    assert!(rt.workspace.get(second).unwrap().editor.dirty());
}

#[test]
fn closing_asks_with_an_alert_for_each_dirty_document() {
    use scarlet_ui::{event::KeyModifiers, pipeline::RenderingPipeline};
    let app = test_app("", None, false);
    let dirty = |id| {
        app.edit(
            id,
            &EditDelta {
                replaced_range: 0..0,
                inserted: "text".into(),
            },
        )
    };
    dirty(app.document_id());
    app.new_document();
    dirty(app.document_id());
    let mut pipeline = RenderingPipeline::new();
    pipeline.set_root(
        Window::new("Close", app.content())
            .decorated(false)
            .size(Size::new(900.0, 600.0))
            .create_element(),
    );
    pipeline.layout_initial();
    let mut keys = |keycodes: &[KeyCode]| {
        for keycode in keycodes {
            pipeline.render();
            pipeline.advance_animations(std::time::Duration::from_secs(1));
            pipeline.render();
            let modifiers = KeyModifiers::empty();
            for event in [
                KeyEvent::Pressed {
                    keycode: *keycode,
                    modifiers,
                },
                KeyEvent::Released {
                    keycode: *keycode,
                    modifiers,
                },
            ] {
                pipeline.handle_event(&Event::Keyboard(event));
            }
        }
    };
    let closing = || app.runtime.lock().unwrap().close.is_some();
    app.request_close(None);
    assert!(closing() && app.confirming.get().is_some());
    keys(&[KeyCode::Escape]);
    assert!(!closing() && app.confirming.get().is_none(), "cancelled");
    // Save, Discard, Cancel: two steps of Tab reach Discard. It asks about
    // the next document at once.
    app.request_close(None);
    keys(&[KeyCode::Tab, KeyCode::Tab, KeyCode::Enter]);
    assert!(closing() && app.confirming.get().is_some(), "asks again");
    assert_eq!(
        app.runtime
            .lock()
            .unwrap()
            .close
            .as_ref()
            .unwrap()
            .discarded
            .len(),
        1
    );
    // Without a window there is no dialog to choose a name in, so saving
    // cannot start and the closing ends instead of waiting forever.
    keys(&[KeyCode::Enter]);
    assert!(!closing() && app.confirming.get().is_none());
    assert_eq!(app.runtime.lock().unwrap().workspace.documents.len(), 2);
}

#[test]
fn a_save_that_fails_ends_the_closing_with_the_reason() {
    let app = test_app("", None, false);
    let id = app.document_id();
    app.edit(
        id,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "text".into(),
        },
    );
    app.request_close(Some(id));
    app.complete_file(
        FileOperation::Save { id, revision: 0 },
        Err("Disk full".into()),
    );
    let rt = app.runtime.lock().unwrap();
    assert!(rt.close.is_none() && rt.workspace.get(id).is_some());
    assert_eq!(app.status.get(), "Disk full");
}

#[test]
fn dropped_files_open_one_after_the_other() {
    let dir = std::env::temp_dir().join(format!("kureha-drop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let files: Vec<_> = ["one.txt", "two.txt"].map(|name| dir.join(name)).into();
    for file in &files {
        std::fs::write(file, "text").unwrap();
    }
    let app = App::new();
    app.open_dropped(files);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.runtime.lock().unwrap().workspace.documents.len() < 2 {
        assert!(std::time::Instant::now() < deadline, "the files open");
        app.poll();
        app.poll_dropped();
        thread::sleep(std::time::Duration::from_millis(5));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn discard_closes_only_target_and_save_completion_updates_original_tab() {
    let app = test_app("", None, false);
    let first = app.document_id();
    app.edit(
        first,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "one".into(),
        },
    );
    let revision = app
        .runtime
        .lock()
        .unwrap()
        .workspace
        .get(first)
        .unwrap()
        .editor
        .revision();
    app.new_document();
    let second = app.document_id();
    app.edit(
        second,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "two".into(),
        },
    );
    app.complete_file(
        FileOperation::Save {
            id: first,
            revision,
        },
        Ok(Completion::Save(PathBuf::from("first.txt"), "first".into())),
    );
    assert_eq!(app.document_id(), second);
    {
        let rt = app.runtime.lock().unwrap();
        assert!(!rt.workspace.get(first).unwrap().editor.dirty());
        assert!(rt.workspace.get(second).unwrap().editor.dirty());
        assert!(rt.workspace.get(second).unwrap().path.is_none());
    }
    app.request_close(Some(second));
    app.discard_close();
    assert!(app.bindings(second).is_none());
    assert_eq!(app.document_id(), first);
    assert_eq!(app.bindings(first).unwrap().document.get().as_str(), "one");
}

#[test]
fn saving_freezes_only_its_target_and_cannot_clean_newer_revision() {
    let app = test_app("", None, false);
    let first = app.document_id();
    app.edit(
        first,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "old".into(),
        },
    );
    let revision = app
        .runtime
        .lock()
        .unwrap()
        .workspace
        .get(first)
        .unwrap()
        .editor
        .revision();
    app.new_document();
    let second = app.document_id();
    let (_sender, receiver) = mpsc::channel();
    app.runtime.lock().unwrap().job = Some(FileJob {
        operation: FileOperation::Save {
            id: first,
            revision,
        },
        receiver,
    });
    assert!(!app.editable(first));
    assert!(app.editable(second));
    app.edit(
        second,
        &EditDelta {
            replaced_range: 0..0,
            inserted: "other tab".into(),
        },
    );
    app.runtime.lock().unwrap().job = None;
    app.edit(
        first,
        &EditDelta {
            replaced_range: 3..3,
            inserted: "new".into(),
        },
    );
    app.complete_file(
        FileOperation::Save {
            id: first,
            revision,
        },
        Ok(Completion::Save("first.txt".into(), "first".into())),
    );
    assert!(
        app.runtime
            .lock()
            .unwrap()
            .workspace
            .get(first)
            .unwrap()
            .editor
            .dirty()
    );
    assert_eq!(
        app.bindings(second).unwrap().document.get().as_str(),
        "other tab"
    );
}

#[test]
fn find_replace_all_is_one_transaction_and_empty_query_does_not_edit() {
    let app = test_app("猫 and 猫", None, false);
    let id = app.document_id();
    app.query.set("猫".into());
    app.find(false);
    assert_eq!(
        app.bindings(id).unwrap().selection.get().normalized_range(),
        Some(0..3)
    );
    app.replacement.set("🍁".into());
    app.replace_all();
    assert_eq!(
        app.bindings(id).unwrap().document.get().as_str(),
        "🍁 and 🍁"
    );
    app.undo(false);
    assert_eq!(
        app.bindings(id).unwrap().document.get().as_str(),
        "猫 and 猫"
    );
    app.query.set(String::new());
    app.replace_all();
    assert_eq!(
        app.bindings(id).unwrap().document.get().as_str(),
        "猫 and 猫"
    );
    assert!(
        !app.runtime
            .lock()
            .unwrap()
            .workspace
            .get(id)
            .unwrap()
            .editor
            .dirty()
    );
}

#[test]
fn workbench_lays_out_without_a_window_at_normal_and_minimum_sizes() {
    use scarlet_ui::element::LayoutConstraints;
    let app = test_app("fn main() {}\n", None, false);
    app.new_document();
    let generation = app.runtime.lock().unwrap().explorer.begin_root_request();
    app.runtime.lock().unwrap().explorer.set_root(
        generation,
        "/project".into(),
        Listing {
            entries: vec![explorer::Entry {
                path: "/project/src".into(),
                directory: true,
            }],
            truncated: false,
        },
    );
    app.refresh_tree();
    for find in [false, true] {
        app.find_open.set(find);
        for size in [Size::new(1100.0, 760.0), Size::new(720.0, 400.0)] {
            let mut element = app.content().create_element();
            assert_eq!(
                element.layout(LayoutConstraints::tight(size.width, size.height)),
                size
            );

            fn inspect(element: &dyn Element, editors: &mut usize) {
                let bounds = element.bounds();
                assert!(
                    bounds.size.width.is_finite() && bounds.size.height.is_finite(),
                    "{} has invalid bounds",
                    element.type_name()
                );
                if element.type_name_debug().contains("TextViewRenderObject") {
                    *editors += 1;
                    assert!(bounds.size.width >= 400.0 && bounds.size.height > 160.0);
                }
                for child in element.children() {
                    inspect(child.as_ref(), editors);
                }
            }

            let mut editors = 0;
            inspect(element.as_ref(), &mut editors);
            assert!(editors > 0, "workbench must contain an editor");
        }
    }
}

#[test]
fn explorer_keeps_scroll_and_user_width_when_workbench_updates() {
    use scarlet_ui::event::{MouseButton, MouseEvent, ScrollSource, WheelPhase};
    use scarlet_ui::pipeline::RenderingPipeline;
    let app = App::new();
    app.runtime.lock().unwrap().explorer.root = Some(PathBuf::from("/project"));
    app.tree_rows.set(
        (0..45)
            .map(|i| Row {
                key: format!("file-{i}"),
                path: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("README.md")),
                label: format!("sample-{i:03}.rs"),
                depth: 0,
                directory: false,
                expanded: false,
                git: None,
            })
            .collect(),
    );
    let window = || {
        Window::new("Editor", app.content())
            .decorated(false)
            .size(Size::new(1100.0, 760.0))
    };
    let mut pipeline = RenderingPipeline::new();
    pipeline.set_paint_enabled(false);
    pipeline.set_root(window().create_element());
    pipeline.layout_initial();
    pipeline.resize(Size::new(1100.0, 1000.0));
    pipeline.render();

    fn sidebar(
        e: &dyn Element,
        origin: Point,
    ) -> Option<(scarlet_ui::element::ElementId, f32, f32, f32)> {
        let p = Point::new(origin.x + e.position().x, origin.y + e.position().y);
        if e.type_name_debug().contains("ScrollViewRenderObject")
            && p.x < 100.0
            && e.bounds().size.height > 200.0
        {
            return Some((
                e.id(),
                e.bounds().size.width,
                e.children()[0].position().y,
                p.y,
            ));
        }
        e.children()
            .iter()
            .find_map(|child| sidebar(child.as_ref(), p))
    }

    let state = |p: &RenderingPipeline| {
        sidebar(p.element_tree().root().unwrap(), Point::ZERO).expect("explorer scroll view")
    };

    // Locate the divider from the laid-out SplitView, including workspace insets.
    fn divider(e: &dyn Element, origin: Point) -> Option<Point> {
        let p = Point::new(origin.x + e.position().x, origin.y + e.position().y);
        if e.type_name_debug().contains("SplitViewRenderObject") && e.bounds().size.width > 1000.0 {
            let left = e.children().first()?;
            let right = e.children().get(1)?;
            return Some(Point::new(
                p.x + (left.bounds().size.width + right.position().x) / 2.0,
                p.y + 340.0,
            ));
        }
        e.children()
            .iter()
            .find_map(|child| divider(child.as_ref(), p))
    }

    let grip = divider(pipeline.element_tree().root().unwrap(), Point::ZERO).unwrap();
    for event in [
        MouseEvent::ButtonPressed {
            button: MouseButton::Left,
            x: grip.x.round(),
            y: 350.0,
            click_count: 1,
        },
        MouseEvent::Moved { x: 330.0, y: 350.0 },
        MouseEvent::ButtonReleased {
            button: MouseButton::Left,
            x: 330.0,
            y: 350.0,
            click_count: 1,
        },
    ] {
        pipeline.handle_event(&Event::Mouse(event));
        pipeline.render();
        if matches!(event, MouseEvent::Moved { .. }) {
            pipeline
                .element_tree_mut()
                .root_mut()
                .unwrap()
                .update(&window());
            pipeline.render();
        }
    }
    let resized = state(&pipeline);
    assert!(resized.1 > 300.0, "sidebar drag: {resized:?}");
    pipeline.handle_event(&Event::Mouse(MouseEvent::Moved { x: 400.0, y: 350.0 }));
    pipeline.render();
    assert_eq!(
        state(&pipeline),
        resized,
        "released divider kept following the pointer"
    );
    pipeline.handle_event(&Event::Mouse(MouseEvent::Wheel {
        delta_x: 0.0,
        delta_y: -980.0,
        x: 100.0,
        y: 300.0,
        phase: WheelPhase::Moved,
        source: ScrollSource::Trackpad,
    }));
    pipeline.render();
    let scrolled = state(&pipeline);
    assert!(scrolled.2 < -30.0, "sidebar wheel: {scrolled:?}");
    for index in 0..3 {
        app.position.set(format!("Ln {}, Col 1", index + 2));
        pipeline
            .element_tree_mut()
            .root_mut()
            .unwrap()
            .update(&window());
        pipeline.render();
        assert_eq!(
            state(&pipeline),
            scrolled,
            "workbench rebuild reset user state"
        );
    }
    // Selecting a visible file must not move the list beneath the pointer.
    for event in [
        MouseEvent::ButtonPressed {
            button: MouseButton::Left,
            x: 100.0,
            y: 800.0,
            click_count: 1,
        },
        MouseEvent::ButtonReleased {
            button: MouseButton::Left,
            x: 100.0,
            y: 800.0,
            click_count: 1,
        },
    ] {
        pipeline.handle_event(&Event::Mouse(event));
        pipeline
            .element_tree_mut()
            .root_mut()
            .unwrap()
            .update(&window());
        pipeline.render();
        assert_eq!(
            state(&pipeline),
            scrolled,
            "clicking a visible row moved the viewport"
        );
    }
    let clicked_index = ((800.0 - scrolled.3 - scrolled.2) / 27.0).floor() as usize;
    assert_eq!(
        app.tree_selected.get(),
        Some(clicked_index),
        "painted row and hit target must agree"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.runtime.lock().unwrap().job.is_some() {
        app.poll();
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.active_id().is_some());
    pipeline
        .element_tree_mut()
        .root_mut()
        .unwrap()
        .update(&window());
    pipeline.render();
    assert_eq!(
        state(&pipeline),
        scrolled,
        "opening the file moved the viewport"
    );

    let x = scrolled.1 + 3.0;
    pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonPressed {
        button: MouseButton::Left,
        x,
        y: 350.0,
        click_count: 1,
    }));
    pipeline.handle_event(&Event::Mouse(MouseEvent::Moved {
        x: x + 25.0,
        y: 350.0,
    }));
    pipeline.render();
    let before_blur = state(&pipeline);
    pipeline.handle_event(&Event::Focus(scarlet_ui::event::FocusEvent::Lost));
    pipeline.handle_event(&Event::Mouse(MouseEvent::Moved {
        x: x + 100.0,
        y: 350.0,
    }));
    pipeline.render();
    assert_eq!(
        state(&pipeline),
        before_blur,
        "focus loss left the divider dragging"
    );
    pipeline.teardown();
}

#[test]
fn selection_and_find_overlay_preserve_document_viewport_and_scroll() {
    use scarlet_ui::event::{MouseButton, MouseEvent, ScrollSource, WheelPhase};
    use scarlet_ui::pipeline::RenderingPipeline;
    let app = test_app(
        &("fn example() { let value = 123; }\n".repeat(250)),
        None,
        false,
    );
    let window = || {
        Window::new("Editor", app.content())
            .decorated(false)
            .size(Size::new(1100.0, 760.0))
    };
    let mut pipeline = RenderingPipeline::new();
    pipeline.set_paint_enabled(false);
    pipeline.set_root(window().create_element());
    pipeline.layout_initial();
    pipeline.render();

    fn document(e: &dyn Element, origin: Point) -> Option<(scarlet_ui::element::ElementId, Rect)> {
        let p = Point::new(origin.x + e.position().x, origin.y + e.position().y);
        if e.type_name_debug().contains("TextViewRenderObject") {
            return Some((e.id(), Rect::new(p, e.bounds().size)));
        }
        e.children().iter().find_map(|c| document(c.as_ref(), p))
    }

    let original = document(pipeline.element_tree().root().unwrap(), Point::ZERO).unwrap();
    let x = original.1.origin.x + 110.0;
    let y = original.1.origin.y + 80.0;
    pipeline.handle_event(&Event::Mouse(MouseEvent::Wheel {
        delta_x: 0.0,
        delta_y: -3000.0,
        x,
        y,
        phase: WheelPhase::Moved,
        source: ScrollSource::Trackpad,
    }));
    pipeline.render();
    let bindings = app.bindings(app.document_id()).unwrap();
    let scroll = bindings.scroll.get();
    assert!(scroll.y > 1000.0);
    pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonPressed {
        button: MouseButton::Left,
        x,
        y,
        click_count: 1,
    }));
    let anchor = bindings.selection.get().anchor;
    for offset in [20.0, 45.0, 70.0, 45.0, 20.0] {
        pipeline.handle_event(&Event::Mouse(MouseEvent::Moved {
            x: x + offset,
            y: y + offset,
        }));
        app.position.set(format!(
            "Ln {}, Col {}",
            bindings.selection.get().caret.byte,
            offset
        ));
        pipeline
            .element_tree_mut()
            .root_mut()
            .unwrap()
            .update(&window());
        pipeline.layout_initial();
        pipeline.render();
        assert_eq!(
            document(pipeline.element_tree().root().unwrap(), Point::ZERO).unwrap(),
            original
        );
        assert_eq!(
            bindings.scroll.get(),
            scroll,
            "selection rebuild moved the document"
        );
        assert_eq!(bindings.selection.get().anchor, anchor);
    }
    pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonReleased {
        button: MouseButton::Left,
        x,
        y,
        click_count: 1,
    }));
    for open in [true, false, true] {
        app.find_open.set(open);
        pipeline
            .element_tree_mut()
            .root_mut()
            .unwrap()
            .update(&window());
        pipeline.layout_initial();
        pipeline.render();
        assert_eq!(
            document(pipeline.element_tree().root().unwrap(), Point::ZERO).unwrap(),
            original,
            "Find changed document height or identity"
        );
        assert_eq!(bindings.scroll.get(), scroll);
    }
    app.find_open.set(false);
    pipeline
        .element_tree_mut()
        .root_mut()
        .unwrap()
        .update(&window());
    pipeline.layout_initial();
    pipeline.render();
    let mut primary = scarlet_ui::event::KeyModifiers::empty();
    if cfg!(target_os = "macos") {
        primary.super_key = true;
    } else {
        primary.control = true;
    }
    pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
        keycode: KeyCode::Char('a'),
        modifiers: primary,
    }));
    pipeline.render();
    assert_eq!(
        bindings.selection.get().normalized_range(),
        Some(0..bindings.document.get().len()),
        "closing Find did not return keyboard focus to the document"
    );
    pipeline.teardown();
}

#[test]
fn changing_theme_updates_existing_button_text_and_editor_surfaces() {
    use scarlet_ui::element::LayoutConstraints;
    use scarlet_ui::renderer::{PaintCommand, PaintContext};
    let app = test_app("fn main() {}", None, false);
    let mut root = app.content().create_element();
    root.layout(LayoutConstraints::tight(1100.0, 760.0));
    app.set_theme(kureha_code::theme::Theme::Dark);
    root.update(&app.content());
    root.layout(LayoutConstraints::tight(1100.0, 760.0));

    fn inspect(e: &dyn Element, expected: Color, found: &mut bool) {
        if let Some(render) = e.render_object() {
            let mut ctx = PaintContext::new();
            render.paint(&mut ctx, Point::ZERO);
            for c in ctx.commands() {
                if let PaintCommand::DrawText { text, color, .. } = c {
                    if text == "Open Folder" {
                        assert_eq!(*color, expected);
                        *found = true;
                    }
                }
            }
        }
        for child in e.children() {
            inspect(child.as_ref(), expected, found);
        }
    }

    let mut found = false;
    inspect(
        root.as_ref(),
        kureha_code::theme::Theme::Dark.colors().foreground,
        &mut found,
    );
    assert!(found);
}

#[test]
fn clicking_document_returns_shortcuts_from_terminal_to_editor() {
    use scarlet_ui::event::{MouseButton, MouseEvent};
    use scarlet_ui::pipeline::RenderingPipeline;
    let app = test_app("fn main() {}", None, false);
    app.new_terminal();
    let terminal = app.terminal.active().unwrap().terminal;
    let window = || {
        Window::new("Focus", app.content())
            .decorated(false)
            .size(Size::new(1100.0, 760.0))
    };
    let mut pipeline = RenderingPipeline::new();
    pipeline.set_paint_enabled(false);
    pipeline.set_root(window().create_element());
    pipeline.layout_initial();
    pipeline.render();
    pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonPressed {
        button: MouseButton::Left,
        x: 500.0,
        y: 160.0,
        click_count: 1,
    }));
    pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonReleased {
        button: MouseButton::Left,
        x: 500.0,
        y: 160.0,
        click_count: 1,
    }));
    pipeline.render();
    assert!(
        !terminal.focused(),
        "terminal kept focus after document click"
    );
    let mut modifiers = scarlet_ui::event::KeyModifiers::empty();
    if cfg!(target_os = "macos") {
        modifiers.super_key = true;
    } else {
        modifiers.control = true;
    }
    pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
        keycode: KeyCode::Char('f'),
        modifiers,
    }));
    pipeline.render();
    assert!(
        app.find_open.get(),
        "Find shortcut did not reach document after leaving terminal"
    );
    pipeline.teardown();
}

fn lifecycle_document(app: &App, name: &str) -> DocumentId {
    let id = app
        .runtime
        .lock()
        .unwrap()
        .workspace
        .open(PathBuf::from(name), "first\nsecond\nthird");
    app.activate(id);
    id
}

fn finish_lifecycle_open(app: &App) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.runtime.lock().unwrap().job.is_some() {
        app.poll();
        assert!(Instant::now() < deadline, "file open did not complete");
        thread::yield_now();
    }
}

#[test]
fn split_lifecycle_remove_right_tab_preserves_left_and_uses_right_neighbors() {
    for close_active in [false, true] {
        let app = test_app("first\nsecond\nthird", None, false);
        let left = app.document_id();
        let left_view = app.bindings_for(left, 0).unwrap();
        left_view.selection.set(TextSelection::collapsed(2));
        app.split_editor(false);
        let background = lifecycle_document(&app, "background.txt");
        let current = lifecycle_document(&app, "current.txt");
        let next = lifecycle_document(&app, "next.txt");
        app.activate(current);
        let current_view = app.bindings_for(current, 1).unwrap();
        current_view.selection.set(TextSelection::collapsed(7));
        let next_view = app.bindings_for(next, 1).unwrap();
        next_view.selection.set(TextSelection::collapsed(9));
        let closed = if close_active { current } else { background };

        app.request_close(Some(closed));

        assert_eq!(app.group_id(0).unwrap(), left);
        assert_eq!(
            app.group_id(1).unwrap(),
            if close_active { next } else { current }
        );
        assert_eq!(app.focused_group.get(), 1);
        assert_eq!(left_view.selection.get(), TextSelection::collapsed(2));
        assert_eq!(next_view.selection.get(), TextSelection::collapsed(9));
        if !close_active {
            assert_eq!(current_view.selection.get(), TextSelection::collapsed(7));
        }
        let rt = app.runtime.lock().unwrap();
        assert!(rt.workspace.get(closed).is_none());
        assert_eq!(rt.group_tabs[0], vec![left]);
        assert!(rt.group_tabs[1].contains(&app.panes.get().get(1).copied().flatten().unwrap()));
    }
}

#[test]
fn split_lifecycle_remove_left_tab_never_selects_a_right_only_document() {
    let app = test_app("first\nsecond\nthird", None, false);
    let left = app.document_id();
    let closed = lifecycle_document(&app, "left-only.txt");
    app.activate(left);
    app.split_editor(false);
    let right = lifecycle_document(&app, "right-only.txt");
    let right_view = app.bindings_for(right, 1).unwrap();
    right_view.selection.set(TextSelection::collapsed(8));
    app.focus_group(0);
    app.activate(closed);

    app.request_close(Some(closed));

    assert_eq!(app.group_id(0).unwrap(), left);
    assert_eq!(app.group_id(1).unwrap(), right);
    assert_eq!(app.focused_group.get(), 0);
    assert_eq!(right_view.selection.get(), TextSelection::collapsed(8));
    let rt = app.runtime.lock().unwrap();
    assert_eq!(rt.group_tabs[0], vec![left]);
    assert_eq!(rt.group_tabs[1], vec![left, right]);
}

#[test]
fn split_lifecycle_removing_last_group_tab_keeps_the_other_group() {
    for group in [0, 1] {
        let app = test_app("first\nsecond\nthird", None, false);
        let left = app.document_id();
        app.split_editor(false);
        let right = lifecycle_document(&app, "right-only.txt");
        app.request_close(Some(left));
        let right_view = app.bindings_for(right, 1).unwrap();
        right_view.selection.set(TextSelection::collapsed(8));
        app.focus_group(group);

        app.request_close(Some(if group == 0 { left } else { right }));

        if group == 0 {
            assert!(!app.group_exists(0));
            assert_eq!(app.group_id(1).unwrap(), right);
            assert_eq!(right_view.selection.get(), TextSelection::collapsed(8));
            assert_eq!(app.runtime.lock().unwrap().group_tabs[1], vec![right]);
        } else {
            assert_eq!(app.group_id(0).unwrap(), left);
            assert!(app.panes.get().get(1).copied().flatten().is_none());
            assert!(app.runtime.lock().unwrap().group_tabs[1].is_empty());
        }
        assert_eq!(app.focused_group.get(), 1 - group);
    }
}

#[test]
fn split_lifecycle_closing_background_shared_tab_keeps_active_selection() {
    let app = test_app("first\nsecond\nthird", None, false);
    let shared = app.document_id();
    let other = lifecycle_document(&app, "other.txt");
    let current = lifecycle_document(&app, "current.txt");
    app.activate(shared);
    app.split_editor(false);
    let right_view = app.bindings_for(shared, 1).unwrap();
    right_view.selection.set(TextSelection::collapsed(8));
    app.focus_group(0);
    app.activate(current);
    let current_view = app.bindings_for(current, 0).unwrap();
    current_view.selection.set(TextSelection::collapsed(3));

    app.request_close(Some(shared));

    assert_eq!(app.group_id(0).unwrap(), current);
    assert_eq!(app.group_id(1).unwrap(), shared);
    assert_eq!(app.focused_group.get(), 0);
    assert_eq!(current_view.selection.get(), TextSelection::collapsed(3));
    assert_eq!(right_view.selection.get(), TextSelection::collapsed(8));
    let rt = app.runtime.lock().unwrap();
    assert!(rt.workspace.get(shared).is_some());
    assert_eq!(rt.group_tabs[0], vec![other, current]);
    assert_eq!(rt.group_tabs[1], vec![shared]);
}

#[test]
fn split_lifecycle_async_open_stays_in_origin_without_stealing_focus() {
    let path =
        std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main_tests.rs"))
            .unwrap();
    for origin in [0, 1] {
        let app = test_app("first\nsecond\nthird", None, false);
        let left = app.document_id();
        app.split_editor(false);
        let right = lifecycle_document(&app, "right-only.txt");
        let left_view = app.bindings_for(left, 0).unwrap();
        let right_view = app.bindings_for(right, 1).unwrap();
        left_view.selection.set(TextSelection::collapsed(2));
        right_view.selection.set(TextSelection::collapsed(8));
        app.focus_group(origin);
        app.open(path.clone());
        assert!(matches!(
            app.runtime.lock().unwrap().job.as_ref().map(|job| &job.operation),
            Some(FileOperation::Open { group }) if *group == origin
        ));
        app.focus_group(1 - origin);
        let focused = app.document_id();

        finish_lifecycle_open(&app);

        let opened = app
            .runtime
            .lock()
            .unwrap()
            .workspace
            .find_path(&path)
            .unwrap();
        assert_eq!(app.group_id(origin).unwrap(), opened);
        assert_eq!(app.focused_group.get(), 1 - origin);
        assert_eq!(app.document_id(), focused);
        assert_eq!(left_view.selection.get(), TextSelection::collapsed(2));
        assert_eq!(right_view.selection.get(), TextSelection::collapsed(8));
        let rt = app.runtime.lock().unwrap();
        assert!(rt.group_tabs[origin].contains(&opened));
        assert!(!rt.group_tabs[1 - origin].contains(&opened));
    }
}

#[test]
fn split_lifecycle_async_open_after_group_close_is_a_background_tab() {
    let path =
        std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main_tests.rs"))
            .unwrap();
    let app = test_app("first\nsecond\nthird", None, false);
    let left = app.document_id();
    let left_view = app.bindings_for(left, 0).unwrap();
    left_view.selection.set(TextSelection::collapsed(3));
    app.split_editor(false);
    app.open(path.clone());
    app.close_split();

    finish_lifecycle_open(&app);

    let rt = app.runtime.lock().unwrap();
    let opened = rt.workspace.find_path(&path).unwrap();
    assert!(rt.group_tabs[0].contains(&opened));
    assert!(rt.group_tabs[1].is_empty());
    drop(rt);
    assert!(app.panes.get().get(1).copied().flatten().is_none());
    assert_eq!(app.focused_group.get(), 0);
    assert_eq!(app.document_id(), left);
    assert_eq!(left_view.selection.get(), TextSelection::collapsed(3));
}

#[test]
fn split_selections_follow_paste_indentation_and_undo_redo() {
    let app = test_app("abc\ndef", Some("XX"), false);
    let id = app.document_id();
    let left = app.bindings(id).unwrap();
    left.selection.set(TextSelection {
        anchor: TextPosition::new(1),
        caret: TextPosition::new(2),
    });
    app.split_editor(false);
    let right = app.bindings(id).unwrap();
    right.selection.set(TextSelection::collapsed(0));
    app.paste();
    finish_clipboard(&app);
    assert_eq!(left.selection.get().normalized_range(), Some(3..4));
    app.undo(false);
    assert_eq!(left.selection.get().normalized_range(), Some(1..2));
    app.undo(true);
    assert_eq!(left.selection.get().normalized_range(), Some(3..4));
    app.undo(false);
    right.selection.set(TextSelection {
        anchor: TextPosition::new(0),
        caret: TextPosition::new(7),
    });
    app.edit_command(super::editing_ui::Command::Indent);
    assert_eq!(left.document.get().as_str(), "    abc\n    def");
    assert_eq!(left.selection.get().normalized_range(), Some(5..6));
    app.undo(false);
    assert_eq!(left.selection.get().normalized_range(), Some(1..2));
    app.undo(true);
    assert_eq!(left.selection.get().normalized_range(), Some(5..6));
}

#[test]
fn empty_workspace_stays_empty_until_a_document_is_explicitly_created_or_opened() {
    use scarlet_ui::pipeline::RenderingPipeline;
    let mut app = App::new();
    assert!(app.runtime.lock().unwrap().workspace.documents.is_empty());
    assert_eq!(app.active_id(), None);
    assert_eq!(app.window_title(), env!("APP_NAME"));
    assert_eq!(app.pane_order(), vec![0]);
    app.look();
    assert!(app.position.get().is_empty());
    assert!(app.language_status.get().is_empty());
    app.save();
    app.save_as();
    app.close_active();
    app.undo(false);
    app.select_all();
    app.copy(false);
    app.paste();
    app.next_tab(false);
    app.split_editor(false);
    assert!(app.runtime.lock().unwrap().workspace.documents.is_empty());
    let mut pipeline = RenderingPipeline::new();
    pipeline.set_root(
        Window::new("Empty", app.content())
            .decorated(false)
            .size(Size::new(900.0, 600.0))
            .create_element(),
    );
    pipeline.layout_initial();
    assert!(pipeline.render().is_some());
    pipeline.teardown();
    app.complete_open(0, "/tmp/only.rs".into(), "fn main() {}".into(), None);
    assert_eq!(app.runtime.lock().unwrap().workspace.documents.len(), 1);
    let id = app.document_id();
    app.remove_document(id);
    assert_eq!(app.active_id(), None);
    assert!(app.runtime.lock().unwrap().workspace.documents.is_empty());
    assert!(
        app.runtime
            .lock()
            .unwrap()
            .group_tabs
            .iter()
            .all(Vec::is_empty)
    );
    assert_eq!(app.window_title(), env!("APP_NAME"));
    app.new_document();
    let rt = app.runtime.lock().unwrap();
    assert_eq!(rt.workspace.documents.len(), 1);
    assert!(rt.workspace.documents[0].path.is_none());
}

fn context_pipeline(app: &App) -> scarlet_ui::pipeline::RenderingPipeline {
    let mut pipeline = scarlet_ui::pipeline::RenderingPipeline::new();
    pipeline.set_paint_enabled(false);
    pipeline.set_text_clipboard(app.runtime.lock().unwrap().clipboard.clone());
    pipeline.set_root(
        Window::new("Context menus", app.content())
            .decorated(false)
            .size(Size::new(1100.0, 760.0))
            .create_element(),
    );
    pipeline.layout_initial();
    pipeline.render();
    pipeline
}

fn widget_rects(element: &dyn Element, parent: Point, kind: &str, result: &mut Vec<Rect>) {
    let origin = Point::new(
        parent.x + element.position().x,
        parent.y + element.position().y,
    );
    if element.type_name_debug().contains(kind) {
        result.push(Rect::new(origin, element.bounds().size));
    }
    for child in element.children() {
        widget_rects(child.as_ref(), origin, kind, result);
    }
}

fn choose_context_row(
    pipeline: &mut scarlet_ui::pipeline::RenderingPipeline,
    point: Point,
    down: usize,
) {
    use scarlet_ui::event::{KeyModifiers, MouseButton, MouseEvent};
    assert!(
        pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonPressed {
            button: MouseButton::Right,
            x: point.x,
            y: point.y,
            click_count: 1,
        }))
    );
    assert!(pipeline.context_menu_is_open());
    pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonReleased {
        button: MouseButton::Right,
        x: point.x,
        y: point.y,
        click_count: 1,
    }));
    for keycode in std::iter::repeat_n(KeyCode::Down, down).chain([KeyCode::Enter]) {
        assert!(pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
            keycode,
            modifiers: KeyModifiers::empty()
        })));
    }
    assert!(!pipeline.context_menu_is_open());
    pipeline.poll_text_clipboard();
}

#[test]
fn code_context_cut_targets_clicked_split_preserves_selection_and_waits_for_write() {
    for fail in [false, true] {
        let app = test_app("left", None, fail);
        let left = app.document_id();
        app.split_editor(false);
        let right = app
            .runtime
            .lock()
            .unwrap()
            .workspace
            .open("right.txt".into(), "a猫🍁z");
        app.activate(right);
        let bindings = app.bindings(right).unwrap();
        let selected = TextSelection {
            anchor: TextPosition::new(1),
            caret: TextPosition::new(8),
        };
        bindings.selection.set(selected);
        app.focus_group(0);
        let mut pipeline = context_pipeline(&app);
        let mut rects = vec![];
        widget_rects(
            pipeline.element_tree().root().unwrap(),
            Point::ZERO,
            "TextViewRenderObject",
            &mut rects,
        );
        let right_rect = rects
            .into_iter()
            .max_by(|a, b| a.origin.x.total_cmp(&b.origin.x))
            .unwrap();
        choose_context_row(
            &mut pipeline,
            Point::new(right_rect.origin.x + 50.0, right_rect.origin.y + 55.0),
            1,
        );
        assert_eq!(app.focused_group.get(), 1);
        assert_eq!(
            bindings.selection.get(),
            selected,
            "right click must preserve selection"
        );
        assert_eq!(
            bindings.document.get().as_str(),
            "a猫🍁z",
            "cut must wait for the write"
        );
        finish_clipboard(&app);
        assert_eq!(
            app.bindings_for(left, 0).unwrap().document.get().as_str(),
            "left"
        );
        assert_eq!(
            bindings.document.get().as_str(),
            if fail { "a猫🍁z" } else { "az" }
        );
        if !fail {
            app.undo(false);
            assert_eq!(bindings.document.get().as_str(), "a猫🍁z");
            assert_eq!(bindings.selection.get(), selected);
        }
        pipeline.teardown();
    }
}

#[test]
fn standard_search_field_context_paste_uses_native_widget_path_without_editing_code() {
    let app = test_app("untouched", Some("日本語"), false);
    app.show_commands();
    let mut pipeline = context_pipeline(&app);
    let mut rects = vec![];
    widget_rects(
        pipeline.element_tree().root().unwrap(),
        Point::ZERO,
        "TextFieldRenderObject",
        &mut rects,
    );
    let field = rects[0];
    // Empty fields skip disabled Cut and Copy, making Paste the first action.
    choose_context_row(
        &mut pipeline,
        Point::new(field.origin.x + 15.0, field.origin.y + 12.0),
        1,
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while !pipeline
        .focused_text_input_state()
        .is_some_and(|state| state.surrounding_text == "日本語")
    {
        pipeline.poll_text_clipboard();
        pipeline.render();
        assert!(Instant::now() < deadline, "field paste timed out");
        thread::yield_now();
    }
    assert!(app.runtime.lock().unwrap().clipboard_job.is_none());
    assert_eq!(
        app.bindings(app.document_id())
            .unwrap()
            .document
            .get()
            .as_str(),
        "untouched"
    );
    pipeline.teardown();
}

#[test]
fn terminal_context_copy_uses_clicked_session_instead_of_active_editor() {
    let app = test_app("do not copy this editor", None, false);
    let copied = Arc::new(Mutex::new(None));
    app.runtime.lock().unwrap().clipboard = Some(TextClipboard::new(TestClipboard {
        text: copied.clone(),
        fail_write: false,
    }));
    app.new_terminal();
    let session = app.terminal.active().unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while !matches!(
        session.terminal.status(),
        kureha_code::terminal::TerminalStatus::Running
    ) {
        app.poll_terminals();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    session
        .terminal
        .send_input("stty -echo; printf '\\033[2J\\033[H日本語 é\\nREADY_MARK\\n'\r".as_bytes());
    while !session.terminal.visible_text().contains("READY_MARK") {
        app.poll_terminals();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    app.attach_terminal(session.id, 0, 0);
    // Keep another terminal in the panel; its context menu must target that
    // exact session, not the one that happens to own editor focus.
    app.new_terminal();
    let other = app.terminal.active().unwrap();
    app.focus_group(0);
    let mut pipeline = context_pipeline(&app);
    let mut rects = vec![];
    widget_rects(
        pipeline.element_tree().root().unwrap(),
        Point::ZERO,
        "TextGridRenderObject",
        &mut rects,
    );
    let panel = *rects
        .iter()
        .max_by(|a, b| a.origin.y.total_cmp(&b.origin.y))
        .unwrap();
    let editor = rects
        .into_iter()
        .min_by(|a, b| a.origin.y.total_cmp(&b.origin.y))
        .unwrap();
    app.terminal.select(other.id);
    choose_context_row(
        &mut pipeline,
        Point::new(editor.origin.x + 20.0, editor.origin.y + 20.0),
        1,
    );
    finish_clipboard(&app);
    let text = copied.lock().unwrap().clone().unwrap();
    assert!(
        text.contains("日本語 é"),
        "clipboard lost UTF-8 or combining text: {text}"
    );
    assert!(text.contains("READY_MARK"));
    assert!(!text.contains("do not copy this editor"));
    assert_eq!(app.terminal.focused_session().unwrap().id, session.id);
    *copied.lock().unwrap() = Some("printf 'PASTED_MARK\\n'\r".into());
    choose_context_row(
        &mut pipeline,
        Point::new(panel.origin.x + 20.0, panel.origin.y + 20.0),
        2,
    );
    finish_clipboard(&app);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !other.terminal.visible_text().contains("PASTED_MARK") {
        app.poll_terminals();
        assert!(
            Instant::now() < deadline,
            "context paste missed the panel session"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!session.terminal.visible_text().contains("PASTED_MARK"));
    assert_eq!(app.terminal.focused_session().unwrap().id, other.id);
    for session in app.terminal.sessions() {
        session.terminal.close();
    }
    pipeline.teardown();
}

#[test]
fn code_selection_drag_keeps_its_split_outside_the_view_and_autoscrolls() {
    use scarlet_ui::event::{MouseButton, MouseEvent};
    let text = "hello 猫 e\u{301} text to select\n\n".repeat(160);
    let app = test_app(&text, None, false);
    let left_id = app.document_id();
    app.split_editor(false);
    let right_id = app
        .runtime
        .lock()
        .unwrap()
        .workspace
        .open("right.txt".into(), "untouched");
    app.activate(right_id);
    app.focus_group(0);
    let left = app.bindings(left_id).unwrap();
    let right = app.bindings(right_id).unwrap();
    let right_selection = right.selection.get();
    let mut pipeline = context_pipeline(&app);
    let mut rects = vec![];
    widget_rects(
        pipeline.element_tree().root().unwrap(),
        Point::ZERO,
        "TextViewRenderObject",
        &mut rects,
    );
    rects.sort_by(|a, b| a.origin.x.total_cmp(&b.origin.x));
    assert_eq!(rects.len(), 2);
    let view = rects[0];
    let start = (view.origin.x + 120.0, view.origin.y + 55.0);
    pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonPressed {
        button: MouseButton::Left,
        x: start.0,
        y: start.1,
        click_count: 1,
    }));
    pipeline.render();
    let anchor = left.selection.get().anchor;
    assert!(anchor.byte > 0);
    pipeline.handle_event(&Event::Mouse(MouseEvent::Moved {
        x: view.origin.x - 35.0,
        y: start.1,
    }));
    pipeline.render();
    assert_eq!(left.selection.get().anchor, anchor);
    assert!(left.selection.get().caret.byte < anchor.byte);
    let outside = (
        rects[1].origin.x + 100.0,
        view.origin.y + view.size.height + 40.,
    );
    pipeline.handle_event(&Event::Mouse(MouseEvent::Moved {
        x: outside.0,
        y: outside.1,
    }));
    pipeline.render();
    assert!(pipeline.has_active_animation());
    for _ in 0..8 {
        pipeline.advance_animations(Duration::from_millis(16));
        pipeline.render();
    }
    assert!(left.scroll.get().y > 0.);
    assert!(left.selection.get().caret.byte > anchor.byte);
    assert_eq!(right.selection.get(), right_selection);
    assert_eq!(app.focused_group.get(), 0);
    pipeline.handle_event(&Event::Mouse(MouseEvent::ButtonReleased {
        button: MouseButton::Left,
        x: outside.0,
        y: outside.1,
        click_count: 1,
    }));
    pipeline.render();
    assert!(!pipeline.has_active_animation());
    let released = left.selection.get();
    pipeline.handle_event(&Event::Mouse(MouseEvent::Moved {
        x: start.0,
        y: start.1,
    }));
    pipeline.render();
    assert_eq!(left.selection.get(), released);
    assert_eq!(left.document.get().as_str().as_ref(), text);
    pipeline.teardown();
}

#[test]
fn tab_input_and_backspace_follow_preferences_without_rewriting_existing_tabs() {
    use scarlet_ui::{event::KeyModifiers, pipeline::RenderingPipeline};
    for (spaces, width) in [(true, 4), (true, 2), (true, 8), (false, 4)] {
        let app = test_app("\tkeep", None, false);
        app.change_preferences(preferences::Change::InsertSpaces(spaces));
        app.change_preferences(preferences::Change::TabSize(width));
        let id = app.document_id();
        let bindings = app.bindings(id).unwrap();
        assert_eq!(bindings.document.get().as_str(), "\tkeep");
        bindings.selection.set(TextSelection::collapsed(0));
        let mut pipeline = RenderingPipeline::new();
        pipeline.set_root(
            Window::new("Input", app.content())
                .size(Size::new(1000.0, 700.0))
                .create_element(),
        );
        pipeline.layout_initial();
        let key = |pipeline: &mut RenderingPipeline, code| {
            pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
                keycode: code,
                modifiers: KeyModifiers::empty(),
            }));
            pipeline.handle_event(&Event::Keyboard(KeyEvent::Released {
                keycode: code,
                modifiers: KeyModifiers::empty(),
            }));
            pipeline.render_for_present().unwrap();
        };
        key(&mut pipeline, KeyCode::Tab);
        let unit = if spaces {
            " ".repeat(width)
        } else {
            "\t".into()
        };
        assert_eq!(bindings.document.get().as_str(), format!("{unit}\tkeep"));
        key(&mut pipeline, KeyCode::Backspace);
        assert_eq!(bindings.document.get().as_str(), "\tkeep");
        app.undo(false);
        assert_eq!(bindings.document.get().as_str(), format!("{unit}\tkeep"));
        pipeline.teardown();
    }
}

#[test]
#[ignore = "manual release-mode workbench input/scroll measurement"]
fn workbench_input_scroll_performance() {
    use scarlet_ui::pipeline::RenderingPipeline;
    for decorations in [false, true] {
        let app = App::new();
        app.complete_open(0, "/tmp/performance.rs".into(), (0..200).map(|i|
            format!("fn example_{i}() {{\n    let value = 42;\n    println!(\"{{value}}\");\n}}\n\n")).collect(), None);
        app.change_preferences(preferences::Change::Minimap(decorations));
        app.change_preferences(preferences::Change::IndentDepthBackground(decorations));
        app.change_preferences(preferences::Change::ActiveBlockGuide(decorations));
        let id = app.document_id();
        app.edit(
            id,
            &EditDelta {
                replaced_range: 0..0,
                inserted: "// ".into(),
            },
        );
        let bindings = app.bindings(id).unwrap();
        bindings.selection.set(TextSelection::collapsed(3));
        let mut pipeline = RenderingPipeline::new();
        pipeline.set_root(
            Window::new("Performance", app.content())
                .decorated(false)
                .size(Size::new(1200.0, 800.0))
                .create_element(),
        );
        pipeline.layout_initial();
        pipeline.render_for_present().unwrap();
        let chrome = app.chrome.get();
        let initial_len = bindings.document.get().len();
        let mut input = Vec::new();
        let mut typing = Vec::new();
        let mut scrolling = Vec::new();
        for i in 0..30 {
            let start = Instant::now();
            pipeline.handle_event(&Event::TextInputCommit {
                text: "x".into(),
                context_id: 1,
                serial: i,
            });
            input.push(start.elapsed().as_micros());
            pipeline.render_for_present().unwrap();
            typing.push(start.elapsed().as_micros());
        }
        assert_eq!(bindings.document.get().len(), initial_len + 30);
        for i in 0..30 {
            let start = Instant::now();
            bindings.scroll.set(TextViewScroll {
                x: 0.0,
                y: i as f32 * 70.0,
            });
            pipeline.render_for_present().unwrap();
            scrolling.push(start.elapsed().as_micros());
        }
        assert_eq!(
            app.chrome.get(),
            chrome,
            "typing/scroll rebuilt the entire workbench"
        );
        for (name, mut times) in [("input", input), ("typing", typing), ("scroll", scrolling)] {
            times.sort();
            eprintln!(
                "PERF decorations={decorations} {name} median={}us p95={}us max={}us",
                times[15], times[28], times[29]
            );
        }
        pipeline.teardown();
    }
}
