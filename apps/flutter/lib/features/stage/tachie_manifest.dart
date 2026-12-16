// SPDX-License-Identifier: MIT

import 'dart:convert';

/// A descriptor error, never a request to render substitute character art.
class TachieManifestException implements Exception {
  const TachieManifestException(this.code, this.message);

  final String code;
  final String message;

  @override
  String toString() => 'TachieManifestException($code): $message';
}

class TachieOutfitLayer {
  const TachieOutfitLayer({
    required this.id,
    required this.path,
    required this.zIndex,
    required this.defaultEnabled,
  });

  final String id;
  final String path;
  final int zIndex;
  final bool defaultEnabled;
}

/// Immutable sprite metadata. Relative image paths resolve against the JSON
/// manifest's original location, not a download cache or the process directory.
class TachieManifest {
  const TachieManifest._({
    required this.baseSprite,
    required this.expressions,
    required this.mouthSprites,
    required this.blinkSprite,
    required this.outfitLayers,
    required this.scale,
    required this.offsetX,
    required this.offsetY,
  });

  final String baseSprite;
  final Map<String, String> expressions;
  final Map<String, String> mouthSprites;
  final String? blinkSprite;
  final List<TachieOutfitLayer> outfitLayers;
  final double scale;
  final double offsetX;
  final double offsetY;

  /// Accepts an inline extension, decoded JSON, JSON text or a direct image.
  factory TachieManifest.parse(Object? descriptor, {Uri? baseUri}) {
    if (descriptor is String && descriptor.trimLeft().startsWith('{')) {
      try {
        descriptor = jsonDecode(descriptor);
      } on FormatException {
        throw const TachieManifestException(
          'invalid-manifest', 'The Tachie manifest is not valid JSON.',
        );
      }
    }
    final Map data = descriptor is Map
        ? descriptor
        : <String, Object?>{'baseSprite': descriptor};
    final base = data['baseSprite'] ?? data['file'] ?? data['url'];
    if (base == null || base is String && base.trim().isEmpty ||
        descriptor is! Map && descriptor is! String) {
      throw const TachieManifestException(
        'missing-sprite', 'Tachie requires a baseSprite portrait image.',
      );
    }
    String sprite(Object? value, String field) {
      if (value is! String || value.trim().isEmpty) {
        throw TachieManifestException('invalid-sprite', '$field must name a sprite image.');
      }
      final path = value.trim();
      final uri = Uri.tryParse(path);
      final windowsPath = RegExp(r'^[a-zA-Z]:[\\/]').hasMatch(path);
      if (uri == null || !windowsPath && uri.hasScheme &&
          !const {'http', 'https', 'file', 'asset'}.contains(uri.scheme) ||
          !RegExp(r'\.(png|webp|jpe?g)$', caseSensitive: false).hasMatch(uri.path) ||
          (uri.scheme == 'http' || uri.scheme == 'https') && uri.host.isEmpty) {
        throw TachieManifestException('invalid-sprite', '$field must name a PNG, WebP or JPG image.');
      }
      return baseUri != null && !uri.hasScheme && !windowsPath
          ? baseUri.resolve(path).toString()
          : path;
    }
    Map<String, String> sprites(String field) {
      final value = data[field];
      if (value == null) return const {};
      if (value is! Map) {
        throw TachieManifestException('invalid-sprite', '$field must be a sprite map.');
      }
      final result = <String, String>{};
      for (final entry in value.entries) {
        if (entry.key is! String || (entry.key as String).trim().isEmpty) {
          throw TachieManifestException('invalid-sprite', '$field needs non-empty sprite tags.');
        }
        result[(entry.key as String).trim()] = sprite(entry.value, field);
      }
      return Map.unmodifiable(result);
    }
    double number(String field, double fallback, {bool positive = false}) {
      final value = data[field];
      if (value == null) return fallback;
      if (value is! num || !value.isFinite || positive && value <= 0) {
        throw TachieManifestException('invalid-sprite', '$field must be a finite ${positive ? 'positive ' : ''}number.');
      }
      return value.toDouble();
    }
    final layers = <TachieOutfitLayer>[];
    final ids = <String>{};
    void layer(Object? raw, [Object? mapId]) {
      if (raw is! Map) {
        throw const TachieManifestException('invalid-sprite', 'outfitLayers entries must be sprite descriptors.');
      }
      final id = raw['id'] ?? mapId;
      final zIndex = raw['zIndex'] ?? 0;
      final enabled = raw['defaultEnabled'] ?? false;
      if (id is! String || id.trim().isEmpty || !ids.add(id) ||
          zIndex is! int || enabled is! bool) {
        throw const TachieManifestException('invalid-sprite', 'Outfit layers need unique ids, integer zIndex and boolean defaultEnabled.');
      }
      layers.add(TachieOutfitLayer(id: id, path: sprite(raw['path'], 'outfitLayers.$id'),
        zIndex: zIndex, defaultEnabled: enabled));
    }
    final rawLayers = data['outfitLayers'];
    if (rawLayers is List) {
      for (final raw in rawLayers) { layer(raw); }
    } else if (rawLayers is Map) {
      for (final entry in rawLayers.entries) { layer(entry.value, entry.key); }
    } else if (rawLayers != null) {
      throw const TachieManifestException('invalid-sprite', 'outfitLayers must be an ordered list or map.');
    }
    final ordered = layers.indexed.toList()..sort((a, b) {
      final order = a.$2.zIndex.compareTo(b.$2.zIndex);
      return order == 0 ? a.$1.compareTo(b.$1) : order;
    });
    return TachieManifest._(
      baseSprite: sprite(base, 'baseSprite'),
      expressions: sprites('expressions'),
      mouthSprites: sprites('mouthSprites'),
      blinkSprite: data['blinkSprite'] == null ? null : sprite(data['blinkSprite'], 'blinkSprite'),
      outfitLayers: List.unmodifiable(ordered.map((entry) => entry.$2)),
      scale: number('scale', 1, positive: true),
      offsetX: number('offsetX', 0),
      offsetY: number('offsetY', 0),
    );
  }
}
