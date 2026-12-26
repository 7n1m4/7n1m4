// SPDX-License-Identifier: MIT
//! Sticker custody, compare-and-save and image admission in disposable profiles.

use std::io::Cursor;

use anima_runtime::stickers::{
    decode_sticker, StickerError, StickerPut, MAX_STICKER_BYTES, MAX_STICKER_SIDE,
};
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeError};
use anima_store::{Database, StickerRepo};
use image::{ImageFormat, Rgba, RgbaImage};
use tokio::sync::broadcast::error::TryRecvError;

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    (dir, paths)
}

fn seed(paths: &ProfilePaths, sql: &str) {
    Database::open(&paths.data.join("airi.sqlite"))
        .unwrap()
        .with_connection(|connection| {
            connection.execute_batch(sql)?;
            Ok(())
        })
        .unwrap();
}

fn png(width: u32, red: u8) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    RgbaImage::from_pixel(width, 1, Rgba([red, 35, 89, 255]))
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn sticker(id: &str, name: &str, data: Vec<u8>) -> StickerPut {
    StickerPut {
        id: id.into(),
        name: name.into(),
        data,
        label: None,
        character_id: None,
        mime_type: None,
        expected_updated_at: None,
    }
}

#[tokio::test]
async fn png_bytes_metadata_and_absent_fields_survive_reopen_and_targeted_deletion() {
    let (_dir, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    assert!(handle.list_stickers().await.unwrap().is_empty());
    assert!(handle
        .get_sticker("stk-does-not-exist")
        .await
        .unwrap()
        .is_none());
    let pixels = png(2, 255);
    let mut input = sticker("  stk-roundtrip  ", " Roundtrip Sticker ", pixels.clone());
    input.label = Some("Roundtrip Label".into());
    input.character_id = Some("char-int118".into());
    input.mime_type = Some("IMAGE/PNG".into());
    let first = handle.put_sticker(input).await.unwrap();
    assert!(matches!(events.try_recv(), Ok(AppEvent::StickersChanged)));
    assert_eq!(first.id, "stk-roundtrip");
    assert_eq!(first.name, "Roundtrip Sticker");
    assert_eq!(first.size, pixels.len() as u64);
    assert_eq!(first.created_at, first.updated_at);
    assert_eq!(first.label.as_deref(), Some("Roundtrip Label"));
    assert_eq!(first.character_id.as_deref(), Some("char-int118"));
    assert_eq!(first.mime_type.as_deref(), Some("image/png"));
    let mut cat = sticker("s1", "cat", png(1, 12));
    cat.label = Some("Cat".into());
    cat.character_id = Some("hero".into());
    cat.mime_type = Some("image/png".into());
    let cat = handle.put_sticker(cat).await.unwrap();
    let bare = handle
        .put_sticker(sticker("s2", "bare", png(1, 20)))
        .await
        .unwrap();
    assert!(bare.label.is_none() && bare.character_id.is_none() && bare.mime_type.is_none());
    runtime.shutdown().await.unwrap();

    // The existing repository must still see exactly its original shape.
    {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        let repo = StickerRepo::new(db);
        let saved = repo.get("s1").unwrap().unwrap();
        assert_eq!(saved.data, png(1, 12));
        let value = serde_json::to_value(saved).unwrap();
        assert_eq!(value["label"], "Cat");
        assert_eq!(value["character_id"], "hero");
        assert_eq!(value["mime_type"], "image/png");
        let bare = serde_json::to_value(repo.get("s2").unwrap().unwrap()).unwrap();
        for field in ["label", "character_id", "mime_type"] {
            assert!(bare.get(field).is_none());
        }
    }
    let reopened = Runtime::open(paths.clone()).unwrap();
    let handle = reopened.handle();
    assert_eq!(
        handle.list_stickers().await.unwrap(),
        [bare.clone(), cat.clone(), first.clone()]
    );
    let read = handle.get_sticker(&first.id).await.unwrap().unwrap();
    assert_eq!(read.data, pixels);
    assert_eq!(read.created_at, first.created_at);
    assert_eq!(read.updated_at, first.updated_at);
    assert_eq!(read.label, first.label);
    assert_eq!(read.character_id, first.character_id);
    assert_eq!(read.mime_type, first.mime_type);
    let mut events = handle.subscribe();
    assert!(handle
        .delete_sticker(&first.id, first.updated_at)
        .await
        .unwrap());
    assert!(matches!(events.try_recv(), Ok(AppEvent::StickersChanged)));
    assert!(!handle
        .delete_sticker(&first.id, first.updated_at)
        .await
        .unwrap());
    assert!(handle.get_sticker(&first.id).await.unwrap().is_none());
    assert!(handle.preview_sticker(&first.id).await.unwrap().is_none());
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    reopened.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let survivors = handle.list_stickers().await.unwrap();
    assert_eq!(survivors, [bare, cat]);
    for row in survivors {
        assert!(handle
            .delete_sticker(&row.id, row.updated_at)
            .await
            .unwrap());
    }
    assert!(handle.list_stickers().await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn list_preserves_exact_blob_sizes_and_tied_order_without_decoding_untrusted_rows() {
    let (_dir, paths) = profile();
    seed(
        &paths,
        "insert into stickers(id,name,data,created_at,updated_at) values
        ('', 'Bad', x'00', 1, 2),
        ('bad', 'Bad2', x'11', 1, 'missing time'),
        ('text', 'Bad size', 'no blob', 1, 2),
        ('ok', 'Okay', x'010203', 1, 2),
        ('sticker-1', 'Wave', x'68656c6c6f', 1700000000000, 1700000001000),
        ('nod', 'Nod', zeroblob(7), 3, 1700000001000),
        ('large', 'Large', zeroblob(786433), 3, 4);",
    );
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let rows = handle.list_stickers().await.unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (r.id.as_str(), r.name.as_str(), r.size))
            .collect::<Vec<_>>(),
        [
            ("nod", "Nod", 7),
            ("sticker-1", "Wave", 5),
            ("large", "Large", 786433),
            ("ok", "Okay", 3)
        ]
    );
    assert_eq!(rows[1].created_at, 1700000000000);
    assert_eq!(rows[1].updated_at, 1700000001000);
    assert!(matches!(
        handle.get_sticker("text").await,
        Err(StickerError::InvalidMetadata)
    ));
    assert!(matches!(
        handle.get_sticker("large").await,
        Err(StickerError::TooLarge)
    ));
    assert!(matches!(
        handle.preview_sticker("large").await,
        Err(StickerError::TooLarge)
    ));
    assert!(matches!(
        handle.get_sticker("sticker-1").await,
        Err(StickerError::InvalidImage)
    ));
    assert!(matches!(
        handle.preview_sticker("ok").await,
        Err(StickerError::InvalidImage)
    ));
    assert!(handle
        .delete_sticker("sticker-1", rows[1].updated_at)
        .await
        .unwrap());
    assert!(!handle
        .delete_sticker("sticker-missing", rows[1].updated_at)
        .await
        .unwrap());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_oversize_or_mislabeled_images_do_not_create_or_replace_a_sticker() {
    let (_dir, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    for bad in [
        sticker("   ", "Wave", png(1, 5)),
        sticker("wave", "  ", png(1, 5)),
        sticker("wave\0other", "Wave", png(1, 5)),
        sticker(&"é".repeat(129), "Wave", png(1, 5)),
        sticker("wave", "Wave", b"not-base64!!".to_vec()),
        sticker("wave", "Wave", Vec::new()),
    ] {
        assert!(matches!(
            handle.put_sticker(bad).await,
            Err(StickerError::InvalidMetadata | StickerError::InvalidImage)
        ));
    }
    assert!(handle.list_stickers().await.unwrap().is_empty());
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    let original = handle
        .put_sticker(sticker("wave", "Keep", png(1, 99)))
        .await
        .unwrap();
    assert!(matches!(events.try_recv(), Ok(AppEvent::StickersChanged)));
    for (data, mime) in [
        (png(1, 34), Some("image/jpeg")),
        (b"\x89PNG\r\n\x1a\n".to_vec(), Some("image/png")),
        (b"<svg>PRIVATE-IMAGE</svg>".to_vec(), None),
        (png(MAX_STICKER_SIDE + 1, 1), None),
        (vec![0; MAX_STICKER_BYTES + 1], None),
    ] {
        let mut change = sticker("wave", "Rejected", data);
        change.mime_type = mime.map(str::to_owned);
        change.expected_updated_at = Some(original.updated_at);
        let error = handle.put_sticker(change).await.unwrap_err();
        assert!(matches!(
            error,
            StickerError::InvalidImage | StickerError::TooLarge
        ));
        assert!(!format!("{error:?} {error}").contains("PRIVATE-IMAGE"));
    }
    assert_eq!(handle.list_stickers().await.unwrap(), [original]);
    assert_eq!(
        handle.get_sticker("wave").await.unwrap().unwrap().data,
        png(1, 99)
    );
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn legacy_images_use_the_same_pixel_and_mime_guards_as_imports() {
    let (_dir, paths) = profile();
    {
        let repo = StickerRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
        repo.put(
            "wide",
            "Wide",
            &png(MAX_STICKER_SIDE + 1, 4),
            None,
            None,
            None,
        )
        .unwrap();
        repo.put(
            "wrong",
            "Wrong MIME",
            &png(1, 4),
            None,
            None,
            Some("image/gif"),
        )
        .unwrap();
        repo.put("empty", "Empty", &[], None, None, None).unwrap();
        repo.put("valid", "Valid", &png(2, 76), None, None, None)
            .unwrap();
    }
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    for id in ["wide", "wrong", "empty"] {
        assert!(matches!(
            handle.get_sticker(id).await,
            Err(StickerError::InvalidImage | StickerError::TooLarge)
        ));
        assert!(matches!(
            handle.preview_sticker(id).await,
            Err(StickerError::InvalidImage | StickerError::TooLarge)
        ));
    }
    let (info, image) = handle.preview_sticker("valid").await.unwrap().unwrap();
    assert_eq!(info.name, "Valid");
    assert_eq!(image.get_pixel(1, 0).0, [76, 35, 89, 255]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn replacement_rename_and_delete_are_fenced_even_on_clock_rollback_and_id_reuse() {
    let (_dir, paths) = profile();
    let image = png(1, 1);
    {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        StickerRepo::new(db)
            .put(
                "wave",
                "Old",
                &image,
                Some("Greeting"),
                Some("hero"),
                Some("image/png"),
            )
            .unwrap();
    }
    seed(
        &paths,
        "update stickers set created_at=123, updated_at=9000000000000;",
    );
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let before = handle.list_stickers().await.unwrap().pop().unwrap();
    let mut events = handle.subscribe();
    let renamed = handle
        .rename_sticker(
            "wave",
            before.updated_at,
            " Wave ".into(),
            Some(" Friendly Wave ".into()),
        )
        .await
        .unwrap();
    assert!(matches!(events.try_recv(), Ok(AppEvent::StickersChanged)));
    assert!(renamed.updated_at > before.updated_at);
    assert_eq!(renamed.created_at, 123);
    assert_eq!(renamed.name, "Wave");
    assert_eq!(renamed.label.as_deref(), Some("Friendly Wave"));
    assert_eq!(renamed.character_id, before.character_id);
    assert_eq!(renamed.mime_type, before.mime_type);
    assert_eq!(
        handle.get_sticker("wave").await.unwrap().unwrap().data,
        image
    );

    let replace = |red, owner: &str, expected_updated_at| StickerPut {
        character_id: Some(owner.into()),
        expected_updated_at,
        ..sticker("wave", "New", png(1, red))
    };
    let revision = Some(renamed.updated_at);
    for bad in [
        replace(2, "hero", None),
        replace(2, "another", revision),
        replace(2, "hero", Some(before.updated_at)),
    ] {
        assert!(matches!(
            handle.put_sticker(bad).await,
            Err(StickerError::Changed)
        ));
    }
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    let (a, b) = tokio::join!(
        handle.put_sticker(replace(12, "hero", revision)),
        handle.put_sticker(replace(42, "hero", revision)),
    );
    let (winner, red) = match (a, b) {
        (Ok(saved), Err(StickerError::Changed)) => (saved, 12),
        (Err(StickerError::Changed), Ok(saved)) => (saved, 42),
        _ => panic!("exactly one concurrent replacement should commit"),
    };
    assert!(matches!(events.try_recv(), Ok(AppEvent::StickersChanged)));
    assert!(winner.updated_at > renamed.updated_at);
    assert_eq!(winner.created_at, 123);
    assert_eq!(
        handle.list_stickers().await.unwrap().as_slice(),
        std::slice::from_ref(&winner)
    );
    let (info, pixels) = handle.preview_sticker("wave").await.unwrap().unwrap();
    assert_eq!(info, winner);
    assert_eq!(pixels.get_pixel(0, 0).0, [red, 35, 89, 255]);
    assert!(matches!(
        handle.delete_sticker("wave", renamed.updated_at).await,
        Err(StickerError::Changed)
    ));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    assert!(handle
        .delete_sticker("wave", winner.updated_at)
        .await
        .unwrap());
    assert!(matches!(
        handle
            .put_sticker(replace(5, "hero", Some(winner.updated_at)))
            .await,
        Err(StickerError::NotFound)
    ));
    assert!(matches!(
        handle
            .rename_sticker("wave", winner.updated_at, "Gone".into(), None)
            .await,
        Err(StickerError::NotFound)
    ));
    let fresh = handle.put_sticker(replace(67, "hero", None)).await.unwrap();
    assert!(fresh.created_at > winner.updated_at);
    assert!(matches!(
        handle
            .rename_sticker("wave", winner.updated_at, "Stale".into(), None)
            .await,
        Err(StickerError::Changed)
    ));
    assert!(matches!(
        handle.delete_sticker("wave", winner.updated_at).await,
        Err(StickerError::Changed)
    ));
    assert_eq!(handle.list_stickers().await.unwrap(), [fresh]);
    assert_eq!(
        handle.get_sticker("wave").await.unwrap().unwrap().data,
        png(1, 67)
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn corrupt_legacy_revisions_cannot_disable_saves_for_other_stickers() {
    let (_dir, paths) = profile();
    seed(
        &paths,
        "insert into stickers(id,name,data,created_at,updated_at) values
        ('broken', 'Broken', x'01', 10, 9223372036854775807),
        ('almost', 'Almost', x'02', 10, 9223372036854775806);",
    );
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    assert!(matches!(
        handle.list_stickers().await,
        Err(StickerError::InvalidMetadata)
    ));
    assert!(matches!(
        handle.delete_sticker("broken", i64::MAX).await,
        Err(StickerError::InvalidMetadata)
    ));
    assert!(matches!(
        handle
            .rename_sticker("almost", i64::MAX - 1, "Rename".into(), None)
            .await,
        Err(StickerError::InvalidMetadata)
    ));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    let good = handle
        .put_sticker(sticker("ok", "Okay", png(1, 32)))
        .await
        .unwrap();
    assert_eq!(handle.list_stickers().await.unwrap(), [good]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn deleting_a_far_future_sticker_does_not_advance_unrelated_timestamps() {
    let (_dir, paths) = profile();
    seed(
        &paths,
        "insert into stickers(id,name,data,created_at,updated_at)
        values ('last', 'Last', x'01', 1, 253402300799999);",
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(handle
        .delete_sticker("last", 253_402_300_799_999)
        .await
        .unwrap());
    let fresh = handle
        .put_sticker(sticker("first", "First", png(1, 2)))
        .await
        .unwrap();
    assert!(fresh.created_at < 253_402_300_799_999);
    let renamed = handle
        .rename_sticker("first", fresh.updated_at, "Renamed".into(), None)
        .await
        .unwrap();
    assert!(renamed.updated_at > fresh.updated_at);
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().list_stickers().await.unwrap(), [renamed]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_commits_and_unreadable_libraries_never_report_success_or_disclose_sql() {
    let (_dir, paths) = profile();
    seed(
        &paths,
        "create trigger corrupt_result after update of name on stickers begin
            update stickers set data='missing blob length' where id=new.id;
        end;
        create trigger deny_delete before delete on stickers begin
            select raise(abort, '/home/secret/PRIVATE-SQL-DETAIL');
        end;",
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let keep = handle
        .put_sticker(sticker("keep", "Keep", png(1, 73)))
        .await
        .unwrap();
    let mut events = handle.subscribe();
    let mut replacement = sticker("keep", "Changed", png(1, 91));
    replacement.expected_updated_at = Some(keep.updated_at);
    assert!(matches!(
        handle.put_sticker(replacement).await,
        Err(StickerError::InvalidMetadata)
    ));
    let error = handle
        .delete_sticker("keep", keep.updated_at)
        .await
        .unwrap_err();
    assert!(matches!(error, StickerError::Runtime(RuntimeError::Store)));
    assert!(!format!("{error:?} {error}").contains("PRIVATE-SQL-DETAIL"));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths.clone()).unwrap();
    assert_eq!(reopened.handle().list_stickers().await.unwrap(), [keep]);
    assert_eq!(
        reopened
            .handle()
            .get_sticker("keep")
            .await
            .unwrap()
            .unwrap()
            .data,
        png(1, 73)
    );
    reopened.shutdown().await.unwrap();

    seed(&paths, "drop table stickers;");
    let broken = Runtime::open(paths).unwrap();
    let handle = broken.handle();
    assert!(matches!(
        handle.list_stickers().await,
        Err(StickerError::Runtime(RuntimeError::Store))
    ));
    assert!(matches!(
        handle.get_sticker("keep").await,
        Err(StickerError::Runtime(RuntimeError::Store))
    ));
    broken.shutdown().await.unwrap();
}

#[tokio::test]
async fn same_id_is_profile_local_and_shutdown_revokes_every_old_handle() {
    let (_left, a) = profile();
    let (_right, b) = profile();
    let left = Runtime::open(a.clone()).unwrap();
    let right = Runtime::open(b).unwrap();
    let h = left.handle();
    let other = right.handle();
    let mut events = other.subscribe();
    let old = h
        .put_sticker(sticker("same", "Left", png(1, 21)))
        .await
        .unwrap();
    assert!(other.list_stickers().await.unwrap().is_empty());
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    other
        .put_sticker(sticker("same", "Right", png(1, 77)))
        .await
        .unwrap();
    left.shutdown().await.unwrap();
    let reopened = Runtime::open(a).unwrap();
    assert!(matches!(
        h.list_stickers().await,
        Err(StickerError::Runtime(RuntimeError::Closed))
    ));
    assert!(matches!(
        h.get_sticker("same").await,
        Err(StickerError::Runtime(RuntimeError::Closed))
    ));
    assert!(matches!(
        h.preview_sticker("same").await,
        Err(StickerError::Runtime(RuntimeError::Closed))
    ));
    assert!(matches!(
        h.rename_sticker("same", old.updated_at, "Stale".into(), None)
            .await,
        Err(StickerError::Runtime(RuntimeError::Closed))
    ));
    assert!(matches!(
        h.put_sticker(sticker("other", "New", png(1, 22))).await,
        Err(StickerError::Runtime(RuntimeError::Closed))
    ));
    assert!(matches!(
        h.delete_sticker("same", old.updated_at).await,
        Err(StickerError::Runtime(RuntimeError::Closed))
    ));
    assert_eq!(reopened.handle().list_stickers().await.unwrap(), [old]);
    assert_eq!(
        reopened
            .handle()
            .get_sticker("same")
            .await
            .unwrap()
            .unwrap()
            .data,
        png(1, 21)
    );
    assert_eq!(
        other.get_sticker("same").await.unwrap().unwrap().data,
        png(1, 77)
    );
    reopened.shutdown().await.unwrap();
    right.shutdown().await.unwrap();
}

#[test]
fn document_previews_are_bounded_and_do_not_trust_a_declared_image_type() {
    let thumbnail = decode_sticker(&png(1024, 55), None).unwrap();
    assert_eq!(thumbnail.dimensions(), (512, 1));
    assert_eq!(thumbnail.get_pixel(0, 0).0, [55, 35, 89, 255]);
    for (format, mime) in [
        (ImageFormat::Jpeg, "image/jpeg"),
        (ImageFormat::Gif, "image/gif"),
        (ImageFormat::WebP, "image/webp"),
    ] {
        let mut encoded = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(2, 3, image::Rgb([255, 0, 0]))
            .write_to(&mut encoded, format)
            .unwrap();
        let data = encoded.into_inner();
        let image = decode_sticker(&data, Some(mime)).unwrap();
        assert_eq!(image.dimensions(), (2, 3));
        assert!(image.get_pixel(0, 0).0[0] > 240);
        assert!(matches!(
            decode_sticker(&data, Some("image/png")),
            Err(StickerError::InvalidImage)
        ));
    }
}
