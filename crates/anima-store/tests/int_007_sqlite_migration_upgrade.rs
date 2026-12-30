//! Deterministic SQLite integration tests for `anima_store` migrations,
//! schema upgrades, reopen persistence, and error handling.
//!
//! These tests exercise [`Database::open`], [`PRAGMA user_version`] migration
//! behaviour, reopen durability across `Database` drops, legacy/partial schema
//! upgrade paths, and invalid-path failure.

use anima_store::{
    CardMetadata, CardMetadataRepo, CardRepo, Database, DatingSimStateRepo, EchoChipRepo,
    JournalRepo, JournalScope, MemoryEmbeddingRepo, MessageRepo, ProviderKind, ProviderRepo,
    ScrubRunRepo, SessionRepo, SettingsRepo, StickerRepo, StoredEchoChip, StoredMessage,
    StoredProvider, StoredScrubRun, StoredSummary, SummaryRepo, SummaryScope, SCHEMA_VERSION,
};
use anyhow::Result;
use rusqlite::Connection;
use tempfile::NamedTempFile;

fn current_user_version(conn: &Connection) -> Result<i32> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let n: i32 = conn.query_row(
        "select count(*) from sqlite_master where type = 'table' and name = ?1",
        [name],
        |row| row.get(0),
    )?;
    Ok(n > 0)
}

fn provider(instance: &str, model: &str) -> StoredProvider {
    StoredProvider {
        id: "local".into(),
        kind: ProviderKind::LocalServer,
        config: serde_json::json!({"model": model}),
        enabled: true,
        updated_at: 100,
        instance_id: instance.into(),
        label: model.into(),
        is_primary: false,
    }
}

#[test]
fn fresh_database_init_reaches_current_schema_version() -> Result<()> {
    let file = NamedTempFile::new()?;
    let db = Database::open(file.path())?;
    assert_eq!(db.with_connection(current_user_version)?, SCHEMA_VERSION);

    // A version stamp alone cannot prove that the composite provider key works.
    let providers = ProviderRepo::new(db);
    let default = provider("", "chat");
    let named = provider("second", "voice");
    providers.upsert(&default)?;
    providers.upsert(&named)?;
    assert_eq!(providers.get_instance("local", "")?, Some(default));
    assert_eq!(providers.get_instance("local", "second")?, Some(named));
    Ok(())
}

