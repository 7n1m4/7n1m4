// SPDX-License-Identifier: MIT
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/features/stage/stage_scene_manager.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late Directory temp;
  setUp(() async => temp = await Directory.systemTemp.createTemp('w244-'));
  tearDown(() async {
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  StageSceneStore store() => StageSceneStore(storageDirectory: temp);

  test('exception toString includes code and message', () {
    const e = StageSceneException('some-code', 'Some message');
    expect(e.toString(), 'StageSceneException(some-code): Some message');
    expect(e.code, 'some-code');
    expect(e.message, 'Some message');
  });

  test('fromJson rejects empty id and unknown kind with invalid-entry', () {
    for (final j in [
      {'id': '', 'kind': 'tint'},
      {'id': 7, 'kind': 'tint'},
      {'id': 'bg-1', 'kind': 'bogus'},
      {'id': 'bg-1'},
    ]) {
      expect(
        () => StageSceneEntry.fromJson(j),
        throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'invalid-entry')),
      );
    }
  });

  test('add with neither tint nor image throws empty-scene, store unchanged', () async {
    final s = store();
    await expectLater(
      s.add(),
      throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'empty-scene')),
    );
    expect(s.entries, isEmpty);
  });

  test('activeFor null returns global, unknown card falls back, per-card wins', () async {
    final s = store();
    final a = await s.add(tint: '#111111');
    final b = await s.add(tint: '#222222');
    await s.activate(a.id);
    await s.activate(b.id, cardId: 'card-1');
    expect(s.activeFor(null), a.id);
    expect(s.activeFor('unknown-card'), a.id);
    expect(s.activeFor('card-1'), b.id);
    expect(s.activeForCard('card-1'), b.id);
    expect(s.activeForCard('unknown-card'), isNull);
    expect(s.entryFor(null), isNull);
    expect(s.entryFor('nope'), isNull);
    expect(s.entryFor(a.id)?.id, a.id);
    expect(s.activeBackgroundFor('card-1').tint, 0xFF222222);
    expect(s.activeBackgroundFor('unknown-card').tint, 0xFF111111);
  });

  test('activateForCard happy, unknown throws, none/null clears per-card only', () async {
    final s = store();
    final a = await s.add(tint: '#111111');
    final b = await s.add(tint: '#222222');
    await s.activate(a.id);
    await s.activateForCard('c1', b.id);
    expect(s.activeForCard('c1'), b.id);
    expect(s.activeFor(null), a.id);

    await expectLater(
      s.activateForCard('c1', 'bg-gone'),
      throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'unknown-scene')),
    );
    expect(s.activeForCard('c1'), b.id, reason: 'failed activate leaves selection intact');

    await s.activateForCard('c1', 'none');
    expect(s.activeForCard('c1'), isNull);
    expect(s.activeFor('c1'), a.id, reason: 'falls back to global');

    await s.activateForCard('c1', b.id);
    await s.activateForCard('c1', null);
    expect(s.activeForCard('c1'), isNull);
  });

  test('deactivate clears global/active fallbacks; seed none/null', () async {
    final s = store();
    final a = await s.add(tint: '#123456');
    await s.activate(a.id);
    s.seedActiveForCard('c1', a.id);
    expect(s.activeForCard('c1'), a.id);
    s.seedActiveForCard('c1', null);
    expect(s.activeForCard('c1'), a.id, reason: 'null seed ignored');
    s.seedActiveForCard('c1', 'unknown-id');
    expect(s.activeForCard('c1'), a.id, reason: 'unknown seed ignored');
    s.seedActiveForCard('c1', 'none');
    expect(s.activeForCard('c1'), isNull);
    await s.deactivate();
    expect(s.activeId, isNull);
    expect(s.activeBackground, StageBackground.none);
    expect(s.activeBackground.kind, StageBackgroundKind.none);
  });

  test('persistence round-trip: file contents and reload selections; tmp cleaned', () async {
    final s = store();
    final a = await s.add(tint: '#ABCDEF');
    await s.activate(a.id);
    await s.activateForCard('c9', a.id);

    final f = File('${temp.path}${Platform.pathSeparator}scenes.json');
    final decoded = jsonDecode(await f.readAsString()) as Map<String, dynamic>;
    expect(decoded['activeId'], a.id);
    expect(decoded['activeByCard'], {'c9': a.id});
    expect((decoded['entries'] as List).single['id'], a.id);
    expect((decoded['entries'] as List).single['kind'], 'tint');
    expect(await File('${f.path}.tmp').exists(), isFalse, reason: 'temp cleaned after rename');

    final s2 = store();
    await s2.load();
    expect(s2.activeId, a.id);
    expect(s2.activeForCard('c9'), a.id);
    expect(s2.entries.map((e) => e.id), contains(a.id));
  });

  test('corrupt JSON and malformed entry on load throw load-failed', () async {
    final f = File('${temp.path}${Platform.pathSeparator}scenes.json');
    await f.writeAsString('{not json');
    await expectLater(
      store().load(),
      throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'load-failed')),
    );
    await f.writeAsString(jsonEncode({'entries': [{'id': '', 'kind': 'tint'}]}));
    await expectLater(
      store().load(),
      throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'load-failed')),
    );
    await f.writeAsString(jsonEncode(['not a map']));
    await expectLater(
      store().load(),
      throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'load-failed')),
    );
  });

  test('save failure when .tmp is a directory throws save-failed', () async {
    await Directory('${temp.path}${Platform.pathSeparator}scenes.json.tmp').create(recursive: true);
    await expectLater(
      store().add(tint: '#111111'),
      throwsA(isA<StageSceneException>().having((e) => e.code, 'code', 'save-failed')),
    );
  });

  test('none-kind entry round-trips via fromJson with id as label; remove unknown false', () async {
    final e = StageSceneEntry.fromJson({'id': 'bg-none', 'kind': 'none'});
    expect(e.kind, StageBackgroundKind.none);
    expect(e.label, 'bg-none');
    expect(e.imagePath, isNull);
    expect(e.toJson()['kind'], 'none');

    final tint = StageSceneEntry.fromJson({'id': 'bg-t', 'kind': 'tint', 'tint': 0xFF123456, 'label': 'Mine'});
    expect(tint.label, 'Mine');
    expect(tint.background.tint, 0xFF123456);

    final s = store();
    await s.add(tint: '#111111');
    expect(await s.remove('bg_unknown'), isFalse);
    expect(s.entries.length, 1);
  });
}
