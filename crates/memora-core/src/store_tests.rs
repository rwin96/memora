use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::settings::{Settings, Theme};

fn open() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    (dir, store)
}

fn q(text: &str) -> Query {
    Query {
        text: text.into(),
        filter: Filter::All,
        limit: 50,
    }
}

fn texts(store: &Store, query: &Query) -> Vec<String> {
    store
        .search(query, 1_000_000)
        .unwrap()
        .into_iter()
        .map(|s| {
            store
                .get(s.id)
                .unwrap()
                .unwrap()
                .text
                .unwrap_or_else(|| "<image>".into())
        })
        .collect()
}

fn add(store: &mut Store, text: &str, now: i64) -> ClipId {
    match store.insert_text(text, "org.test.App", now).unwrap() {
        InsertOutcome::Inserted { id, .. } | InsertOutcome::Existing { id } => id,
        InsertOutcome::RejectedFull => panic!("rejected"),
    }
}

fn image(seed: u8) -> NewImage {
    NewImage {
        bytes: vec![seed; 64],
        mime_type: "image/png".into(),
        width: Some(8),
        height: Some(8),
        thumbnail_png: Some(vec![seed, 1, 2, 3]),
    }
}

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn storage_is_private() {
    let (dir, _store) = open();
    assert_eq!(mode(dir.path()), 0o700);
    assert_eq!(mode(&dir.path().join("assets")), 0o700);
    assert_eq!(mode(&dir.path().join("memora.db")), 0o600);
}

#[test]
fn newest_first_and_duplicates_move_to_top() {
    let (_d, mut s) = open();
    let a = add(&mut s, "alpha", 1);
    add(&mut s, "beta", 2);
    assert_eq!(texts(&s, &q("")), ["beta", "alpha"]);
    assert_eq!(
        s.insert_text("alpha", "x", 3).unwrap(),
        InsertOutcome::Existing { id: a }
    );
    assert_eq!(texts(&s, &q("")), ["alpha", "beta"]);
    assert_eq!(s.counts().unwrap().total, 2);
}

#[test]
fn ordering_is_stable_within_one_millisecond() {
    let (_d, mut s) = open();
    for t in ["one", "two", "three"] {
        add(&mut s, t, 5);
    }
    assert_eq!(texts(&s, &q("")), ["three", "two", "one"]);
}

#[test]
fn empty_text_is_rejected() {
    let (_d, mut s) = open();
    assert!(matches!(
        s.insert_text("  \n", "", 1),
        Err(StoreError::EmptyText)
    ));
}

#[test]
fn search_english_case_insensitive_substring() {
    let (_d, mut s) = open();
    add(&mut s, "kubectl get pods -n production", 1);
    add(
        &mut s,
        "SELECT * FROM users WHERE email LIKE '%@example.com'",
        2,
    );
    assert_eq!(texts(&s, &q("KUBECTL")), ["kubectl get pods -n production"]);
    assert_eq!(texts(&s, &q("xample")).len(), 1);
    assert_eq!(
        texts(&s, &q("pods kubectl")),
        ["kubectl get pods -n production"]
    );
    assert!(texts(&s, &q("pods users")).is_empty());
}

#[test]
fn search_persian_normalization() {
    let (_d, mut s) = open();
    add(&mut s, "می\u{200C}خواهم فردا جلسه را برگزار کنیم", 1);
    add(&mut s, "كتاب يك", 2);
    add(&mut s, "شماره سفارش ۱۲۳۴۵", 3);
    assert_eq!(texts(&s, &q("میخواهم")).len(), 1);
    assert_eq!(texts(&s, &q("خواهم")).len(), 1);
    assert_eq!(texts(&s, &q("کتاب")), ["كتاب يك"]);
    assert_eq!(texts(&s, &q("12345")), ["شماره سفارش ۱۲۳۴۵"]);
}

#[test]
fn short_terms_and_special_characters() {
    let (_d, mut s) = open();
    add(&mut s, "go build ./...", 1);
    add(&mut s, "100% done_now", 2);
    add(&mut s, "say \"hi\"", 3);
    assert_eq!(texts(&s, &q("go")), ["go build ./..."]);
    assert_eq!(texts(&s, &q("%")), ["100% done_now"]);
    assert_eq!(texts(&s, &q("_n")), ["100% done_now"]);
    assert_eq!(texts(&s, &q("\"hi\"")), ["say \"hi\""]);
    assert_eq!(texts(&s, &q("go build")), ["go build ./..."]);
}

