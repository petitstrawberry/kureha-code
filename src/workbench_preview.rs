//! Reproducible visual fixtures, rendered by ScarletUI rather than a mockup.
//! Run with KUREHA_WORKBENCH_PREVIEW=artifacts/bubble-glass and
//! `cargo test --bin kureha-code workbench_preview -- --ignored --test-threads=1`.
use super::*;
use kureha_code::{syntax, theme::Theme};
use scarlet_ui::pipeline::RenderingPipeline;
use std::{
    io::Write,
    time::{Duration, Instant},
};

#[test]
#[ignore = "manual visual review; writes PPM files to KUREHA_WORKBENCH_PREVIEW"]
fn workbench_preview() {
    let directory =
        PathBuf::from(std::env::var_os("KUREHA_WORKBENCH_PREVIEW").expect("preview directory"));
    std::fs::create_dir_all(&directory).unwrap();
    let themes = Theme::ALL
        .into_iter()
        .chain(
            kureha_code::theme::PRESETS
                .iter()
                .map(|(id, _)| kureha_code::theme::preset(id).unwrap()),
        )
        .chain([kureha_code::theme::parse_theme(
            "name='Code Colors'\nbase='light'\n[code]\ntheme='tokyo-night'\nfont_size=18",
        )
        .unwrap()]);
    // Optional custom candidates use the same native workbench fixture.
    let themes: Vec<_> = if let Some(path) = std::env::var_os("KUREHA_PREVIEW_THEME_DIR") {
        let mut paths: Vec<_> = std::fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
            .collect();
        paths.sort();
        paths
            .into_iter()
            .map(|path| {
                kureha_code::theme::parse_theme(&std::fs::read_to_string(path).unwrap()).unwrap()
            })
            .collect()
    } else {
        themes.collect()
    };
    for theme in themes {
        for scene in [
            "empty",
            "workbench",
            "find",
            "palette",
            "search",
            "themes",
            "settings",
            "close",
        ] {
            if !matches!(theme, Theme::Light | Theme::Dark)
                && !theme.name().starts_with("Kureha")
                && scene != "workbench"
            {
                continue;
            }
            // KUREHA_PREVIEW_SCENE renders one scene only.
            if std::env::var("KUREHA_PREVIEW_SCENE").is_ok_and(|only| only != scene) {
                continue;
            }
            let app = if scene == "empty" {
                App::new()
            } else {
                App::with_document()
            };
            app.set_theme(theme.clone());
            if scene != "empty" {
                app.runtime.lock().unwrap().explorer.root = Some("/project/kureha-code".into());
                app.tree_rows.set(
                    [
                        ("kureha-code", true, 0),
                        ("assets", true, 1),
                        ("src", true, 1),
                        ("editor.rs", false, 2),
                        ("explorer.rs", false, 2),
                        ("hover.rs", false, 2),
                        ("main.rs", false, 2),
                        ("theme.rs", false, 2),
                        ("ui.rs", false, 2),
                        ("Cargo.lock", false, 1),
                        ("Cargo.toml", false, 1),
                        ("flake.nix", false, 1),
                        ("README.md", false, 1),
                    ]
                    .into_iter()
                    .map(|(name, directory, depth)| Row {
                        key: name.into(),
                        label: name.into(),
                        path: Some(PathBuf::from("/project/kureha-code").join(name)),
                        directory,
                        depth,
                        expanded: directory && name != "assets",
                        git: None,
                    })
                    .collect(),
                );
                app.tree_selected.set(Some(7));
                let path = PathBuf::from("/project/kureha-code/src/theme.rs");
                let id = app
                    .runtime
                    .lock()
                    .unwrap()
                    .workspace
                    .open(path.clone(), include_str!("theme.rs"));
                app.activate(id);
                app.language_status.set("Rust".into());
            }
            match scene {
                "find" => app.show_find(),
                "palette" => {
                    app.show_commands();
                    app.poll_navigation();
                }
                "themes" => app.show_theme_picker(false),
                "search" => app.show_project_search(),
                "settings" => app.open_settings(),
                "close" => {
                    let id = app.document_id();
                    app.edit(
                        id,
                        &EditDelta {
                            replaced_range: 0..0,
                            inserted: "// ".into(),
                        },
                    );
                    app.request_close(Some(id));
                }
                _ => {}
            }
            let mut pipeline = RenderingPipeline::new();
            pipeline.set_root(
                Window::new("Kureha Code", app.content())
                    .decorated(false)
                    .size(Size::new(1280.0, 800.0))
                    .create_element(),
            );
            pipeline.layout_initial();
            if scene == "close" {
                // The alert fades in.
                pipeline.render();
                pipeline.advance_animations(Duration::from_secs(1));
            } else if !matches!(scene, "empty" | "settings") {
                let id = app.active_id().unwrap();
                let path = PathBuf::from("/project/kureha-code/src/theme.rs");
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    syntax::poll();
                    if syntax::cached(id, 0, Some(&path))
                        .is_some_and(|snapshot| !snapshot.spans().is_empty())
                    {
                        app.syntax_revision
                            .update(|revision| *revision = revision.wrapping_add(1));
                        break;
                    }
                    assert!(Instant::now() < deadline, "syntax fixture timed out");
                    thread::sleep(Duration::from_millis(5));
                }
            }
            let buffer = pipeline.render().expect("workbench paints");
            let rgb: Vec<_> = buffer
                .data()
                .chunks_exact(4)
                .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
                .collect();
            image::save_buffer(
                directory.join(format!("{scene}-{}.png", theme.name().to_lowercase())),
                &rgb,
                buffer.width(),
                buffer.height(),
                image::ColorType::Rgb8,
            )
            .unwrap();
            let mut file = std::io::BufWriter::new(
                std::fs::File::create(
                    directory.join(format!("{scene}-{}.ppm", theme.name().to_lowercase())),
                )
                .unwrap(),
            );
            write!(file, "P6\n{} {}\n255\n", buffer.width(), buffer.height()).unwrap();
            for pixel in buffer.data().chunks_exact(4) {
                file.write_all(&[pixel[2], pixel[1], pixel[0]]).unwrap();
            }
            pipeline.teardown();
        }
    }
}

