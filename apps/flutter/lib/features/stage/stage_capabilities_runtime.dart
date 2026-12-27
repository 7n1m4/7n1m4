// SPDX-License-Identifier: MIT

// Pure runtime readers for saved display-model metadata and card outfits.
// The customizer persists labels/usable flags, outfit slots and VFX keyword
// bindings in `stage-model.catalog`; cards carry expression outfits under
// `extensions.airi.outfits`. This runtime turns those saved rows into concrete
// display-model resolution, VFX bindings, outfit expression weights and mesh
// visibility without depending on Flutter or platform channels.

/// Default VFX keyword bindings, mirrored from the deleted TS AuraController
/// (`DEFAULT_VFX_MAPPINGS` in `packages/stage-ui-three/src/vfx/auras/`,
/// web-death C3 `f40c2d277`). Shared with the model customizer so seeded and
/// reset defaults stay identical.
const Map<String, List<String>> defaultVfxMappings = <String, List<String>>{
  'fire': <String>['angry', 'anger', 'rage', 'furious', 'fire', 'burn'],
  'electric': <String>[
    'excited',
    'focused',
    'spark',
    'electric',
    'shocked',
    'energetic',
  ],
  'magic': <String>[
    'magic',
    'mystic',
    'arcane',
    'wonder',
    'spell',
    'curious',
    'think',
  ],
  'verdant': <String>[
    'peaceful',
    'calm',
    'verdant',
    'nature',
    'healed',
    'relax',
  ],
};

/// Default aura duration for resolved VFX bindings (fork default: 4 seconds).
const Duration kDefaultVfxAuraDuration = Duration(milliseconds: 4000);

/// Strict tolerance used when deciding whether an overlay's saved expression
/// weights match the current composed state.
const double kOutfitExpressionEpsilon = 0.05;

/// One saved capability row `{rawKey, label, usable}`.
class StageCapability {
  const StageCapability({
    required this.rawKey,
    required this.label,
    required this.usable,
  });

  final String rawKey;
  final String label;
  final bool usable;
}

class _CapabilityCatalog {
  const _CapabilityCatalog(this.rows);

  final List<StageCapability> rows;

  bool get isEmpty => rows.isEmpty;

  static _CapabilityCatalog fromRaw(Object? raw) {
    if (raw is! List) return const _CapabilityCatalog(<StageCapability>[]);
    final rows = <StageCapability>[];
    for (final item in raw) {
      if (item is! Map) continue;
      final rawKey = item['rawKey'];
      if (rawKey is! String || rawKey.trim().isEmpty) continue;
      final label = item['label'];
      final usable = item['usable'];
      rows.add(
        StageCapability(
          rawKey: rawKey,
          label: label is String && label.trim().isNotEmpty ? label : rawKey,
          usable: usable is bool ? usable : true,
        ),
      );
    }
    return _CapabilityCatalog(rows);
  }

  StageCapability? find(String tag) {
    final needle = tag.trim().toLowerCase();
    if (needle.isEmpty) return null;
    for (final row in rows) {
      if (row.rawKey.toLowerCase() == needle ||
          row.label.toLowerCase() == needle) {
        return row;
      }
    }
    return null;
  }
}

/// Resolved VFX binding for one cue tag.
class StageVfxResolution {
  const StageVfxResolution({
    required this.archetype,
    required this.duration,
  });

  final String archetype;
  final Duration duration;
}

enum StageOutfitType { base, overlay }

/// One saved outfit row, shared by card outfits and model wardrobe slots.
class StageOutfit {
  const StageOutfit({
    required this.id,
    required this.name,
    required this.type,
    required this.expressions,
    required this.meshes,
    required this.defaultEnabled,
    this.icon,
    this.tag,
  });

  final String id;
  final String name;
  final StageOutfitType type;
  final String? icon;
  final String? tag;
  final List<String> meshes;
  final Map<String, double> expressions;
  final bool defaultEnabled;
}

/// One clean runtime source of truth for saved model capabilities, VFX
/// bindings and active outfit expression/mesh state.
class StageCapabilitiesRuntime {
  StageCapabilitiesRuntime({
    Map<String, dynamic>? model,
    Map<String, dynamic>? card,
  }) : this._parts(
         model ?? const <String, dynamic>{},
         card ?? const <String, dynamic>{},
       );