#[test]
fn search_metadata_and_filters() {
    let (_d, mut s) = open();
    s.insert_text("from firefox", "org.mozilla.firefox", 1)
        .unwrap();
    s.insert_text("from terminal", "org.gnome.Ptyxis", 2)
        .unwrap();
    s.insert_image(&image(1), "org.gnome.Screenshot", 3)
        .unwrap();
    assert_eq!(texts(&s, &q("mozilla")), ["from firefox"]);
    assert_eq!(texts(&s, &q("screenshot")), ["<image>"]);
    let only = |filter| {
        texts(
            &s,
            &Query {
                text: String::new(),
                filter,
                limit: 50,
            },
        )
    };
    assert_eq!(only(Filter::Image), ["<image>"]);
    assert_eq!(only(Filter::Text), ["from terminal", "from firefox"]);
    assert!(only(Filter::Pinned).is_empty());
}

#[test]
fn search_preview_shows_match_of_long_text() {
    let (_d, mut s) = open();
    let long = format!("{} needle at the end", "filler ".repeat(400));
    add(&mut s, &long, 1);
    let hit = &s.search(&q("needle"), 10).unwrap()[0];
    assert!(hit.preview.contains("needle"), "{}", hit.preview);
    let listed = &s.search(&q(""), 10).unwrap()[0];
    assert!(listed.preview.starts_with("filler"));
}

#[test]
fn more_relevant_and_more_recent_rank_first() {
    let (_d, mut s) = open();
    add(&mut s, "deploy", 1);
    add(&mut s, "deploy", 1); // duplicate: no new row
    add(&mut s, "old deploy notes", 1_000);
    add(&mut s, "new deploy notes", 900_000_000);
    let hits = texts(&s, &q("deploy notes"));
    assert_eq!(hits, ["new deploy notes", "old deploy notes"]);
}

#[test]
fn edit_updates_text_and_index_without_duplicates() {
    let (_d, mut s) = open();
    let id = add(&mut s, "draft text", 1);
    add(&mut s, "other", 2);
    s.set_pinned(id, true).unwrap();
    assert_eq!(
        s.update_text(id, "final wording", 10).unwrap(),
        EditOutcome::Updated
    );
    let clip = s.get(id).unwrap().unwrap();
    assert_eq!(clip.text.as_deref(), Some("final wording"));
    assert!(clip.pinned);
    assert_eq!(clip.updated_at, 10);
    assert!(texts(&s, &q("draft")).is_empty());
    assert_eq!(texts(&s, &q("wording")), ["final wording"]);
    assert_eq!(s.counts().unwrap().total, 2);
    assert_eq!(
        s.update_text(id, "final wording", 11).unwrap(),
        EditOutcome::Unchanged
    );
    // Capturing the edited text again finds the same record.
    assert_eq!(
        s.insert_text("final wording", "", 12).unwrap(),
        InsertOutcome::Existing { id }
    );
}

#[test]
fn edit_into_existing_text_merges() {
    let (_d, mut s) = open();
    let a = add(&mut s, "a", 1);
    let b = add(&mut s, "b", 2);
    s.set_pinned(b, true).unwrap();
    assert_eq!(
        s.update_text(a, "b", 3).unwrap(),
        EditOutcome::Merged { removed: b }
    );
    assert_eq!(
        s.counts().unwrap(),
        Counts {
            total: 1,
            pinned: 1
        }
    );
    assert!(s.get(b).unwrap().is_none());
}

#[test]
fn edit_rejects_empty_and_images() {
    let (_d, mut s) = open();
    let t = add(&mut s, "text", 1);
    let InsertOutcome::Inserted { id: img, .. } = s.insert_image(&image(2), "", 2).unwrap() else {
        panic!()
    };
    assert!(matches!(
        s.update_text(t, " ", 3),
        Err(StoreError::EmptyText)
    ));
    assert!(matches!(
        s.update_text(img, "x", 3),
        Err(StoreError::NotText)
    ));
    assert!(matches!(
        s.update_text(9999, "x", 3),
        Err(StoreError::NotFound)
    ));
}

