// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../daemon_client/daemon_client.dart';
import '../../connection/connection_error.dart';
import '../../ui/loading_placeholder.dart';
import '../../legacy/timestamps.dart';
import 'provider_policy.dart';
import 'providers_engine.dart';
import '../speech/speech_engine_status.dart';

/// Secret-shaped config keys that must never reach the widget tree, even if
/// a buggy daemon echoed them. The daemon already redacts; this is the
/// second line of defence asserted by the UI tests.
bool _isSecretShapedKey(String key) {
  final normalized = key.replaceAll(RegExp(r'[^a-zA-Z0-9]'), '').toLowerCase();
  const substrings = <String>[
    'apikey',
    'authheader',
    'authorization',
    'secret',
    'password',
    'credential',
    'bearer',
  ];
  if (substrings.any(normalized.contains)) return true;
  return normalized.endsWith('token') || normalized.endsWith('key');
}

List<String> _redactedConfigKeys(Map<String, dynamic> config) =>
    config.keys.where((k) => !_isSecretShapedKey(k)).toList()..sort();

/// Drop secret-looking tokens from daemon-supplied human text (reasons,
/// notes) before it reaches the widget tree. Length-bounded so a hostile
/// or buggy reply cannot grow the tree unboundedly.
String _sanitizeDaemonText(String text) {
  final trimmed = text.trim();
  final bounded = trimmed.length > 280
      ? '${trimmed.substring(0, 280)}…'
      : trimmed;
  return bounded.replaceAllMapped(
    RegExp(r'\b(sk-|ghp_|Bearer\s+)\S+', caseSensitive: false),
    (_) => '[redacted]',
  );
}

/// Read-only projection of a provider row. Only allowlisted metadata from
/// `providers.list` reaches the widget tree: credentials never do.
class _ProviderRow {
  const _ProviderRow({
    required this.id,
    required this.kind,
    required this.model,
    required this.baseUrl,
    required this.enabled,
    required this.updatedAt,
    this.instanceId = '',
    this.label = '',
    this.isPrimary = false,
  });

  factory _ProviderRow.fromJson(Map<String, dynamic> json) => _ProviderRow(
    id: (json['id'] ?? '').toString(),
    kind: (json['kind'] ?? '').toString(),
    model: (json['model'] ?? '').toString(),
    baseUrl: (json['baseUrl'] ?? json['base_url'] ?? '').toString(),
    enabled: json['enabled'] == true,
    // This timestamp also identifies the reviewed revision for deletion.
    // Never round a malformed revision into an account we can delete.
    updatedAt: switch (json['updatedAt'] ?? json['updated_at']) {
      int value => parseWireTimestamp(value),
      _ => null,
    },
    instanceId: (json['instanceId'] ?? json['instance_id'] ?? '').toString(),
    label: (json['label'] ?? '').toString(),
    isPrimary: json['isPrimary'] == true || json['is_primary'] == true,
  );

  final String id;
  final String kind;
  final String model;
  final String baseUrl;
  final bool enabled;

  /// The daemon's `ProviderInfo.updatedAt` (ms epoch); null when the reply
  /// carries no usable timestamp.
  final DateTime? updatedAt;
  final String instanceId;
  final String label;
  final bool isPrimary;

  String get exactInstance => instanceId.isEmpty ? '*' : instanceId;
  String get selector => '$id:$exactInstance';
}

class _ModelFavorite {
  const _ModelFavorite({
    required this.id,
    required this.raw,
    required this.provider,
    required this.model,
  });

  factory _ModelFavorite.fromJson(Map<String, dynamic> json) => _ModelFavorite(
    id: (json['id'] ?? '').toString(),
    raw: json,
    provider: (json['provider'] ?? '').toString(),
    model: (json['model'] ?? '').toString(),
  );

  /// The opaque daemon record, kept verbatim so `serverWebSearch`/`options`
  /// survive every round-trip untouched.
  final Map<String, dynamic> raw;
  final String id;
  final String provider;
  final String model;

  String get name => (raw['name'] ?? '').toString();
}

Map<String, dynamic> _favoriteRecord(String provider, String model) =>
    <String, dynamic>{
      'id': DateTime.now().microsecondsSinceEpoch.toString(),
      'name': '$provider (${model.split('/').last})',
      'provider': provider,
      'model': model,
    };

List<_ModelFavorite> _parseFavorites(Object? value) {
  if (value is! List) return const <_ModelFavorite>[];
  final favorites = <_ModelFavorite>[];
  for (final entry in value) {
    if (entry is! Map) continue;
    final record = entry is Map<String, dynamic>
        ? entry
        : Map<String, dynamic>.from(entry);
    final provider = (record['provider'] ?? '').toString();
    final model = (record['model'] ?? '').toString();
    if (provider.isEmpty || model.isEmpty || model == '*') continue;
    favorites.add(_ModelFavorite.fromJson(record));
  }
  return favorites;
}

List<String> _parseDeletedKeys(Object? value) {
  if (value is! List) return const <String>[];
  return value
      .map((entry) => entry.toString())
      .where(
        (key) => key.isNotEmpty && !key.endsWith(':*') && !key.endsWith('::*'),
      )
      .toList();
}

class _ProviderModel {
  const _ProviderModel({required this.id, this.ownedBy});

  factory _ProviderModel.fromJson(Map<String, dynamic> json) => _ProviderModel(
    id: (json['id'] ?? '').toString(),
    ownedBy: json['ownedBy']?.toString() ?? json['owned_by']?.toString(),
  );

  final String id;
  final String? ownedBy;
}

class ProvidersScreen extends StatefulWidget {
  const ProvidersScreen({
    super.key,
    required this.client,
    this.initialProviderId,
  });
  final DaemonClient client;

  /// Provider to select on arrival (the tail of a provider deep link). The
  /// matching row is loaded into the existing edit form, like an Edit tap.
  final String? initialProviderId;

  @override
  State<ProvidersScreen> createState() => _ProvidersScreenState();
}

class _ProvidersScreenState extends State<ProvidersScreen> {
  String _kind = '';
  _ProviderRow? _editing;
  final TextEditingController _id = TextEditingController();
  final TextEditingController _model = TextEditingController();
  final TextEditingController _baseUrl = TextEditingController();
  final TextEditingController _apiKey = TextEditingController();

  List<_ProviderRow> _providers = const <_ProviderRow>[];
  Set<String> _chatSelectors = const <String>{};
  bool _loading = true;
  bool _busy = false;
  bool _enabled = true;
  String? _error;
  String? _status;
  String? _modelsProviderId;
  int _modelsGeneration = 0;
  int _listGeneration = 0;
  late StreamSubscription<DaemonStatus> _statusSub;
  late DaemonStatus _connection;
  int _connectionGeneration = 0;
  Map<String, List<_ProviderModel>> _modelsByProvider = const {};
  bool _modelsLoading = false;
  String? _modelsError;
  bool _initialTargetApplied = false;

