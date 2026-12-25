// SPDX-License-Identifier: MIT
//! ZIP extraction for Spine and MMD. Rune supplies the owning profile's
//! cache per load. Legacy callers without a profile use the platform cache.
//!
//! The cache key is `sha256` of the canonical (as-read) zip bytes plus a
//! filesystem-friendly slug of the archive file name. A bundle is considered
//! cached once `.complete` and `manifest.json` exist in its directory; the
//! extraction goes through a temporary sibling directory and a rename so a
//! crashed extraction never poisons the cache.

use anyhow::{anyhow, bail, Context};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// One extracted member of the bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleEntry {
    /// Path of the member inside the zip (forward slashes).
    pub zip_path: String,
    /// Absolute path of the extracted file on disk.
    pub extracted_path: PathBuf,
    /// Size in bytes.
    pub len: u64,
}

/// A model package extracted (or cache-hit) on disk.
#[derive(Debug, Clone)]
pub struct ModelBundle {
    /// Directory holding the extracted entries.
    pub root: PathBuf,
    /// Directory contents as recorded in the manifest.
    pub entries: Vec<BundleEntry>,
    /// Hex-encoded sha256 of the archive bytes.
    pub hash: String,
    /// Whether this open reused the on-disk cache.
    pub cache_hit: bool,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    hash: String,
    source_name: String,
    entries: Vec<ManifestEntry>,
}

#[derive(Serialize, Deserialize)]
struct ManifestEntry {
    zip_path: String,
    file_name: String,
    len: u64,
}

const MARKER: &str = ".complete";
const MANIFEST: &str = "manifest.json";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Flat,
    // PMX texture references and companion motions are relative to the model.
    MmdTree,
}

/// A missing root is the legacy ABI. A scoped load must never fall back to
/// platform storage, even when creating or opening its directory fails.
pub(crate) fn load_cache_root(root: Option<&Path>) -> anyhow::Result<PathBuf> {
    let Some(root) = root else {
        return model_cache_root();
    };
    if root.as_os_str().is_empty()
        || root
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        || root.is_symlink()
        || root.parent().is_some_and(Path::is_symlink)
    {
        bail!("invalid model extraction directory");
    }
    fs::create_dir_all(root).context("create profile model cache")?;
    root.canonicalize().context("resolve profile model cache")
}