#[test]
fn retention_evicts_oldest_unpinned_only() {
    let (_d, mut s) = open();
    s.set_capacity(MIN_CAPACITY).unwrap();
    let first = add(&mut s, "item 0", 0);
    s.set_pinned(first, true).unwrap();
    for i in 1..MIN_CAPACITY as i64 {
        add(&mut s, &format!("item {i}"), i);
    }
    assert_eq!(s.counts().unwrap().total, MIN_CAPACITY);
    let outcome = s.insert_text("newest", "", 1_000).unwrap();
    assert!(matches!(
        outcome,
        InsertOutcome::Inserted { evicted: 1, .. }
    ));
    assert_eq!(s.counts().unwrap().total, MIN_CAPACITY);
    assert!(s.get(first).unwrap().is_some(), "pinned item survives");
    assert!(
        texts(&s, &q("item 1")).iter().all(|t| t != "item 1"),
        "oldest unpinned evicted"
    );
}

#[test]
fn full_of_pinned_rejects_instead_of_deleting() {
    let (_d, mut s) = open();
    s.set_capacity(MIN_CAPACITY).unwrap();
    for i in 0..MIN_CAPACITY as i64 {
        let id = add(&mut s, &format!("pinned {i}"), i);
        s.set_pinned(id, true).unwrap();
    }
    assert_eq!(
        s.insert_text("one more", "", 999).unwrap(),
        InsertOutcome::RejectedFull
    );
    assert_eq!(
        s.counts().unwrap(),
        Counts {
            total: MIN_CAPACITY,
            pinned: MIN_CAPACITY
        }
    );
    // A duplicate of a pinned item is still accepted (moves to top).
    assert!(matches!(
        s.insert_text("pinned 3", "", 1000).unwrap(),
        InsertOutcome::Existing { .. }
    ));
}

#[test]
fn capacity_is_clamped_persisted_and_enforced() {
    let (dir, mut s) = open();
    for i in 0..150 {
        add(&mut s, &format!("x{i}"), i);
    }
    assert_eq!(s.set_capacity(10).unwrap(), 50); // clamped to 100
    assert_eq!(s.capacity(), MIN_CAPACITY);
    s.set_capacity(999_999).unwrap();
    assert_eq!(s.capacity(), MAX_CAPACITY);
    s.set_capacity(120).unwrap();
    drop(s);
    assert_eq!(Store::open(dir.path()).unwrap().capacity(), 120);
}

#[test]
fn images_are_stored_privately_outside_the_database() {
    let (_d, mut s) = open();
    let InsertOutcome::Inserted { id, .. } = s.insert_image(&image(7), "app", 1).unwrap() else {
        panic!()
    };
    let meta = s.get(id).unwrap().unwrap().image.unwrap();
    assert_eq!(std::fs::read(&meta.path).unwrap(), vec![7u8; 64]);
    assert_eq!(mode(&meta.path), 0o600);
    assert_eq!(
        (meta.width, meta.height, meta.file_size),
        (Some(8), Some(8), 64)
    );
    assert!(meta.thumbnail.as_ref().unwrap().exists());
    assert_eq!(
        s.insert_image(&image(7), "app", 2).unwrap(),
        InsertOutcome::Existing { id }
    );
}

#[test]
fn delete_and_undo_round_trip_including_files() {
    let (dir, mut s) = open();
    let t = add(&mut s, "keep me", 1);
    s.set_pinned(t, true).unwrap();
    let InsertOutcome::Inserted { id: img, .. } = s.insert_image(&image(3), "", 2).unwrap() else {
        panic!()
    };
    let meta = s.get(img).unwrap().unwrap().image.unwrap();

    let deleted = s.delete(img).unwrap();
    assert!(!meta.path.exists());
    assert!(texts(&s, &q("")).iter().all(|t| t != "<image>"));
    assert_eq!(s.restore(deleted).unwrap(), img);
    assert!(meta.path.exists() && meta.thumbnail.as_ref().unwrap().exists());

    let deleted = s.delete(t).unwrap();
    assert!(texts(&s, &q("keep")).is_empty());
    s.restore(deleted).unwrap();
    let back = s.get(t).unwrap().unwrap();
    assert!(back.pinned && back.text.as_deref() == Some("keep me"));
    assert_eq!(texts(&s, &q("keep")), ["keep me"]);

    let deleted = s.delete(img).unwrap();
    s.purge(&deleted);
    assert_eq!(
        std::fs::read_dir(dir.path().join("trash")).unwrap().count(),
        0
    );
}

#[test]
fn undo_after_recapture_keeps_single_record() {
    let (_d, mut s) = open();
    let id = add(&mut s, "same", 1);
    s.set_pinned(id, true).unwrap();
    let deleted = s.delete(id).unwrap();
    let again = add(&mut s, "same", 2);
    assert_eq!(s.restore(deleted).unwrap(), again);
    assert_eq!(
        s.counts().unwrap(),
        Counts {
            total: 1,
            pinned: 1
        }
    );
}

