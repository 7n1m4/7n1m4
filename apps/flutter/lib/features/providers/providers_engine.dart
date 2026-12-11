// SPDX-License-Identifier: GPL-3.0-or-later

import '../../daemon_client/daemon_client.dart';

/// Typed engine wrappers for the providers spine (V-01..V-04, V-08).
///
/// These live here, not in daemon_client.dart, because that file is owned
/// elsewhere this wave. They still go through the public [DaemonClient.call]
/// transport (the only public seam) and promote a failed reply to
/// [DaemonClientException] exactly like the in-file wrappers do. No secret
/// value is ever accepted or returned by these helpers: payloads carry ids
/// only, replies are parsed as the secret-free wire shapes in wire.rs.
extension ProvidersEngineClient on DaemonClient {
  Future<RpcReply> engineCallOk(
    String action, {
    Map<String, dynamic>? payload,
  }) async {
    final reply = await call(action, payload: payload);
    if (!reply.ok) {
      throw DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: reply.error?.message ?? '$action failed.',
        code: reply.error?.code,
      );
    }
    return reply;
  }

  static Map<String, dynamic> _dataMap(RpcReply reply, String action) {
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid $action reply.',
      );
    }
    return data;
  }

  /// `providers.get_instance` (V-01). [instanceId] is the composite tail;
  /// omit it for the legacy row. The reply config is daemon-redacted.
  Future<ProviderInstance> providersGetInstance(
    String providerId, {
    String? instanceId,
  }) async {
    final reply = await engineCallOk(
      'providers.get_instance',
      payload: <String, dynamic>{
        'providerId': providerId,
        if (instanceId != null && instanceId.isNotEmpty)
          'instanceId': instanceId,
      },
    );
    return ProviderInstance.fromJson(_dataMap(reply, 'providers.get_instance'));
  }

  /// `providers.validate` (V-02). Gated daemon-side; the verdict reply is
  /// secret-free by wire type. [config] is an inline overlay (ids/fields
  /// only in this client; never a credential value from the UI form).
  Future<ProviderValidation> providersValidate({
    required String definitionId,
    String? instanceId,
    bool force = false,
  }) async {
    final reply = await engineCallOk(
      'providers.validate',
      payload: <String, dynamic>{
        'definitionId': definitionId,
        if (instanceId != null && instanceId.isNotEmpty)
          'instanceId': instanceId,
        if (force) 'force': true,
      },
    );
    return ProviderValidation.fromJson(_dataMap(reply, 'providers.validate'));
  }

  /// `providers.voices` (V-03). Unknown ids answer an empty list.
  Future<(String provider, List<ProviderVoice>)> providersVoices(
    String providerId,
  ) async {
    final reply = await engineCallOk(
      'providers.voices',
      payload: <String, dynamic>{'providerId': providerId},
    );
    final data = _dataMap(reply, 'providers.voices');
    final raw = data['voices'];
    return (
      (data['provider'] ?? providerId).toString(),
      raw is List
          ? raw
                .whereType<Map<String, dynamic>>()
                .map(ProviderVoice.fromJson)
                .toList(growable: false)
          : const <ProviderVoice>[],
    );
  }

  /// `providers.capabilities` (V-03).
  Future<ProviderCapabilities> providersCapabilities(String providerId) async {
    final reply = await engineCallOk(
      'providers.capabilities',
      payload: <String, dynamic>{'providerId': providerId},
    );
    return ProviderCapabilities.fromJson(
      _dataMap(reply, 'providers.capabilities'),
    );
  }

  /// `providers.voice_designs.list` (V-03, ungated).
  Future<List<VoiceDesign>> providersVoiceDesignsList(String providerId) async {
    final reply = await engineCallOk(
      'providers.voice_designs.list',
      payload: <String, dynamic>{'providerId': providerId},
    );
    final data = _dataMap(reply, 'providers.voice_designs.list');
    final raw = data['designs'];
    return raw is List
        ? raw
              .whereType<Map<String, dynamic>>()
              .map(VoiceDesign.fromJson)
              .toList(growable: false)
        : const <VoiceDesign>[];
  }

  /// `providers.voice_designs.save` (V-03, gated). Returns the stored record.
  Future<VoiceDesign> providersVoiceDesignsSave(
    String providerId,
    Map<String, dynamic> design,
  ) async {
    final reply = await engineCallOk(
      'providers.voice_designs.save',
      payload: <String, dynamic>{'providerId': providerId, 'design': design},
    );
    final data = _dataMap(reply, 'providers.voice_designs.save');
    final saved = data['design'];
    // Never fabricate a saved record from the request payload: a reply
    // without a stored design surfaces as an empty-id design instead.
    return VoiceDesign.fromJson(
      saved is Map<String, dynamic> ? saved : const <String, dynamic>{},
    );
  }

  /// `providers.voice_designs.delete` (V-03, gated).
  Future<bool> providersVoiceDesignsDelete(String providerId, String id) async {
    final reply = await engineCallOk(
      'providers.voice_designs.delete',
      payload: <String, dynamic>{'providerId': providerId, 'id': id},
    );
    final data = _dataMap(reply, 'providers.voice_designs.delete');
    return data['deleted'] == true;
  }

  /// `providers.load_model` (V-04, gated).
  Future<ProviderLifecycle> providersLoadModel(String providerId) async {
    final reply = await engineCallOk(
      'providers.load_model',
      payload: <String, dynamic>{'providerId': providerId},
    );
    return ProviderLifecycle.fromJson(_dataMap(reply, 'providers.load_model'));
  }

  /// `providers.dispose_instance` (V-04, gated).
  Future<ProviderLifecycle> providersDisposeInstance(String providerId) async {
    final reply = await engineCallOk(
      'providers.dispose_instance',
      payload: <String, dynamic>{'providerId': providerId},
    );
    return ProviderLifecycle.fromJson(
      _dataMap(reply, 'providers.dispose_instance'),
    );
  }

  /// `providers.catalog` (V-08).
  Future<ProviderCatalog> providersCatalog() async {
    final reply = await engineCallOk('providers.catalog');
    return ProviderCatalog.fromJson(_dataMap(reply, 'providers.catalog'));
  }

  /// `providers.registry` (V-08). Live-read per call on the daemon; the
  /// add-instance picker fetches it on demand, never on boot.
  Future<ProviderRegistry> providersRegistry() async {
    final reply = await engineCallOk('providers.registry');
    return ProviderRegistry.fromJson(_dataMap(reply, 'providers.registry'));
  }
}