  // Daemon-owned selection, mirrored in this widget only as read-only UI
  // state. Writes go through `settings.set` on the daemon, never local storage.
  static const String _activeSection = 'chat-provider';
  static const String _cardsSection = 'cards';
  static const String _favoritesSection = 'model-favorites';
  List<_ModelFavorite> _favorites = const <_ModelFavorite>[];
  List<String> _deletedKeys = const <String>[];
  bool _favoritesSaving = false;
  String _activeProvider = '';
  String _activeModel = '';
  String? _activeProviderId;
  String? _activeModelId;
  bool _activeSaving = false;
  // Engine spine (V-01..V-04, V-08), keyed by composite provider:instance.
  bool _engineLoading = false;
  String? _engineError;
  Map<String, ProviderInstance> _instances = const {};
  Map<String, ProviderValidation> _validations = const {};
  Map<String, ProviderCapabilities> _capabilities = const {};
  Map<String, bool> _loaded = const {};
  Map<String, String> _lifecycleNotes = const {};
  Map<String, List<ProviderVoice>> _voices = const {};
  Map<String, List<VoiceDesign>> _designs = const {};
  bool _catalogLoading = false;
  String? _catalogError;
  String? _catalogVersion;
  Map<String, dynamic> _catalogCounts = const {};
  List<Object?> _catalogPlatforms = const <Object?>[];
  List<Object?> _catalogModels = const <Object?>[];
  bool _catalogExpanded = false;
  bool _registryLoading = false;
  String? _registryError;
  List<ProviderRegistryEntry> _registryDefinitions =
      const <ProviderRegistryEntry>[];
  ProviderRegistryEntry? _selectedDefinition;
  String? _expandedProviderKey;

  String _rowKey(_ProviderRow row) =>
      row.instanceId.isEmpty ? row.id : '${row.id}:${row.instanceId}';

  /// Required credential labels for the picked definition, shown as a hint
  /// above the form fields. The form collects the single write-only API key;
  /// definitions needing more credentials surface what they need here.
  String? get _selectedCredentialsHint {
    final selected = _selectedDefinition;
    if (selected == null || selected.credentials.isEmpty) return null;
    final labels = selected.credentials
        .map((field) => field.label.isEmpty ? field.key : field.label)
        .join(', ');
    return _sanitizeDaemonText('Credentials: $labels');
  }

  @override
  void initState() {
    super.initState();
    _watchConnection();
    _load();
  }

  void _watchConnection() {
    _connection = widget.client.snapshot;
    _statusSub = widget.client.statusStream.listen((next) {
      final previous = _connection;
      _connection = next;
      if (previous.isConnected &&
          (!next.isConnected || next.host != previous.host)) {
        setState(_expireReviews);
      }
    });
  }

  // A new connection can serve another profile with identical IDs and
  // timestamps. Only an explicit refresh can supply rows to review again.
  void _expireReviews() {
    ++_connectionGeneration;
    ++_listGeneration;
    _resetModelRequest();
    _providers = const [];
    _chatSelectors = const {};
    _loading = false;
    _busy = false;
    _clearForm();
    _error = 'Connection changed. Refresh providers and review the account again.';
  }