#[test]
#[ignore = "manual native-renderer review; writes terminal layout PPMs"]
fn terminal_layout_preview() {
    let directory =
        PathBuf::from(std::env::var_os("KUREHA_WORKBENCH_PREVIEW").expect("preview directory"));
    std::fs::create_dir_all(&directory).unwrap();
    let app = App::with_document();
    app.apply_theme(kureha_code::theme::preset("kureha").unwrap());
    let first = app
        .runtime
        .lock()
        .unwrap()
        .workspace
        .open(PathBuf::from("src/main.rs"), include_str!("main.rs"));
    app.activate(first);
    app.split_editor(false);
    let second = app
        .runtime
        .lock()
        .unwrap()
        .workspace
        .open(PathBuf::from("src/groups.rs"), include_str!("groups.rs"));
    app.activate(second);
    app.new_terminal();
    let terminal = app.terminal.active().unwrap().terminal;
    let deadline = Instant::now() + Duration::from_secs(8);
    while terminal.status() != kureha_code::terminal::TerminalStatus::Running {
        terminal.poll();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    terminal.send_input(b"exec /bin/sh -i\r");
    terminal.send_input(b"stty -echo; printf '\\033[2J\\033[H\\033[38;5;211mKureha Code\\033[0m\\n\\n$ cargo test\\n\\n\\033[32mAll checks passed.\\033[0m\\n\\nSession stays alive when hidden or moved.\\nReady.\\n'\r");
    let mut pipeline = RenderingPipeline::new();
    for scene in [
        "terminal-bottom",
        "terminal-three-columns",
        "terminal-hidden",
        "terminal-restored",
    ] {
        match scene {
            "terminal-three-columns" => {
                let id = app.terminal.active().unwrap().id;
                app.new_terminal();
                app.split_terminal_from_panel(id, None, tab_drag::Edge::Right);
            }
            "terminal-hidden" => app.hide_panel(),
            "terminal-restored" => app.toggle_panel(),
            _ => {}
        }
        let window = || {
            Window::new("Kureha", app.content())
                .decorated(false)
                .size(Size::new(1440.0, 900.0))
        };
        pipeline.set_root(window().create_element());
        pipeline.layout_initial();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            app.poll_terminals();
            syntax::poll();
            pipeline
                .element_tree_mut()
                .root_mut()
                .unwrap()
                .update(&window());
            pipeline.render();
            thread::sleep(Duration::from_millis(20));
        }
        pipeline.set_root(window().create_element());
        pipeline.layout_initial();
        let buffer = pipeline.render().expect("terminal layout paints");
        let mut file = std::io::BufWriter::new(
            std::fs::File::create(directory.join(format!("{scene}.ppm"))).unwrap(),
        );
        write!(file, "P6\n{} {}\n255\n", buffer.width(), buffer.height()).unwrap();
        for pixel in buffer.data().chunks_exact(4) {
            file.write_all(&[pixel[2], pixel[1], pixel[0]]).unwrap();
        }
    }
    pipeline.teardown();
    for session in app.terminal.sessions() {
        session.terminal.close();
    }
}