impl ModelBundle {
    /// Open a model bundle zip: hash it, reuse the extraction cache when
    /// present, otherwise extract into a fresh cache directory and mark it
    /// complete.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("model")
            .to_string();
        Self::open_bytes(&bytes, &name)
    }

    /// Same as [`ModelBundle::open`] but from in-memory bytes. `name` is only
    /// used for the cache slug.
    pub fn open_bytes(bytes: &[u8], name: &str) -> anyhow::Result<Self> {
        let cache_root = model_cache_root()?;
        Self::open_bytes_with_root(bytes, name, &cache_root)
    }

    /// Extract a Spine bundle into an explicit cache root.
    pub fn open_bytes_with_root(
        bytes: &[u8],
        name: &str,
        cache_root: &Path,
    ) -> anyhow::Result<Self> {
        Self::extract(bytes, name, cache_root, Layout::Flat)
    }

    pub(crate) fn open_mmd(bytes: &[u8], cache_root: &Path) -> anyhow::Result<Self> {
        Self::extract(bytes, "mmd", cache_root, Layout::MmdTree)
    }

    fn extract(
        bytes: &[u8],
        name: &str,
        cache_root: &Path,
        layout: Layout,
    ) -> anyhow::Result<Self> {
        let hash = hex_sha256(bytes);
        let key = match layout {
            Layout::Flat => format!("{}-{}", slugify(name), &hash[..16]),
            Layout::MmdTree => format!("mmd.{}", &hash[..16]),
        };
        let dest = cache_root.join(key);
        if dest.is_symlink() {
            bail!("model cache entry is a symlink");
        }
        if dest.is_dir() {
            if dest.join(MARKER).is_file() {
                if let Ok(bundle) = Self::from_cache(&dest, &hash, layout) {
                    return Ok(bundle);
                }
            }
            // A partial or corrupt entry blocks an atomic install until removed.
            fs::remove_dir_all(&dest).context("discard incomplete model cache entry")?;
        }

        let entries = extract_to_temp_then_rename(bytes, cache_root, &dest, &hash, name, layout)?;
        Ok(ModelBundle {
            root: dest,
            entries,
            hash,
            cache_hit: false,
        })
    }

    fn from_cache(dest: &Path, hash: &str, layout: Layout) -> anyhow::Result<Self> {
        if dest.is_symlink() || dest.join(MANIFEST).is_symlink() || dest.join(MARKER).is_symlink() {
            bail!("redirected model cache metadata");
        }
        let manifest_bytes = fs::read(dest.join(MANIFEST)).context("read manifest")?;
        let manifest: Manifest =
            serde_json::from_slice(&manifest_bytes).context("parse manifest")?;
        if manifest.hash != hash {
            bail!(
                "manifest hash mismatch (cache entry for {})",
                manifest.source_name
            );
        }
        let mut entries = Vec::with_capacity(manifest.entries.len());
        for entry in manifest.entries {
            let extracted = match layout {
                Layout::Flat => safe_join(dest, &entry.file_name),
                Layout::MmdTree => sanitize_zip_path(&entry.zip_path)
                    .filter(|name| name == &entry.zip_path && !name.contains('\\'))
                    .map(|name| dest.join(name)),
            }
            .ok_or_else(|| anyhow!("manifest entry escapes cache dir: {}", entry.file_name))?;
            if extracted
                .ancestors()
                .take_while(|p| *p != dest)
                .any(Path::is_symlink)
            {
                bail!("redirected model cache entry");
            }
            if !extracted.is_file() {
                bail!("cached entry missing: {}", entry.file_name);
            }
            entries.push(BundleEntry {
                zip_path: entry.zip_path,
                extracted_path: extracted,
                len: entry.len,
            });
        }
        Ok(ModelBundle {
            root: dest.to_path_buf(),
            entries,
            hash: hash.to_string(),
            cache_hit: true,
        })
    }

    /// All entries whose zip path ends with one of `exts` (case-insensitive,
    /// leading dot optional).
    pub fn find(&self, exts: &[&str]) -> Vec<&BundleEntry> {
        self.entries
            .iter()
            .filter(|entry| {
                let lower = entry.zip_path.to_lowercase();
                exts.iter().any(|ext| {
                    let ext = ext.trim_start_matches('.').to_lowercase();
                    lower.ends_with(&format!(".{ext}"))
                })
            })
            .collect()
    }

    /// First entry matching `ext`, if any.
    pub fn find_first(&self, ext: &str) -> Option<&BundleEntry> {
        self.find(&[ext]).into_iter().next()
    }

    /// Read an entry's bytes from disk.
    pub fn read_entry(&self, entry: &BundleEntry) -> anyhow::Result<Vec<u8>> {
        Ok(fs::read(&entry.extracted_path)?)
    }
}

/// Spine-specific view over a [`ModelBundle`]: locates the skeleton, atlas
/// and texture pages that the Spine runtime consumes.
#[derive(Debug, Clone)]
pub struct SpineBundleLayout {
    /// Path of the skeleton file inside the bundle.
    pub skeleton_zip_path: String,
    /// Whether the skeleton is binary (`.skel`) or JSON (`.json`).
    pub skeleton_binary: bool,
    /// Path of the atlas file inside the bundle.
    pub atlas_zip_path: String,
    /// Full classification of texture pages (zip paths), as located in the bundle.
    pub texture_zip_paths: Vec<String>,
}

impl ModelBundle {
    /// Locate the spine entry points (`*.atlas`, `*.json`|`*.skel`, textures).
    ///
    /// When multiple skeletons exist (multi-variant zips) the first one in
    /// sorted zip order is picked; variant selection is a UI concern, not the
    /// loader's.
    pub fn spine_layout(&self) -> Option<SpineBundleLayout> {
        let atlas = self.find_first("atlas").or_else(|| {
            self.entries
                .iter()
                .find(|e| e.zip_path.to_lowercase().ends_with(".atlas.txt"))
        })?;

        let skeleton_json = self
            .entries
            .iter()
            .filter(|e| e.zip_path.to_lowercase().ends_with(".json"))
            .find(|e| !is_manifest_json(&e.zip_path));
        let skeleton_skel = self.find_first("skel");

        // Prefer .skel when both exist (matches editor exports containing
        // both), otherwise fall back to the JSON skeleton.
        let (skeleton_zip_path, skeleton_binary) = match (skeleton_skel, skeleton_json) {
            (Some(skel), _) => (skel.zip_path.clone(), true),
            (None, Some(json)) => (json.zip_path.clone(), false),
            (None, None) => return None,
        };

        let textures: Vec<String> = self
            .entries
            .iter()
            .filter(|e| {
                let lower = e.zip_path.to_lowercase();
                [".png", ".webp", ".jpg", ".jpeg"]
                    .iter()
                    .any(|ext| lower.ends_with(ext))
            })
            .map(|e| e.zip_path.clone())
            .collect();

        Some(SpineBundleLayout {
            skeleton_zip_path,
            skeleton_binary,
            atlas_zip_path: atlas.zip_path.clone(),
            texture_zip_paths: textures,
        })
    }
}

