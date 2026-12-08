use super::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "winc-plugin-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn package(&self, script: &str) -> PathBuf {
        let path = self.0.join("source");
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("plugin.json"),
            r#"{
          "id":"test.transform", "name":"Test", "version":"1", "api_version":1,
          "commands":[{"id":"run", "title":"Transform", "script":"main.rhai"}]
        }"#,
        )
        .unwrap();
        fs::write(path.join("main.rhai"), script).unwrap();
        path
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn input(text: &str, ending: &str, command: &str) -> Input {
    Input {
        text: text.into(),
        line_ending: ending.into(),
        command: command.into(),
    }
}

#[test]
fn scripts_receive_unicode_text_line_endings_commands_and_options() {
    let dir = Temp::new();
    // Keep host API coverage independent of the separately maintained plugin collection.
    let source = dir.package("options.prefix + command + line_ending + text");
    let root = dir.0.join("installed");
    install(&root, &source).unwrap();
    let mut catalog = load(&root);
    assert!(catalog.errors.is_empty(), "{:?}", catalog.errors);
    let plugin = &mut catalog.plugins[0];
    plugin.manifest.commands[0]
        .options
        .insert("prefix".into(), "测试:".into());
    for ending in ["\n", "\r\n", "\r"] {
        let text = format!("甲{ending}乙😀{ending}");
        assert_eq!(
            plugin
                .run(input(&text, ending, "run"), Arc::default())
                .unwrap(),
            format!("测试:run{ending}{text}")
        );
    }
}

#[test]
fn installing_reloading_disabling_and_uninstalling_are_persistent() {
    let dir = Temp::new();
    let source = dir.package("text.to_upper()");
    let root = dir.0.join("installed");
    let id = install(&root, &source.join("plugin.json")).unwrap();
    assert!(install(&root, &source).is_err());
    assert_eq!(
        load(&root).plugins[0]
            .run(input("abc", "\n", "run"), Arc::default())
            .unwrap(),
        "ABC"
    );
    set_enabled(&root, &id, false).unwrap();
    let p = &load(&root).plugins[0];
    assert!(!p.enabled);
    assert!(p.run(input("abc", "\n", "run"), Arc::default()).is_err());
    set_enabled(&root, &id, true).unwrap();
    assert!(load(&root).plugins[0].enabled);
    fs::write(root.join(&id).join("main.rhai"), "text + \"!\"").unwrap();
    assert_eq!(
        load(&root).plugins[0]
            .run(input("a", "\n", "run"), Arc::default())
            .unwrap(),
        "a!"
    );
    uninstall(&root, &id).unwrap();
    assert!(load(&root).plugins.is_empty());
    assert!(source.is_dir());
}

#[test]
fn invalid_packages_never_leave_a_partial_installation() {
    let dir = Temp::new();
    let source = dir.package("let = ;");
    let root = dir.0.join("installed");
    assert!(install(&root, &source).is_err());
    assert!(!root.join("test.transform").exists());
    fs::write(source.join("main.rhai"), "text").unwrap();
    let manifest = fs::read_to_string(source.join("plugin.json")).unwrap();
    for bad in [
        manifest.replace("main.rhai", "../outside.rhai"),
        manifest.replace("api_version\":1", "api_version\":3"),
        manifest.replace("test.transform", "../escape"),
    ] {
        fs::write(source.join("plugin.json"), bad).unwrap();
        assert!(install(&root, &source).is_err());
    }
}

#[test]
fn a_broken_installed_script_remains_manageable_and_can_be_repaired() {
    let dir = Temp::new();
    let source = dir.package("text");
    let root = dir.0.join("installed");
    let id = install(&root, &source).unwrap();
    let script = root.join(&id).join("main.rhai");
    fs::write(&script, "let = ;").unwrap();
    let catalog = load(&root);
    assert_eq!(catalog.plugins.len(), 1);
    assert!(catalog.plugins[0].error.is_some());
    assert_eq!(catalog.errors.len(), 1);
    set_enabled(&root, &id, false).unwrap();
    assert!(!load(&root).plugins[0].enabled);
    fs::write(script, "text").unwrap();
    assert!(load(&root).plugins[0].error.is_none());
    uninstall(&root, &id).unwrap();
    assert!(load(&root).plugins.is_empty());
}

#[test]
fn grain_limits_loops_recursion_output_and_invalid_return_values() {
    for source in [
        "loop {}",
        "fn recurse() { recurse() } recurse()",
        "42",
        "let x = \"a\"; loop { x += x; }",
        "eval(\"text\")",
        "import \"file\" as x;",
    ] {
        let dir = Temp::new();
        let source = dir.package(source);
        let root = dir.0.join("installed");
        if install(&root, &source).is_ok() {
            assert!(
                load(&root).plugins[0]
                    .run(input("a", "\n", "run"), Arc::default())
                    .is_err()
            );
        }
    }
    let dir = Temp::new();
    let source = dir.package("loop {}");
    let root = dir.0.join("installed");
    install(&root, &source).unwrap();
    let p = &load(&root).plugins[0];
    assert!(
        p.run(input("a", "\n", "run"), Arc::new(AtomicBool::new(true)))
            .is_err()
    );
}