/// One `providers.get_instance` reply (wire shape in wire.rs).
class ProviderInstance {
  const ProviderInstance({
    required this.id,
    required this.kind,
    required this.config,
    required this.enabled,
    required this.updatedAtMs,
    required this.instanceId,
    required this.label,
    required this.isPrimary,
  });

  factory ProviderInstance.fromJson(Map<String, dynamic> json) {
    final updated = json['updatedAt'];
    return ProviderInstance(
      id: (json['id'] ?? '').toString(),
      kind: (json['kind'] ?? '').toString(),
      config: json['config'] is Map<String, dynamic>
          ? json['config'] as Map<String, dynamic>
          : const <String, dynamic>{},
      enabled: json['enabled'] == true,
      updatedAtMs: updated is num ? updated.toInt() : 0,
      instanceId: (json['instanceId'] ?? json['instance_id'] ?? '').toString(),
      label: (json['label'] ?? '').toString(),
      isPrimary: json['isPrimary'] == true || json['is_primary'] == true,
    );
  }

  final String id;
  final String kind;

  /// Secret-redacted stored config (keys only are ever shown by the UI).
  final Map<String, dynamic> config;
  final bool enabled;
  final int updatedAtMs;
  final String instanceId;
  final String label;
  final bool isPrimary;

  String get compositeId => instanceId.isEmpty ? id : '$id:$instanceId';
}

/// One `providers.validate` verdict (V-02). Secret-free by wire type.
class ProviderValidation {
  const ProviderValidation({
    required this.valid,
    required this.reason,
    required this.hasCredentials,
    required this.cached,
  });

  factory ProviderValidation.fromJson(Map<String, dynamic> json) =>
      ProviderValidation(
        valid: json['valid'] == true,
        reason: (json['reason'] ?? '').toString(),
        hasCredentials: json['hasCredentials'] == true,
        cached: json['cached'] == true,
      );