  @override
  void didUpdateWidget(ProvidersScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.client != oldWidget.client) {
      _statusSub.cancel();
      _expireReviews();
      _watchConnection();
    }
  }

  @override
  void dispose() {
    _statusSub.cancel();
    _id.dispose();
    _model.dispose();
    _baseUrl.dispose();
    _apiKey.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final generation = ++_listGeneration;
    setState(() => _error = null);
    try {
      final providers = await widget.client.providersList();
      if (!mounted || generation != _listGeneration) return;
      final rows = <_ProviderRow>[];
      for (final item in providers.where(isChatAccount)) {
        rows.add(_ProviderRow.fromJson(item));
      }
      // A bare family follows its primary, not an arbitrary enabled sibling.
      // Explicit named selections must keep their exact account identity.
      // Include unsupported primaries in this check: filtering one out must
      // not make a surviving default account take over its selection.
      final primaryFamilies = {
        for (final row in providers)
          if (row['isPrimary'] == true || row['is_primary'] == true) row['id'],
      };
      final selectors = <String>{
        for (final row in rows)
          if (row.enabled) ...[
            // The daemon may omit a retired primary entirely. Always offer
            // the exact default, distinct from a bare lookup that can fail.
            row.selector,
            if (row.isPrimary ||
                (row.instanceId.isEmpty && !primaryFamilies.contains(row.id)))
              row.id,
          ],
      };
      // F-14 host leg: read the daemon-owned chat-provider selection through
      // the typed wrapper only. No raw `client.call`, no local decoding.
      final active = await widget.client.settingsGet(_activeSection);
      if (!mounted || generation != _listGeneration) return;
      // Favorites are fail-soft: a missing/malformed section or a down daemon
      // leg here must not block the providers list from rendering.
      Map<String, dynamic> favoritesBlob = const <String, dynamic>{};
      try {
        favoritesBlob = await widget.client.settingsGet(_favoritesSection);
      } on Object {
        favoritesBlob = const <String, dynamic>{};
      }
      if (mounted && generation == _listGeneration) {
        setState(() {
          _providers = rows;
          _chatSelectors = selectors;
          _expandedProviderKey = null;
          _engineError = null;
          _instances = const {};
          _validations = const {};
          _capabilities = const {};
          _voices = const {};
          _designs = const {};
          _loaded = const {};
          _lifecycleNotes = const {};
          _modelsByProvider = const {};
          _resetModelRequest();
          _activeProvider = (active['activeProvider'] ?? '').toString();
          _activeModel = (active['activeModel'] ?? '').toString();
          _activeProviderId = _activeProvider.isEmpty ? null : _activeProvider;
          _activeModelId = _activeModel.isEmpty ? null : _activeModel;
          _favorites = _parseFavorites(favoritesBlob['favorites']);
          _deletedKeys = _parseDeletedKeys(favoritesBlob['deletedKeys']);
        });
        if (_canSelect(_activeProvider)) _loadActiveModels(_activeProvider);
        final target = widget.initialProviderId;
        if (!_initialTargetApplied && target != null && target.isNotEmpty) {
          for (final row in rows) {
            if (row.selector == target ||
                (row.id == target &&
                    (row.isPrimary ||
                        (row.instanceId.isEmpty &&
                            !primaryFamilies.contains(row.id))))) {
              _edit(row);
              _initialTargetApplied = true;
              break;
            }
          }
        }
      }
    } catch (e) {
      if (mounted && generation == _listGeneration) {
        setState(() {
          _error = userSafeConnectionError(e, context: 'providers.list:');
          _status = null;
        });
      }
    } finally {
      if (mounted && generation == _listGeneration) {
        setState(() => _loading = false);
      }
    }
  }

  /// Run a mutation through its typed wrapper, surface a sanitized error on
  /// failure, then refresh the list. [onSuccess] receives the wrapper's typed
  /// result (a saved id or a deleted flag).
  Future<void> _mutate(
    String context,
    Future<Object?> Function() action,
    void Function(Object? data) onSuccess,
  ) async {
    // Debounce: a second mutation while one is in flight is dropped, so a
    // double-tap on Save cannot double-write the same row.
    if (_busy) return;
    final generation = _connectionGeneration;
    bool current() => mounted && generation == _connectionGeneration;
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final data = await action();
      if (!current()) return;
      // providers.delete can succeed as an RPC without removing a row.
      if (data == false) {
        _providerUnavailable();
        return;
      }
      setState(() => onSuccess(data));
      await _load();
    } catch (e) {
      if (current()) {
        setState(() => _error = userSafeConnectionError(e, context: context));
      }
    } finally {
      if (current()) setState(() => _busy = false);
    }
  }

  Future<void> _save() async {
    final id = _id.text.trim();
    final kind = _kind;
    if (id.isEmpty || kind.isEmpty) {
      setState(() {
        _error = 'Provider id and kind are required.';
        _status = null;
      });
      return;
    }
    final editing = _editing;
    if (!supportsChatAccount(id, kind) || (editing != null && id != editing.id)) {
      setState(() {
        _error = 'Choose a local or OpenAI-compatible provider.';
        _status = null;
      });
      return;
    }
    final payload = <String, dynamic>{
      'id': id,
      if (editing != null) 'instanceId': editing.exactInstance,
      'kind': kind,
      'model': _model.text.trim(),
      if (editing == null || _baseUrl.text != editing.baseUrl)
        'baseUrl': _baseUrl.text.trim(),
      'enabled': _enabled,
    };
    // Write-only: never prefill this field from a list reply, never echo it.
    // The daemon keeps a stored credential unless rotation is opted into,
    // so only a typed key rotates.
    if (_apiKey.text.isNotEmpty) {
      payload['apiKey'] = _apiKey.text;
      payload['rotateSecrets'] = true;
    }
    await _mutate(
      'providers.save:',
      () async {
        final savedId = await widget.client.providersSave(payload);
        // A save that the daemon cannot resolve into a usable model is not a
        // success: surface the validation error rather than an optimistic
        // 'Saved' message on top of a broken row.
        if (payload['enabled'] == true) {
          await widget.client.providersModels(
            '$savedId:${editing?.exactInstance ?? '*'}',
          );
        }
        return savedId;
      },
      (data) {
        final savedId = data?.toString() ?? id;
        _status = 'Saved provider $savedId';
        _apiKey.clear();
      },
    );
  }

  void _providerUnavailable() {
    setState(() {
      _error = 'That provider is unavailable.';
      _status = null;
    });
  }

  Future<void> _delete() async {
    final id = _id.text.trim();
    if (id.isEmpty) {
      setState(() {
        _error = 'Provider id is required.';
        _status = null;
      });
      return;
    }
    final editing = _editing;
    if (editing == null || id != editing.id) {
      _providerUnavailable();
      return;
    }
    await _deleteInstance(editing, fromEditor: true);
  }

  /// Partial update: the daemon keeps stored credentials when a save omits
  /// them, so toggling enabled must never send a (possibly empty) key.
  /// It omits `rotateSecrets` too, so a toggle never rotates the stored credential.
  Future<void> _setEnabled(_ProviderRow row, bool enabled) async {
    await _mutate(
      'providers.save:',
      () => widget.client.providersSave(<String, dynamic>{
        'id': row.id,
        'instanceId': row.exactInstance,
        'kind': row.kind,
        'enabled': enabled,
      }),
      (_) {
        _status = '${enabled ? 'Enabled' : 'Disabled'} provider ${row.id}';
      },
    );
  }

  Future<void> _setPrimary(_ProviderRow row) async {
    await _mutate(
      'providers.save:',
      () => widget.client.providersSave(<String, dynamic>{
        'id': row.id,
        'instanceId': row.exactInstance,
        'setPrimary': true,
      }),
      (_) {
        _status =
            'Set primary instance ${row.instanceId.isEmpty ? row.id : row.instanceId}';
      },
    );
  }

  Future<void> _deleteInstance(_ProviderRow row, {bool fromEditor = false}) async {
    final revision = row.updatedAt?.millisecondsSinceEpoch;
    // A refresh can replace the row while the confirmation is open. Never
    // transfer approval to a new row, even one with the same name and ID.
    bool current() {
      final status = widget.client.snapshot;
      return status.isConnected &&
          status.host == _connection.host &&
          _providers.contains(row) &&
          (!fromEditor || (_editing == row && _id.text.trim() == row.id));
    }
    if (revision == null || !current()) {
      _providerUnavailable();
      return;
    }
    setState(() {
      _error = null;
      _status = null;
    });
    final target = row.label.isEmpty
        ? row.selector
        : '${_sanitizeDaemonText(row.label)} (${row.selector})';
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('Delete instance?'),
        content: Text('Delete instance $target? This cannot be undone.'),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    if (!current()) {
      _providerUnavailable();
      return;
    }
    await _mutate(
      'providers.delete:',
      () => widget.client.providersDelete(
        row.id,
        instanceId: row.exactInstance,
        expectedUpdatedAt: revision,
      ),
      (_) {
        if (_editing?.selector == row.selector) _clearForm();
        _status = fromEditor
            ? 'Deleted provider ${row.selector}'
            : 'Deleted instance ${row.selector}';
      },
    );
  }

  Future<void> _addInstance(_ProviderRow row) async {
    final controller = TextEditingController();
    final label = await showDialog<String>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('Add instance'),
        content: TextField(
          controller: controller,
          decoration: const InputDecoration(labelText: 'Label'),
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(controller.text.trim()),
            child: const Text('Add'),
          ),
        ],
      ),
    );
    WidgetsBinding.instance.addPostFrameCallback((_) => controller.dispose());
    if (label == null || label.isEmpty || !mounted) return;
    final instanceId = DateTime.now().microsecondsSinceEpoch.toString();
    await _mutate(
      'providers.save:',
      () => widget.client.providersSave(<String, dynamic>{
        'id': row.id,
        'kind': row.kind,
        'instanceId': instanceId,
        'label': label,
        'enabled': true,
      }),
      (_) {
        _status = 'Added instance $label';
      },
    );
  }

  void _resetModelRequest() {
    ++_modelsGeneration;
    _modelsLoading = false;
    _modelsProviderId = null;
    _modelsError = null;
  }

  bool _canSelect(String? id) => _chatSelectors.contains(id);

  bool get _selectionUnavailable =>
      _activeProviderId != null && !_canSelect(_activeProviderId);

  void _onActiveProviderChanged(String? id) {
    if (id != null && !_canSelect(id)) return;
    setState(() {
      _activeProviderId = id;
      _activeModelId = null;
      if (id == null) _resetModelRequest();
    });
    if (id != null) _loadActiveModels(id);
  }

  Future<void> _loadActiveModels(String id) async {
    final generation = ++_modelsGeneration;
    bool current() => mounted && generation == _modelsGeneration;
    setState(() {
      _modelsLoading = true;
      _modelsError = null;
      _modelsProviderId = id;
    });
    try {
      final (_, modelsReply) = await widget.client.providersModels(id);
      if (current()) {
        setState(() {
          _modelsByProvider = <String, List<_ProviderModel>>{
            ..._modelsByProvider,
            id: modelsReply.map(_ProviderModel.fromJson).toList(),
          };
        });
      }
    } catch (e) {
      if (current()) {
        setState(
          () => _modelsError = userSafeConnectionError(
            e,
            context: 'providers.models:',
          ),
        );
      }
    } finally {
      if (current()) setState(() => _modelsLoading = false);
    }
  }

  Future<void> _saveActiveSelection() async {
    if (_selectionUnavailable) return;
    final providerId = _activeProviderId ?? '';
    final model = _activeModelId ?? '';
    setState(() {
      _busy = true;
      _activeSaving = true;
      _error = null;
      _status = null;
    });
    try {
      final ok = await widget.client.settingsSet(
        _activeSection,
        <String, dynamic>{'activeProvider': providerId, 'activeModel': model},
      );
      if (ok) {
        // Deleted TS `provider-model-browser.vue:90-107` also stamped the selection
        // onto the active card (`extensions.airi.modules.consciousness`).
        await _writeActiveCardConsciousness(providerId, model);
        // Favorites are saved explicitly via "Save current selection as
        // favorite" below, not silently here: this path stays selection-only
        // (plus the fail-soft card stamp above), matching the R-064 slice.
      }
      if (mounted) {
        setState(() {
          if (ok) {
            _activeProvider = providerId;
            _activeModel = model;
            _status = providerId.isEmpty
                ? 'Cleared chat provider selection'
                : 'Chat provider: $providerId${model.isEmpty ? '' : ' · $model'}';
          } else {
            _error = 'Could not save the active chat provider.';
          }
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(e, context: 'settings.set:'),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(e, context: 'settings.set:'),
        );
      }
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
          _activeSaving = false;
        });
      }
    }
  }

  /// Upsert `{provider, model}` into the daemon `model-favorites` section,
  /// mirroring the deleted TS `provider-model-browser.vue:74-88`: an existing pair keeps its
  /// id and opaque fields, only the display name refreshes; a new pair gets
  /// `{id, name: "<Provider> (<model>)"}` and its tombstones are dropped.
  /// Do not overwrite unrelated favorites when the current set is unreadable.
  Future<bool> _upsertFavorite(String providerId, String model) async {
    if (providerId.isEmpty || model.isEmpty || model == '*') return false;
    try {
      final blob = await widget.client.settingsGet(_favoritesSection);
      final favorites = _parseFavorites(blob['favorites']);
      final deletedKeys = _parseDeletedKeys(blob['deletedKeys']);
      final nextDeleted = deletedKeys
          .where(
            (key) =>
                key != '$providerId::$model' && key != '$providerId:$model',
          )
          .toList();
      final records = favorites.map((fav) => fav.raw).toList();
      final index = favorites.indexWhere(
        (fav) => fav.provider == providerId && fav.model == model,
      );
      if (index >= 0) {
        records[index] = <String, dynamic>{
          ...records[index],
          'name': '$providerId (${model.split('/').last})',
        };
      } else {
        records.add(_favoriteRecord(providerId, model));
      }
      final ok = await widget.client.settingsSet(
        _favoritesSection,
        <String, dynamic>{'favorites': records, 'deletedKeys': nextDeleted},
      );
      if (ok && mounted) {
        setState(() {
          _favorites = _parseFavorites(records);
          _deletedKeys = nextDeleted;
        });
      }
      return ok;
    } on Object {
      return false;
    }
  }

  /// Explicit "save current selection as favorite" action. A failure here is
  /// surfaced so the user knows the favorite did not stick; the screen stays
  /// usable either way.
  Future<void> _saveCurrentAsFavorite() async {
    final providerId = _activeProviderId ?? '';
    final model = _activeModelId ?? '';
    if (!_canSelect(providerId) || model.isEmpty) {
      setState(() {
        _error = 'Pick a provider and model first.';
        _status = null;
      });
      return;
    }
    setState(() {
      _favoritesSaving = true;
      _error = null;
      _status = null;
    });
    try {
      final ok = await _upsertFavorite(providerId, model);
      if (mounted) {
        setState(() {
          if (ok) {
            _status = 'Favorite saved: $providerId (${model.split('/').last})';
          } else {
            _error = 'Could not save the favorite.';
          }
        });
      }
    } finally {
      if (mounted) setState(() => _favoritesSaving = false);
    }
  }

  /// Delete one favorite row. Removes the record and appends both tombstone
  /// forms (`provider::model` and legacy `provider:model`), deduped, mirroring
  /// the deleted TS `BrainModelPicker.vue:145-157`. Fail-soft on the daemon leg: if the write
  /// throws, the row stays listed and an error is surfaced.
  Future<void> _deleteFavorite(_ModelFavorite favorite) async {
    if (_favoritesSaving) return;
    setState(() {
      _favoritesSaving = true;
      _error = null;
      _status = null;
    });
    try {
      final records = _favorites
          .where((fav) => fav.id != favorite.id)
          .map((fav) => fav.raw)
          .toList();
      final deletedKeys = List<String>.from(_deletedKeys);
      for (final key in <String>[
        '${favorite.provider}::${favorite.model}',
        '${favorite.provider}:${favorite.model}',
      ]) {
        if (!deletedKeys.contains(key)) deletedKeys.add(key);
      }
      final ok = await widget.client.settingsSet(
        _favoritesSection,
        <String, dynamic>{'favorites': records, 'deletedKeys': deletedKeys},
      );
      if (!mounted) return;
      setState(() {
        if (ok) {
          _favorites = _parseFavorites(records);
          _deletedKeys = deletedKeys;
          _status = 'Deleted favorite ${favorite.provider}';
        } else {
          _error = 'Could not delete the favorite.';
        }
      });
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(e, context: 'settings.set:'),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(e, context: 'settings.set:'),
        );
      }
    } finally {
      if (mounted) setState(() => _favoritesSaving = false);
    }
  }

  /// Apply a favorite through the same save path as `Use for chat`:
  /// `settings.set` on `chat-provider` plus the fail-soft card consciousness
  /// stamp. Tapping a row only stages the selection; the caller presses apply.
  void _stageFavorite(_ModelFavorite favorite) {
    if (!_canSelect(favorite.provider)) return;
    setState(() {
      _activeProviderId = favorite.provider;
      _activeModelId = favorite.model;
    });
    _loadActiveModels(favorite.provider);
  }

  /// Stamp `extensions.airi.modules.consciousness` on the active card
  /// (`settings/cards.activeCardId`), mirroring
  /// the deleted TS `provider-model-browser.vue:92-106`. Whole-document spread: sibling
  /// keys survive, both root and nested `data` mirrors are updated (the
  /// `withCardActiveField` / starter-card convention). Fail-soft: the
  /// settings save already landed, so any failure here is swallowed and
  /// never turns a successful save into an error. No active card or a
  /// cleared selection is a no-op.
  Future<void> _writeActiveCardConsciousness(
    String providerId,
    String model,
  ) async {
    if (providerId.isEmpty) return;
    try {
      final cards = await widget.client.settingsGet(_cardsSection);
      final rawId = cards['activeCardId'] ?? cards['active_card_id'];
      if (rawId is! String || rawId.isEmpty) return;
      final card = await widget.client.cardsGet(rawId);
      if (card == null) return;
      await widget.client.cardsUpdate(
        id: rawId,
        name: null,
        document: _withCardConsciousness(card, providerId, model),
      );
    } on Object {
      // Best-effort stamp: the settings save above already landed.
    }
  }

  /// Merge `consciousness: {provider, model}` into
  /// `extensions.airi.modules` in every envelope present (root and
  /// nested `data`), preserving all sibling keys verbatim.
  Map<String, dynamic> _withCardConsciousness(
    Map<String, dynamic> card,
    String providerId,
    String model,
  ) {
    Map<String, dynamic> asMap(Object? value) => value is Map<String, dynamic>
        ? value
        : value is Map
        ? Map<String, dynamic>.from(value)
        : const <String, dynamic>{};
    Map<String, dynamic> stamp(Map<String, dynamic> entry) {
      final extensions = asMap(entry['extensions']);
      final airi = asMap(extensions['airi']);
      final modules = asMap(airi['modules']);
      final consciousness = asMap(modules['consciousness']);
      return <String, dynamic>{
        ...entry,
        'extensions': <String, dynamic>{
          ...extensions,
          'airi': <String, dynamic>{
            ...airi,
            'modules': <String, dynamic>{
              ...modules,
              'consciousness': <String, dynamic>{
                ...consciousness,
                'provider': providerId,
                'model': model,
              },
            },
          },
        },
      };
    }

    final updated = stamp(card);
    final data = card['data'];
    if (data is Map) {
      updated['data'] = stamp(asMap(data));
    }
    return updated;
  }

  void _clearForm() {
    _id.clear();
    _editing = null;
    _kind = '';
    _selectedDefinition = null;
    _model.clear();
    _baseUrl.clear();
    _apiKey.clear();
    _enabled = true;
  }

  void _edit(_ProviderRow row) {
    setState(() {
      _editing = row;
      _id.text = row.id;
      _kind = row.kind;
      _selectedDefinition = null;
      _model.text = row.model;
      _baseUrl.text = row.baseUrl;
      _apiKey.clear();
      _enabled = row.enabled;
      _error = null;
      _status = null;
    });
  }

  Future<void> _loadEngineDetail(_ProviderRow row) async {
    final key = _rowKey(row);
    bool current() => mounted && _providers.contains(row);
    setState(() {
      _engineLoading = true;
      _engineError = null;
      _expandedProviderKey = key;
    });
    try {
      // Detail, capabilities, voices and designs load together; one failing
      // leg does not hide the others, and get_instance is the detail source.
      ProviderInstance? instance;
      ProviderCapabilities? capabilities;
      List<ProviderVoice> voices = const <ProviderVoice>[];
      List<VoiceDesign> designs = const <VoiceDesign>[];
      try {
        instance = await widget.client.providersGetInstance(
          row.id,
          instanceId: row.exactInstance,
        );
      } on DaemonClientException catch (e) {
        if (current()) {
          setState(
            () => _engineError = userSafeConnectionError(
              e,
              context: 'providers.get_instance:',
            ),
          );
        }
      }
      try {
        capabilities = await widget.client.providersCapabilities(row.id);
      } on DaemonClientException catch (e) {
        if (current()) {
          setState(
            () => _engineError = userSafeConnectionError(
              e,
              context: 'providers.capabilities:',
            ),
          );
        }
      }
      try {
        final (_, v) = await widget.client.providersVoices(row.id);
        voices = v;
        designs = await widget.client.providersVoiceDesignsList(row.id);
      } on DaemonClientException catch (e) {
        if (current()) {
          setState(
            () => _engineError = userSafeConnectionError(
              e,
              context: 'providers.voices:',
            ),
          );
        }
      }
      if (current()) {
        setState(() {
          if (instance != null) {
            _instances = <String, ProviderInstance>{
              ..._instances,
              key: instance,
            };
          }
          if (capabilities != null) {
            _capabilities = <String, ProviderCapabilities>{
              ..._capabilities,
              key: capabilities,
            };
          }
          _voices = <String, List<ProviderVoice>>{..._voices, key: voices};
          _designs = <String, List<VoiceDesign>>{..._designs, key: designs};
        });
      }
    } catch (e) {
      if (current()) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: 'providers.get_instance:',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _engineLoading = false);
    }
  }

  Future<void> _validate(_ProviderRow row) async {
    final key = _rowKey(row);
    setState(() {
      _engineLoading = true;
      _expandedProviderKey = key;
    });
    try {
      final verdict = await widget.client.providersValidate(
        definitionId: row.id,
        instanceId: row.exactInstance,
      );
      if (mounted && _providers.contains(row)) {
        setState(() {
          _validations = <String, ProviderValidation>{
            ..._validations,
            key: verdict,
          };
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: 'providers.validate:',
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: 'providers.validate:',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _engineLoading = false);
    }
  }

  Future<void> _loadLifecycle(_ProviderRow row, bool load) async {
    final key = _rowKey(row);
    setState(() {
      _engineLoading = true;
      _expandedProviderKey = key;
    });
    try {
      final reply = load
          ? await widget.client.providersLoadModel(row.id)
          : await widget.client.providersDisposeInstance(row.id);
      if (mounted && _providers.contains(row)) {
        setState(() {
          _loaded = <String, bool>{..._loaded, key: reply.loaded};
          _lifecycleNotes = <String, String>{
            ..._lifecycleNotes,
            key: reply.note,
          };
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: load
                ? 'providers.load_model:'
                : 'providers.dispose_instance:',
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: load
                ? 'providers.load_model:'
                : 'providers.dispose_instance:',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _engineLoading = false);
    }
  }

  Future<void> _saveVoiceDesign(_ProviderRow row) async {
    final key = _rowKey(row);
    final nameController = TextEditingController();
    final promptController = TextEditingController();
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('New voice design'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            TextField(
              controller: nameController,
              decoration: const InputDecoration(labelText: 'Name'),
            ),
            TextField(
              controller: promptController,
              decoration: const InputDecoration(labelText: 'Design prompt'),
            ),
          ],
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Save design'),
          ),
        ],
      ),
    );
    final name = nameController.text.trim();
    final prompt = promptController.text.trim();
    // The dialog's exit animation still references the fields; dispose on
    // the next frame, after they have left the tree.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      nameController.dispose();
      promptController.dispose();
    });
    if (confirmed != true || name.isEmpty || prompt.isEmpty || !mounted) return;
    setState(() => _engineLoading = true);
    try {
      // Daemon persists the record verbatim and requires a content-derived
      // id; derive a stable one from the prompt bytes (no crypto import).
      var hash = 0;
      for (final unit in prompt.codeUnits) {
        hash = (hash * 31 + unit) & 0x7fffffff;
      }
      final id = 'ming-design-${hash.toRadixString(16).padLeft(8, '0')}';
      final saved = await widget.client.providersVoiceDesignsSave(
        row.id,
        <String, dynamic>{'id': id, 'name': name, 'designPrompt': prompt},
      );
      if (mounted) {
        setState(() {
          final existing = _designs[key] ?? const <VoiceDesign>[];
          _designs = <String, List<VoiceDesign>>{
            ..._designs,
            key: <VoiceDesign>[...existing, saved],
          };
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: 'providers.voice_designs.save:',
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: 'providers.voice_designs.save:',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _engineLoading = false);
    }
  }

  Future<void> _deleteVoiceDesign(_ProviderRow row, VoiceDesign design) async {
    final key = _rowKey(row);
    setState(() => _engineLoading = true);
    try {
      await widget.client.providersVoiceDesignsDelete(row.id, design.id);
      if (mounted) {
        setState(() {
          final existing = _designs[key] ?? const <VoiceDesign>[];
          _designs = <String, List<VoiceDesign>>{
            ..._designs,
            key: existing.where((d) => d.id != design.id).toList(),
          };
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: 'providers.voice_designs.delete:',
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _engineError = userSafeConnectionError(
            e,
            context: 'providers.voice_designs.delete:',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _engineLoading = false);
    }
  }

  Future<void> _loadCatalog() async {
    setState(() {
      _catalogLoading = true;
      _catalogError = null;
      _catalogExpanded = true;
    });
    try {
      final catalog = await widget.client.providersCatalog();
      if (mounted) {
        setState(() {
          _catalogVersion = catalog.version;
          _catalogCounts = catalog.counts;
          _catalogPlatforms = catalog.platforms;
          _catalogModels = catalog.models;
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () => _catalogError = userSafeConnectionError(
            e,
            context: 'providers.catalog:',
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _catalogError = userSafeConnectionError(
            e,
            context: 'providers.catalog:',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _catalogLoading = false);
    }
  }

  /// Fetch the daemon's provider definitions for the add-instance picker.
  /// Runs only when the user opens the picker — never on boot (a boot fetch
  /// would have no consumer until the form is used).
  Future<void> _loadRegistry() async {
    setState(() {
      _registryLoading = true;
      _registryError = null;
    });
    try {
      final registry = await widget.client.providersRegistry();
      if (mounted) {
        setState(() {
          // Only chat definitions create instances through this form; the
          // merged speech/transcription rows are configured on their own
          // surfaces and cannot be saved as provider instances here.
          final definitions = registry.providers
              .where(
                (entry) => entry.category == 'chat' &&
                    supportsChatAccount(entry.id, entry.kind),
              )
              .toList(growable: false);
          _registryDefinitions = definitions;
          if (_selectedDefinition != null &&
              !definitions.any(
                (entry) => entry.id == _selectedDefinition!.id,
              )) {
            _selectedDefinition = null;
          }
          if (definitions.isEmpty) {
            _registryError = 'No provider definitions available.';
          }
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () => _registryError = userSafeConnectionError(
            e,
            context: 'providers.registry:',
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _registryError = userSafeConnectionError(
            e,
            context: 'providers.registry:',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _registryLoading = false);
    }
  }

  /// Populate the form from a picked definition: id, save kind and base URL
  /// follow the definition; the credential fields stay below for the user.
  void _applyDefinition(ProviderRegistryEntry definition) {
    setState(() {
      if (_editing != null) _clearForm();
      _selectedDefinition = definition;
      _kind = definition.kind;
      // Prefill the id from the definition, but never clobber an id the
      // user already typed; the base URL is a definition default and is
      // re-applied on every pick.
      if (_id.text.trim().isEmpty) _id.text = definition.id;
      _baseUrl.text = definition.baseUrl ?? '';
    });
  }

  bool _rowExpanded(_ProviderRow row) => _expandedProviderKey == _rowKey(row);

  Widget _buildEngineDetail(_ProviderRow row, ColorScheme colorScheme) {
    final key = _rowKey(row);
    final instance = _instances[key];
    final validation = _validations[key];
    final capabilities = _capabilities[key];
    final voices = _voices[key] ?? const <ProviderVoice>[];
    final designs = _designs[key] ?? const <VoiceDesign>[];
    final loaded = _loaded[key];
    final note = _lifecycleNotes[key];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        if (instance != null) ...<Widget>[
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: Text('instance ${instance.compositeId}'),
          ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: Text(
              '${instance.kind} · ${instance.enabled ? 'enabled' : 'disabled'}'
              '${instance.isPrimary ? ' · primary' : ''}',
            ),
          ),
          if (_redactedConfigKeys(instance.config).isNotEmpty)
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: Text(
                'config keys: ${_redactedConfigKeys(instance.config).join(', ')}',
              ),
            ),
        ],
        if (capabilities != null)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: Text(
              'category ${capabilities.category}'
              '${capabilities.label == null || capabilities.label!.isEmpty ? '' : ' · ${capabilities.label}'}'
              ' · speech ${capabilities.speechSynthesize ? 'admitted' : 'not admitted'}'
              '${capabilities.requiresApiKey ? ' · needs API key' : ''}',
            ),
          ),
        if (validation != null)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: Text(
              validation.valid
                  ? 'Validation: valid${validation.cached ? ' (cached)' : ''}'
                  : 'Validation: invalid — ${_sanitizeDaemonText(validation.reason)}',
              style: validation.valid
                  ? null
                  : TextStyle(color: colorScheme.error),
            ),
          ),
        if (loaded != null)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: Text(
              'Engine: ${EngineLifecycleStatus(providerId: row.id, loaded: loaded, note: note ?? '').label}',
            ),
          ),
        if (note != null && note.isNotEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: Text(_sanitizeDaemonText(note)),
          ),
        for (final voice in voices)
          ListTile(
            key: Key('voice-${voice.id}'),
            title: Text(voice.name.isEmpty ? voice.id : voice.name),
            subtitle: Text(
              <String>[
                voice.id,
                if (voice.gender != null && voice.gender!.isNotEmpty)
                  voice.gender!,
                if (voice.languages.isNotEmpty) voice.languages.join(', '),
                if (voice.description != null && voice.description!.isNotEmpty)
                  voice.description!,
              ].join(' · '),
            ),
          ),
        if (voices.isEmpty && _voices.containsKey(key))
          const Padding(
            padding: EdgeInsets.symmetric(horizontal: 16),
            child: Text('No voices for this provider'),
          ),
        for (final design in designs)
          ListTile(
            key: Key('design-${design.id}'),
            title: Text(design.name),
            subtitle: Text(design.designPrompt),
            trailing: TextButton(
              key: Key('delete-design-${design.id}'),
              onPressed: _engineLoading
                  ? null
                  : () => _deleteVoiceDesign(row, design),
              child: const Text('Delete design'),
            ),
          ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final colorScheme = Theme.of(context).colorScheme;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Providers'),
        actions: <Widget>[
          IconButton(
            icon: const Icon(Icons.refresh),
            tooltip: 'Refresh',
            onPressed: _busy ? null : _load,
          ),
        ],
      ),
      body: _loading
          ? LoadingPlaceholder(
              child: ListView(
                padding: const EdgeInsets.all(16),
                children: <Widget>[
                  for (final height in <double>[320, 180, 96, 96])
                    Padding(
                      padding: const EdgeInsets.only(bottom: 8),
                      child: DecoratedBox(
                        decoration: BoxDecoration(
                          color: colorScheme.onSurface.withValues(alpha: 0.08),
                          borderRadius: BorderRadius.circular(12),
                        ),
                        child: SizedBox(height: height, width: double.infinity),
                      ),
                    ),
                ],
              ),
            )
          : RefreshIndicator(
              onRefresh: _load,
              child: ListView(
                padding: const EdgeInsets.all(16),
                children: <Widget>[
                  if (_error != null)
                    Text(_error!, style: TextStyle(color: colorScheme.error)),
                  if (_status != null) Text(_status!),
                  if (_engineError != null)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 8),
                      child: Text(
                        _engineError!,
                        style: TextStyle(color: colorScheme.error),
                      ),
                    ),
                  if (_engineLoading)
                    const Padding(
                      padding: EdgeInsets.only(bottom: 8),
                      child: LinearProgressIndicator(),
                    ),
                  Card(
                    child: Padding(
                      padding: const EdgeInsets.all(12),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: <Widget>[
                          if (_editing case final row?)
                            ListTile(
                              title: Text('Editing ${row.selector}'),
                              trailing: TextButton(
                                onPressed: _busy ? null : () => setState(_clearForm),
                                child: const Text('New account'),
                              ),
                            ),
                          TextField(
                            controller: _id,
                            decoration: const InputDecoration(
                              labelText: 'Provider ID',
                            ),
                          ),
                          OutlinedButton(
                            onPressed: _registryLoading ? null : _loadRegistry,
                            child: const Text('Browse definitions'),
                          ),
                          if (_registryLoading)
                            const Padding(
                              padding: EdgeInsets.only(top: 8),
                              child: LinearProgressIndicator(),
                            ),
                          if (_registryError != null)
                            Padding(
                              padding: const EdgeInsets.only(top: 8),
                              child: Text(
                                _registryError!,
                                style: TextStyle(color: colorScheme.error),
                              ),
                            ),
                          if (_registryDefinitions.isNotEmpty) ...<Widget>[
                            const SizedBox(height: 8),
                            DropdownButtonFormField<String>(
                              initialValue: _selectedDefinition?.id,
                              decoration: const InputDecoration(
                                labelText: 'Definition',
                              ),
                              hint: const Text('Choose a definition'),
                              items: <DropdownMenuItem<String>>[
                                for (final definition in _registryDefinitions)
                                  DropdownMenuItem<String>(
                                    value: definition.id,
                                    child: Text(
                                      _sanitizeDaemonText(
                                        definition.label.isEmpty
                                            ? definition.id
                                            : definition.label,
                                      ),
                                    ),
                                  ),
                              ],
                              onChanged: _busy
                                  ? null
                                  : (value) {
                                      if (value == null) return;
                                      for (final definition
                                          in _registryDefinitions) {
                                        if (definition.id == value) {
                                          _applyDefinition(definition);
                                          break;
                                        }
                                      }
                                    },
                            ),
                          ],
                          if (_selectedCredentialsHint != null)
                            Padding(
                              padding: const EdgeInsets.only(top: 8),
                              child: Text(_selectedCredentialsHint!),
                            ),
                          TextField(
                            controller: _model,
                            decoration: const InputDecoration(
                              labelText: 'Model',
                            ),
                          ),
                          TextField(
                            controller: _baseUrl,
                            decoration: const InputDecoration(
                              labelText: 'Base URL',
                            ),
                          ),
                          TextField(
                            controller: _apiKey,
                            obscureText: true,
                            decoration: const InputDecoration(
                              labelText: 'API key (write-only)',
                            ),
                          ),
                          CheckboxListTile(
                            title: const Text('Enabled'),
                            value: _enabled,
                            onChanged: (value) =>
                                setState(() => _enabled = value ?? false),
                          ),
                          Row(
                            children: <Widget>[
                              FilledButton(
                                onPressed: _busy ? null : _save,
                                child: const Text('Save'),
                              ),
                              const SizedBox(width: 8),
                              OutlinedButton(
                                onPressed: _busy ? null : _delete,
                                child: const Text('Delete'),
                              ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  ),
                  const SizedBox(height: 8),
                  Card(
                    child: Padding(
                      padding: const EdgeInsets.all(12),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: <Widget>[
                          const Text(
                            'Active chat provider',
                            style: TextStyle(fontWeight: FontWeight.bold),
                          ),
                          const SizedBox(height: 8),
                          DropdownButtonFormField<String>(
                            initialValue: _activeProviderId,
                            decoration: const InputDecoration(
                              labelText: 'Provider for chat',
                            ),
                            hint: const Text('No provider selected'),
                            items: <DropdownMenuItem<String>>[
                              const DropdownMenuItem<String>(
                                value: null,
                                child: Text('No provider selected'),
                              ),
                              if (_selectionUnavailable)
                                DropdownMenuItem<String>(
                                  value: _activeProviderId,
                                  enabled: false,
                                  child: Text('$_activeProviderId (unavailable)'),
                                ),
                              for (final selector in _chatSelectors)
                                DropdownMenuItem<String>(
                                  value: selector,
                                  child: Text(selector),
                                ),
                            ],
                            onChanged: _busy ? null : _onActiveProviderChanged,
                          ),
                          DropdownButtonFormField<String>(
                            initialValue: _activeModelId,
                            decoration: const InputDecoration(
                              labelText: 'Model for chat',
                            ),
                            hint: const Text('Provider default'),
                            items: <DropdownMenuItem<String>>[
                              const DropdownMenuItem<String>(
                                value: null,
                                child: Text('Provider default'),
                              ),
                              if (_activeModelId != null &&
                                  !(_modelsByProvider[_activeProviderId] ??
                                          const <_ProviderModel>[])
                                      .any((m) => m.id == _activeModelId))
                                DropdownMenuItem<String>(
                                  value: _activeModelId,
                                  child: Text(_activeModelId!),
                                ),
                              for (final model
                                  in _modelsByProvider[_activeProviderId] ??
                                      const <_ProviderModel>[])
                                DropdownMenuItem<String>(
                                  value: model.id,
                                  child: Text(model.id),
                                ),
                            ],
                            onChanged: _busy || !_canSelect(_activeProviderId)
                                ? null
                                : (value) =>
                                      setState(() => _activeModelId = value),
                          ),
                          if (_modelsLoading &&
                              _modelsProviderId == _activeProviderId)
                            const Padding(
                              padding: EdgeInsets.only(top: 8),
                              child: LinearProgressIndicator(),
                            ),
                          if (_modelsError != null &&
                              _modelsProviderId == _activeProviderId)
                            Padding(
                              padding: const EdgeInsets.only(top: 8),
                              child: Text(
                                _modelsError!,
                                style: TextStyle(color: colorScheme.error),
                              ),
                            ),
                          const SizedBox(height: 8),
                          FilledButton(
                            onPressed: _busy || _activeSaving || _selectionUnavailable
                                ? null
                                : _saveActiveSelection,
                            child: const Text('Use for chat'),
                          ),
                        ],
                      ),
                    ),
                  ),
                  const SizedBox(height: 8),
                  Card(
                    child: Padding(
                      padding: const EdgeInsets.all(12),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: <Widget>[
                          const Text(
                            'Favorite models',
                            style: TextStyle(fontWeight: FontWeight.bold),
                          ),
                          const SizedBox(height: 8),
                          if (_favorites.isEmpty)
                            const Text('No favorite models yet')
                          else
                            for (final favorite in _favorites)
                              ListTile(
                                key: Key('favorite-${favorite.id}'),
                                title: Text(
                                  favorite.name.isEmpty
                                      ? '${favorite.provider} (${favorite.model.split('/').last})'
                                      : _sanitizeDaemonText(favorite.name),
                                ),
                                subtitle: Text(
                                  '${favorite.provider} · ${favorite.model}',
                                ),
                                onTap: _busy || !_canSelect(favorite.provider)
                                    ? null
                                    : () => _stageFavorite(favorite),
                                trailing: TextButton(
                                  key: Key('delete-favorite-${favorite.id}'),
                                  onPressed: _favoritesSaving
                                      ? null
                                      : () => _deleteFavorite(favorite),
                                  child: const Text('Delete'),
                                ),
                              ),
                          const SizedBox(height: 8),
                          OutlinedButton(
                            key: const Key('save-current-favorite'),
                            onPressed: _busy || _favoritesSaving || _selectionUnavailable
                                ? null
                                : _saveCurrentAsFavorite,
                            child: const Text(
                              'Save current selection as favorite',
                            ),
                          ),
                          const SizedBox(height: 4),
                          const Text(
                            'Tap a favorite to stage it, then press Use for chat.',
                          ),
                        ],
                      ),
                    ),
                  ),
                  const SizedBox(height: 8),
                  if (_providers.isEmpty && _error == null)
                    const ListTile(title: Text('No providers configured')),
                  for (final row in _providers)
                    Card(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: <Widget>[
                          ListTile(
                            title: Text(row.id),
                            subtitle: Text(
                              '${row.kind} · ${row.model}'
                              '${row.baseUrl.isEmpty ? '' : ' · ${row.baseUrl}'}'
                              ' · ${row.enabled ? 'enabled' : 'disabled'}'
                              '${row.updatedAt == null ? '' : ' · updated ${formatWireTimestamp(row.updatedAt!)}'}',
                            ),
                          ),
                          if (row.instanceId.isNotEmpty ||
                              row.label.isNotEmpty ||
                              row.isPrimary)
                            Padding(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 16,
                              ),
                              child: Text(
                                'instance: ${row.instanceId.isEmpty ? row.id : row.instanceId}'
                                '${row.label.isEmpty ? '' : ' · ${row.label}'}'
                                '${row.isPrimary ? ' · primary' : ''}',
                              ),
                            ),
                          OverflowBar(
                            spacing: 8,
                            alignment: MainAxisAlignment.end,
                            overflowSpacing: 8,
                            overflowAlignment: OverflowBarAlignment.end,
                            children: <Widget>[
                              TextButton(
                                onPressed: _busy ? null : () => _edit(row),
                                child: const Text('Edit'),
                              ),
                              TextButton(
                                onPressed: _busy
                                    ? null
                                    : () => _setEnabled(row, !row.enabled),
                                child: Text(row.enabled ? 'Disable' : 'Enable'),
                              ),
                              if (!row.isPrimary)
                                TextButton(
                                  key: Key(
                                    'set-primary-${row.instanceId.isEmpty ? row.id : row.instanceId}',
                                  ),
                                  onPressed: _busy
                                      ? null
                                      : () => _setPrimary(row),
                                  child: const Text('Set primary'),
                                ),
                              TextButton(
                                key: Key(
                                  'delete-instance-${row.instanceId.isEmpty ? row.id : row.instanceId}',
                                ),
                                onPressed: _busy
                                    ? null
                                    : () => _deleteInstance(row),
                                child: const Text('Delete instance'),
                              ),
                              TextButton(
                                key: Key(
                                  'add-instance-${row.instanceId.isEmpty ? row.id : row.instanceId}',
                                ),
                                onPressed: _busy
                                    ? null
                                    : () => _addInstance(row),
                                child: const Text('Add instance'),
                              ),
                            ],
                          ),
                          OutlinedButton(
                            onPressed: _busy || _modelsLoading || !row.enabled
                                ? null
                                : () => _loadActiveModels(row.selector),
                            child: const Text('Models'),
                          ),
                          if (_modelsError != null &&
                              _modelsProviderId == row.selector)
                            Text(
                              _modelsError!,
                              style: TextStyle(color: colorScheme.error),
                            ),
                          if (_modelsLoading && _modelsProviderId == row.selector)
                            const Padding(
                              padding: EdgeInsets.all(8),
                              child: Center(child: CircularProgressIndicator()),
                            )
                          else
                            for (final model
                                in _modelsByProvider[row.selector] ??
                                    const <_ProviderModel>[])
                              ListTile(
                                title: Text(model.id),
                                subtitle:
                                    model.ownedBy == null ||
                                        model.ownedBy!.isEmpty
                                    ? null
                                    : Text(model.ownedBy!),
                              ),
                          Padding(
                            padding: const EdgeInsets.symmetric(horizontal: 16),
                            child: Wrap(
                              spacing: 8,
                              children: <Widget>[
                                TextButton(
                                  key: Key('detail-${_rowKey(row)}'),
                                  onPressed: _engineLoading
                                      ? null
                                      : () => _loadEngineDetail(row),
                                  child: const Text('Details'),
                                ),
                                TextButton(
                                  key: Key('validate-${_rowKey(row)}'),
                                  onPressed: _engineLoading
                                      ? null
                                      : () => _validate(row),
                                  child: const Text('Validate'),
                                ),
                                TextButton(
                                  key: Key('load-${_rowKey(row)}'),
                                  onPressed: _engineLoading
                                      ? null
                                      : () => _loadLifecycle(row, true),
                                  child: const Text('Load engine'),
                                ),
                                TextButton(
                                  key: Key('dispose-${_rowKey(row)}'),
                                  onPressed: _engineLoading
                                      ? null
                                      : () => _loadLifecycle(row, false),
                                  child: const Text('Dispose engine'),
                                ),
                                TextButton(
                                  key: Key('new-design-${_rowKey(row)}'),
                                  onPressed: _engineLoading
                                      ? null
                                      : () => _saveVoiceDesign(row),
                                  child: const Text('New voice design'),
                                ),
                              ],
                            ),
                          ),
                          if (_rowExpanded(row))
                            _buildEngineDetail(row, colorScheme),
                        ],
                      ),
                    ),
                  // Expandable engine detail lives above the models list; catalog card follows rows.
                  Card(
                    child: Padding(
                      padding: const EdgeInsets.all(12),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: <Widget>[
                          const Text(
                            'Provider catalog',
                            style: TextStyle(fontWeight: FontWeight.bold),
                          ),
                          const SizedBox(height: 8),
                          if (_catalogVersion != null)
                            Text('Catalog $_catalogVersion'),
                          if (_catalogCounts.isNotEmpty)
                            Text(
                              'Sections: ${_catalogCounts.entries.map((e) => '${e.key} ${e.value}').join(', ')}',
                            ),
                          if (_catalogError != null)
                            Text(
                              _catalogError!,
                              style: TextStyle(color: colorScheme.error),
                            ),
                          if (_catalogLoading) const LinearProgressIndicator(),
                          OutlinedButton(
                            onPressed: _catalogLoading ? null : _loadCatalog,
                            child: const Text('Browse catalog'),
                          ),
                          if (_catalogExpanded && _catalogPlatforms.isNotEmpty)
                            for (final entry in _catalogPlatforms.take(20))
                              if (entry is Map<String, dynamic>)
                                ListTile(
                                  title: Text(
                                    (entry['name'] ?? entry['id'] ?? '')
                                        .toString(),
                                  ),
                                  subtitle: Text(
                                    (entry['platform'] ?? entry['id'] ?? '')
                                        .toString(),
                                  ),
                                ),
                          if (_catalogExpanded && _catalogModels.isNotEmpty)
                            for (final entry in _catalogModels.take(20))
                              if (entry is Map<String, dynamic>)
                                ListTile(
                                  title: Text(
                                    (entry['modelId'] ??
                                            entry['id'] ??
                                            entry['name'] ??
                                            '')
                                        .toString(),
                                  ),
                                  subtitle: Text(
                                    (entry['platform'] ??
                                            entry['provider'] ??
                                            '')
                                        .toString(),
                                  ),
                                ),
                        ],
                      ),
                    ),
                  ),
                ],
              ),
            ),
    );
  }
}
