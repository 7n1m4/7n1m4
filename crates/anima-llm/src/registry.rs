// SPDX-License-Identifier: MIT

//! Data-driven provider registry.
//!
//! [`PROVIDER_DEFS`] lists OpenAI-compatible services and local engines.
//! [`LlmProviderKind::OpenAiCompatible`] and [`LlmProviderKind::LocalServer`]
//! share one HTTP client for rows with [`CompatFlags::chat`] enabled.
//!
//! Implemented-vs-stubbed status per row lives in the crate-level docs
//! (see [`crate`]) and in each row's [`CompatFlags::note`].

use serde::{Deserialize, Serialize};

/// Provider kind — selects the client implementation in `build_client`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LlmProviderKind {
    /// OpenAI-compatible `POST {base}/chat/completions` (+ `GET {base}/models`).
    OpenAiCompatible,
    /// Local server (Ollama / LM Studio). OpenAI-compatible wire; may need no API key.
    LocalServer,
}

/// A single credential field rendered by the UI and consumed by [`crate::ProviderConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CredentialField {
    /// Key in [`crate::ProviderConfig`] (`api_key`, `base_url`, `model`, ...) or a provider-specific extra.
    pub key: &'static str,
    /// Human-readable label.
    pub label: &'static str,
    /// Whether the value is a secret (never log fully).
    pub secret: bool,
    /// Whether the field must be set before the client can be used.
    pub required: bool,
    /// Optional placeholder/hint.
    pub placeholder: Option<&'static str>,
}

/// Typed description of the credentials a provider needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CredentialSchema {
    /// Fields, in display order.
    pub fields: &'static [CredentialField],
}

const fn field(
    key: &'static str,
    label: &'static str,
    secret: bool,
    required: bool,
    placeholder: Option<&'static str>,
) -> CredentialField {
    CredentialField {
        key,
        label,
        secret,
        required,
        placeholder,
    }
}

const API_KEY_REQUIRED: CredentialField = field("api_key", "API Key", true, true, Some("sk-..."));
const API_KEY_OPTIONAL: CredentialField = field("api_key", "API Key", true, false, Some("sk-..."));
const BASE_URL_OPTIONAL: CredentialField = field("base_url", "Base URL", false, false, None);
const BASE_URL_REQUIRED: CredentialField = field("base_url", "Base URL", false, true, None);
const MODEL_REQUIRED: CredentialField = field("model", "Model", false, true, None);

const OPENAI_STANDARD: &[CredentialField] = &[API_KEY_REQUIRED, BASE_URL_OPTIONAL, MODEL_REQUIRED];
const OPENAI_COMPATIBLE: &[CredentialField] =
    &[API_KEY_REQUIRED, BASE_URL_REQUIRED, MODEL_REQUIRED];
const OLLAMA_LOCAL: &[CredentialField] = &[BASE_URL_OPTIONAL, MODEL_REQUIRED];
const CLOUDFLARE_FIELDS: &[CredentialField] = &[
    API_KEY_REQUIRED,
    field("account_id", "Cloudflare Account ID", false, true, None),
    BASE_URL_OPTIONAL,
    MODEL_REQUIRED,
];
const AZURE_FIELDS: &[CredentialField] = &[
    field("api_key", "API Key", true, true, None),
    field(
        "base_url",
        "Base URL (deployment-scoped)",
        false,
        true,
        Some("https://<resource>.cognitiveservices.azure.com/openai/deployments/<deployment>"),
    ),
    MODEL_REQUIRED,
];
const POLLINATIONS_FIELDS: &[CredentialField] =
    &[API_KEY_OPTIONAL, BASE_URL_OPTIONAL, MODEL_REQUIRED];
const LOCAL_ENGINE_FIELDS: &[CredentialField] = &[];

impl CredentialSchema {
    /// Standard hosted OpenAI-compatible credential set: `api_key` required,
    /// `base_url` optional override, `model` required.
    pub const fn openai_standard() -> Self {
        Self {
            fields: OPENAI_STANDARD,
        }
    }

    /// Generic "OpenAI Compatible" entry: both `api_key` and `base_url` required.
    pub const fn openai_compatible() -> Self {
        Self {
            fields: OPENAI_COMPATIBLE,
        }
    }

    /// Local server (Ollama / LM Studio): no API key, optional `base_url` override.
    pub const fn ollama_local() -> Self {
        Self {
            fields: OLLAMA_LOCAL,
        }
    }

