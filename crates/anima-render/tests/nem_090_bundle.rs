// SPDX-License-Identifier: MIT
//! Integration tests for [`crate::bundle`] public exports only.
//! Private helpers (`sanitize_zip_path`, `flatten_name`, …) are exercised
//! indirectly through [`ModelBundle::open_bytes_with_root`].

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use anima_render::bundle::{BundleEntry, ModelBundle, SpineBundleLayout};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            writer.start_file(*name, options).expect("start zip member");
            writer.write_all(data).expect("write zip member");
        }
        writer.finish().expect("finish zip");
    }
    buf.into_inner()
}

fn test_root(tag: &str) -> std::path::PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "airi-nem090-{tag}-{pid}-{n}",
        pid = std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn skeleton_zip() -> Vec<u8> {
    build_zip(&[
        ("dummy.atlas", b"spineboy.png\nsize:64,64\nformat:RGBA8888\nfilter:Linear,Linear\n\nbody\nbounds:2,2,60,60\nrotate:0\n"),
        ("skeleton.json", br#"{"skeleton":{"spine":"4.2.18"},"bones":[{"name":"root"}],"animations":{"idle":{"bones":{}}}}"#),
        ("tex.png", &[]),
    ])
}

// 1 — invalid / corrupt archive bytes error cleanly and leave no residue.
#[test]
fn invalid_non_zip_bytes_return_error_and_leave_no_cache_residue() {
    let cache_root = test_root("invalid-bytes");
    let garbage: Vec<u8> = (0u8..=255).cycle().take(512).collect();
    let result = ModelBundle::open_bytes_with_root(&garbage, "invalid-bytes", &cache_root);
    assert!(result.is_err(), "binary garbage is not a zip archive");
    let message = format!("{:#}", result.err().unwrap());
    assert!(
        message.contains("zip"),
        "error should mention zip, got: {message}"
    );

    let leftovers: Vec<_> = std::fs::read_dir(&cache_root)
        .expect("cache root readable")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".tmp-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "failed extraction left temp residue: {leftovers:?}"
    );
    assert!(
        !cache_root.read_dir().expect("cache root").next().is_some(),
        "no cache directory may be created for invalid bytes"
    );
}