#[test]
fn fresh_database_creates_all_expected_core_tables() -> Result<()> {
    let file = NamedTempFile::new()?;
    let db = Database::open(file.path())?;

    let expected = [
        "settings",
        "providers",
        "sessions",
        "messages",
        "summaries",
        "journal_entries",
        "memory_embeddings",
        "scrub_runs",
        "card_metadata",
        "cards",
        "dating_sim_state",
        "echo_chips",
        "stickers",
    ];
    db.with_connection(|conn| {
        for table in expected {
            assert!(table_exists(conn, table)?, "missing table {table}");
        }
        Ok(())
    })?;

    let settings = SettingsRepo::new(db.clone());
    settings.set("theme", &"dark")?;
    assert_eq!(settings.get::<String>("theme")?.as_deref(), Some("dark"));
    let providers = ProviderRepo::new(db.clone());
    let account = provider("work", "chat");
    providers.upsert(&account)?;
    assert_eq!(providers.get_instance("local", "work")?, Some(account));

    let cards = CardRepo::new(db.clone());
    let card = cards.insert("hero", r#"{"name":"Hero"}"#, "Hero")?;
    assert_eq!(cards.get("hero")?, Some(card));
    let flags = CardMetadataRepo::new(db.clone());
    flags.set("hero", false, true)?;
    assert_eq!(
        flags.get("hero")?,
        CardMetadata {
            liked: false,
            bookmarked: true
        }
    );
    let story = DatingSimStateRepo::new(db.clone());
    let scene = r#"{"scene":"garden"}"#;
    story.set("hero", scene)?;
    assert_eq!(story.get("hero")?.as_deref(), Some(scene));
    let stickers = StickerRepo::new(db.clone());
    let sticker = stickers.put(
        "star",
        "Star",
        b"\x00\xff",
        Some("Gold"),
        Some("hero"),
        Some("image/png"),
    )?;
    assert_eq!(stickers.get("star")?, Some(sticker));

    let sessions = SessionRepo::new(db.clone());
    let session = sessions.create("visit", "A visit")?;
    assert_eq!(sessions.get("visit")?, Some(session));
    let messages = MessageRepo::new(db.clone());
    let message = StoredMessage {
        id: "hello".into(),
        session_id: "visit".into(),
        role: "user".into(),
        content: "See you in the garden".into(),
        created_at: 101,
        metadata: serde_json::json!({"character": "hero"}),
    };
    messages.insert(&message)?;
    assert_eq!(messages.list("visit")?, [message]);

    let summaries = SummaryRepo::new(db.clone());
    let summary = StoredSummary {
        id: "day-one".into(),
        day: "2026-05-01".into(),
        content: "Planned a visit".into(),
        source_session_ids: vec!["visit".into()],
        token_estimate: 4,
        created_at: 102,
        character_id: Some("hero".into()),
        universe_id: Some("home".into()),
    };
    summaries.insert(&summary)?;
    assert_eq!(summaries.list_by_day("2026-05-01")?, [summary]);
    let chips = EchoChipRepo::new(db.clone());
    let chip = StoredEchoChip {
        id: "place".into(),
        character_id: "hero".into(),
        universe_id: Some("home".into()),
        chip_json: r#"{"place":"garden"}"#.into(),
        created_at: 103,
    };
    chips.insert_chip(&chip)?;
    assert_eq!(
        chips.list_by_character_scoped("hero", Some("home"))?,
        [chip]
    );

    // Appending a scoped note writes both the journal and its retrieval index.
    let journal = JournalRepo::new(db.clone());
    let scope = JournalScope {
        character_id: Some("hero".into()),
        universe_id: Some("home".into()),
    };
    let vector = [0.25, -0.5];
    let id = journal.append_scoped("note", "Garden gate", Some(&vector), &scope)?;
    let notes = journal.search_scoped(&scope, 1)?;
    assert_eq!(notes[0].id, id);
    assert_eq!(notes[0].content, "Garden gate");
    let prompt_scope = SummaryScope {
        character_id: scope.character_id,
        universe_id: scope.universe_id,
    };
    let indexed =
        MemoryEmbeddingRepo::new(db.clone()).list_for_prompt(1, Some("journal"), &prompt_scope)?;
    assert_eq!(indexed[0].id, id);
    assert_eq!(indexed[0].content, "Garden gate");
    assert_eq!(indexed[0].vector, vector);

    let run = StoredScrubRun {
        id: "scrub".into(),
        started_at: 104,
        sessions_scanned: 1,
        images_extracted: 2,
        bytes_extracted: 300,
        backup_path: Some("backup.zip".into()),
    };
    ScrubRunRepo::new(db.clone()).insert(&run)?;
    // The scrub log is write-only through its repository.
    let recorded: (i64, u64, u64, u64, Option<String>) =
        db.with_connection(|conn| {
            Ok(conn.query_row(
            "select started_at, sessions_scanned, images_extracted, bytes_extracted, backup_path
             from scrub_runs where id = ?1",
            [&run.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )?)
        })?;
    assert_eq!(
        recorded,
        (
            run.started_at,
            run.sessions_scanned,
            run.images_extracted,
            run.bytes_extracted,
            run.backup_path
        )
    );
    Ok(())
}

#[test]
fn repeated_open_is_idempotent_and_preserves_schema_version() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    let db1 = Database::open(&path).expect("first open");
    let version1 = db1
        .with_connection(current_user_version)
        .expect("read version");
    assert!(version1 >= 15);

    SessionRepo::new(db1.clone())
        .create("s1", "First")
        .expect("seed session");

    // Second open on the same file must be idempotent: no re-migration errors,
    // version unchanged, seeded data intact.
    let db2 = Database::open(&path).expect("second open");
    let version2 = db2
        .with_connection(current_user_version)
        .expect("read version");
    assert_eq!(version2, version1);

    let session = SessionRepo::new(db2)
        .get("s1")
        .expect("read session")
        .expect("session must survive repeated open");
    assert_eq!(session.title, "First");
}

#[test]
fn reopen_durability_across_db_drop() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        SettingsRepo::new(db.clone())
            .set("theme", &"dark".to_string())
            .expect("set setting");
        SessionRepo::new(db)
            .create("s-durable", "Durable session")
            .expect("create session");
    } // db dropped here; WAL checkpoint + file closed

    let db = Database::open(&path).expect("reopen db");
    let theme: Option<String> = SettingsRepo::new(db.clone())
        .get("theme")
        .expect("get setting");
    assert_eq!(theme, Some("dark".to_string()));

    let session = SessionRepo::new(db)
        .get("s-durable")
        .expect("read session")
        .expect("session must survive db drop and reopen");
    assert_eq!(session.title, "Durable session");
}