    /// Cloudflare Workers AI: token plus account id (endpoint is account-scoped).
    pub const fn cloudflare() -> Self {
        Self {
            fields: CLOUDFLARE_FIELDS,
        }
    }

    /// Azure OpenAI / Azure AI Foundry: `api_key` plus deployment-scoped `base_url`.
    pub const fn azure() -> Self {
        Self {
            fields: AZURE_FIELDS,
        }
    }

    /// Pollinations: keyless by default; `api_key` optional for the paid tier.
    pub const fn pollinations() -> Self {
        Self {
            fields: POLLINATIONS_FIELDS,
        }
    }

    /// On-device engine with no remote credential surface (Laya / OpenJev).
    pub const fn local_engine() -> Self {
        Self {
            fields: LOCAL_ENGINE_FIELDS,
        }
    }

    /// `true` when the schema requires an API key.
    pub fn requires_api_key(&self) -> bool {
        self.fields.iter().any(|f| f.key == "api_key" && f.required)
    }

    /// Look up a field by key.
    pub fn field(&self, key: &str) -> Option<&'static CredentialField> {
        self.fields.iter().find(|f| f.key == key)
    }
}

/// Capability/intent flags for a provider.
///
/// `vision`/multimodal support is deliberately *not* declared: it is a
/// per-model property, not per-provider. `chat: false` marks on-device engines
/// that are not served by the HTTP client. [`crate::build_client`] maps them
/// to [`crate::UnsupportedChatClient`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CompatFlags {
    /// Provider can serve chat completions via a wired client today.
    pub chat: bool,
    /// Streaming (SSE) responses are supported.
    pub streaming: bool,
    /// The wire accepts a `tools` parameter.
    pub tools: bool,
    /// `GET {base}/models` (or equivalent) list endpoint exists.
    pub models_endpoint: bool,
    /// Free-form note surfaced in docs/UI (quirks, caveats).
    pub note: Option<&'static str>,
}

const OPENAI_WIRE: CompatFlags = CompatFlags {
    chat: true,
    streaming: true,
    tools: true,
    models_endpoint: true,
    note: None,
};

const fn wire(note: Option<&'static str>) -> CompatFlags {
    CompatFlags {
        note,
        ..OPENAI_WIRE
    }
}

const NO_CHAT: CompatFlags = CompatFlags {
    chat: false,
    streaming: false,
    tools: false,
    models_endpoint: false,
    note: None,
};

const fn no_chat(note: &'static str) -> CompatFlags {
    CompatFlags {
        note: Some(note),
        ..NO_CHAT
    }
}

/// Wire flags for the native in-process llama.cpp provider.
///
/// Not served by [`crate::build_client`] (which would produce a
/// base-url-less OpenAI-compatible client pointing nowhere); `airi-core`'s
/// `resolve_provider` intercepts this id before the registry fallback and
/// builds `airi-local-llm::LlamaChatProvider` instead. `tools` and
/// `models_endpoint` are false — the native bridge does neither today.
const LOCAL_CPP_LOCAL: CompatFlags = CompatFlags {
    chat: false,
    streaming: true,
    tools: false,
    models_endpoint: false,
    note: Some("native in-process GGUF inference via llama-cpp-2; no HTTP server; model path from AIRI_QT_LLAMA_MODEL or settings/local-llm; served by anima-local-llm::LlamaChatProvider, intercepted by id in airi-core resolve_provider (build_client returns the stub for this row)"),
};

/// Provider descriptor (static registry row).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ProviderDef {
    /// Id used in configs/stores.
    pub id: &'static str,
    /// Human-readable label.
    pub label: &'static str,
    /// Client implementation selection.
    pub kind: LlmProviderKind,
    /// Default base URL, if any.
    pub base_url: Option<&'static str>,
    /// Credential schema for the UI/config boundary.
    pub credential: CredentialSchema,
    /// Capability/intent flags.
    pub compat: CompatFlags,
    /// Canonical row this id duplicates (same wire + defaults), if any.
    /// Alias rows stay in the catalog for stored configs; they carry no
    /// behavior of their own.
    pub alias_of: Option<&'static str>,
}

