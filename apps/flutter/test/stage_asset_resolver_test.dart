// SPDX-License-Identifier: MIT

// Hermetic coverage for the model asset seam. No network, no committed model:
// local files are synthetic temp files and remote bytes come from an injected
// downloader. Cache entries are content-named and atomically renamed.

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/ui/model_stage.dart';

DisplayModel _model(String source, String value) => DisplayModel(
  kind: ModelKind.vrm,
  asset: ModelAssetRef(kind: ModelKind.vrm, source: source, value: value),
);

void main() {
  late Directory temp;

  setUp(() async {
    temp = await Directory.systemTemp.createTemp('stage-asset-test-');
  });

  tearDown(() async {
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  test('a local file resolves to its absolute path and fingerprint', () async {
    final file = File('${temp.path}${Platform.pathSeparator}model.vrm');
    await file.writeAsBytes(<int>[1, 2, 3, 4]);
    final resolver = ModelAssetResolver(cacheDirectory: temp);

    final asset = await resolver.resolve(_model('file', file.path));

    expect(asset.path, file.absolute.path);
    expect(asset.source, 'file');
    expect(asset.byteLength, 4);
    expect(asset.fingerprint, isNotEmpty);
    expect(
      await File(
        '${temp.path}${Platform.pathSeparator}${asset.fingerprint}.bin',
      ).exists(),
      isFalse,
      reason: 'local files are used in place, never copied into the cache',
    );
  });

  test('replacing local asset changes fingerprint', () async {
    final file = File('${temp.path}${Platform.pathSeparator}model.vrm');
    await file.writeAsBytes(<int>[1, 2, 3, 4]);
    final resolver = ModelAssetResolver(cacheDirectory: temp);
    final first = await resolver.resolve(_model('file', file.path));
    await file.writeAsBytes(<int>[1, 2, 3, 4, 5, 6, 7, 8]);
    final second = await resolver.resolve(_model('file', file.path));
    expect(second.path, first.path);
    expect(second.byteLength, greaterThan(first.byteLength));
    expect(second.fingerprint, isNot(first.fingerprint));
  });
  test('a missing local file is a loud missing-asset error', () async {
    final resolver = ModelAssetResolver(cacheDirectory: temp);
    expect(
      () => resolver.resolve(_model('file', '${temp.path}/absent.vrm')),
      throwsA(
        isA<ModelAssetException>().having(
          (error) => error.code,
          'code',
          'missing-asset',
        ),
      ),
    );
  });

  test('the same remote bytes hit the cache once with one download', () async {
    var downloads = 0;
    final resolver = ModelAssetResolver(
      cacheDirectory: temp,
      downloader: (uri) async {
        downloads++;
        expect(uri.scheme, 'https');
        return <int>[9, 8, 7];
      },
    );

    final first = await resolver.resolve(
      _model('url', 'https://example.com/a.vrm'),
    );
    final second = await resolver.resolve(
      _model('url', 'https://example.com/a.vrm'),
    );

    expect(downloads, 1);
    expect(first.fingerprint, second.fingerprint);
    expect(first.path, second.path);
    expect(File(first.path).existsSync(), isTrue);
    expect(second.byteLength, 3);
  });

  test(
    'persisted remote bytes are exact and reused by a new resolver',
    () async {
      const expected = <int>[0x00, 0xfe, 0x81, 0xc3, 0x28, 0x7f, 0x00, 0x99];
      const uri = 'https://example.invalid/models/bytes.vrm';
      final firstResolver = ModelAssetResolver(
        cacheDirectory: temp,
        downloader: (parsed) async {
          expect(parsed.toString(), uri);
          return expected;
        },
      );

      final first = await firstResolver.resolve(_model('url', uri));
      expect(await File(first.path).readAsBytes(), orderedEquals(expected));

      final secondResolver = ModelAssetResolver(
        cacheDirectory: temp,
        downloader: (_) async => throw StateError('download must not run'),
      );
      final second = await secondResolver.resolve(_model('url', uri));

      expect(second.path, first.path);
      expect(await File(second.path).readAsBytes(), orderedEquals(expected));
    },
  );

  test('a download failure is typed and leaves no cache entry', () async {
    final resolver = ModelAssetResolver(
      cacheDirectory: temp,
      downloader: (uri) => throw StateError('socket text'),
    );

    await expectLater(
      resolver.resolve(_model('url', 'https://example.com/a.vrm')),
      throwsA(
        isA<ModelAssetException>().having(
          (error) => error.code,
          'code',
          'download-failed',
        ),
      ),
    );
    expect(temp.listSync().where((entity) => entity is File), isEmpty);
  });

  test('remote assets without a downloader fail loudly', () async {
    final resolver = ModelAssetResolver(cacheDirectory: temp);
    await expectLater(
      resolver.resolve(_model('url', 'https://example.com/a.vrm')),
      throwsA(
        isA<ModelAssetException>().having(
          (error) => error.code,
          'code',
          'no-downloader',
        ),
      ),
    );
  });

  test('an invalid descriptor never reaches the resolver', () async {
    final resolver = ModelAssetResolver(cacheDirectory: temp);
    await expectLater(
      resolver.resolve(_model('url', 'ftp://example.com/a.vrm')),
      throwsA(
        isA<ModelAssetException>().having(
          (error) => error.code,
          'code',
          'invalid-asset',
        ),
      ),
    );
  });

  test('a cache entry deleted after a valid resolution is re-downloaded', () async {
    var downloads = 0;
    final resolver = ModelAssetResolver(
      cacheDirectory: temp,
      downloader: (uri) async {
        downloads++;
        return <int>[9, 8, 7];
      },
    );
    final first = await resolver.resolve(
      _model('url', 'https://example.com/a.vrm'),
    );
    await File(first.path).delete();
    await resolver.resolve(_model('url', 'https://example.com/a.vrm'));
    expect(downloads, 2);
  });
}
