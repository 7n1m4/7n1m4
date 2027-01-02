// SPDX-License-Identifier: MIT

// Deterministic unit tests covering the exact public API of
// apps/flutter/lib/features/stage/model_asset_resolver.dart: local/remote
// resolution, missing/empty/invalid paths, and the injected downloader and
// cache directory. No platform channels, widget pump, network, or real user
// cache involved.

import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/ui/model_stage.dart';

DisplayModel _localModel(ModelKind kind, String path) => DisplayModel(
  kind: kind,
  asset: ModelAssetRef(kind: kind, source: 'file', value: path),
);

Future<Directory> _tempDir() async =>
    Directory.systemTemp.createTemp('nem027-');

void main() {
  group('ModelAssetResolver', () {
    test('resolves local model files for every kind: vrm, tachie', () async {
      final dir = await _tempDir();
      final resolver = ModelAssetResolver(cacheDirectory: dir);
      try {
        const kinds = <ModelKind, String>{
          ModelKind.vrm: 'character.vrm',
          ModelKind.tachie: 'portrait.png',
        };
        for (final entry in kinds.entries) {
          final file = File(
            '${dir.path}${Platform.pathSeparator}${entry.value}',
          );
          await file.writeAsBytes([1, 2, 3, 4]);

          final resolved = await resolver.resolve(
            _localModel(entry.key, file.path),
          );
          expect(resolved.path, file.absolute.path);
          expect(resolved.source, 'file');
          expect(resolved.originalValue, file.path);
          expect(resolved.byteLength, 4);
          expect(resolved.fingerprint, isNotEmpty);

          // Fingerprint is deterministic across resolutions of the same file.
          final again = await resolver.resolve(
            _localModel(entry.key, file.path),
          );
          expect(again.fingerprint, resolved.fingerprint);
          expect(again.byteLength, resolved.byteLength);
        }
      } finally {
        await dir.delete(recursive: true);
      }
    });

    test('throws missing-asset for a missing local file', () async {
      final dir = await _tempDir();
      final resolver = ModelAssetResolver(cacheDirectory: dir);
      try {
        final missing =
            '${dir.path}${Platform.pathSeparator}does-not-exist.vrm';
        await expectLater(
          resolver.resolve(_localModel(ModelKind.vrm, missing)),
          throwsA(
            predicate<ModelAssetException>((e) => e.code == 'missing-asset'),
          ),
        );
      } finally {
        await dir.delete(recursive: true);
      }
    });

    test('throws missing-asset for an empty asset value', () async {
      final dir = await _tempDir();
      final resolver = ModelAssetResolver(cacheDirectory: dir);
      try {
        const empty = DisplayModel(
          kind: ModelKind.vrm,
          asset: ModelAssetRef(
            kind: ModelKind.vrm,
            source: 'file',
            value: '   ',
          ),
        );
        await expectLater(
          resolver.resolve(empty),
          throwsA(
            predicate<ModelAssetException>((e) => e.code == 'missing-asset'),
          ),
        );
      } finally {
        await dir.delete(recursive: true);
      }
    });

    test('throws invalid-asset for a non-http(s) url', () async {
      final dir = await _tempDir();
      final resolver = ModelAssetResolver(cacheDirectory: dir);
      try {
        const bad = DisplayModel(
          kind: ModelKind.vrm,
          asset: ModelAssetRef(
            kind: ModelKind.vrm,
            source: 'url',
            value: 'ftp://example.com/character.vrm',
          ),
        );
        await expectLater(
          resolver.resolve(bad),
          throwsA(
            predicate<ModelAssetException>((e) => e.code == 'invalid-asset'),
          ),
        );
      } finally {
        await dir.delete(recursive: true);
      }
    });

    test(
      'resolves a remote url via the injected downloader and cache directory',
      () async {
        final cache = await _tempDir();
        final modelCache = await modelCacheDirectory(base: () async => cache);
        expect(
          modelCache.path,
          '${cache.path}${Platform.pathSeparator}model-cache',
        );

        final bytes = Uint8List.fromList([9, 8, 7]);
        int downloads = 0;
        Uri? lastUri;
        final resolver = ModelAssetResolver(
          cacheDirectory: cache,
          downloader: (uri) async {
            downloads++;
            lastUri = uri;
            return bytes;
          },
        );
        const remote = DisplayModel(
          kind: ModelKind.vrm,
          asset: ModelAssetRef(
            kind: ModelKind.vrm,
            source: 'url',
            value: 'https://example.com/character.vrm',
          ),
        );

        final resolved = await resolver.resolve(remote);
        expect(resolved.source, 'url');
        expect(resolved.originalValue, 'https://example.com/character.vrm');
        expect(resolved.byteLength, 3);
        expect(resolved.fingerprint, isNotEmpty);
        expect(downloads, 1);
        expect(lastUri, Uri.parse('https://example.com/character.vrm'));

        // Cache hit: a second resolve does not re-download and reuses the path.
        final again = await resolver.resolve(remote);
        expect(downloads, 1);
        expect(again.path, resolved.path);
        expect(again.fingerprint, resolved.fingerprint);

        await cache.delete(recursive: true);
      },
    );

    test(
      'remote resolution fails without a downloader and on download failure',
      () async {
        const remote = DisplayModel(
          kind: ModelKind.vrm,
          asset: ModelAssetRef(
            kind: ModelKind.vrm,
            source: 'url',
            value: 'https://example.com/character.vrm',
          ),
        );
        final cache = await _tempDir();
        try {
          final noDownloader = ModelAssetResolver(cacheDirectory: cache);
          await expectLater(
            noDownloader.resolve(remote),
            throwsA(
              predicate<ModelAssetException>((e) => e.code == 'no-downloader'),
            ),
          );

          final failing = ModelAssetResolver(
            cacheDirectory: cache,
            downloader: (uri) async => throw StateError('boom'),
          );
          await expectLater(
            failing.resolve(remote),
            throwsA(
              predicate<ModelAssetException>(
                (e) => e.code == 'download-failed',
              ),
            ),
          );
        } finally {
          await cache.delete(recursive: true);
        }
      },
    );
  });
}