#[test]
fn legacy_v1_upgrade_preserves_sessions_and_creates_memory_tables() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let conn = Connection::open(&path).expect("create v1 database");
        conn.execute_batch(
            r#"
            create table settings (
                key text primary key,
                value text not null,
                updated_at integer not null
            );
            create table providers (
                id text primary key,
                kind text not null,
                config text not null,
                enabled integer not null default 1,
                updated_at integer not null
            );
            create table sessions (
                id text primary key,
                title text not null default '',
                created_at integer not null,
                updated_at integer not null,
                metadata text not null default '{}'
            );
            create table messages (
                id text primary key,
                session_id text not null references sessions(id) on delete cascade,
                role text not null,
                content text not null,
                created_at integer not null,
                metadata text not null default '{}'
            );
            create index idx_messages_session_id on messages(session_id);
            create index idx_messages_created_at on messages(created_at);
            insert into settings values ('theme', '"dark"', 99);
            insert into providers values ('local', 'local-server', '{"model":"chat"}', 1, 100);
            insert into sessions values ('keep-me', 'Legacy session', 101, 102, '{"character":"hero"}');
            insert into messages values (
                'greeting', 'keep-me', 'assistant', 'Meet me at the garden gate.', 102,
                '{"provider":"local","usage":{"tokens":7}}'
            );
            pragma user_version = 1;
            "#,
        )
        .expect("seed v1 schema and rows");
    }

    let db = Database::open(&path).expect("reopen and migrate");
    let version = db
        .with_connection(current_user_version)
        .expect("read user_version");
    assert!(version >= 15);

    // v1 data survived the upgrade.
    let session = SessionRepo::new(db.clone())
        .get("keep-me")
        .expect("read session")
        .expect("legacy session must survive upgrade");
    assert_eq!(session.title, "Legacy session");
    assert_eq!(session.metadata, serde_json::json!({"character": "hero"}));
    assert_eq!(
        SettingsRepo::new(db.clone())
            .get_with_updated_at::<String>("theme")
            .expect("read migrated setting"),
        Some(("dark".to_owned(), 99))
    );
    assert_eq!(
        ProviderRepo::new(db.clone())
            .get_instance("local", "")
            .expect("read migrated default instance"),
        Some(StoredProvider {
            label: String::new(),
            ..provider("", "chat")
        })
    );
    let message = StoredMessage {
        id: "greeting".into(),
        session_id: "keep-me".into(),
        role: "assistant".into(),
        content: "Meet me at the garden gate.".into(),
        created_at: 102,
        metadata: serde_json::json!({"provider": "local", "usage": {"tokens": 7}}),
    };
    let check_message = |db: &Database| {
        let messages = MessageRepo::new(db.clone())
            .list("keep-me")
            .expect("read migrated conversation");
        assert_eq!(messages.as_slice(), std::slice::from_ref(&message));
    };
    check_message(&db);

    // Newly created v2+ tables are usable after upgrade.
    let journal_count = JournalRepo::new(db.clone()).count().expect("count journal");
    assert_eq!(journal_count, 0);
    db.with_connection(|conn| {
        assert!(table_exists(conn, "scrub_runs").unwrap());
        Ok(())
    })
    .expect("check scrub_runs table");

    let id = JournalRepo::new(db.clone())
        .append("note", "Meet hero at the garden gate", None)
        .expect("append after migration");
    let check_journal = |db: Database| {
        let entries = JournalRepo::new(db).list_recent(2).expect("read journal");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, id);
        assert_eq!(entries[0].content, "Meet hero at the garden gate");
    };
    check_journal(db);
    let reopened = Database::open(&path).expect("reopen migrated database");
    check_message(&reopened);
    check_journal(reopened);
}