fn is_manifest_json(zip_path: &str) -> bool {
    let lower = zip_path.to_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    matches!(
        base,
        "model0.json" | "package.json" | "index.json" | "manifest.json" | "spine.project.json"
    )
}

fn extract_to_temp_then_rename(
    bytes: &[u8],
    cache_root: &Path,
    dest: &Path,
    hash: &str,
    source_name: &str,
    layout: Layout,
) -> anyhow::Result<Vec<BundleEntry>> {
    fs::create_dir_all(cache_root).context("create model-cache root")?;

    // A second load of the same model must not remove an in-flight extraction.
    let mut nonce = 0;
    let tmp = loop {
        let candidate = cache_root.join(format!(
            ".tmp-{}-{}-{nonce}",
            std::process::id(),
            &hash[..16]
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => nonce += 1,
            Err(e) => return Err(e).context("create temp extraction dir"),
        }
    };

    let result = (|| -> anyhow::Result<Vec<BundleEntry>> {
        let reader = std::io::Cursor::new(bytes);
        let mut archive = zip::ZipArchive::new(reader).context("not a readable zip archive")?;

        let mut entries = Vec::new();
        let mut used_names = BTreeMap::<String, usize>::new();
        for index in 0..archive.len() {
            let mut member = archive.by_index(index).context("read zip member")?;
            if member.is_dir() {
                continue;
            }
            let raw_name = member
                .name()
                .context("read zip member name")?
                .as_ref()
                .replace('\\', "/");
            if raw_name.starts_with('/') {
                continue;
            }
            let Some(zip_path) = sanitize_zip_path(&raw_name) else {
                continue;
            };
            let relative = match layout {
                Layout::Flat => flatten_name(&zip_path, &mut used_names),
                Layout::MmdTree => zip_path.clone(),
            };
            let target = tmp.join(&relative);
            if layout == Layout::MmdTree {
                fs::create_dir_all(target.parent().context("missing model member parent")?)?;
            }
            let mut out = fs::File::create(&target)
                .with_context(|| format!("create {}", target.display()))?;
            let len = std::io::copy(&mut member, &mut out).context("extract zip member")?;
            entries.push(BundleEntry {
                zip_path,
                extracted_path: dest.join(&relative), // final location after rename
                len,
            });
        }

        // Rewrite paths to the final (renamed) directory.
        let manifest = Manifest {
            hash: hash.to_string(),
            source_name: source_name.to_string(),
            entries: entries
                .iter()
                .map(|e| ManifestEntry {
                    zip_path: e.zip_path.clone(),
                    file_name: e
                        .extracted_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default()
                        .to_string(),
                    len: e.len,
                })
                .collect(),
        };
        fs::write(tmp.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)
            .context("write manifest")?;
        fs::write(tmp.join(MARKER), hash.as_bytes()).context("write marker")?;
        Ok(entries)
    })();

    match result {
        Ok(entries) => {
            // Swap into place. If the destination already exists (another
            // process won the race), discard the temp dir and use theirs.
            match fs::rename(&tmp, dest) {
                Ok(()) => Ok(entries),
                Err(_) if dest.join(MARKER).is_file() => {
                    let _ = fs::remove_dir_all(&tmp);
                    ModelBundle::from_cache(dest, hash, layout).map(|b| b.entries)
                }
                Err(error) => {
                    let _ = fs::remove_dir_all(&tmp);
                    Err(error).context("install model-cache entry")
                }
            }
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&tmp);
            Err(error)
        }
    }
}