  StageCapabilitiesRuntime._parts(
    Map<String, dynamic> model,
    Map<String, dynamic> card,
  ) : _expressions = _CapabilityCatalog.fromRaw(model['expressionCapabilities']),
      _motions = _CapabilityCatalog.fromRaw(model['motionCapabilities']),
      _savedVfx = _parseVfxMappings(model['vfxMappings']),
      outfits = List<StageOutfit>.unmodifiable(
        _mergeOutfits(
          _parseOutfits(model['outfits']),
          _parseOutfits(_cardOutfitsRaw(card)),
        ),
      ) {
    initialActiveOutfits();
  }

  factory StageCapabilitiesRuntime.fromSettings({
    Map<String, dynamic>? card,
    Map<String, dynamic>? stageModel,
  }) {
    final section = stageModel ?? const <String, dynamic>{};
    final targetId =
        _cardModelId(card) ?? _nonEmptyString(section['modelId']);
    var row = const <String, dynamic>{};
    final catalog = section['catalog'];
    if (targetId != null && catalog is List) {
      for (final candidate in catalog) {
        if (candidate is Map<String, dynamic> && candidate['id'] == targetId) {
          row = candidate;
          break;
        }
      }
    }
    return StageCapabilitiesRuntime(model: row, card: card);
  }

  final _CapabilityCatalog _expressions;
  final _CapabilityCatalog _motions;
  final Map<String, List<String>> _savedVfx;
  final List<StageOutfit> outfits;
  late final Map<String, StageOutfit> _outfitsById = <String, StageOutfit>{
    for (final outfit in outfits) outfit.id: outfit,
  };
  final Set<String> _activeIds = <String>{};
  final List<String> _priority = <String>[];
  Set<String> _effectiveIds = const <String>{};
  Map<String, double> _expressionWeights = const <String, double>{};
  Map<String, bool> _meshVisibility = const <String, bool>{};

  // -------------------------------------------------------------------------
  // Capabilities
  // -------------------------------------------------------------------------

  /// Resolves an expression tag by case-insensitive label or raw key.
  ///
  /// With no saved expression catalog, unknown tags pass through unchanged so
  /// models without customizer metadata keep their existing cue behavior. A
  /// saved row with `usable: false` is returned here and rejected by
  /// [resolvePlayableExpression].
  StageCapability? resolveExpression(String tag) =>
      _resolve(_expressions, tag);

  /// Resolves an expression tag to a playable raw key, or null when the saved
  /// row is explicitly unusable or unknown in a populated catalog.
  String? resolvePlayableExpression(String tag) {
    final resolved = resolveExpression(tag);
    return resolved != null && resolved.usable ? resolved.rawKey : null;
  }

  StageCapability? resolveMotion(String tag) => _resolve(_motions, tag);

  String? resolvePlayableMotion(String tag) {
    final resolved = resolveMotion(tag);
    return resolved != null && resolved.usable ? resolved.rawKey : null;
  }

  StageCapability? _resolve(_CapabilityCatalog catalog, String tag) {
    if (catalog.isEmpty) {
      final trimmed = tag.trim();
      if (trimmed.isEmpty) return null;
      return StageCapability(rawKey: trimmed, label: trimmed, usable: true);
    }
    return catalog.find(tag);
  }

  // -------------------------------------------------------------------------
  // VFX keyword bindings
  // -------------------------------------------------------------------------

  /// Resolves a cue tag or archetype to its VFX archetype. Saved mappings are
  /// checked before the defaults so customizer bindings take effect; direct
  /// archetype names trigger immediately. Exact lowercased keyword match.
  StageVfxResolution? resolveVfx(String tag, {Duration? duration}) {
    final normalized = tag.trim().toLowerCase();
    if (normalized.isEmpty) return null;
    final effectiveDuration = duration ?? kDefaultVfxAuraDuration;
    if (_savedVfx.containsKey(normalized) ||
        defaultVfxMappings.containsKey(normalized)) {
      return StageVfxResolution(
        archetype: normalized,
        duration: effectiveDuration,
      );
    }
    String? archetype;
    for (final entry in _savedVfx.entries) {
      if (entry.value.contains(normalized)) {
        archetype = entry.key;
        break;
      }
    }
    if (archetype == null) {
      for (final entry in defaultVfxMappings.entries) {
        if (entry.value.contains(normalized)) {
          archetype = entry.key;
          break;
        }
      }
    }
    if (archetype == null) return null;
    return StageVfxResolution(
      archetype: archetype,
      duration: effectiveDuration,
    );
  }