const fn def(
    id: &'static str,
    label: &'static str,
    kind: LlmProviderKind,
    base_url: Option<&'static str>,
    credential: CredentialSchema,
    compat: CompatFlags,
) -> ProviderDef {
    ProviderDef {
        id,
        label,
        kind,
        base_url,
        credential,
        compat,
        alias_of: None,
    }
}

const fn alias(
    id: &'static str,
    label: &'static str,
    kind: LlmProviderKind,
    base_url: Option<&'static str>,
    credential: CredentialSchema,
    compat: CompatFlags,
    alias_of: &'static str,
) -> ProviderDef {
    ProviderDef {
        id,
        label,
        kind,
        base_url,
        credential,
        compat,
        alias_of: Some(alias_of),
    }
}

const ARK_NOTE: Option<&'static str> = Some(
    "Volcengine Ark wire is OpenAI-compatible (createOpenAI in the deleted stage-ui, web-death C3 f40c2d277); manifest's OpenAI-compatible:no reflects custom validators, not the wire protocol",
);

/// Static registry of OpenAI-compatible providers and local engines.
pub static PROVIDER_DEFS: &[ProviderDef] = &[
    def("302-ai", "302.AI", LlmProviderKind::OpenAiCompatible, Some("https://api.302.ai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("aihubmix", "AIHubMix", LlmProviderKind::OpenAiCompatible, Some("https://aihubmix.com/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("alibaba-cloud", "Alibaba Cloud", LlmProviderKind::OpenAiCompatible, None, CredentialSchema::openai_standard(), wire(Some("workspace-scoped compatible-mode endpoint; set base_url to your DashScope/Bailian workspace URL"))),
    def("atlascloud", "Atlas Cloud", LlmProviderKind::OpenAiCompatible, Some("https://api.atlascloud.ai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    alias("azure-ai-foundry", "Azure AI Foundry", LlmProviderKind::OpenAiCompatible, None, CredentialSchema::azure(), wire(Some("deployment-scoped base_url; ?api-version= passthrough not supported yet — front with openai-compatible proxy if needed")), "azure-openai"),
    def("azure-openai", "Azure OpenAI", LlmProviderKind::OpenAiCompatible, None, CredentialSchema::azure(), wire(Some("deployment-scoped base_url; ?api-version= passthrough not supported yet — front with openai-compatible proxy if needed"))),
    def("byteplus", "BytePlus", LlmProviderKind::OpenAiCompatible, Some("https://ark.ap-southeast.bytepluses.com/api/v3"), CredentialSchema::openai_standard(), wire(ARK_NOTE)),
    alias("byteplus-coding-plan", "BytePlus Coding Plan", LlmProviderKind::OpenAiCompatible, Some("https://ark.ap-southeast.bytepluses.com/api/coding/v3"), CredentialSchema::openai_standard(), wire(ARK_NOTE), "byteplus"),
    def("cerebras-ai", "Cerebras", LlmProviderKind::OpenAiCompatible, Some("https://api.cerebras.ai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("cloudflare-workers-ai", "Cloudflare Workers AI", LlmProviderKind::OpenAiCompatible, None, CredentialSchema::cloudflare(), wire(Some("OpenAI-compatible endpoint defaults to /client/v4/accounts/{account_id}/ai/v1"))),
    def("comet-api", "CometAPI", LlmProviderKind::OpenAiCompatible, Some("https://api.cometapi.com/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("deepseek", "DeepSeek", LlmProviderKind::OpenAiCompatible, Some("https://api.deepseek.com"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("featherless-ai", "Featherless.ai", LlmProviderKind::OpenAiCompatible, Some("https://api.featherless.ai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("fireworks-ai", "Fireworks.ai", LlmProviderKind::OpenAiCompatible, Some("https://api.fireworks.ai/inference/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("groq", "Groq", LlmProviderKind::OpenAiCompatible, Some("https://api.groq.com/openai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("kilo", "Kilo", LlmProviderKind::OpenAiCompatible, Some("https://api.kilo.ai/api/gateway/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("laya-local", "Local Laya (On-Device)", LlmProviderKind::LocalServer, None, CredentialSchema::local_engine(), no_chat("on-device ONNX engine; lands in a later phase")),
    def("llama-cpp-local", "Llama.cpp (Local GGUF)", LlmProviderKind::LocalServer, None, CredentialSchema::local_engine(), LOCAL_CPP_LOCAL),
    def("lm-studio", "LM Studio", LlmProviderKind::LocalServer, Some("http://localhost:1234/v1"), CredentialSchema::ollama_local(), wire(Some("local; no API key required"))),
    def("mimo", "MiMo", LlmProviderKind::OpenAiCompatible, Some("https://api.xiaomimimo.com/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("minimax", "MiniMax", LlmProviderKind::OpenAiCompatible, Some("https://api.minimax.io/v1"), CredentialSchema::openai_standard(), wire(Some("international endpoint; for the CN endpoint set base_url to https://api.minimaxi.com/v1"))),
    def("mistral-ai", "Mistral", LlmProviderKind::OpenAiCompatible, Some("https://api.mistral.ai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("modelscope", "ModelScope", LlmProviderKind::OpenAiCompatible, Some("https://api-inference.modelscope.cn/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("moonshot-ai", "Moonshot AI", LlmProviderKind::OpenAiCompatible, Some("https://api.moonshot.ai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("n1n", "n1n", LlmProviderKind::OpenAiCompatible, Some("https://api.n1n.ai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("novita-ai", "Novita", LlmProviderKind::OpenAiCompatible, Some("https://api.novita.ai/openai"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("nvidia", "NVIDIA NIM", LlmProviderKind::OpenAiCompatible, Some("https://integrate.api.nvidia.com/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("ollama", "Ollama", LlmProviderKind::LocalServer, Some("http://localhost:11434/v1"), CredentialSchema::ollama_local(), wire(Some("local; no API key required"))),
    def("openai", "OpenAI", LlmProviderKind::OpenAiCompatible, Some("https://api.openai.com/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("openai-compatible", "OpenAI Compatible", LlmProviderKind::OpenAiCompatible, None, CredentialSchema::openai_compatible(), OPENAI_WIRE),
    def("opencode-go", "OpenCode Go", LlmProviderKind::OpenAiCompatible, Some("https://opencode.ai/zen/go/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("openjev-local", "OpenJev (On-Device)", LlmProviderKind::LocalServer, None, CredentialSchema::local_engine(), no_chat("on-device ModernBERT decision engine; lands in a later phase")),
    def("openpaths", "OpenPaths", LlmProviderKind::OpenAiCompatible, Some("https://openpaths.io/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("openrouter-ai", "OpenRouter", LlmProviderKind::OpenAiCompatible, Some("https://openrouter.ai/api/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("opper", "Opper", LlmProviderKind::OpenAiCompatible, Some("https://api.opper.ai/v3/compat"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("perplexity-ai", "Perplexity", LlmProviderKind::OpenAiCompatible, Some("https://api.perplexity.ai"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("pollinations", "Pollinations AI", LlmProviderKind::OpenAiCompatible, Some("https://text.pollinations.ai/openai"), CredentialSchema::pollinations(), wire(Some("keyless by default; api_key optional for the paid tier"))),
    def("together-ai", "Together.ai", LlmProviderKind::OpenAiCompatible, Some("https://api.together.xyz/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    alias("volcengine-coding-plan", "Volcengine Coding Plan", LlmProviderKind::OpenAiCompatible, Some("https://ark.cn-beijing.volces.com/api/coding/v3"), CredentialSchema::openai_standard(), wire(ARK_NOTE), "byteplus"),
    def("xai", "xAI", LlmProviderKind::OpenAiCompatible, Some("https://api.x.ai/v1"), CredentialSchema::openai_standard(), OPENAI_WIRE),
    def("zai", "Z.ai", LlmProviderKind::OpenAiCompatible, Some("https://api.z.ai/api/paas/v4"), CredentialSchema::openai_standard(), OPENAI_WIRE),
];

/// Provider stored config (typed; secrets are opaque strings).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(from = "StoredConfig")]
pub struct ProviderConfig {
    /// API key or token.
    #[serde(default, alias = "apiKey", skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Base URL override.
    #[serde(default, alias = "baseUrl", skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Model default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Extra JSON options retained at persistence boundary only.
    #[serde(default)]
    pub extra_json: serde_json::Map<String, serde_json::Value>,
}

// Settings forms emit account_id at the top level. Older stored provider
// rows already carry provider-specific options under extra_json.
#[derive(Deserialize)]
struct StoredConfig {
    #[serde(alias = "apiKey")]
    api_key: Option<String>,
    #[serde(alias = "baseUrl")]
    base_url: Option<String>,
    model: Option<String>,
    #[serde(alias = "accountId")]
    account_id: Option<String>,
    #[serde(default)]
    extra_json: serde_json::Map<String, serde_json::Value>,
}

impl From<StoredConfig> for ProviderConfig {
    fn from(mut stored: StoredConfig) -> Self {
        if let Some(account) = stored.account_id {
            stored
                .extra_json
                .insert("account_id".into(), account.into());
        }
        Self {
            api_key: stored.api_key,
            base_url: stored.base_url,
            model: stored.model,
            extra_json: stored.extra_json,
        }
    }
}

impl ProviderConfig {
    /// Look up a raw extra field (e.g. `account_id`) from `extra_json`.
    pub fn extra_str<'a>(&'a self, key: &str) -> Option<&'a str> {
        self.extra_json.get(key).and_then(|v| v.as_str())
    }
}

/// Typed registry view over [`PROVIDER_DEFS`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ProviderRegistry;

impl ProviderRegistry {
    /// Build a registry (stateless; the def list is static).
    pub fn new() -> Self {
        Self
    }

    /// All provider defs.
    pub fn all(&self) -> &'static [ProviderDef] {
        PROVIDER_DEFS
    }

    /// Number of registered providers.
    pub fn len(&self) -> usize {
        PROVIDER_DEFS.len()
    }

    /// Whether the registry is empty (never, in practice).
    pub fn is_empty(&self) -> bool {
        PROVIDER_DEFS.is_empty()
    }

    /// Lookup by id.
    pub fn get(&self, id: &str) -> Option<&'static ProviderDef> {
        PROVIDER_DEFS.iter().find(|d| d.id == id)
    }

    /// All registered provider ids.
    pub fn ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        PROVIDER_DEFS.iter().map(|d| d.id)
    }
}

#[cfg(test)]
mod tdd_w024_tests {
    use super::*;

    #[tokio::test]
    async fn lookup_by_id_returns_known_defs_and_kinds() {
        let r = ProviderRegistry::new();
        let openai = r.get("openai").expect("openai present");
        assert_eq!(openai.kind, LlmProviderKind::OpenAiCompatible);
        assert_eq!(openai.base_url, Some("https://api.openai.com/v1"));
        assert_eq!(
            r.get("lm-studio").unwrap().kind,
            LlmProviderKind::LocalServer
        );
        assert_eq!(r.get("ollama").unwrap().kind, LlmProviderKind::LocalServer);

        // The labels are not decorative: the listed rows dispatch to the same
        // OpenAI-compatible protocol on their own endpoints.
        let cfg = |base_url: Option<&str>| ProviderConfig {
            api_key: Some("sk-test".into()),
            base_url: base_url.map(str::to_owned),
            model: None,
            extra_json: serde_json::Map::new(),
        };
        for id in ["openai", "lm-studio", "ollama"] {
            let def = r.get(id).expect("registry row");
            let client = crate::build_client(def, cfg(None)).expect("client builds");
            assert_eq!(client.id(), id);
        }
        // openai-compatible has no default endpoint, so the client proves the
        // override path and the wire by issuing its own request.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind wire fixture");
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let client = crate::build_client(r.get("openai-compatible").unwrap(), cfg(Some(&base_url)))
            .expect("override endpoint builds");
        let capture = async move {
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            let (mut socket, _) = listener.accept().await.expect("accept wire request");
            let mut wire = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = socket.read(&mut buffer).await.expect("read headers");
                assert_ne!(count, 0, "request ended before headers");
                wire.extend_from_slice(&buffer[..count]);
                if wire.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            let sse = "data: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write finite SSE");
            socket.shutdown().await.expect("close response");
            String::from_utf8(wire).expect("utf8 headers")
        };
        let send = async {
            use futures_util::StreamExt as _;
            let mut stream = client
                .stream(crate::types::ChatRequest::new(
                    "gpt-test",
                    vec![crate::types::ChatMessage::text(
                        crate::types::Role::User,
                        "hi",
                    )],
                ))
                .await
                .expect("open production stream");
            assert!(stream.next().await.is_none(), "finite SSE ends at DONE");
        };
        let (wire, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(capture, send)
        })
        .await
        .expect("wire capture finishes within fixture deadline");
        let mut lines = wire.split("\r\n");
        assert_eq!(
            lines.next(),
            Some("POST /v1/chat/completions HTTP/1.1"),
            "{wire}"
        );
        assert!(
            lines.any(|line| line
                .split_once(':')
                .is_some_and(|(name, value)| name.eq_ignore_ascii_case("authorization")
                    && value.trim() == "Bearer sk-test")),
            "openai-compatible row did not authenticate the OpenAI wire: {wire}"
        );
    }

    #[test]
    fn missing_and_case_sensitive_ids_return_none() {
        let r = ProviderRegistry::new();
        assert!(r.get("does-not-exist").is_none());
        assert!(r.get("OpenAI").is_none());
        assert!(r.get("").is_none());
    }

    #[test]
    fn catalog_has_41_unique_nonempty_ids_matching_len() {
        let r = ProviderRegistry::new();
        assert_eq!(r.len(), 41);
        assert!(!r.is_empty());
        assert_eq!(r.all().len(), 41);
        let ids: Vec<_> = r.ids().collect();
        assert_eq!(ids.len(), 41);
        for (i, id) in ids.iter().enumerate() {
            assert!(!id.is_empty());
            assert!(!ids[..i].contains(id), "duplicate id {id}");
        }
        // Default registry is stateless-equivalent.
        assert_eq!(ProviderRegistry.len(), 41);
        // A default instance resolves the very ids this catalog enumerates.
        let default = ProviderRegistry;
        for id in &ids {
            assert_eq!(
                default.get(id).expect("catalog id resolves").id,
                *id,
                "default instance lookup for {id}"
            );
        }
    }

    #[test]
    fn aliases_point_at_existing_canonical_rows() {
        let r = ProviderRegistry::new();
        for d in r.all() {
            if let Some(target) = d.alias_of {
                let canon = r.get(target).expect("alias target exists");
                assert_ne!(canon.id, d.id);
                assert!(canon.alias_of.is_none(), "alias chain via {}", d.id);
            }
        }
        assert_eq!(
            r.get("azure-ai-foundry").unwrap().alias_of,
            Some("azure-openai")
        );
        assert_eq!(r.get("byteplus").unwrap().alias_of, None);
    }

    #[test]
    fn credential_schemas_required_api_key_match_kind() {
        let r = ProviderRegistry::new();
        // Hosted OpenAI-compatible requires api_key; local ollama does not.
        assert!(r.get("openai").unwrap().credential.requires_api_key());
        assert!(!r.get("ollama").unwrap().credential.requires_api_key());
        assert!(!r.get("pollinations").unwrap().credential.requires_api_key());
        let schema = CredentialSchema::openai_standard();
        assert!(schema.field("api_key").unwrap().secret);
        assert!(schema.field("api_key").unwrap().required);
        assert!(!schema.field("base_url").unwrap().required);
        assert!(schema.field("model").unwrap().required);
        assert!(schema.field("account_id").is_none());
        // Generic compatible requires base_url too.
        let compat = r.get("openai-compatible").unwrap();
        assert!(compat.credential.field("base_url").unwrap().required);
        assert!(compat.base_url.is_none());
        // Local engine has no credential surface.
        assert!(CredentialSchema::local_engine().fields.is_empty());
        assert!(!CredentialSchema::local_engine().requires_api_key());
    }

    #[test]
    fn compat_flags_chat_vs_no_chat_and_cloudflare_fields() {
        let r = ProviderRegistry::new();
        let openai = r.get("openai").unwrap();
        assert!(openai.compat.chat && openai.compat.streaming && openai.compat.tools);
        assert!(openai.compat.models_endpoint);
        let cf = r.get("cloudflare-workers-ai").unwrap();
        assert!(cf.credential.field("account_id").unwrap().required);
        // Every chat:false row carries an explanatory note; wire rows may not.
        for d in r.all() {
            if !d.compat.chat {
                assert_eq!(
                    d.kind,
                    LlmProviderKind::LocalServer,
                    "{} is not local",
                    d.id
                );
                assert!(d.compat.note.is_some(), "no_chat row {} lacks note", d.id);
            }
        }
        // llama-cpp-local: streaming native, but no tools/models endpoint.
        let llama = r.get("llama-cpp-local").unwrap();
        assert!(!llama.compat.chat && llama.compat.streaming);
        assert!(!llama.compat.tools && !llama.compat.models_endpoint);
    }
}