#[test]
fn legacy_v6_card_metadata_upgrade_preserves_flags_and_adds_cards() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        // Simulate a legacy v6 card_metadata table with a beta shape (only
        // card_id/liked/updated_at, missing bookmarked), then reset the version
        // so reopen runs the v6 rebuild migration.
        let db = Database::open(&path).expect("open db");
        db.with_connection(|conn| {
            conn.execute_batch(
                "drop table if exists card_metadata;
                 create table card_metadata (
                     card_id text primary key,
                     liked integer not null default 0,
                     updated_at integer not null
                 );
                 insert into card_metadata (card_id, liked, updated_at)
                 values ('card-legacy', 1, 1000);
                 pragma user_version = 5;",
            )?;
            Ok(())
        })
        .expect("seed legacy v6 state");
    }

    let db = Database::open(&path).expect("reopen and migrate v6->current");
    let version = db
        .with_connection(current_user_version)
        .expect("read user_version");
    assert!(version >= 15);
    assert_eq!(
        CardMetadataRepo::new(db.clone())
            .get("card-legacy")
            .expect("read migrated legacy flags"),
        CardMetadata {
            liked: true,
            bookmarked: false
        }
    );

    // v7 cards table now exists and is usable.
    let repo = CardRepo::new(db.clone());
    repo.insert("card-new", r#"{"name":"New Card"}"#, "New Card")
        .expect("insert card after upgrade");
    let card = repo
        .get("card-new")
        .expect("read card")
        .expect("card must exist after upgrade");
    assert_eq!(card.name, "New Card");
}

#[test]
fn invalid_path_open_fails_with_error() {
    // Opening a path that resolves to an existing directory must fail, since
    // SQLite cannot open a directory as a database file.
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("is_a_directory");
    std::fs::create_dir(&db_path).expect("create directory");

    let err = match Database::open(&db_path) {
        Err(e) => e,
        Ok(_) => panic!("opening a directory must fail"),
    };
    assert!(
        err.to_string().contains("failed to open database"),
        "unexpected error: {err:#}"
    );
}

#[test]
fn reopen_applies_migration_idempotently_and_preserves_journal_entries() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        let id = JournalRepo::new(db.clone())
            .append("note", "persisted across reopen", None)
            .expect("append journal");
        assert!(!id.is_empty());
    }

    // Reopen twice; migration must be idempotent and rows preserved.
    for _ in 0..2 {
        let db = Database::open(&path).expect("reopen db");
        let version = db
            .with_connection(current_user_version)
            .expect("read user_version");
        assert!(version >= 15);
        let entries = JournalRepo::new(db.clone())
            .list_recent(10)
            .expect("list journal");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].content, "persisted across reopen");
    }
}

#[test]
fn reopen_does_not_duplicate_or_lose_sessions_and_messages() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db);
        sessions.create("s-keep", "Keep").expect("create session");
        messages
            .insert(&StoredMessage {
                id: "m-keep".to_string(),
                session_id: "s-keep".to_string(),
                role: "user".to_string(),
                content: "hello".to_string(),
                created_at: 42,
                metadata: serde_json::json!({}),
            })
            .expect("insert message");
    }

    let db = Database::open(&path).expect("reopen db");
    let sessions = SessionRepo::new(db.clone());
    let messages = MessageRepo::new(db);

    assert!(sessions.get("s-keep").expect("read session").is_some());
    let listed = messages.list("s-keep").expect("list messages");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].content, "hello");

    // Session delete cascades to messages across reopen.
    assert!(sessions.delete("s-keep").expect("delete session"));
    assert!(messages.list("s-keep").expect("list messages").is_empty());
}