#[test]
#[ignore = "manual outer-edge layout review"]
fn outer_layout_preview() {
    let directory =
        PathBuf::from(std::env::var_os("KUREHA_WORKBENCH_PREVIEW").expect("preview directory"));
    std::fs::create_dir_all(&directory).unwrap();
    let app = App::with_document();
    app.apply_theme(kureha_code::theme::preset("kureha").unwrap());
    let first = app
        .runtime
        .lock()
        .unwrap()
        .workspace
        .open(PathBuf::from("src/main.rs"), include_str!("main.rs"));
    app.activate(first);
    app.split_editor(true);
    let id = app
        .runtime
        .lock()
        .unwrap()
        .workspace
        .open(PathBuf::from("src/groups.rs"), include_str!("groups.rs"));
    app.activate(id);
    app.split_tab_outer(id, 1, tab_drag::Edge::Right);
    let mut pipeline = RenderingPipeline::new();
    pipeline.set_root(
        Window::new("Outer", app.content())
            .decorated(false)
            .size(Size::new(1440.0, 900.0))
            .create_element(),
    );
    pipeline.layout_initial();
    let buffer = pipeline.render().unwrap();
    let mut file = std::io::BufWriter::new(
        std::fs::File::create(directory.join("editor-outer-right.ppm")).unwrap(),
    );
    write!(file, "P6\n{} {}\n255\n", buffer.width(), buffer.height()).unwrap();
    for pixel in buffer.data().chunks_exact(4) {
        file.write_all(&[pixel[2], pixel[1], pixel[0]]).unwrap();
    }
    pipeline.teardown();
}

#[test]
#[ignore = "manual selection highlight review; writes PPM files"]
fn selection_highlight_preview() {
    let directory =
        PathBuf::from(std::env::var_os("KUREHA_WORKBENCH_PREVIEW").expect("preview directory"));
    std::fs::create_dir_all(&directory).unwrap();
    for preset in ["kureha", "monokai"] {
        let app = App::new();
        app.apply_theme(kureha_code::theme::preset(preset).unwrap());
        let text = "First selected line\n\n\nLast selected line\nUnselected line\n";
        let id = app
            .runtime
            .lock()
            .unwrap()
            .workspace
            .open("selection.txt".into(), text);
        app.activate(id);
        app.bindings(id).unwrap().selection.set(TextSelection {
            anchor: TextPosition::new(6),
            caret: TextPosition::new(text.find("Unselected").unwrap()),
        });
        let mut pipeline = RenderingPipeline::new();
        pipeline.set_root(
            Window::new("Selection", app.content())
                .decorated(false)
                .size(Size::new(920., 400.))
                .create_element(),
        );
        pipeline.layout_initial();
        let buffer = pipeline.render().unwrap();
        let mut file = std::io::BufWriter::new(
            std::fs::File::create(directory.join(format!("selection-{preset}.ppm"))).unwrap(),
        );
        write!(file, "P6\n{} {}\n255\n", buffer.width(), buffer.height()).unwrap();
        for pixel in buffer.data().chunks_exact(4) {
            file.write_all(&[pixel[2], pixel[1], pixel[0]]).unwrap();
        }
        pipeline.teardown();
    }
}