fn sanitize_zip_path(name: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in name.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            p if p.contains(':') || p.contains('\0') => return None,
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Flatten a zip path into a unique cache file name (keeps the basename,
/// disambiguates collisions). Entries are re-paired to zip paths through the
/// manifest, so flat naming does not lose information.
fn flatten_name(zip_path: &str, used: &mut BTreeMap<String, usize>) -> String {
    let base = zip_path.rsplit('/').next().unwrap_or(zip_path);
    let base = sanitize_file_name(base);
    let count = used.entry(base.clone()).or_insert(0);
    let flat = if *count == 0 {
        base.clone()
    } else {
        let stem = base.trim_end_matches('.');
        match base.rsplit_once('.') {
            Some((stem, ext)) => format!("{stem}-{}.{ext}", *count),
            None => format!("{stem}-{}", *count),
        }
    };
    *count += 1;
    flat
}

fn sanitize_file_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn safe_join(root: &Path, file_name: &str) -> Option<PathBuf> {
    if file_name.contains(['/', '\\', ':', '\0']) || file_name == ".." || file_name.is_empty() {
        return None;
    }
    Some(root.join(file_name))
}

fn slugify(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    let trimmed = if trimmed.is_empty() { "model" } else { trimmed };
    trimmed.chars().take(48).collect()
}

fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Legacy extraction root for callers that do not supply a profile cache.
pub fn model_cache_root() -> anyhow::Result<PathBuf> {
    let base = dirs::data_dir().context("failed to resolve platform data directory")?;
    Ok(base.join("airi-slint").join("model-cache"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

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
        let dir =
            std::env::temp_dir().join(format!("airi-bundle-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn synthetic_zip() -> Vec<u8> {
        build_zip(&[
            ("dummy.atlas", b"spineboy.png\nsize:64,64\nformat:RGBA8888\nfilter:Linear,Linear\n\nbody\nbounds:2,2,60,60\nrotate:0\n"),
            ("skeleton.json", br#"{"skeleton":{"spine":"4.2.18"},"bones":[{"name":"root"}],"animations":{"idle":{"bones":{}}}}"#),
            ("tex.png", &[]),
        ])
    }

    #[test]
    fn bundle_extracts_and_locations_entries() {
        let zip = synthetic_zip();
        let bundle =
            ModelBundle::open_bytes_with_root(&zip, "synthetic-test", &test_root("extract"))
                .expect("open bundle");
        assert!(!bundle.cache_hit);
        let atlas = bundle.find_first("atlas").expect("atlas entry");
        assert_eq!(atlas.zip_path, "dummy.atlas");
        let skel = bundle.find_first("json").expect("skeleton entry");
        assert_eq!(skel.zip_path, "skeleton.json");
        let png = bundle.find_first("png").expect("png entry");
        assert_eq!(png.zip_path, "tex.png");
        assert!(bundle.root.join("dummy.atlas").is_file());
        let layout = bundle.spine_layout().expect("spine layout");
        assert_eq!(layout.skeleton_zip_path, "skeleton.json");
        assert!(!layout.skeleton_binary);
        assert_eq!(layout.texture_zip_paths, vec!["tex.png".to_string()]);
    }

    #[test]
    fn second_open_hits_cache() {
        let zip = synthetic_zip();
        let cache_dir = test_root("cache");
        let first = ModelBundle::open_bytes_with_root(&zip, "synthetic-cache-test", &cache_dir)
            .expect("first open");
        let second = ModelBundle::open_bytes_with_root(&zip, "synthetic-cache-test", &cache_dir)
            .expect("second open");
        assert!(!first.cache_hit);
        assert!(second.cache_hit);
        assert_eq!(first.root, second.root);
        assert_eq!(first.entries.len(), second.entries.len());
    }

    #[test]
    fn similar_bundle_entries_remain_isolated() {
        let cache_root = test_root("similar-isolated");
        let zip_a = build_zip(&[
            ("skeleton.json", br#"{"model":"alpha"}"#),
            ("model.txt", b"alpha-bytes"),
        ]);
        let zip_b = build_zip(&[
            ("skeleton.json", br#"{"model":"alpha-two"}"#),
            ("model.txt", b"alpha-two-bytes!!"),
        ]);
        let a =
            ModelBundle::open_bytes_with_root(&zip_a, "model-alpha", &cache_root).expect("open a");
        let b =
            ModelBundle::open_bytes_with_root(&zip_b, "model-alpha2", &cache_root).expect("open b");
        assert!(!a.cache_hit && !b.cache_hit);
        assert_ne!(a.root, b.root);
        assert_ne!(a.hash, b.hash);
        let read = |bundle: &ModelBundle, path: &str| {
            let entry = bundle
                .entries
                .iter()
                .find(|e| e.zip_path == path)
                .expect("entry present");
            bundle.read_entry(entry).expect("read entry")
        };
        assert_eq!(read(&a, "model.txt"), b"alpha-bytes");
        assert_eq!(read(&b, "model.txt"), b"alpha-two-bytes!!");
        assert_eq!(read(&a, "skeleton.json"), br#"{"model":"alpha"}"#);
        assert_eq!(read(&b, "skeleton.json"), br#"{"model":"alpha-two"}"#);
        let a2 = ModelBundle::open_bytes_with_root(&zip_a, "model-alpha", &cache_root)
            .expect("reopen a");
        let b2 = ModelBundle::open_bytes_with_root(&zip_b, "model-alpha2", &cache_root)
            .expect("reopen b");
        assert!(a2.cache_hit && b2.cache_hit);
        assert_eq!(read(&a2, "model.txt"), b"alpha-bytes");
        assert_eq!(read(&b2, "model.txt"), b"alpha-two-bytes!!");
    }

    #[test]
    fn corrupt_zip_errors_cleanly() {
        let result = ModelBundle::open_bytes_with_root(
            b"this is not a zip",
            "synthetic-corrupt-test",
            &test_root("corrupt"),
        );
        assert!(result.is_err());
        let message = format!("{:#}", result.err().unwrap());
        assert!(message.contains("zip"), "unexpected error: {message}");
    }

    #[test]
    fn zip_slip_members_are_rejected() {
        let zip = build_zip(&[
            ("../evil.txt", b"nope"),
            ("ok.atlas", b"ok-page\nsize:1,1\n"),
        ]);
        let bundle =
            ModelBundle::open_bytes_with_root(&zip, "synthetic-slip-test", &test_root("slip"))
                .expect("open");
        assert_eq!(bundle.entries.len(), 1);
        assert_eq!(bundle.entries[0].zip_path, "ok.atlas");
    }

    #[test]
    fn entries_under_different_roots_keep_manifest_zip_paths() {
        let cache_root = test_root("different-roots");
        let zip = build_zip(&[
            ("alpha/skeleton.json", br#"{"model":"alpha"}"#),
            ("beta/texture.txt", b"beta-bytes"),
        ]);
        let bundle = ModelBundle::open_bytes_with_root(&zip, "multi-root", &cache_root)
            .expect("open multi-root bundle");
        assert!(!bundle.cache_hit);
        let mut zip_paths: Vec<&str> = bundle.entries.iter().map(|e| e.zip_path.as_str()).collect();
        zip_paths.sort_unstable();
        assert_eq!(zip_paths, vec!["alpha/skeleton.json", "beta/texture.txt"]);
        let read = |b: &ModelBundle, path: &str| {
            let entry = b
                .entries
                .iter()
                .find(|e| e.zip_path == path)
                .expect("entry present");
            b.read_entry(entry).expect("read entry")
        };
        assert_eq!(
            read(&bundle, "alpha/skeleton.json"),
            br#"{"model":"alpha"}"#
        );
        assert_eq!(read(&bundle, "beta/texture.txt"), b"beta-bytes");
        let reopened = ModelBundle::open_bytes_with_root(&zip, "multi-root", &cache_root)
            .expect("reopen from cache");
        assert!(reopened.cache_hit);
        assert_eq!(reopened.root, bundle.root);
        assert_eq!(
            read(&reopened, "alpha/skeleton.json"),
            br#"{"model":"alpha"}"#
        );
        assert_eq!(read(&reopened, "beta/texture.txt"), b"beta-bytes");
    }

    #[test]
    fn empty_zip_archive_opens_with_no_entries_and_no_spine_layout() {
        let zip = build_zip(&[]);
        let bundle = ModelBundle::open_bytes_with_root(&zip, "empty-test", &test_root("empty"))
            .expect("an empty zip is a readable archive");
        assert!(!bundle.cache_hit);
        assert!(bundle.entries.is_empty(), "empty zip must yield no entries");
        assert!(bundle.find_first("atlas").is_none());
        assert!(bundle.spine_layout().is_none());
    }

    #[test]
    fn zip_with_only_a_traversal_member_extracts_to_no_entries() {
        // `zip_slip_members_are_rejected` covers a traversal member beside a
        // good one; here the traversal member is the ONLY member, so the
        // bundle opens with zero entries and nothing escapes the cache root.
        let zip = build_zip(&[("../outside.json", br#"{"escaped":true}"#)]);
        let cache_root = test_root("only-traversal");
        let bundle = ModelBundle::open_bytes_with_root(&zip, "only-traversal", &cache_root)
            .expect("open traversal-only zip");
        assert!(
            bundle.entries.is_empty(),
            "the traversal member must be skipped, not extracted"
        );
        assert!(bundle.spine_layout().is_none());
        assert!(
            !cache_root.join("outside.json").exists(),
            "nothing may be written outside the extraction dir"
        );
    }

    #[test]
    fn garbage_bytes_error_cleanly_without_leaving_a_cache_entry() {
        // `corrupt_zip_errors_cleanly` covers non-zip text; this one feeds
        // binary garbage (no zip signatures anywhere) and asserts the failed
        // extraction leaves no installable cache entry behind.
        let cache_root = test_root("garbage");
        let garbage: Vec<u8> = (0u8..=255).collect();
        let result = ModelBundle::open_bytes_with_root(&garbage, "garbage-test", &cache_root);
        assert!(result.is_err(), "binary garbage is not a zip archive");
        let message = format!("{:#}", result.err().unwrap());
        assert!(message.contains("zip"), "unexpected error: {message}");
        // No slug-hash directory and no temp extraction dir may survive.
        let leftovers: Vec<_> = std::fs::read_dir(&cache_root)
            .expect("cache root")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains("garbage") || name.starts_with(".tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "failed extraction left residue: {leftovers:?}"
        );
    }

    #[test]
    fn spine_layout_is_none_without_an_atlas() {
        // Skeleton + texture but NO .atlas: spine_layout() must be None.
        let zip = build_zip(&[
            ("skeleton.json", br#"{"skeleton":{"spine":"4.2.18"}}"#),
            ("tex.png", &[]),
        ]);
        let bundle = ModelBundle::open_bytes_with_root(&zip, "no-atlas", &test_root("no-atlas"))
            .expect("open bundle without atlas");
        assert!(bundle.find_first("atlas").is_none());
        assert!(
            bundle.spine_layout().is_none(),
            "a bundle without .atlas has no spine layout"
        );
    }

    #[test]
    fn spine_layout_is_none_without_a_skeleton() {
        // Atlas + texture but neither .json (non-manifest) nor .skel.
        let zip = build_zip(&[("dummy.atlas", b"page.png\nsize:1,1\n"), ("tex.png", &[])]);
        let bundle =
            ModelBundle::open_bytes_with_root(&zip, "no-skeleton", &test_root("no-skeleton"))
                .expect("open bundle without skeleton");
        assert!(bundle.find_first("atlas").is_some());
        assert!(
            bundle.spine_layout().is_none(),
            "a bundle without a skeleton has no spine layout"
        );
    }

    #[test]
    fn multi_page_spine_zip_lists_all_texture_pages_in_zip_order() {
        let zip = build_zip(&[
            ("model.atlas", b"page_a.png\nsize:8,8\nformat:RGBA8888\nfilter:Linear,Linear\nbody\nbounds:0,0,8,8\npage_b.png\nsize:8,8\nformat:RGBA8888\nfilter:Linear,Linear\nbody2\nbounds:0,0,8,8\n"),
            ("skeleton.json", br#"{"skeleton":{"spine":"4.2.18"}}"#),
            ("page_a.png", &[0u8; 8]),
            ("page_b.webp", &[0u8; 4]),
            ("page_c.jpg", &[0u8; 2]),
            ("notes.txt", b"not a texture"),
        ]);
        let bundle =
            ModelBundle::open_bytes_with_root(&zip, "multi-page", &test_root("multi-page"))
                .expect("open multi-page bundle");
        let layout = bundle.spine_layout().expect("spine layout");
        assert_eq!(layout.atlas_zip_path, "model.atlas");
        assert_eq!(layout.skeleton_zip_path, "skeleton.json");
        assert!(!layout.skeleton_binary);
        // Every image member in archive order; the .txt member is excluded.
        assert_eq!(
            layout.texture_zip_paths,
            vec![
                "page_a.png".to_string(),
                "page_b.webp".to_string(),
                "page_c.jpg".to_string(),
            ]
        );
    }

    #[test]
    fn binary_skel_skeleton_is_preferred_and_flagged_binary() {
        // Editor exports can carry both .json and .skel; .skel wins and is
        // flagged binary.
        let zip = build_zip(&[
            ("model.atlas", b"page.png\nsize:8,8\n"),
            ("skeleton.json", br#"{"skeleton":{"spine":"4.2.18"}}"#),
            ("skeleton.skel", &[0xDE, 0xAD, 0xBE, 0xEF]),
            ("page.png", &[0u8; 8]),
        ]);
        let bundle =
            ModelBundle::open_bytes_with_root(&zip, "binary-skel", &test_root("binary-skel"))
                .expect("open binary-skel bundle");
        let layout = bundle.spine_layout().expect("spine layout");
        assert_eq!(layout.skeleton_zip_path, "skeleton.skel");
        assert!(
            layout.skeleton_binary,
            ".skel skeletons must be flagged binary"
        );
        assert_eq!(layout.texture_zip_paths, vec!["page.png".to_string()]);
    }

    #[test]
    fn binary_skel_only_skeleton_is_flagged_binary() {
        // .skel with no .json sibling at all also reports binary=true.
        let zip = build_zip(&[
            ("model.atlas", b"page.png\nsize:8,8\n"),
            ("skeleton.skel", &[0x01, 0x02, 0x03]),
            ("page.png", &[0u8; 8]),
        ]);
        let bundle = ModelBundle::open_bytes_with_root(&zip, "skel-only", &test_root("skel-only"))
            .expect("open skel-only bundle");
        let layout = bundle.spine_layout().expect("spine layout");
        assert_eq!(layout.skeleton_zip_path, "skeleton.skel");
        assert!(layout.skeleton_binary);
    }
}

#[cfg(test)]
mod tdd_w147_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn sanitize_zip_path_rejects_traversal_colon_nul_and_empty() {
        assert_eq!(sanitize_zip_path("../evil.txt"), None);
        assert_eq!(sanitize_zip_path("a/../../evil.txt"), None);
        assert_eq!(sanitize_zip_path("a/.."), None);
        assert_eq!(sanitize_zip_path(".."), None);
        assert_eq!(sanitize_zip_path("C:/evil.txt"), None);
        assert_eq!(sanitize_zip_path("a/b:c.txt"), None);
        assert_eq!(sanitize_zip_path("a/b\0c.txt"), None);
        assert_eq!(sanitize_zip_path(""), None);
        assert_eq!(sanitize_zip_path("."), None);
        assert_eq!(sanitize_zip_path("/"), None);
        assert_eq!(sanitize_zip_path("./"), None);
    }

    #[test]
    fn sanitize_zip_path_normalizes_redundant_separators_and_dots() {
        assert_eq!(
            sanitize_zip_path("alpha//beta/./tex.png").as_deref(),
            Some("alpha/beta/tex.png")
        );
        assert_eq!(
            sanitize_zip_path("./skeleton.json").as_deref(),
            Some("skeleton.json")
        );
        assert_eq!(sanitize_zip_path("a/b/").as_deref(), Some("a/b"));
        // A leading slash is stripped (empty component skipped), leaving the
        // relative remainder; the drive-letter/colon form above is rejected.
        assert_eq!(
            sanitize_zip_path("/abs/tex.png").as_deref(),
            Some("abs/tex.png")
        );
    }

    #[test]
    fn flatten_name_dedups_basenames_with_numeric_suffixes() {
        let mut used = BTreeMap::new();
        assert_eq!(flatten_name("alpha/tex.png", &mut used), "tex.png");
        assert_eq!(flatten_name("beta/tex.png", &mut used), "tex-1.png");
        assert_eq!(flatten_name("gamma/tex.png", &mut used), "tex-2.png");
        // Extensionless basenames get a bare numeric suffix.
        assert_eq!(flatten_name("x/README", &mut used), "README");
        assert_eq!(flatten_name("y/README", &mut used), "README-1");
        // Distinct basenames are counted independently.
        assert_eq!(flatten_name("z/other.png", &mut used), "other.png");
        // Same zip path flattened again continues the sequence, not resets.
        assert_eq!(flatten_name("alpha/tex.png", &mut used), "tex-3.png");
    }

    #[test]
    fn sanitize_file_name_replaces_unsafe_chars_and_keeps_safe_ones() {
        assert_eq!(sanitize_file_name("my file (1).png"), "my_file__1_.png");
        assert_eq!(sanitize_file_name("a/b\\c:d*e?f"), "a_b_c_d_e_f");
        assert_eq!(sanitize_file_name("keep-艳.func_x"), "keep-艳.func_x");
        assert_eq!(sanitize_file_name(""), "");
        assert_eq!(sanitize_file_name("..."), "...");
        assert_eq!(sanitize_file_name("café.txt"), "café.txt");
    }

    #[test]
    fn slugify_lowercases_replaces_separators_trims_and_caps_at_48() {
        assert_eq!(slugify("Hello World!"), "hello-world");
        assert_eq!(slugify("My_Model 2.0"), "my-model-2-0");
        assert_eq!(slugify("--Already--Slugged--"), "already--slugged");
        assert_eq!(slugify(""), "model");
        assert_eq!(slugify("---"), "model");
        assert_eq!(slugify("!!!"), "model");
        let long = slugify(&"a".repeat(60));
        assert_eq!(long, "a".repeat(48));
        assert_eq!(long.len(), 48);
    }

    #[test]
    fn safe_join_rejects_escapes_and_accepts_plain_names() {
        let root = Path::new("/cache/root");
        assert_eq!(
            safe_join(root, "tex.png"),
            Some(PathBuf::from("/cache/root/tex.png"))
        );
        assert_eq!(safe_join(root, ".complete"), Some(root.join(".complete")));
        assert_eq!(safe_join(root, "..foo"), Some(root.join("..foo")));
        assert_eq!(safe_join(root, ""), None);
        assert_eq!(safe_join(root, ".."), None);
        assert_eq!(safe_join(root, "../evil"), None);
        assert_eq!(safe_join(root, "a/b"), None);
        assert_eq!(safe_join(root, "a\\b"), None);
        assert_eq!(safe_join(root, "/abs"), None);
    }

    #[test]
    fn hex_sha256_matches_known_vectors() {
        assert_eq!(
            hex_sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hex_sha256(b"abc").len(), 64);
        assert_ne!(hex_sha256(b"abc"), hex_sha256(b"abd"));
    }

    #[test]
    fn is_manifest_json_matches_only_listed_basenames_case_insensitively() {
        for path in [
            "manifest.json",
            "Dir/MANIFEST.JSON",
            "a/b/model0.json",
            "package.json",
            "index.json",
            "shared/spine.project.json",
        ] {
            assert!(is_manifest_json(path), "{path} should be a manifest");
        }
        for path in [
            "skeleton.json",
            "manifest.json.bak",
            "mymanifest.json",
            "dir/manifest.json/extra.txt",
            "tex.png",
            "",
        ] {
            assert!(!is_manifest_json(path), "{path} should not be a manifest");
        }
    }

    #[test]
    fn find_and_find_first_are_case_insensitive_and_dot_optional() {
        let bundle = ModelBundle {
            root: PathBuf::from("/cache/x"),
            entries: vec![
                BundleEntry {
                    zip_path: "a/TEX.PNG".to_string(),
                    extracted_path: PathBuf::from("/cache/x/TEX.PNG"),
                    len: 3,
                },
                BundleEntry {
                    zip_path: "b/notes.png.txt".to_string(),
                    extracted_path: PathBuf::from("/cache/x/notes.png.txt"),
                    len: 4,
                },
                BundleEntry {
                    zip_path: "c/readme".to_string(),
                    extracted_path: PathBuf::from("/cache/x/readme"),
                    len: 5,
                },
            ],
            hash: "deadbeef".to_string(),
            cache_hit: true,
        };
        let pngs: Vec<&str> = bundle
            .find(&["png"])
            .iter()
            .map(|e| e.zip_path.as_str())
            .collect();
        assert_eq!(pngs, vec!["a/TEX.PNG"]);
        // Leading dot is optional; matching is on the final extension only.
        let mixed: Vec<&str> = bundle
            .find(&[".PNG", "txt"])
            .iter()
            .map(|e| e.zip_path.as_str())
            .collect();
        assert_eq!(mixed, vec!["a/TEX.PNG", "b/notes.png.txt"]);
        assert_eq!(
            bundle.find_first(".txt").map(|e| e.zip_path.as_str()),
            Some("b/notes.png.txt")
        );
        assert_eq!(
            bundle.find_first("missing").map(|e| e.zip_path.as_str()),
            None
        );
        assert!(bundle.find(&[]).is_empty());
        assert!(bundle.find(&[""]).is_empty());
    }
}