  static Map<String, List<String>> _parseVfxMappings(Object? raw) {
    if (raw is! Map) return const <String, List<String>>{};
    final result = <String, List<String>>{};
    for (final entry in raw.entries) {
      final rawKey = entry.key;
      final rawValues = entry.value;
      if (rawKey is! String || rawValues is! List) continue;
      final key = rawKey.trim().toLowerCase();
      if (key.isEmpty) continue;
      final keywords = <String>[];
      for (final value in rawValues) {
        if (value is! String) continue;
        final keyword = value.trim().toLowerCase();
        if (keyword.isNotEmpty && !keywords.contains(keyword)) {
          keywords.add(keyword);
        }
      }
      result[key] = keywords;
    }
    return result;
  }

  // -------------------------------------------------------------------------
  // Saved outfits
  // -------------------------------------------------------------------------

  /// Activates every outfit whose saved `defaultEnabled` flag is true and
  /// returns the active set. Called at construction so saved defaults are
  /// restored automatically instead of remaining inert metadata.
  Set<String> initialActiveOutfits() {
    _activeIds
      ..clear()
      ..addAll(<String>[
        for (final outfit in outfits)
          if (outfit.defaultEnabled) outfit.id,
      ]);
    _priority
      ..clear()
      ..addAll(<String>[for (final outfit in outfits) outfit.id]);
    _updateOutfitState();
    return Set<String>.unmodifiable(_activeIds);
  }

  /// Whether [id] currently contributes to the composed outfit state.
  ///
  /// Overlay expression outfits are considered active only when every saved
  /// target weight is within [kOutfitExpressionEpsilon] of the composed
  /// weights, so conflicting overlays cannot both claim active state.
  bool isOutfitActive(String id) => _effectiveIds.contains(id);

  /// Effective active outfit ids (base slots and overlays matching weights).
  Set<String> get activeOutfitIds => _effectiveIds;

  /// Toggle or select [id].
  ///
  /// Selecting a base clears sibling bases' active state and expression
  /// channels; selecting the sole active base is a no-op. Overlays toggle
  /// on/off and gain priority when activated. Returns false for unknown ids
  /// or a redundant active-base selection.
  bool toggleOutfit(String id) {
    final outfit = _outfitsById[id];
    if (outfit == null) return false;
    if (outfit.type == StageOutfitType.base) {
      var changed = _activeIds.add(id);
      for (final other in outfits) {
        if (other.type == StageOutfitType.base && other.id != id) {
          if (_activeIds.remove(other.id)) changed = true;
        }
      }
      if (changed) _updateOutfitState();
      return changed;
    }
    if (isOutfitActive(id)) {
      _activeIds.remove(id);
      _priority.remove(id);
    } else {
      _activeIds.add(id);
      _priority.remove(id);
      _priority.add(id);
    }
    _updateOutfitState();
    return true;
  }

  /// Composed expression weights for all saved expression channels. Inactive
  /// outfit channels remain present at `0` so renderers can clear them.
  Map<String, double> get activeExpressionWeights => _expressionWeights;

  /// Visibility of every mesh named by an outfit slot. Meshes named by active
  /// outfits are visible; meshes only named by inactive slots are hidden.
  Map<String, bool> get meshVisibility => _meshVisibility;

  Iterable<StageOutfit> _orderedOutfits() sync* {
    for (final outfit in outfits) {
      if (outfit.type == StageOutfitType.base && _activeIds.contains(outfit.id)) {
        yield outfit;
      }
    }
    for (final id in _priority) {
      final outfit = _outfitsById[id]!;
      if (outfit.type == StageOutfitType.overlay && _activeIds.contains(id)) {
        yield outfit;
      }
    }
  }

  void _updateOutfitState() {
    final ordered = _orderedOutfits().toList(growable: false);
    final weights = <String, double>{
      for (final outfit in outfits)
        for (final key in outfit.expressions.keys) key: 0.0,
    };
    for (final outfit in ordered) {
      weights.addAll(outfit.expressions);
    }
    final effective = <String>{
      for (final outfit in ordered)
        if (_matchesWeights(outfit, weights)) outfit.id,
    };
    // Clear expression channels belonging only to conflicting overlays. The
    // active set and the published channels must describe the same outfits.
    weights.updateAll((key, value) => 0.0);
    for (final outfit in ordered) {
      if (effective.contains(outfit.id)) weights.addAll(outfit.expressions);
    }
    final visibility = <String, bool>{
      for (final outfit in outfits)
        for (final mesh in outfit.meshes) mesh: false,
    };
    for (final outfit in ordered) {
      if (!effective.contains(outfit.id)) continue;
      for (final mesh in outfit.meshes) {
        visibility[mesh] = true;
      }
    }
    _effectiveIds = Set<String>.unmodifiable(effective);
    _expressionWeights = Map<String, double>.unmodifiable(weights);
    _meshVisibility = Map<String, bool>.unmodifiable(visibility);
  }

