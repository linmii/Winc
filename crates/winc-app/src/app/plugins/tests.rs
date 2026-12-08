//! End-to-end command registration, key bindings and editor transactions without a window.

use super::*;
use crate::keymap::{Action, Context, Custom, Lookup, Os, Preset};
use std::sync::atomic::AtomicU64;

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "winc-plugin-app-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn package(&self, script: &str) -> PathBuf {
        // Generate a minimal host fixture instead of depending on external plugin sources.
        let source = self.0.join("source");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(
            source.join("plugin.json"),
            r#"{
                "id":"test.transform", "name":"Test", "version":"1", "api_version":1,
                "commands":[{"id":"run", "title":"测试转换 / Test Transform", "script":"main.rhai"}]
            }"#,
        )
        .unwrap();
        std::fs::write(source.join("main.rhai"), script).unwrap();
        source
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn test_app(text: &str) -> (App, Temp, Action) {
    test_app_with_script(text, "text.to_upper()")
}

fn test_app_with_script(text: &str, script: &str) -> (App, Temp, Action) {
    let temp = Temp::new();
    let source = temp.package(script);
    let root = temp.0.join("installed");
    winc_plugin::install(&root, &source).unwrap();
    let mut editor = Editor::default();
    editor.new_untitled();
    editor
        .active_mut()
        .unwrap()
        .apply(winc_core::Transaction::new(
            vec![Change {
                start: 0,
                removed: String::new(),
                inserted: text.into(),
            }],
            Selection::point(0),
            Selection::point(0),
            winc_core::EditKind::Other,
        ));
    let mut app = App::for_test(editor, Config::default());
    app.plugins.root = Some(root);
    keymap::plugins::install(Vec::new());
    app.reload_plugins();
    let action = Action::from_id("plugin:test.transform/run").unwrap();
    (app, temp, action)
}

fn text(app: &App) -> String {
    app.editor
        .active()
        .unwrap()
        .text_range(0, usize::MAX)
        .unwrap()
}

fn open_disk_document(app: &mut App, dir: &Temp, original: &str) -> PathBuf {
    let path = dir.0.join("large.txt");
    std::fs::write(&path, original).unwrap();
    let doc = app.editor.active_mut().unwrap();
    *doc = winc_editor::Document::open(doc.id, path.clone()).unwrap();
    assert!(doc.is_large());
    path
}

fn clear_app(text: &str) -> (App, Temp, Action) {
    let (mut app, dir, _) = test_app(text);
    // 清空命令只有清单，不需要把大文件作为脚本输入。
    let root = dir.0.join("installed");
    winc_plugin::uninstall(&root, "test.transform").unwrap();
    std::fs::write(dir.0.join("source/plugin.json"), r#"{
        "id":"test.clear", "name":"Clear", "version":"1.0.0", "api_version":2,
        "commands":[{"id":"clear", "title":"清空文件内容 / Clear File Content", "action":"clear-document"}]
    }"#).unwrap();
    std::fs::remove_file(dir.0.join("source/main.rhai")).unwrap();
    app.import_plugin(dir.0.join("source"));
    let action = Action::from_id("plugin:test.clear/clear").unwrap();
    (app, dir, action)
}

#[test]
fn clear_document_plugin_ignores_selections_and_restores_them_on_undo() {
    for selections in [
        vec![Selection::point(2)],
        vec![Selection::new(1, 3)],
        vec![Selection::new(1, 3), Selection::new(8, 5)],
    ] {
        let original = "甲乙\r\n丙丁\r\n末尾";
        let (mut app, _dir, action) = clear_app(original);
        let doc = app.editor.active_mut().unwrap();
        doc.set_selections(selections, 0);
        let before = doc.selections();
        let ending = doc.line_ending;
        assert!(app.run_action(action));
        assert!(app.notices.top().is_none());
        let doc = app.editor.active().unwrap();
        assert_eq!(doc.text().end_pos(), 0);
        assert_eq!(doc.text().line_count(), 1);
        assert_eq!(doc.selections(), (vec![Selection::point(0)], 0));
        assert_eq!(doc.line_ending, ending);
        app.run(Command::Undo);
        assert_eq!(text(&app), original);
        assert_eq!(app.editor.active().unwrap().selections(), before);
        app.run(Command::Redo);
        assert_eq!(text(&app), "");
        app.run(Command::Insert("new".into()));
        app.run(Command::Undo);
        assert_eq!(text(&app), "");
        app.run(Command::Undo);
        assert_eq!(text(&app), original);
    }
}