#[test]
fn echo_chips_survive_reopen_and_accept_universe_scoping_after_upgrade() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        // Simulate a database at v9 where echo_chips existed without
        // universe_id, then reset the version so reopen runs the v13 migration
        // that adds the nullable universe_id column.
        let db = Database::open(&path).expect("open db");
        db.with_connection(|conn| {
            conn.execute_batch(
                "drop table if exists echo_chips;
                 create table echo_chips (
                     id text primary key,
                     character_id text not null,
                     chip_json text not null,
                     created_at integer not null
                 );
                 insert into echo_chips (id, character_id, chip_json, created_at)
                 values ('chip-1', 'char-a', '{\"x\":1}', 100);
                 pragma user_version = 9;",
            )?;
            Ok(())
        })
        .expect("seed legacy v9 state");
    }

    let db = Database::open(&path).expect("reopen and migrate v9->current");
    let version = db
        .with_connection(current_user_version)
        .expect("read user_version");
    assert!(version >= 15);

    let repo = EchoChipRepo::new(db.clone());
    let chips = repo.list("char-a").expect("list echo chips");
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].id, "chip-1");
    assert_eq!(chips[0].chip_json, r#"{"x":1}"#);
    assert_eq!(chips[0].universe_id, None);
    assert_eq!(chips[0].character_id, "char-a");
    assert_eq!(chips[0].created_at, 100);
    let legacy = chips[0].clone();

    // New inserts with universe scoping work after upgrade.
    let scoped = StoredEchoChip {
        id: "chip-2".to_string(),
        character_id: "char-a".to_string(),
        universe_id: Some("universe-1".to_string()),
        chip_json: r#"{"y":2}"#.to_string(),
        created_at: 200,
    };
    repo.insert_chip(&scoped)
        .expect("insert chip after upgrade");
    let assert_visibility = |repo: &EchoChipRepo| {
        let chips = repo.list("char-a").expect("list echo chips");
        assert_eq!(chips.len(), 2);
        assert_eq!(chips, [scoped.clone(), legacy.clone()]);
        let matching = repo
            .list_by_character_scoped("char-a", Some("universe-1"))
            .expect("list matching universe after upgrade");
        assert_eq!(matching, [scoped.clone(), legacy.clone()]);
        let foreign = repo
            .list_by_character_scoped("char-a", Some("universe-2"))
            .expect("list foreign universe after upgrade");
        assert_eq!(foreign.as_slice(), std::slice::from_ref(&legacy));
    };
    assert_visibility(&repo);
    drop(repo);
    drop(db);

    let db = Database::open(&path).expect("reopen upgraded echo chips");
    assert_visibility(&EchoChipRepo::new(db));
}

#[test]
fn settings_cas_write_is_rejected_after_reopen_when_stale() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        let repo = SettingsRepo::new(db.clone());
        repo.set("counter", &1i64).expect("set counter");
        let (_val, stamp) = repo
            .get_with_updated_at::<i64>("counter")
            .expect("get with stamp")
            .expect("counter exists");
        // Bump the value externally so the snapshot is stale.
        repo.set("counter", &2i64).expect("bump counter");

        let err = repo
            .set_if_unchanged("counter", &3i64, stamp)
            .expect_err("stale CAS must be rejected");
        assert!(
            err.to_string().contains("stale snapshot"),
            "unexpected error: {err:#}"
        );
    }

    // After reopen, the persisted value is 2 and a fresh CAS snapshot works.
    let db = Database::open(&path).expect("reopen db");
    let repo = SettingsRepo::new(db);
    let val: Option<i64> = repo.get("counter").expect("get counter");
    assert_eq!(val, Some(2));
    let (_val, stamp) = repo
        .get_with_updated_at::<i64>("counter")
        .expect("get with stamp")
        .expect("counter exists");
    repo.set_if_unchanged("counter", &3i64, stamp)
        .expect("fresh CAS succeeds");
    let val: Option<i64> = repo.get("counter").expect("get counter");
    assert_eq!(val, Some(3));
}

#[test]
fn providers_survive_reopen_and_migration() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        let repo = ProviderRepo::new(db.clone());
        repo.upsert(&anima_store::StoredProvider {
            id: "openrouter".to_string(),
            kind: ProviderKind::OpenAiCompatible,
            config: serde_json::json!({"base_url": "https://openrouter.ai/api/v1"}),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        })
        .expect("upsert provider");
    }

    let db = Database::open(&path).expect("reopen db");
    let repo = ProviderRepo::new(db);
    let p = repo
        .get("openrouter")
        .expect("get provider")
        .expect("provider must survive reopen");
    assert_eq!(p.id, "openrouter");
    assert!(p.enabled);
}