  final bool valid;
  final String reason;
  final bool hasCredentials;
  final bool cached;
}

/// One `providers.voices` row (V-03).
class ProviderVoice {
  const ProviderVoice({
    required this.id,
    required this.name,
    required this.provider,
    this.description,
    this.gender,
    this.compatibleModels = const <String>[],
    this.languages = const <String>[],
  });

  factory ProviderVoice.fromJson(Map<String, dynamic> json) {
    final langs = json['languages'];
    final models = json['compatibleModels'];
    return ProviderVoice(
      id: (json['id'] ?? '').toString(),
      name: (json['name'] ?? '').toString(),
      provider: (json['provider'] ?? '').toString(),
      description: json['description']?.toString(),
      gender: json['gender']?.toString(),
      compatibleModels: models is List
          ? models.map((e) => e.toString()).toList(growable: false)
          : const <String>[],
      languages: langs is List
          ? langs
                .whereType<Map<String, dynamic>>()
                .map((m) => (m['code'] ?? '').toString())
                .where((c) => c.isNotEmpty)
                .toList(growable: false)
          : const <String>[],
    );
  }

  final String id;
  final String name;
  final String provider;
  final String? description;
  final String? gender;
  final List<String> compatibleModels;
  final List<String> languages;
}

/// One `providers.capabilities` projection (V-03). All presence bits only.
class ProviderCapabilities {
  const ProviderCapabilities({
    required this.providerId,
    this.label,
    required this.category,
    this.tasks = const <String>[],
    this.chat = false,
    this.streaming = false,
    this.tools = false,
    this.modelsEndpoint = false,
    this.speechSynthesize = false,
    this.requiresApiKey = false,
    this.baseUrl,
    this.defaultModel,
  });

  factory ProviderCapabilities.fromJson(Map<String, dynamic> json) {
    final tasks = json['tasks'];
    return ProviderCapabilities(
      providerId: (json['providerId'] ?? json['provider_id'] ?? '').toString(),
      label: json['label']?.toString(),
      category: (json['category'] ?? '').toString(),
      tasks: tasks is List
          ? tasks.map((e) => e.toString()).toList(growable: false)
          : const <String>[],
      chat: json['chat'] == true,
      streaming: json['streaming'] == true,
      tools: json['tools'] == true,
      modelsEndpoint: json['modelsEndpoint'] == true,
      speechSynthesize: json['speechSynthesize'] == true,
      requiresApiKey: json['requiresApiKey'] == true,
      baseUrl: json['baseUrl']?.toString(),
      defaultModel: json['defaultModel']?.toString(),
    );
  }

  final String providerId;
  final String? label;
  final String category;
  final List<String> tasks;
  final bool chat;
  final bool streaming;
  final bool tools;
  final bool modelsEndpoint;
  final bool speechSynthesize;
  final bool requiresApiKey;
  final String? baseUrl;
  final String? defaultModel;
}

/// One stored voice design (V-03).
class VoiceDesign {
  const VoiceDesign({
    required this.id,
    required this.name,
    required this.designPrompt,
    this.provider = '',
  });

  factory VoiceDesign.fromJson(Map<String, dynamic> json) => VoiceDesign(
    id: (json['id'] ?? '').toString(),
    name: (json['name'] ?? json['id'] ?? '').toString(),
    designPrompt: (json['designPrompt'] ?? '').toString(),
    provider: (json['provider'] ?? '').toString(),
  );

  final String id;
  final String name;
  final String designPrompt;
  final String provider;
}

/// One `providers.load_model` / `dispose_instance` reply (V-04).
class ProviderLifecycle {
  const ProviderLifecycle({
    required this.providerId,
    required this.loaded,
    required this.note,
  });

  factory ProviderLifecycle.fromJson(Map<String, dynamic> json) =>
      ProviderLifecycle(
        providerId: (json['providerId'] ?? json['provider_id'] ?? '')
            .toString(),
        loaded: json['loaded'] == true,
        note: (json['note'] ?? '').toString(),
      );

  final String providerId;

  /// True only for a daemon-native handle (kokoro-local). Client-side
  /// engines answer false with an honest "runs on device" note.
  final bool loaded;
  final String note;
}