// 2 — path traversal members are skipped and nothing escapes the cache root.
#[test]
fn path_traversal_members_are_skipped_and_nothing_escapes_cache_root() {
    let zip = build_zip(&[
        ("../evil.txt", b"nope"),
        ("a/../../outside.json", br#"{"escaped":true}"#),
        ("ok.atlas", b"ok-page\nsize:1,1\n"),
        ("skeleton.json", br#"{}"#),
    ]);
    let cache_root = test_root("traversal");
    let bundle = ModelBundle::open_bytes_with_root(&zip, "traversal", &cache_root)
        .expect("traversal zip must still open");
    assert_eq!(bundle.entries.len(), 2, "traversal members must be skipped");
    let zip_paths: Vec<&str> = bundle.entries.iter().map(|e| e.zip_path.as_str()).collect();
    assert!(zip_paths.contains(&"ok.atlas"));
    assert!(zip_paths.contains(&"skeleton.json"));
    assert!(!zip_paths
        .iter()
        .any(|p| p.contains("evil") || p.contains("outside")));

    // No file may appear outside the extraction directory.
    let outside = cache_root.join("evil.txt");
    assert!(!outside.exists(), "nothing may escape the cache root");
    let outside2 = cache_root.join("outside.json");
    assert!(!outside2.exists(), "nothing may escape the cache root");
    assert!(bundle.root.is_dir());
    assert!(bundle.root.join("ok.atlas").is_file());
    assert!(bundle.root.join("skeleton.json").is_file());
}

// 3 — valid minimal bundle extracts, locates entries, and reports a spine layout.
#[test]
fn valid_minimal_bundle_extracts_and_locates_entries() {
    let zip = skeleton_zip();
    let cache_root = test_root("valid-minimal");
    let bundle = ModelBundle::open_bytes_with_root(&zip, "valid-minimal", &cache_root)
        .expect("open valid bundle");
    assert!(!bundle.cache_hit);
    assert_eq!(bundle.hash.len(), 64);

    let atlas = bundle.find_first("atlas").expect("atlas entry");
    assert_eq!(atlas.zip_path, "dummy.atlas");
    let skel = bundle.find_first("json").expect("skeleton entry");
    assert_eq!(skel.zip_path, "skeleton.json");
    let png = bundle.find_first("png").expect("png entry");
    assert_eq!(png.zip_path, "tex.png");

    // Extracted files exist on disk and are readable.
    assert!(bundle.root.join("dummy.atlas").is_file());
    assert!(bundle.root.join("skeleton.json").is_file());
    assert!(bundle.root.join("tex.png").is_file());
    let bytes = bundle.read_entry(atlas).expect("read atlas entry");
    assert!(!bytes.is_empty());

    let layout: SpineBundleLayout = bundle.spine_layout().expect("spine layout");
    assert_eq!(layout.skeleton_zip_path, "skeleton.json");
    assert!(!layout.skeleton_binary);
    assert_eq!(layout.atlas_zip_path, "dummy.atlas");
    assert_eq!(layout.texture_zip_paths, vec!["tex.png".to_string()]);

    // Missing entries report None rather than erroring.
    assert!(bundle.find_first("webp").is_none());
    assert!(bundle.find(&["nonexistent"]).is_empty());
}

// 4 — reopening the same bytes hits the cache with the same root and entries.
#[test]
fn reopen_same_bytes_hits_cache_with_same_root_and_entries() {
    let zip = skeleton_zip();
    let cache_root = test_root("cache-hit");
    let first =
        ModelBundle::open_bytes_with_root(&zip, "cache-hit", &cache_root).expect("first open");
    let second =
        ModelBundle::open_bytes_with_root(&zip, "cache-hit", &cache_root).expect("second open");
    assert!(!first.cache_hit);
    assert!(second.cache_hit);
    assert_eq!(first.root, second.root);
    assert_eq!(first.hash, second.hash);
    assert_eq!(first.entries.len(), second.entries.len());

    let read = |bundle: &ModelBundle, path: &str| {
        let entry = bundle
            .entries
            .iter()
            .find(|e| e.zip_path == path)
            .expect("entry present");
        bundle.read_entry(entry).expect("read entry")
    };
    assert_eq!(read(&first, "tex.png"), read(&second, "tex.png"));
    assert_eq!(
        read(&first, "skeleton.json"),
        read(&second, "skeleton.json")
    );
}

// 5 — read_entry errors when the extracted file is missing.
#[test]
fn read_entry_errors_when_extracted_file_is_missing() {
    let zip = skeleton_zip();
    let cache_root = test_root("read-missing");
    let bundle =
        ModelBundle::open_bytes_with_root(&zip, "read-missing", &cache_root).expect("open bundle");
    let entry = bundle.entries.first().expect("one entry").clone();
    std::fs::remove_file(&entry.extracted_path).expect("remove extracted file");
    let result = bundle.read_entry(&entry);
    assert!(result.is_err(), "read_entry on missing file must error");
    let message = format!("{:#}", result.err().unwrap());
    assert!(
        message.contains("No such file") || message.contains("No such file or directory"),
        "unexpected error: {message}"
    );
}

// 6 — a corrupt / wrong-hash manifest invalidates the cache and triggers re-extraction.
#[test]
fn corrupt_manifest_cache_is_invalidated_and_reextracted() {
    let zip = skeleton_zip();
    let cache_root = test_root("corrupt-manifest");
    let first = ModelBundle::open_bytes_with_root(&zip, "corrupt-manifest", &cache_root)
        .expect("first open");
    assert!(!first.cache_hit);

    // Corrupt the cached manifest while keeping the completion marker.
    let manifest_path = first.root.join("manifest.json");
    std::fs::write(&manifest_path, b"{ not valid json }").expect("corrupt manifest");
    assert!(manifest_path.is_file());
    assert!(first.root.join(".complete").is_file());

    let second = ModelBundle::open_bytes_with_root(&zip, "corrupt-manifest", &cache_root)
        .expect("reopen after manifest corruption");
    assert!(
        !second.cache_hit,
        "corrupt manifest must invalidate the cache and force re-extraction"
    );
    assert_eq!(second.root, first.root);
    assert_eq!(second.hash, first.hash);

    // Re-extracted entries must still be complete and readable.
    let atlas = second
        .find_first("atlas")
        .expect("atlas entry after re-extract");
    assert_eq!(atlas.zip_path, "dummy.atlas");
    let bytes = second.read_entry(atlas).expect("read re-extracted atlas");
    assert!(!bytes.is_empty());
    assert!(second.root.join("skeleton.json").is_file());
    assert!(second.root.join("tex.png").is_file());

    // A third open now hits the (fresh) cache.
    let third = ModelBundle::open_bytes_with_root(&zip, "corrupt-manifest", &cache_root)
        .expect("third open");
    assert!(third.cache_hit);
}

// Hand-constructed entries let us exercise read_entry / find paths without a zip.
#[test]
fn find_and_read_entry_work_on_hand_constructed_bundle() {
    let root = test_root("hand-constructed");
    std::fs::write(root.join("tex.png"), b"PNG").expect("write png");
    let bundle = ModelBundle {
        root: root.clone(),
        entries: vec![BundleEntry {
            zip_path: "textures/tex.png".to_string(),
            extracted_path: root.join("tex.png"),
            len: 3,
        }],
        hash: "aaaa".repeat(16),
        cache_hit: false,
    };
    let entry = bundle
        .find_first("png")
        .expect("hand-constructed png entry");
    assert_eq!(entry.zip_path, "textures/tex.png");
    assert_eq!(
        bundle
            .read_entry(entry)
            .expect("read hand-constructed entry"),
        b"PNG"
    );

    let zip = build_zip(&[
        ("textures/tex.png", b"PNG"),
        ("variants/nested/tex.png", b"alternate\0PNG"),
    ]);
    let cache = tempfile::tempdir().expect("temporary bundle cache");
    for cache_hit in [false, true] {
        let opened = ModelBundle::open_bytes_with_root(&zip, "textures", cache.path())
            .expect("open texture bundle");
        assert_eq!(opened.cache_hit, cache_hit);
        let first = opened.find_first("png").expect("first texture");
        assert_eq!(first.zip_path, "textures/tex.png");
        let textures = opened.find(&["png"]);
        assert_eq!(textures.len(), 2);
        let second = textures[1];
        assert_eq!(second.zip_path, "variants/nested/tex.png");
        assert_ne!(first.extracted_path, second.extracted_path);
        assert_eq!(opened.read_entry(first).unwrap(), b"PNG");
        assert_eq!(opened.read_entry(second).unwrap(), b"alternate\0PNG");
    }
}