  bool _matchesWeights(StageOutfit outfit, Map<String, double> weights) {
    if (outfit.type != StageOutfitType.overlay) return true;
    for (final entry in outfit.expressions.entries) {
      if ((weights[entry.key]! - entry.value).abs() >= kOutfitExpressionEpsilon) {
        return false;
      }
    }
    return true;
  }

  static List<StageOutfit> _parseOutfits(Object? raw) {
    if (raw is! List) return const <StageOutfit>[];
    final result = <StageOutfit>[];
    for (final row in raw) {
      if (row is! Map) continue;
      final id = row['id'];
      if (id is! String || id.trim().isEmpty) continue;
      final name = row['name'];
      final icon = row['icon'];
      final tag = row['tag'];
      final expressions = <String, double>{};
      final rawExpressions = row['expressions'];
      if (rawExpressions is Map) {
        for (final entry in rawExpressions.entries) {
          final key = entry.key;
          final value = entry.value;
          if (key is String && key.isNotEmpty && value is num && value.isFinite) {
            expressions[key] = value.toDouble();
          }
        }
      }
      final meshes = <String>[];
      final rawMeshes = row['meshes'];
      if (rawMeshes is List) {
        for (final mesh in rawMeshes) {
          if (mesh is String && mesh.isNotEmpty) meshes.add(mesh);
        }
      }
      result.add(
        StageOutfit(
          id: id,
          name: name is String && name.trim().isNotEmpty ? name : id,
          icon: icon is String && icon.isNotEmpty ? icon : null,
          tag: tag is String && tag.isNotEmpty ? tag : null,
          type: row['type'] == 'overlay'
              ? StageOutfitType.overlay
              : StageOutfitType.base,
          expressions: Map<String, double>.unmodifiable(expressions),
          meshes: List<String>.unmodifiable(meshes),
          defaultEnabled: row['defaultEnabled'] == true,
        ),
      );
    }
    return result;
  }

  static List<StageOutfit> _mergeOutfits(
    List<StageOutfit> model,
    List<StageOutfit> card,
  ) {
    if (model.isEmpty) return card;
    if (card.isEmpty) return model;
    final byId = <String, StageOutfit>{
      for (final outfit in model) outfit.id: outfit,
    };
    for (final outfit in card) {
      byId[outfit.id] = outfit;
    }
    return byId.values.toList(growable: false);
  }

  static List<Map<dynamic, dynamic>> _airiExtensions(
    Map<String, dynamic>? card,
  ) {
    if (card == null) return const <Map<dynamic, dynamic>>[];
    final result = <Map<dynamic, dynamic>>[];
    final extensions = card['extensions'];
    if (extensions is Map && extensions['airi'] is Map) {
      result.add(extensions['airi'] as Map);
    }
    final data = card['data'];
    if (data is Map) {
      final nested = data['extensions'];
      if (nested is Map && nested['airi'] is Map) {
        result.add(nested['airi'] as Map);
      }
    }
    return result;
  }

  static Object? _cardOutfitsRaw(Map<String, dynamic> card) {
    for (final airi in _airiExtensions(card)) {
      final outfits = airi['outfits'];
      if (outfits is List) return outfits;
    }
    return null;
  }

  static String? _cardModelId(Map<String, dynamic>? card) {
    for (final airi in _airiExtensions(card)) {
      final activeState = airi['active_state'];
      if (activeState is Map) {
        final id = _nonEmptyString(activeState['displayModelId']);
        if (id != null) return id;
      }
      final modules = airi['modules'];
      if (modules is Map) {
        final id = _nonEmptyString(modules['displayModelId']);
        if (id != null) return id;
      }
      final direct = _nonEmptyString(airi['displayModelId']);
      if (direct != null) return direct;
    }
    return null;
  }

  static String? _nonEmptyString(Object? value) {
    if (value is! String) return null;
    final trimmed = value.trim();
    return trimmed.isEmpty ? null : trimmed;
  }
}