/// Selected explorer rows, the active tab and the palette's selected row in
/// every bundled theme, as PNGs: `KUREHA_WORKBENCH_PREVIEW=<folder>
/// cargo test --bin kureha-code selection_preview -- --ignored`.
#[test]
#[ignore = "manual visual review; writes PNG files to KUREHA_WORKBENCH_PREVIEW"]
fn selection_preview() {
    let directory =
        PathBuf::from(std::env::var_os("KUREHA_WORKBENCH_PREVIEW").expect("preview directory"));
    std::fs::create_dir_all(&directory).unwrap();
    let themes = [Theme::Light, Theme::Dark].into_iter().chain(
        kureha_code::theme::PRESETS
            .iter()
            .map(|(id, _)| kureha_code::theme::preset(id).unwrap()),
    );
    for theme in themes {
        for scene in ["workbench", "palette"] {
            let app = App::new();
            app.set_theme(theme.clone());
            app.runtime.lock().unwrap().explorer.root = Some("/project/kureha-code".into());
            app.tree_rows.set(
                [
                    ("kureha-code", true, 0),
                    ("src", true, 1),
                    ("explorer.rs", false, 2),
                    ("main.rs", false, 2),
                    ("theme.rs", false, 2),
                    ("ui.rs", false, 2),
                    ("flake.nix", false, 1),
                    ("README.md", false, 1),
                ]
                .into_iter()
                .map(|(name, directory, depth)| Row {
                    key: name.into(),
                    label: name.into(),
                    path: Some(PathBuf::from("/project/kureha-code").join(name)),
                    directory,
                    depth,
                    expanded: directory,
                    git: None,
                })
                .collect(),
            );
            app.tree_selected.set(Some(4));
            for (name, text) in [
                ("main.rs", "fn main() {}\n"),
                ("flake.nix", "{ }\n"),
                ("theme.rs", "pub struct Theme;\n"),
            ] {
                let id = app
                    .runtime
                    .lock()
                    .unwrap()
                    .workspace
                    .open(PathBuf::from("/project/kureha-code/src").join(name), text);
                app.activate(id);
            }
            if scene == "palette" {
                app.show_commands();
                app.poll_navigation();
            }
            let mut pipeline = RenderingPipeline::new();
            pipeline.set_root(
                Window::new("Kureha Code", app.content())
                    .decorated(false)
                    .size(Size::new(1100.0, 560.0))
                    .create_element(),
            );
            pipeline.layout_initial();
            if scene == "palette" {
                // Type into the palette's field and select what was typed.
                use scarlet_ui::{
                    Event, KeyEvent,
                    event::{KeyCode, KeyModifiers},
                };
                pipeline.render();
                for c in "theme".chars() {
                    pipeline.handle_event(&Event::Keyboard(KeyEvent::Char { c }));
                }
                let shift = KeyModifiers {
                    shift: true,
                    ..Default::default()
                };
                pipeline.handle_event(&Event::Keyboard(KeyEvent::Pressed {
                    keycode: KeyCode::Home,
                    modifiers: shift,
                }));
                pipeline.handle_event(&Event::Keyboard(KeyEvent::Released {
                    keycode: KeyCode::Home,
                    modifiers: shift,
                }));
                app.poll_navigation();
            }
            let buffer = pipeline.render().expect("workbench paints");
            let pixels = buffer
                .data()
                .chunks_exact(4)
                .flat_map(|p| [p[2], p[1], p[0]])
                .collect();
            image::RgbImage::from_raw(buffer.width(), buffer.height(), pixels)
                .unwrap()
                .save(directory.join(format!(
                    "{scene}-{}.png",
                    theme.name().to_lowercase().replace(' ', "-")
                )))
                .unwrap();
            pipeline.teardown();
        }
    }
}

/// Reproducible UI-thread typing workload; no timing assertions in CI.
#[test]
#[ignore = "manual release typing benchmark"]
fn typing_benchmark() {
    for minimap in [false, true] {
        let app = App::with_document();
        app.minimap_visible.set(minimap);
        let source = include_str!("main.rs");
        let id = app
            .runtime
            .lock()
            .unwrap()
            .workspace
            .open(PathBuf::from("/benchmark/main.rs"), source);
        app.activate(id);
        let mut pipeline = RenderingPipeline::new();
        pipeline.set_root(
            Window::new("Typing", app.content())
                .decorated(false)
                .size(Size::new(1280.0, 800.0))
                .create_element(),
        );
        pipeline.layout_initial();
        pipeline.render();
        thread::sleep(Duration::from_millis(300));
        if syntax::poll() {
            app.syntax_revision.update(|r| *r += 1);
        }
        pipeline.render();
        let mut edits = Vec::new();
        let mut frames = Vec::new();
        for index in 0..24 {
            let start = Instant::now();
            let delta = EditDelta {
                replaced_range: 3..3 + usize::from(index % 2 == 1),
                inserted: if index % 2 == 0 {
                    "x".into()
                } else {
                    String::new()
                },
            };
            app.edit(id, &delta);
            app.schedule_completion(id, &delta);
            edits.push(start.elapsed().as_secs_f64() * 1000.0);
            let start = Instant::now();
            pipeline.render();
            frames.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        edits.sort_by(f64::total_cmp);
        frames.sort_by(f64::total_cmp);
        eprintln!(
            "TYPING minimap={minimap} lines={} edit_median_ms={:.3} frame_median_ms={:.3} frame_p95_ms={:.3}",
            source.lines().count(),
            edits[12],
            frames[12],
            frames[22]
        );
    }
}