#[test]
fn trash_is_emptied_on_open() {
    let (dir, mut s) = open();
    s.insert_image(&image(4), "", 1).unwrap();
    let id = s.search(&q(""), 1).unwrap()[0].id;
    let _pending_undo = s.delete(id).unwrap();
    drop(s);
    Store::open(dir.path()).unwrap();
    assert_eq!(
        std::fs::read_dir(dir.path().join("trash")).unwrap().count(),
        0
    );
}

#[test]
fn clear_keeps_pinned_unless_asked() {
    let (dir, mut s) = open();
    let p = add(&mut s, "pinned", 1);
    s.set_pinned(p, true).unwrap();
    add(&mut s, "loose", 2);
    s.insert_image(&image(5), "", 3).unwrap();
    assert_eq!(s.clear(false).unwrap(), 2);
    assert_eq!(texts(&s, &q("")), ["pinned"]);
    assert_eq!(
        std::fs::read_dir(dir.path().join("assets"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(s.clear(true).unwrap(), 1);
    assert_eq!(s.counts().unwrap().total, 0);
}

#[test]
fn history_and_settings_survive_reopen() {
    let (dir, mut s) = open();
    add(&mut s, "persist me", 1);
    let settings = Settings {
        capture_enabled: false,
        skip_secrets: false,
        check_updates: false,
        show_indicator: false,
        paste_on_copy: true,
        excluded_apps: vec![
            "org.keepassxc.KeePassXC".into(),
            "com.bitwarden.desktop".into(),
        ],
        theme: Theme::Dark,
        palette: "ocean".into(),
    };
    settings.save(&s).unwrap();
    drop(s);
    let s = Store::open(dir.path()).unwrap();
    assert_eq!(texts(&s, &q("persist")), ["persist me"]);
    assert_eq!(Settings::load(&s).unwrap(), settings);
    assert!(settings.is_excluded("org.keepassxc.KeePassXC.desktop"));
    assert!(!settings.is_excluded(""));
}

/// Performance targets at full capacity, on disk. Run in release mode:
/// `cargo test --release -p memora-core -- --ignored --nocapture`
#[test]
#[ignore = "performance benchmark; run explicitly in release mode"]
fn performance_at_5000_entries() {
    use std::time::Instant;
    let (_d, mut s) = open();
    let words = "deploy server config token kubernetes docker nginx python rust gnome \
                 سلام جلسه گزارش پروژه فردا قرارداد مشتری سفارش پرداخت"
        .split_whitespace()
        .collect::<Vec<_>>();
    let mut seed = 7u64;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    let started = Instant::now();
    for i in 0..MAX_CAPACITY as i64 {
        let n = [5, 20, 80, 400][next() % 4];
        let text: Vec<&str> = (0..n).map(|_| words[next() % words.len()]).collect();
        add(&mut s, &format!("{} id{i}", text.join(" ")), i);
    }
    let fill = started.elapsed();
    let t = Instant::now();
    add(&mut s, "one more at capacity", 10_000);
    let insert_at_cap = t.elapsed();
    assert_eq!(s.counts().unwrap().total, MAX_CAPACITY);

    let mut worst = std::time::Duration::ZERO;
    for query in [
        "",
        "kubernetes",
        "جلسه",
        "id4999",
        "nginx python",
        "ku",
        "سل",
        "پروژه docker",
    ] {
        let t = Instant::now();
        let hits = s
            .search(
                &Query {
                    text: query.into(),
                    filter: Filter::All,
                    limit: 100,
                },
                20_000,
            )
            .unwrap();
        let took = t.elapsed();
        worst = worst.max(took);
        println!(
            "search {query:>14?}: {:>3} hits in {:>6.2} ms",
            hits.len(),
            took.as_secs_f64() * 1e3
        );
    }
    println!(
        "fill {MAX_CAPACITY}: {:.2} s; insert at capacity: {:.2} ms",
        fill.as_secs_f64(),
        insert_at_cap.as_secs_f64() * 1e3
    );
    assert!(
        worst.as_millis() < 100,
        "search slower than 100 ms: {worst:?}"
    );
    assert!(
        insert_at_cap.as_millis() < 50,
        "insert at capacity too slow: {insert_at_cap:?}"
    );
}
