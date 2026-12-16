// SPDX-License-Identifier: MIT

// TDD coverage for ComposerDraftStore corrupt-file fallback branches:
// missing file, non-JSON garbage, non-map JSON, map without a map-valued
// 'drafts' key, and non-string draft entries. Each asserts the resulting
// loaded state (empty / partial), not merely absence of a throw.

import 'dart:convert';
import 'dart:io';

import 'package:anima_control/features/chat/composer_draft_store.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late Directory temp;
  final stores = <ComposerDraftStore>[];

  ComposerDraftStore newStore() {
    final store = ComposerDraftStore(storageDirectory: temp);
    stores.add(store);
    return store;
  }

  File draftFile() => File(
        '${temp.path}${Platform.pathSeparator}${ComposerDraftStore.fileName}',
      );

  Future<ComposerDraftStore> loadedFrom(String contents) async {
    draftFile().writeAsStringSync(contents);
    final store = newStore();
    await store.ready();
    return store;
  }

  setUp(() async {
    temp = await Directory.systemTemp.createTemp('w218-draft-store-');
  });

  tearDown(() async {
    // flush() cancels any pending debounce timer for each store.
    for (final store in stores) {
      store.flush();
    }
    stores.clear();
    if (await temp.exists()) {
      await temp.delete(recursive: true);
    }
  });

  test('missing draft file loads as empty for every key', () async {
    final store = newStore();
    await store.ready();
    expect(draftFile().existsSync(), isFalse);
    expect(store.read('s1'), isNull);
    expect(store.read(''), isNull);
  });

  test('non-JSON garbage is ignored and loads empty (catch branch)', () async {
    final store = await loadedFrom('this is not json {{{');
    expect(store.read('s1'), isNull);
    expect(store.read(''), isNull);
  });

  test('empty file is ignored and loads empty (catch branch)', () async {
    final store = await loadedFrom('');
    expect(store.read('s1'), isNull);
  });

  test('truncated JSON object is ignored and loads empty', () async {
    final store = await loadedFrom('{"version":1,"drafts":{"s1":"half');
    expect(store.read('s1'), isNull);
  });

  test('JSON list at top level loads empty (decoded is! Map)', () async {
    final store = await loadedFrom(jsonEncode(<dynamic>[
      <String, dynamic>{'s1': 'text'},
    ]));
    expect(store.read('s1'), isNull);
    expect(store.read(''), isNull);
  });

  test('JSON string at top level loads empty (decoded is! Map)', () async {
    final store = await loadedFrom(jsonEncode('just a string'));
    expect(store.read('s1'), isNull);
  });

  test('JSON number at top level loads empty (decoded is! Map)', () async {
    final store = await loadedFrom('42');
    expect(store.read('s1'), isNull);
  });

  test('map without a drafts key loads empty (drafts is! Map)', () async {
    final store = await loadedFrom(jsonEncode(<String, dynamic>{
      'version': 1,
      'other': <String, String>{'s1': 'text'},
    }));
    expect(store.read('s1'), isNull);
  });

  test('drafts as a list loads empty (drafts is! Map)', () async {
    final store = await loadedFrom(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': <dynamic>[
        <String, String>{'s1': 'text'},
      ],
    }));
    expect(store.read('s1'), isNull);
  });

  test('drafts as a string loads empty (drafts is! Map)', () async {
    final store = await loadedFrom(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': 's1=text',
    }));
    expect(store.read('s1'), isNull);
  });

  test('drafts as null loads empty (drafts is! Map)', () async {
    final store = await loadedFrom(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': null,
    }));
    expect(store.read('s1'), isNull);
  });

  test('non-string draft values are skipped, string values kept', () async {
    final store = await loadedFrom(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': <String, dynamic>{
        'good': 'kept',
        'num': 7,
        'bool': true,
        'nested': <String, String>{'x': 'y'},
        'list': <String>['z'],
        'nothing': null,
      },
    }));
    expect(store.read('good'), 'kept');
    expect(store.read('num'), isNull);
    expect(store.read('bool'), isNull);
    expect(store.read('nested'), isNull);
    expect(store.read('list'), isNull);
    expect(store.read('nothing'), isNull);
  });

  test('valid file round-trips through a fresh store instance', () async {
    draftFile().writeAsStringSync(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': <String, String>{'s1': 'alpha', 's2': 'beta', '': 'pre-session'},
    }));
    final store = newStore();
    await store.ready();
    expect(store.read('s1'), 'alpha');
    expect(store.read('s2'), 'beta');
    expect(store.read(''), 'pre-session');
    expect(store.read('unknown'), isNull);
  });

  test('write then flush persists per-session drafts a new store reloads',
      () async {
    final store = newStore();
    await store.ready();
    store.write('a', 'draft-a');
    store.write('b', 'draft-b');
    store.write('', 'draft-empty-key');
    store.flush();

    final decoded =
        jsonDecode(draftFile().readAsStringSync()) as Map<String, dynamic>;
    expect(decoded['version'], 1);
    expect(decoded['drafts'], <String, String>{
      'a': 'draft-a',
      'b': 'draft-b',
      '': 'draft-empty-key',
    });

    final reloaded = newStore();
    await reloaded.ready();
    expect(reloaded.read('a'), 'draft-a');
    expect(reloaded.read('b'), 'draft-b');
    expect(reloaded.read(''), 'draft-empty-key');
  });

  test('writing one session does not disturb another session', () async {
    final store = newStore();
    await store.ready();
    store.write('a', 'one');
    store.write('b', 'two');
    store.write('a', 'one-updated');
    expect(store.read('a'), 'one-updated');
    expect(store.read('b'), 'two');
    store.flush();

    final reloaded = newStore();
    await reloaded.ready();
    expect(reloaded.read('a'), 'one-updated');
    expect(reloaded.read('b'), 'two');
  });

  test('empty write deletes only that session draft (clear semantics)',
      () async {
    draftFile().writeAsStringSync(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': <String, String>{'s1': 'stale', 's2': 'keep'},
    }));
    final store = newStore();
    await store.ready();
    store.write('s1', '');
    expect(store.read('s1'), isNull);
    expect(store.read('s2'), 'keep');
    store.flush();

    final reloaded = newStore();
    await reloaded.ready();
    expect(reloaded.read('s1'), isNull);
    expect(reloaded.read('s2'), 'keep');
  });

  test('corrupt file is replaced by valid JSON on the next flush', () async {
    final store = await loadedFrom('garbage!!!');
    store.write('s1', 'fresh');
    store.flush();

    final decoded =
        jsonDecode(draftFile().readAsStringSync()) as Map<String, dynamic>;
    expect((decoded['drafts'] as Map)['s1'], 'fresh');
  });

  test('write before ready overrides the disk value for that key', () async {
    draftFile().writeAsStringSync(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': <String, String>{'s1': 'on-disk', 's2': 'untouched'},
    }));
    final store = newStore();
    store.write('s1', 'typed-early');
    await store.ready();
    expect(store.read('s1'), 'typed-early');
    expect(store.read('s2'), 'untouched');
  });

  test('clear before ready wins over the disk draft for that key', () async {
    draftFile().writeAsStringSync(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': <String, String>{'s1': 'on-disk', 's2': 'untouched'},
    }));
    final store = newStore();
    store.write('s1', '');
    await store.ready();
    expect(store.read('s1'), isNull);
    expect(store.read('s2'), 'untouched');
  });

  test('ready is idempotent: repeated calls keep the same loaded drafts',
      () async {
    final store = await loadedFrom(jsonEncode(<String, dynamic>{
      'version': 1,
      'drafts': <String, String>{'s1': 'stable'},
    }));
    await store.ready();
    await store.ready();
    expect(store.read('s1'), 'stable');
  });
}
