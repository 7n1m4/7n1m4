// SPDX-License-Identifier: MIT
// nem200: edge cases for StageSceneStore public API.

import 'dart:convert';
import 'dart:io';

import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/features/stage/stage_scene_manager.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  setUpAll(() {
    TestWidgetsFlutterBinding.ensureInitialized();
  });

  group('StageSceneStore builtin seeding', () {
    late Directory dir;
    late StageSceneStore store;

    setUp(() async {
      dir = await Directory.systemTemp.createTemp('anima-nem037-');
      store = StageSceneStore(storageDirectory: dir);
    });

    tearDown(() async {
      await dir.delete(recursive: true);
    });

    test('load seeds both bundled Vue backdrops into an empty library', () async {
      await store.load();

      final ids = store.entries.map((e) => e.id).toList();
      expect(ids, contains('builtin:cozy-tea-corner'));
      expect(ids, contains('builtin:cute-streaming-room'));
      expect(store.entries.length, 2);
      expect(store.activeId, isNull);
    });

    test('load does not overwrite an existing entry that shares a builtin id', () async {
      await File('${dir.path}/scenes.json').writeAsString(jsonEncode(<String, dynamic>{
        'entries': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'builtin:cozy-tea-corner',
            'label': 'User corner',
            'kind': 'tint',
            'tint': null,
            'imagePath': null,
            'fingerprint': null,
          },
        ],
        'activeId': null,
        'activeByCard': <String, dynamic>{},
      }));

      await store.load();

      final ids = store.entries.map((e) => e.id).toList();
      expect(ids, contains('builtin:cozy-tea-corner'));
      expect(ids, contains('builtin:cute-streaming-room'));
      expect(store.entries.length, 2);
      expect(store.entryFor('builtin:cozy-tea-corner')?.label, 'User corner');
    });
  });

  group('StageSceneStore per-card selection', () {
    late Directory dir;
    late StageSceneStore store;

    setUp(() async {
      dir = await Directory.systemTemp.createTemp('anima-nem037-');
      store = StageSceneStore(storageDirectory: dir);
      await store.load();
    });

    tearDown(() async {
      await dir.delete(recursive: true);
    });

    test('activateForCard selects a per-card scene without touching library-wide selection', () async {
      await store.activateForCard('card-a', 'builtin:cozy-tea-corner');

      expect(store.activeForCard('card-a'), 'builtin:cozy-tea-corner');
      expect(store.activeBackgroundFor('card-a').kind, isNot(StageBackgroundKind.none));
      expect(store.activeId, isNull);
      expect(store.activeFor(null), isNull);
    });

    test('remove of the active library scene clears activeId and per-card references', () async {
      await store.activate('builtin:cozy-tea-corner');
      await store.activateForCard('card-a', 'builtin:cute-streaming-room');
      await store.activateForCard('card-b', 'builtin:cozy-tea-corner');

      await store.remove('builtin:cozy-tea-corner');

      expect(store.activeId, isNull);
      expect(store.entryFor('builtin:cozy-tea-corner'), isNull);
      expect(store.activeForCard('card-b'), isNull);
      expect(store.activeForCard('card-a'), 'builtin:cute-streaming-room');
    });
  });

  group('StageSceneStore invalid / missing scene id handling', () {
    late Directory dir;
    late StageSceneStore store;

    setUp(() async {
      dir = await Directory.systemTemp.createTemp('anima-nem037-');
      store = StageSceneStore(storageDirectory: dir);
      await store.load();
    });

    tearDown(() async {
      await dir.delete(recursive: true);
    });

    test('activateForCard with unknown id throws unknown-scene and leaves selection intact', () async {
      expect(
        () async => await store.activateForCard('card-a', 'builtin:does-not-exist'),
        throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'unknown-scene')),
      );
      expect(store.activeForCard('card-a'), isNull);
    });

    test('activate with unknown id throws unknown-scene', () async {
      expect(
        () async => await store.activate('builtin:does-not-exist'),
        throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'unknown-scene')),
      );
      expect(store.activeId, isNull);
    });

    test('seedActiveForCard with unrecognized id leaves existing selection intact', () async {
      await store.activateForCard('card-a', 'builtin:cozy-tea-corner');
      store.seedActiveForCard('card-a', 'builtin:does-not-exist');

      expect(store.activeForCard('card-a'), 'builtin:cozy-tea-corner');
    });
  });
}