#[test]
fn clear_document_plugin_exceeds_script_limits_and_preserves_disk_until_save() {
    let line = "甲乙丙丁\n";
    let original = line.repeat(winc_plugin::MAX_TEXT_BYTES / line.len() + 1);
    let (mut app, dir, action) = clear_app("");
    let path = open_disk_document(&mut app, &dir, &original);
    let doc = app.editor.active_mut().unwrap();
    // 超过脚本的字节数和选区数限制，清空全文仍可执行。
    doc.set_selections(
        (0..300).map(|i| Selection::new(i * 5, i * 5 + 1)).collect(),
        42,
    );
    let before = doc.selections();
    let end = doc.text().end_pos();
    assert!(app.run_action(action));
    assert!(app.notices.top().is_none());
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().end_pos(), 0);
    assert!(doc.is_large() && doc.is_dirty());
    assert_eq!(
        std::fs::metadata(&path).unwrap().len(),
        original.len() as u64
    );
    app.run(Command::Undo);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().end_pos(), end);
    assert_eq!(doc.selections(), before);
    assert!(!doc.is_dirty());
    app.run(Command::Redo);
    app.editor.active_mut().unwrap().save().unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    app.run(Command::Undo);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().end_pos(), end);
    assert_eq!(doc.text_range(0, 5).unwrap(), line);
    assert_eq!(doc.text_range(end - 5, end).unwrap(), line);
    assert_eq!(doc.selections(), before);
    // 保存后的撤销也完整恢复内容，而不只是恢复字节数和首尾。
    app.editor.active_mut().unwrap().save().unwrap();
    assert!(std::fs::read_to_string(path).unwrap() == original);
}

#[test]
fn clear_document_plugin_noop_and_readonly_leave_history_untouched() {
    let (mut app, _dir, action) = clear_app("keep");
    let doc = app.editor.active_mut().unwrap();
    doc.set_locked(true);
    let revision = doc.revision;
    app.run_action(action);
    assert_eq!(text(&app), "keep");
    assert_eq!(app.editor.active().unwrap().revision, revision);
    app.editor.active_mut().unwrap().set_locked(false);
    app.run_action(action);
    let revision = app.editor.active().unwrap().revision;
    app.run_action(action);
    assert_eq!(app.editor.active().unwrap().revision, revision);
    app.run(Command::Undo);
    assert_eq!(text(&app), "keep");

    let (mut app, _dir, action) = clear_app("");
    let doc = app.editor.active().unwrap();
    let revision = doc.revision;
    let dirty = doc.is_dirty();
    app.run_action(action);
    let doc = app.editor.active().unwrap();
    assert_eq!((doc.revision, doc.is_dirty()), (revision, dirty));
}

#[test]
fn clear_document_plugin_respects_disabling_and_keyboard_bindings() {
    let (mut app, dir, action) = clear_app("keep");
    app.config
        .shortcuts
        .insert(action.id(), vec!["ctrl+alt+k".into()]);
    keymap::install_from(&app.config);
    let key = keymap::parse_spec("ctrl+alt+k").unwrap().0;
    assert!(app.on_shortcut(key));
    assert_eq!(text(&app), "");
    app.run(Command::Undo);
    winc_plugin::set_enabled(&dir.0.join("installed"), "test.clear", false).unwrap();
    app.reload_plugins();
    assert!(!app.action_available(action));
    app.run_action(action);
    assert_eq!(text(&app), "keep");
}

