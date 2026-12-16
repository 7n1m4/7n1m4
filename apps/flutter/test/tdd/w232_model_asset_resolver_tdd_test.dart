// SPDX-License-Identifier: MIT

// W232 slice tests for model_asset_resolver.dart: exception formatting,
// cache-directory failure wrapping, and the cache-write failure path
// (write/rename errors must surface as cache-failed with temp cleanup
// attempted, never as a partial cache entry).

import 'dart:io';

import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_failure.dart';
import 'package:anima_control/ui/model_stage.dart';
import 'package:flutter_test/flutter_test.dart';

DisplayModel _model(String source, String value) => DisplayModel(
  kind: ModelKind.vrm,
  asset: ModelAssetRef(kind: ModelKind.vrm, source: source, value: value),
);

String _join(String a, String b) => '$a${Platform.pathSeparator}$b';

void main() {
  late Directory temp;

  setUp(() async {
    temp = await Directory.systemTemp.createTemp('w232-resolver-test-');
  });

  tearDown(() async {
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  group('ModelAssetException', () {
    test('toString renders code and message exactly', () {
      const error = ModelAssetException('missing-asset', 'gone from disk');
      expect(error.code, 'missing-asset');
      expect(error.message, 'gone from disk');
      expect(error.toString(), 'ModelAssetException(missing-asset): gone from disk');
    });

    test('is a ModelFailure carrying the stable code', () {
      const error = ModelAssetException('cache-failed', 'nope');
      expect(error, isA<ModelFailure>());
      const ModelFailure failure = error;
      expect(failure.code, 'cache-failed');
      expect(failure.message, 'nope');
      expect(failure.toString(), 'ModelAssetException(cache-failed): nope');
    });

    test('thrown resolver errors carry the same toString form', () async {
      final resolver = ModelAssetResolver(cacheDirectory: temp);
      Object? caught;
      try {
        await resolver.resolve(_model('file', _join(temp.path, 'absent.vrm')));
      } on ModelAssetException catch (e) {
        caught = e;
      }
      expect(caught, isA<ModelAssetException>());
      expect(
        caught.toString(),
        'ModelAssetException(missing-asset): '
        'The model file does not exist on this device.',
      );
    });
  });

  group('modelCacheDirectory', () {
    test('joins injected base with model-cache without creating it', () async {
      final result = await modelCacheDirectory(base: () async => temp);
      expect(result.path, _join(temp.path, 'model-cache'));
      expect(await result.exists(), isFalse);
    });

    test('wraps a failing base lookup as cache-directory', () async {
      await expectLater(
        modelCacheDirectory(
          base: () async => throw StateError('path_provider exploded'),
        ),
        throwsA(
          isA<ModelAssetException>()
              .having((e) => e.code, 'code', 'cache-directory')
              .having(
                (e) => e.message,
                'message',
                contains('path_provider exploded'),
              ),
        ),
      );
    });

    test('injected provider failure propagates raw, unlike the default lookup', () async {
      // The constructor substitutes an injected provider verbatim; only the
      // default `modelCacheDirectory` lookup wraps into `cache-directory`.
      final resolver = ModelAssetResolver(
        cacheDirectoryProvider: () async => throw StateError('no cache base'),
        downloader: (_) async => <int>[1],
      );
      await expectLater(
        resolver.resolve(_model('url', 'https://example.com/a.vrm')),
        throwsA(isA<StateError>()),
      );
    });
  });

  group('cache write failures (lines 181-189)', () {
    ModelAssetResolver fixedKeyResolver(Directory cache) => ModelAssetResolver(
      cacheDirectory: cache,
      fingerprint: (_) => 'fixedkey',
      downloader: (_) async => <int>[7, 7, 7],
    );

    test('temp path occupied by a directory fails as cache-failed', () async {
      final cache = Directory(_join(temp.path, 'cache'));
      await cache.create(recursive: true);
      // writeAsBytes to this path must fail: it is a directory, not a file.
      final tempEntity = Directory(_join(cache.path, 'fixedkey.bin.tmp'));
      await tempEntity.create(recursive: true);

      final resolver = fixedKeyResolver(cache);
      await expectLater(
        resolver.resolve(_model('url', 'https://example.com/a.vrm')),
        throwsA(
          isA<ModelAssetException>()
              .having((e) => e.code, 'code', 'cache-failed')
              .having((e) => e.message, 'message', contains('FileSystemException')),
        ),
      );
      // No partially-written target file may appear.
      expect(File(_join(cache.path, 'fixedkey.bin')).existsSync(), isFalse);
    });

    test('rename onto an existing directory fails cache-failed and removes temp', () async {
      final cache = Directory(_join(temp.path, 'cache'));
      await cache.create(recursive: true);
      // Target is a non-empty directory; renaming the temp file onto it fails,
      // so cleanup should delete the temp file before rethrowing.
      final targetDir = Directory(_join(cache.path, 'fixedkey.bin'));
      await targetDir.create(recursive: true);
      await File(_join(targetDir.path, 'inner.txt')).writeAsString('keep me');

      final resolver = fixedKeyResolver(cache);
      await expectLater(
        resolver.resolve(_model('url', 'https://example.com/a.vrm')),
        throwsA(
          isA<ModelAssetException>()
              .having((e) => e.code, 'code', 'cache-failed')
              .having((e) => e.message, 'message', contains('FileSystemException')),
        ),
      );
      expect(
        File(_join(cache.path, 'fixedkey.bin.tmp')).existsSync(),
        isFalse,
        reason: 'failed cache write must clean up its temp file',
      );
      expect(
        await File(_join(targetDir.path, 'inner.txt')).readAsString(),
        'keep me',
        reason: 'cleanup must not disturb the pre-existing directory',
      );
    });

    test('cache-failed message names only the error type, not its detail', () async {
      final cache = Directory(_join(temp.path, 'cache'));
      await cache.create(recursive: true);
      final targetDir = Directory(_join(cache.path, 'fixedkey.bin'));
      await targetDir.create();

      final resolver = fixedKeyResolver(cache);
      Object? caught;
      try {
        await resolver.resolve(_model('url', 'https://example.com/a.vrm'));
      } on ModelAssetException catch (e) {
        caught = e;
      }
      expect(caught, isA<ModelAssetException>());
      final error = caught! as ModelAssetException;
      expect(error.message, contains('(FileSystemException)'));
      expect(error.message, isNot(contains(cache.path)));
      expect(error.toString(), startsWith('ModelAssetException(cache-failed): '));
    });
  });

  group('resolver branches', () {
    test('custom fingerprint drives cache key and reported fingerprint', () async {
      final resolver = ModelAssetResolver(
        cacheDirectory: temp,
        fingerprint: (bytes) => 'k${bytes.length}',
        downloader: (_) async => <int>[1, 2, 3],
      );
      const uri = 'https://example.com/model.vrm';
      final asset = await resolver.resolve(_model('url', uri));
      // Cache key comes from fingerprinting the URL code units...
      final expectedKey = 'k${uri.codeUnits.length}';
      expect(asset.path, _join(temp.absolute.path, '$expectedKey.bin'));
      // ...while the reported fingerprint comes from fingerprinting bytes.
      expect(asset.fingerprint, 'k3');
      expect(asset.byteLength, 3);
      expect(asset.source, 'url');
      expect(asset.originalValue, uri);
      expect(await File(asset.path).readAsBytes(), orderedEquals(<int>[1, 2, 3]));
    });

    test('remote value is trimmed before download and reporting', () async {
      Uri? seen;
      final resolver = ModelAssetResolver(
        cacheDirectory: temp,
        downloader: (uri) async {
          seen = uri;
          return <int>[42];
        },
      );
      final asset = await resolver.resolve(
        _model('url', '  https://example.com/trim.vrm  '),
      );
      expect(seen.toString(), 'https://example.com/trim.vrm');
      expect(asset.originalValue, 'https://example.com/trim.vrm');
      expect(asset.byteLength, 1);
    });

    test('empty download caches a zero-byte entry and is reused', () async {
      var downloads = 0;
      final resolver = ModelAssetResolver(
        cacheDirectory: temp,
        downloader: (_) async {
          downloads++;
          return <int>[];
        },
      );
      final first = await resolver.resolve(
        _model('url', 'https://example.com/empty.vrm'),
      );
      final second = await resolver.resolve(
        _model('url', 'https://example.com/empty.vrm'),
      );
      expect(downloads, 1);
      expect(first.byteLength, 0);
      expect(second.byteLength, 0);
      expect(first.path, second.path);
      expect(await File(first.path).length(), 0);
    });

    test('distinct remote URLs cache to distinct entries', () async {
      final resolver = ModelAssetResolver(
        cacheDirectory: temp,
        downloader: (uri) async =>
            uri.path.endsWith('a.vrm') ? <int>[1] : <int>[2, 2],
      );
      final a = await resolver.resolve(_model('url', 'https://example.com/a.vrm'));
      final b = await resolver.resolve(_model('url', 'https://example.com/b.vrm'));
      expect(a.path, isNot(b.path));
      expect(a.byteLength, 1);
      expect(b.byteLength, 2);
      expect(await File(a.path).readAsBytes(), orderedEquals(<int>[1]));
      expect(await File(b.path).readAsBytes(), orderedEquals(<int>[2, 2]));
    });

    test('download failure hides transport detail behind its type', () async {
      final resolver = ModelAssetResolver(
        cacheDirectory: temp,
        downloader: (_) async => throw StateError('secret socket detail'),
      );
      Object? caught;
      try {
        await resolver.resolve(_model('url', 'https://example.com/a.vrm'));
      } on ModelAssetException catch (e) {
        caught = e;
      }
      expect(caught, isA<ModelAssetException>());
      final error = caught! as ModelAssetException;
      expect(error.code, 'download-failed');
      expect(error.message, contains('(StateError)'));
      expect(error.message, isNot(contains('secret socket detail')));
      expect(temp.listSync().whereType<File>(), isEmpty);
    });

    test('local asset with surrounding whitespace and null source resolves', () async {
      final file = File(_join(temp.path, 'spaced.vrm'));
      await file.writeAsBytes(<int>[5, 6]);
      const model = DisplayModel(
        kind: ModelKind.vrm,
        asset: ModelAssetRef(kind: ModelKind.vrm, value: '  spaced-placeholder  '),
      );
      // Null source is treated as local; use the real path via a file model.
      final localModel = DisplayModel(
        kind: ModelKind.vrm,
        asset: ModelAssetRef(
          kind: ModelKind.vrm,
          source: null,
          value: '  ${file.path}  ',
        ),
      );
      expect(model.problem, isNull);
      final resolver = ModelAssetResolver(cacheDirectory: temp);
      final asset = await resolver.resolve(localModel);
      expect(asset.path, file.absolute.path);
      expect(asset.source, 'file');
      expect(asset.originalValue, file.path);
      expect(asset.byteLength, 2);
    });

    test('missing asset descriptor throws missing-asset', () async {
      final resolver = ModelAssetResolver(cacheDirectory: temp);
      await expectLater(
        resolver.resolve(const DisplayModel(kind: ModelKind.vrm)),
        throwsA(
          isA<ModelAssetException>()
              .having((e) => e.code, 'code', 'missing-asset')
              .having((e) => e.message, 'message', contains('Missing model asset')),
        ),
      );
    });

    test('unknown source throws invalid-asset', () async {
      final resolver = ModelAssetResolver(cacheDirectory: temp);
      await expectLater(
        resolver.resolve(_model('ftp', 'whatever')),
        throwsA(
          isA<ModelAssetException>().having(
            (e) => e.code,
            'code',
            'invalid-asset',
          ),
        ),
      );
    });

    test('bare display-model id throws unknown-model-kind', () async {
      final resolver = ModelAssetResolver(cacheDirectory: temp);
      const model = DisplayModel(
        kind: ModelKind.none,
        asset: ModelAssetRef(kind: ModelKind.none, value: 'dm-123'),
        displayModelId: 'dm-123',
      );
      await expectLater(
        resolver.resolve(model),
        throwsA(
          isA<ModelAssetException>()
              .having((e) => e.code, 'code', 'unknown-model-kind')
              .having(
                (e) => e.message,
                'message',
                contains('requires daemon catalog resolution'),
              ),
        ),
      );
    });

    test('empty local file resolves with zero length', () async {
      final file = File(_join(temp.path, 'empty.vrm'));
      await file.writeAsBytes(<int>[]);
      final resolver = ModelAssetResolver(cacheDirectory: temp);
      final asset = await resolver.resolve(_model('file', file.path));
      expect(asset.byteLength, 0);
      expect(asset.path, file.absolute.path);
      expect(asset.fingerprint, isNotEmpty);
    });
  });
}