/// One `providers.catalog` reply (V-08). Sections are opaque passthrough.
class ProviderCatalog {
  const ProviderCatalog({
    required this.version,
    this.generatedAt,
    this.tier,
    this.counts = const <String, dynamic>{},
    this.platforms = const <Object?>[],
    this.models = const <Object?>[],
  });

  factory ProviderCatalog.fromJson(Map<String, dynamic> json) {
    final counts = json['counts'];
    List<Object?> section(String key) {
      final raw = json[key];
      return raw is List ? raw.toList(growable: false) : const <Object?>[];
    }

    return ProviderCatalog(
      version: (json['version'] ?? '').toString(),
      generatedAt: json['generatedAt']?.toString(),
      tier: json['tier']?.toString(),
      counts: counts is Map<String, dynamic>
          ? counts
          : const <String, dynamic>{},
      platforms: section('platforms'),
      models: section('models'),
    );
  }

  final String version;
  final String? generatedAt;
  final String? tier;
  final Map<String, dynamic> counts;
  final List<Object?> platforms;
  final List<Object?> models;
}

/// One `providers.registry` reply (V-08). The daemon merges LLM definitions,
/// speech definitions and transcription ids into one untyped array; entries
/// keep only the fields the add-instance picker consumes, and absent fields
/// (per category) stay null/empty instead of being fabricated.
class ProviderRegistry {
  const ProviderRegistry({
    required this.version,
    this.providers = const <ProviderRegistryEntry>[],
  });

  factory ProviderRegistry.fromJson(Map<String, dynamic> json) {
    final raw = json['providers'];
    final version = json['version'];
    return ProviderRegistry(
      version: version is num ? version.toInt() : 0,
      providers: raw is List
          ? raw
                .whereType<Map<String, dynamic>>()
                .map(ProviderRegistryEntry.fromJson)
                .toList(growable: false)
          : const <ProviderRegistryEntry>[],
    );
  }

  final int version;
  final List<ProviderRegistryEntry> providers;
}

/// One merged `providers.registry` row.
class ProviderRegistryEntry {
  const ProviderRegistryEntry({
    required this.id,
    required this.label,
    required this.category,
    this.kind = '',
    this.baseUrl,
    this.defaultModel,
    this.requiresApiKey = false,
    this.credentials = const <ProviderCredentialField>[],
    this.compatNote,
  });

  factory ProviderRegistryEntry.fromJson(Map<String, dynamic> json) {
    final compat = json['compat'];
    final credentials = json['credentials'];
    return ProviderRegistryEntry(
      id: (json['id'] ?? '').toString(),
      label: (json['label'] ?? '').toString(),
      category: (json['category'] ?? '').toString(),
      kind: (json['kind'] ?? '').toString(),
      baseUrl: json['baseUrl']?.toString(),
      defaultModel: json['defaultModel']?.toString(),
      requiresApiKey: json['requiresApiKey'] == true,
      credentials: credentials is List
          ? credentials
                .whereType<Map<String, dynamic>>()
                .map(ProviderCredentialField.fromJson)
                .toList(growable: false)
          : const <ProviderCredentialField>[],
      compatNote: compat is Map<String, dynamic>
          ? compat['note']?.toString()
          : null,
    );
  }

  final String id;
  final String label;

  /// `chat`, `speech` or `transcription` (daemon-merged category).
  final String category;

  /// Save kind for chat definitions; the speech family name for speech rows.
  final String kind;
  final String? baseUrl;
  final String? defaultModel;
  final bool requiresApiKey;
  final List<ProviderCredentialField> credentials;
  final String? compatNote;
}

/// One credential field a `providers.registry` chat definition declares.
class ProviderCredentialField {
  const ProviderCredentialField({
    required this.key,
    required this.label,
    this.secret = false,
    this.required = false,
  });

  factory ProviderCredentialField.fromJson(Map<String, dynamic> json) =>
      ProviderCredentialField(
        key: (json['key'] ?? '').toString(),
        label: (json['label'] ?? '').toString(),
        secret: json['secret'] == true,
        required: json['required'] == true,
      );

  final String key;
  final String label;
  final bool secret;
  final bool required;
}