#[test]
fn large_file_plugins_transform_save_and_undo_in_one_step() {
    let line = "繁體漢字".repeat(64) + "\n";
    let original = line.repeat(winc_editor::LARGE_FILE as usize / line.len() + 1);
    let expected = original.replace('體', "体");
    for selected in [false, true] {
        let (mut app, dir, action) = test_app_with_script("", r#"text.replace("體", "体"); text"#);
        let path = open_disk_document(&mut app, &dir, &original);
        if selected {
            let doc = app.editor.active_mut().unwrap();
            doc.set_selections(vec![Selection::new(0, doc.text().end_pos())], 0);
        }
        let selections = app.editor.active().unwrap().selections();
        assert!(app.run_action(action));
        assert!(app.notices.top().is_none());
        assert!(text(&app) == expected);
        assert!(app.editor.active().unwrap().is_large());
        // 转换后从文件后部读取一屏，覆盖真实界面使用的行索引和逐行读取路径。
        let buffer = app.editor.active().unwrap().text();
        let first = buffer.line_count() * 3 / 4;
        let converted_line = line.trim_end().replace('體', "体");
        for row in first..first + 80 {
            assert_eq!(buffer.line_content(row).slice(), converted_line);
            assert_eq!(buffer.line_of(buffer.line_start(row)), row);
        }
        // 保存后仍使用磁盘分段存储，撤销需要恢复之前的全部原文和选区。
        app.editor.active_mut().unwrap().save().unwrap();
        assert!(std::fs::read_to_string(&path).unwrap() == expected);
        app.run(Command::Undo);
        assert!(text(&app) == original);
        assert_eq!(app.editor.active().unwrap().selections(), selections);
        app.run(Command::Redo);
        assert!(text(&app) == expected);
    }
}

#[test]
fn large_file_plugin_limit_counts_selected_ranges_instead_of_the_whole_file() {
    let line = "繁體漢字".repeat(64) + "\n";
    let count = winc_plugin::MAX_TEXT_BYTES / line.len() + 1;
    let original = line.repeat(count);
    let (mut app, dir, action) = test_app_with_script("", r#"text.replace("體", "体"); text"#);
    open_disk_document(&mut app, &dir, &original);
    assert!(app.run_action(action));
    assert_eq!(
        app.notices.top().unwrap().text,
        t!(
            "plugin-input-text-limit",
            bytes = original.len(),
            limit = winc_plugin::MAX_TEXT_BYTES / (1024 * 1024)
        )
    );
    assert!(!app.editor.active().unwrap().is_dirty());

    // 文件超过 64 MiB，仍能转换位于首尾的两个小选区；空的主光标不计入文本大小。
    let tail = (count - 1) * line.chars().count() + 1;
    let doc = app.editor.active_mut().unwrap();
    doc.set_selections(
        vec![
            Selection::new(1, 2),
            Selection::new(tail, tail + 1),
            Selection::point(doc.text().end_pos()),
        ],
        2,
    );
    let selections = doc.selections();
    assert!(app.run_action(action));
    let doc = app.editor.active().unwrap();
    assert!(doc.is_large());
    assert_eq!(doc.text_range(0, 2).unwrap(), "繁体");
    assert_eq!(doc.text_range(tail, tail + 1).unwrap(), "体");
    app.run(Command::Undo);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text_range(0, 2).unwrap(), "繁體");
    assert_eq!(doc.text_range(tail, tail + 1).unwrap(), "體");
    assert_eq!(doc.selections(), selections);
}

#[test]
fn large_file_plugin_results_are_rejected_after_edits_reload_or_locking() {
    let line = "繁體漢字".repeat(64) + "\n";
    let original = line.repeat(winc_editor::LARGE_FILE as usize / line.len() + 1);
    for invalidation in ["edit", "reload", "lock", "disk"] {
        let (mut app, dir, _action) = test_app("");
        let path = open_disk_document(&mut app, &dir, &original);
        let doc = app.editor.active().unwrap();
        let token = Arc::new(AtomicBool::new(false));
        let sent = plugin_source(doc).unwrap();
        app.plugins.running = Some(Pending {
            document: doc.id,
            revision: doc.revision,
            sent: sent.clone(),
            cancel: token.clone(),
            title: "Test".into(),
        });
        let doc = app.editor.active_mut().unwrap();
        match invalidation {
            "edit" => {
                doc.selection = Selection::point(doc.text().end_pos());
                doc.execute(Command::Insert("新增".into()), 10, 4);
            }
            "reload" => {
                std::fs::write(&path, "磁盘的新内容\n").unwrap();
                doc.sync_with_disk().unwrap();
            }
            "lock" => doc.set_locked(true),
            "disk" => {
                std::fs::write(&path, "外部修改\n").unwrap();
                // 文件在索引后被截短：读取任务也必须拒绝，而不是把残缺文本交给脚本。
                assert!(plugin_input(&sent, 0..2).is_err());
            }
            _ => unreachable!(),
        }
        let revision = doc.revision;
        let dirty = doc.is_dirty();
        app.plugins
            .channel
            .0
            .send(Outcome::Edited(
                token,
                Ok(vec![Change {
                    start: 1,
                    removed: "體".into(),
                    inserted: "体".into(),
                }]),
            ))
            .unwrap();
        app.poll_plugins();
        let doc = app.editor.active().unwrap();
        assert_eq!(doc.revision, revision);
        assert_eq!(doc.is_dirty(), dirty);
        assert_eq!(
            app.notices.top().unwrap().text,
            t!("plugin-document-changed")
        );
        if invalidation == "reload" {
            assert_eq!(text(&app), "磁盘的新内容\n");
        } else if invalidation != "disk" {
            assert_eq!(doc.text_range(0, 2).unwrap(), "繁體");
        }
    }
}

#[test]
fn imports_and_reloads_plugins_in_the_portable_or_user_directory() {
    for portable in [true, false] {
        let temp = Temp::new();
        let source = temp.package("text.to_upper()");
        // 配置目录恰好叫 data 不代表便携版，必须使用实际的便携模式判断结果。
        let data = temp.0.join("data");
        std::fs::create_dir(&data).unwrap();
        let config = data.join("config.json");
        let root = plugin_directory(Some(&config), portable.then_some(data.as_path())).unwrap();
        let expected = if portable { &temp.0 } else { &data }.join("plugins");
        let unused = if portable { &data } else { &temp.0 }.join("plugins");
        let mut app = App::for_test(Editor::default(), Config::default());
        app.plugins.root = Some(root);
        keymap::plugins::install(Vec::new());
        app.import_plugin(source.clone());
        assert!(expected.join("test.transform/plugin.json").is_file());
        assert!(!unused.exists());

        // 清空命令后重新加载，确认发现、禁用和卸载都使用同一个目录。
        keymap::plugins::install(Vec::new());
        app.reload_plugins();
        let action = Action::from_id("plugin:test.transform/run").unwrap();
        assert!(app.action_available(action));
        app.manage_plugins();
        app.run_menu_command(MenuCommand::PluginEnable(0, false));
        assert!(expected.join("test.transform/.disabled").is_file());
        app.manage_plugins();
        app.run_menu_command(MenuCommand::PluginRemove(0));
        assert!(!expected.join("test.transform").exists());
    }
}

#[test]
fn plugin_command_transforms_and_undoes_the_document() {
    let (mut app, _dir, action) = test_app("甲a\n乙b\n");
    // 上游将静态命令列表拆到单独模块，管理命令和动态脚本都必须继续注册。
    for management in [
        Action::ImportPluginFolder,
        Action::ImportPluginPackage,
        Action::ManagePlugins,
        Action::ReloadPlugins,
    ] {
        assert!(palette().contains(&management));
        assert_eq!(Action::from_id(&management.id()), Some(management));
    }
    assert!(palette().contains(&action));
    assert!(app.run_action(action));
    assert_eq!(text(&app), "甲A\n乙B\n");
    app.run(Command::Undo);
    assert_eq!(text(&app), "甲a\n乙b\n");
    app.run(Command::Redo);
    assert_eq!(text(&app), "甲A\n乙B\n");
}

#[test]
fn plugins_transform_more_than_eight_mib_and_undo_once() {
    let line = "甲乙丙丁\n";
    let original = line.repeat((8 << 20) / line.len() + 1);
    for selected in [false, true] {
        let (mut app, _dir, action) = test_app_with_script(&original, r#""转换\n" + text"#);
        if selected {
            let doc = app.editor.active_mut().unwrap();
            doc.set_selections(vec![Selection::new(0, doc.text().end_pos())], 0);
        }
        let selections = app.editor.active().unwrap().selections();
        assert!(app.run_action(action));
        let transformed = text(&app);
        assert_eq!(transformed.strip_prefix("转换\n"), Some(original.as_str()));
        app.run(Command::Undo);
        assert!(text(&app) == original);
        assert_eq!(app.editor.active().unwrap().selections(), selections);
    }
}

#[test]
fn oversized_plugin_input_reports_utf8_bytes_without_changing_text() {
    let original = "甲".repeat(winc_plugin::MAX_TEXT_BYTES / 3) + "ab";
    let (mut app, _dir, action) = test_app_with_script(&original, r#""changed""#);
    assert!(app.run_action(action));
    assert!(app.plugins.running.is_none());
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().end_pos(), original.chars().count());
    assert_eq!(doc.text_range(0, 1).unwrap(), "甲");
    assert_eq!(
        app.notices.top().unwrap().text,
        t!(
            "plugin-input-text-limit",
            bytes = original.len(),
            limit = winc_plugin::MAX_TEXT_BYTES / (1024 * 1024)
        )
    );
}

#[test]
fn plugin_selection_limit_reports_count_and_accepts_exactly_256() {
    for count in [MAX_PLUGIN_SELECTIONS, MAX_PLUGIN_SELECTIONS + 1] {
        let original = "a\n".repeat(count);
        let (mut app, _dir, action) = test_app(&original);
        // 留出未选中的换行，避免相邻选区合并后无法覆盖数量限制。
        app.editor.active_mut().unwrap().set_selections(
            (0..count)
                .map(|i| Selection::new(i * 2, i * 2 + 1))
                .collect(),
            0,
        );
        assert!(app.run_action(action));
        if count == MAX_PLUGIN_SELECTIONS {
            assert_eq!(text(&app), "A\n".repeat(count));
        } else {
            assert_eq!(text(&app), original);
            assert_eq!(
                app.notices.top().unwrap().text,
                t!(
                    "plugin-input-selection-limit",
                    count = count,
                    limit = MAX_PLUGIN_SELECTIONS
                )
            );
        }
    }
}

#[test]
fn plugin_output_limit_counts_all_selections_and_applies_nothing_on_failure() {
    // 每个选区的输出都小于 64 MiB，但总输出超限时必须保留原文。
    let line = "甲".repeat(64) + "\n";
    let part = line.repeat(winc_plugin::MAX_TEXT_BYTES / 4 / line.len() + 1);
    let original = format!("{part}|{part}");
    let end = part.chars().count();
    let (mut app, _dir, action) = test_app_with_script(&original, "text + text");
    app.editor.active_mut().unwrap().set_selections(
        vec![Selection::new(0, end), Selection::new(end + 1, end * 2 + 1)],
        0,
    );
    let selections = app.editor.active().unwrap().selections();
    assert!(app.run_action(action));
    assert!(text(&app) == original);
    assert_eq!(app.editor.active().unwrap().selections(), selections);
    let error = t!(
        "plugin-output-text-limit",
        bytes = part.len() * 4,
        limit = winc_plugin::MAX_TEXT_BYTES / (1024 * 1024)
    );
    assert_eq!(
        app.notices.top().unwrap().text,
        t!("plugin-error", error = error)
    );
}

#[test]
fn empty_plugin_output_leaves_one_editor_line_and_can_be_undone() {
    for ending in ["\n", "\r\n", "\r"] {
        for select_all in [false, true] {
            let original = ending.repeat(3);
            let (mut app, _dir, action) = test_app_with_script(&original, r#""""#);
            if select_all {
                app.editor
                    .active_mut()
                    .unwrap()
                    .set_selections(vec![Selection::new(0, original.chars().count())], 0);
            }
            assert!(app.run_action(action));
            assert_eq!(text(&app), "");
            assert_eq!(app.editor.active().unwrap().text().line_count(), 1);
            // 对空文档再次运行不增加撤销步骤，一次撤销就能恢复原来的空行。
            assert!(app.run_action(action));
            assert_eq!(text(&app), "");
            app.run(Command::Undo);
            assert_eq!(text(&app), original);
            app.run(Command::Redo);
            assert_eq!(text(&app), "");
        }
    }
}

#[test]
fn only_selected_text_changes_and_multiselections_undo_as_one_step() {
    let original = "前\na\na\n中\nb\nb\n后";
    let (mut app, _dir, action) = test_app(original);
    app.editor
        .active_mut()
        .unwrap()
        .set_selections(vec![Selection::new(2, 6), Selection::new(8, 12)], 0);
    let selections = app.editor.active().unwrap().selections();
    app.run_action(action);
    assert_eq!(text(&app), "前\nA\nA\n中\nB\nB\n后");
    app.run(Command::Undo);
    assert_eq!(text(&app), original);
    assert_eq!(app.editor.active().unwrap().selections(), selections);
}

#[test]
fn plugin_command_handles_selections_atomically_and_supports_undo() {
    let left = "abc";
    let right = "def";
    let transformed_left = "ABC";
    let transformed_right = "DEF";
    for selected in [false, true] {
        for valid in [false, true] {
            let right = if valid { right } else { "invalid" };
            let original = if selected {
                format!("前\n{left}\n中\n{right}\n后")
            } else {
                right.to_string()
            };
            let (mut app, _dir, action) = test_app_with_script(
                &original,
                r#"if text == "invalid" { throw "rejected input"; } text.to_upper()"#,
            );
            assert!(palette().contains(&action));
            if selected {
                let left_end = 2 + left.chars().count();
                let right_start = left_end + 3;
                app.editor.active_mut().unwrap().set_selections(
                    vec![
                        Selection::new(2, left_end),
                        Selection::new(right_start, right_start + right.chars().count()),
                    ],
                    0,
                );
            }
            let selections = app.editor.active().unwrap().selections();
            assert!(app.run_action(action));
            if valid {
                let expected = if selected {
                    format!("前\n{transformed_left}\n中\n{transformed_right}\n后")
                } else {
                    transformed_right.to_string()
                };
                assert_eq!(text(&app), expected);
                app.run(Command::Undo);
                assert_eq!(text(&app), original);
                assert_eq!(app.editor.active().unwrap().selections(), selections);
                app.run(Command::Redo);
                assert_eq!(text(&app), expected);
            } else {
                // A failure in the second selection must not apply the successful first result.
                assert_eq!(text(&app), original);
                assert_eq!(app.editor.active().unwrap().selections(), selections);
            }
        }
    }
}

#[test]
fn shortcuts_persist_while_plugins_are_disabled_or_missing() {
    let (mut app, dir, action) = test_app("a\na\n");
    let id = action.id();
    app.config
        .shortcuts
        .insert(id.clone(), vec!["ctrl+alt+u".into()]);
    keymap::install_from(&app.config);
    let key = keymap::parse_spec("ctrl+alt+u").unwrap().0;
    assert_eq!(
        keymap::lookup(&keymap::current(), key, None, Context::Editor),
        Lookup::Run(vec![action])
    );
    assert!(app.on_shortcut(key));
    assert_eq!(text(&app), "A\nA\n");
    winc_plugin::set_enabled(&dir.0.join("installed"), "test.transform", false).unwrap();
    app.reload_plugins();
    assert!(!app.action_available(action));
    assert_eq!(
        keymap::lookup(&keymap::current(), key, None, Context::Editor),
        Lookup::None
    );
    let (custom, errors) = Custom::from_config(&app.config.shortcuts);
    assert!(errors.is_empty());
    assert!(custom.to_config(Os::CURRENT).contains_key(&id));
    keymap::plugins::install(Vec::new());
    keymap::install(Preset::VsCode, &custom);
    assert!(
        Custom::from_config(&app.config.shortcuts)
            .0
            .to_config(Os::CURRENT)
            .contains_key(&id)
    );
    let unknown = std::collections::BTreeMap::from([(
        "plugin:missing/run".into(),
        vec!["ctrl+alt+j".into()],
    )]);
    assert_eq!(
        Custom::from_config(&unknown).0.to_config(Os::CURRENT),
        unknown
    );
    winc_plugin::set_enabled(&dir.0.join("installed"), "test.transform", true).unwrap();
    app.reload_plugins();
    assert_eq!(Action::from_id(&id), Some(action));
    assert_eq!(
        keymap::lookup(&keymap::current(), key, None, Context::Editor),
        Lookup::Run(vec![action])
    );
}

#[test]
fn readonly_and_stale_results_do_not_change_text() {
    let (mut app, _dir, action) = test_app("a\na\n");
    app.editor.active_mut().unwrap().set_locked(true);
    app.run_action(action);
    assert_eq!(text(&app), "a\na\n");
    app.editor.active_mut().unwrap().set_locked(false);
    let doc = app.editor.active().unwrap();
    let token = Arc::new(AtomicBool::new(false));
    app.plugins.running = Some(Pending {
        document: doc.id,
        revision: doc.revision,
        sent: plugin_source(doc).unwrap(),
        cancel: token.clone(),
        title: "Test".into(),
    });
    let doc = app.editor.active_mut().unwrap();
    doc.apply(winc_core::Transaction::new(
        vec![Change {
            start: 0,
            removed: String::new(),
            inserted: "new\n".into(),
        }],
        doc.selection,
        Selection::point(0),
        winc_core::EditKind::Other,
    ));
    app.plugins
        .channel
        .0
        .send(Outcome::Edited(
            token,
            Ok(vec![Change {
                start: 0,
                removed: "a\na\n".into(),
                inserted: "a\n".into(),
            }]),
        ))
        .unwrap();
    app.poll_plugins();
    assert_eq!(text(&app), "new\na\na\n");
}

#[test]
fn manager_menu_disables_enables_and_uninstalls_the_chosen_plugin() {
    let (mut app, _dir, action) = test_app("a\na\n");
    app.manage_plugins();
    assert!(app.overlays.context_menu.is_some());
    app.run_menu_command(MenuCommand::PluginEnable(0, false));
    assert!(!app.action_available(action));
    app.manage_plugins();
    app.run_menu_command(MenuCommand::PluginEnable(0, true));
    assert!(app.action_available(action));
    app.manage_plugins();
    app.run_menu_command(MenuCommand::PluginRemove(0));
    assert!(!app.action_available(action));
    assert!(!palette().contains(&action));
}
