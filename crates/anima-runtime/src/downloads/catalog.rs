// SPDX-License-Identifier: MIT
//! Opt-in model files. A verified file is not a prepared inference engine.

/// The only model downloads offered by the runtime.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ModelId {
    /// Multilingual speech recognition for the optional local Whisper engine.
    Whisper,
    /// Vision weights only; no inference code, tokenizer or observation permission.
    Moondream,
}

/// Metadata shown before consent. Only the runtime chooses the file and integrity pin.
pub struct ModelInfo {
    /// Model and variant offered for download.
    pub name: &'static str,
    /// Publisher's model card at the exact revision being downloaded.
    pub source: &'static str,
    /// License declared on that revision's model card.
    pub license: &'static str,
    /// Original model publisher and, where applicable, format conversion credit.
    pub attribution: &'static str,
    /// Data format of the single file, not an executable or a repository checkout.
    pub format: &'static str,
    /// Exact file size, also the upper bound for a transfer.
    pub bytes: u64,
    pub(super) filename: &'static str,
    pub(super) url: &'static str,
    pub(super) sha256: &'static str,
}

impl ModelId {
    /// Returns the reviewed, revision-pinned artifact without accessing disk or network.
    pub const fn info(self) -> &'static ModelInfo {
        // Pins use siblings[].lfs.{size,sha256} from Hugging Face's public
        // /api/models/{repo}/revision/{commit}?blobs=true, not Git blob IDs
        // or the SHA-1 checksums printed on the whisper.cpp model card.
        match self {
            Self::Whisper => &ModelInfo {
                name: "Whisper tiny (multilingual)",
                source: "https://huggingface.co/ggerganov/whisper.cpp/blob/5359861c739e955e79d9a303bcbc70fb988958b1/README.md",
                license: "MIT",
                attribution: "OpenAI (2022) · GGML conversion by ggerganov (whisper.cpp)",
                format: "GGML Q5_1",
                bytes: 32_152_673,
                filename: "ggml-tiny-q5_1.bin",
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny-q5_1.bin",
                sha256: "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7",
            },
            Self::Moondream => &ModelInfo {
                name: "Moondream 2",
                source: "https://huggingface.co/vikhyatk/moondream2/blob/5d6c926f44e26b07957b0dd315bbedcb4c17a5fe/README.md",
                license: "Apache-2.0",
                attribution: "Vik Korrapati (vikhyatk) · Moondream 2, 2025-06-21",
                format: "SafeTensors weights only",
                bytes: 3_854_538_968,
                filename: "model.safetensors",
                url: "https://huggingface.co/vikhyatk/moondream2/resolve/5d6c926f44e26b07957b0dd315bbedcb4c17a5fe/model.safetensors",
                sha256: "70a7d94c0c8349eb58ed2d9e636ef2d0916960f321ecabeac6354b8ba3d7403f",
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ModelId;

    #[test]
    fn consent_card_and_download_share_an_immutable_revision_and_full_digest() {
        for model in [ModelId::Whisper, ModelId::Moondream] {
            let info = model.info();
            let (repository, card) = info.source.split_once("/blob/").unwrap();
            let revision = card.strip_suffix("/README.md").unwrap();
            assert_eq!(revision.len(), 40);
            assert!(revision.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(
                info.url,
                format!("{repository}/resolve/{revision}/{}", info.filename)
            );
            assert_eq!(info.sha256.len(), 64);
            assert!(info
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        }
    }
}
