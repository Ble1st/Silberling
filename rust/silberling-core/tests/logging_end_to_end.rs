use silberling_core::logging::{self, Level};

#[test]
fn init_write_filter_and_reinit() {
    let dir = std::env::temp_dir().join(format!("silberling-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let path = logging::init(&dir, "E2E", Level::Debug).expect("init");
    assert_eq!(path, dir.join("session-E2E.log"));

    log::info!(target: "silberling_core::test", "über das log-Makro");
    log::trace!(target: "silberling_core::test", "unter dem Level – darf nicht erscheinen");
    logging::write(Level::Warn, "kt/Test", Some("main thread"), Some(42), "zeile eins\nzeile zwei");
    logging::set_level(Level::Trace);
    log::trace!(target: "silberling_core::test", "jetzt sichtbar");
    log::trace!(target: "jni::wrapper::jnienv", "fremdes TRACE – muss gefiltert werden");
    log::info!(target: "jni::wrapper::jnienv", "fremdes INFO bleibt");
    assert_eq!(logging::init(&dir, "ANDERS", Level::Error).unwrap(), path);

    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.lines().collect();

    assert!(lines[0].contains(" I ") && lines[0].contains("silberling-core") && lines[0].contains("Logging gestartet"));
    assert!(content.contains("| über das log-Makro"));
    assert!(!content.contains("darf nicht erscheinen"));
    assert!(content.contains("| jetzt sichtbar"));
    assert!(!content.contains("muss gefiltert werden"));
    assert!(content.contains("jni::wrapper::jnienv | fremdes INFO bleibt"));
    assert!(content.contains("Aufzeichnungs-Level geändert: Debug → Trace"));
    assert!(content.contains("init erneut aufgerufen"));

    let warn: Vec<&&str> = lines.iter().filter(|l| l.contains("kt/Test")).collect();
    assert_eq!(warn.len(), 2);
    for line in &warn {
        let (prefix, _) = line.split_once(" | ").unwrap();
        let fields: Vec<&str> = prefix.split_whitespace().collect();
        assert_eq!(fields.len(), 7, "{line}");
        assert_eq!(fields[3], "W");
        assert_eq!(fields[4], "42");
        assert_eq!(fields[5], "main_thread");
        assert_eq!(fields[6], "kt/Test");
    }
    assert!(warn[0].ends_with("| zeile eins") && warn[1].ends_with("| zeile zwei"));

    std::fs::remove_dir_all(dir).unwrap();
}