#[test]
fn character_transforms_receive_budget_for_their_input_and_remain_cancellable() {
    let dir = Temp::new();
    // 字符遍历和字典查询会超过旧的固定操作次数，预算须随输入增长。
    let source = dir.package(
        r#"
        let entries = #{ "漢": "汉", "體": "体", "後": "后" };
        let result = "";
        for character in text {
            let value = entries[character.to_string()];
            if value == () { result += character; }
            else { result += value; }
        }
        result
        "#,
    );
    let root = dir.0.join("installed");
    install(&root, &source).unwrap();
    let catalog = load(&root);
    let plugin = &catalog.plugins[0];
    let text = "漢體後😀\n".repeat(100_000);
    let result = plugin
        .run(input(&text, "\n", "run"), Arc::default())
        .unwrap();
    assert!(result == "汉体后😀\n".repeat(100_000));
    let error = plugin
        .run(input(&text, "\n", "run"), Arc::new(AtomicBool::new(true)))
        .unwrap_err();
    assert!(error.to_string().contains("Script terminated"), "{error}");
}

#[test]
fn text_limits_accept_64_mib_and_reject_larger_utf8_input_and_output() {
    let dir = Temp::new();
    let source = dir.package(r#"text + "!""#);
    let root = dir.0.join("installed");
    install(&root, &source).unwrap();
    let catalog = load(&root);
    let plugin = &catalog.plugins[0];

    // 输入为上限减一字节，输出恰好 64 MiB；中文字符数量远小于字节数。
    let mut text = "甲".repeat(MAX_TEXT_BYTES / 3);
    assert_eq!(text.len(), MAX_TEXT_BYTES - 1);
    let output = plugin
        .run(input(&text, "\n", "run"), Arc::default())
        .unwrap();
    assert_eq!(output.len(), MAX_TEXT_BYTES);
    assert!(output.starts_with(&text) && output.ends_with('!'));
    drop(output);

    text.push('a');
    assert!(
        plugin
            .run(input(&text, "\n", "run"), Arc::default())
            .is_err()
    );
    // 恰好达到输入上限仍可执行；上一条失败来自输出超限。
    fs::write(root.join("test.transform/main.rhai"), "text").unwrap();
    let catalog = load(&root);
    let plugin = &catalog.plugins[0];
    assert_eq!(
        plugin
            .run(input(&text, "\n", "run"), Arc::default())
            .unwrap()
            .len(),
        MAX_TEXT_BYTES
    );
    text.push('b');
    let error = plugin
        .run(input(&text, "\n", "run"), Arc::default())
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "Plugin input is {} UTF-8 bytes; the limit is 64 MiB",
            MAX_TEXT_BYTES + 1
        )
    );
}

fn zip_file(path: &Path, entries: &[(&str, &str)]) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, contents) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(contents.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn zip_import_validates_paths_and_copies_only_declared_files() {
    let dir = Temp::new();
    let source = dir.package("text");
    let manifest = fs::read_to_string(source.join("plugin.json")).unwrap();
    let archive = dir.0.join("plugin.zip");
    zip_file(
        &archive,
        &[
            ("plugin.json", &manifest),
            ("main.rhai", "text"),
            ("unused.txt", "ignored"),
        ],
    );
    let root = dir.0.join("installed");
    install(&root, &archive).unwrap();
    assert!(!root.join("test.transform/unused.txt").exists());
    for bad in [
        "../escaped.txt",
        "C:/escaped.txt",
        "nested/../../escaped.txt",
        "file:stream",
    ] {
        zip_file(
            &archive,
            &[
                ("plugin.json", &manifest),
                ("main.rhai", "text"),
                (bad, "bad"),
            ],
        );
        assert!(install(&dir.0.join("other"), &archive).is_err());
    }
    assert!(!dir.0.join("escaped.txt").exists());
}

#[test]
fn host_action_packages_install_from_directory_and_zip_without_scripts() {
    let dir = Temp::new();
    let source = dir.0.join("source");
    fs::create_dir(&source).unwrap();
    let manifest = r#"{
        "id":"test.clear", "name":"Clear", "version":"1.0.0", "api_version":2,
        "commands":[{"id":"clear", "title":"Clear Document", "action":"clear-document"}]
    }"#;
    fs::write(source.join("plugin.json"), manifest).unwrap();
    let archive = dir.0.join("clear.zip");
    zip_file(&archive, &[("plugin.json", manifest)]);
    for (index, source) in [source, archive].iter().enumerate() {
        let root = dir.0.join(format!("installed-{index}"));
        install(&root, source).unwrap();
        let catalog = load(&root);
        assert!(catalog.errors.is_empty(), "{:?}", catalog.errors);
        let plugin = &catalog.plugins[0];
        let command = &plugin.manifest.commands[0];
        assert_eq!(command.action, Some(HostAction::ClearDocument));
        assert!(command.script.is_none());
        assert!(
            plugin
                .run(input("abc", "\n", "clear"), Arc::default())
                .is_err()
        );
        set_enabled(&root, "test.clear", false).unwrap();
        assert!(!load(&root).plugins[0].enabled);
        uninstall(&root, "test.clear").unwrap();
    }
}

#[test]
fn host_action_manifests_reject_ambiguous_or_unsupported_entry_points() {
    let dir = Temp::new();
    let source = dir.package("text");
    for (version, entry) in [
        (1, r#""action":"clear-document""#),
        (2, r#""action":"unknown""#),
        (2, r#""action":"clear-document", "script":"main.rhai""#),
        (2, r#""action":"clear-document", "options":{"unused":true}"#),
        (2, r#""script":null"#),
    ] {
        let manifest = format!(
            r#"{{"id":"test.clear", "name":"Clear", "version":"1", "api_version":{version},
            "commands":[{{"id":"clear", "title":"Clear", {entry}}}]}}"#
        );
        fs::write(source.join("plugin.json"), manifest).unwrap();
        assert!(
            install(&dir.0.join("installed"), &source).is_err(),
            "{entry}"
        );
        assert!(!dir.0.join("installed/test.clear").exists());
    }
}
