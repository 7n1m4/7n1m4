// SPDX-License-Identifier: MIT

// Edge cases of ComposerDraftStore: saving/loading/clearing per-session
// drafts, empty drafts, attachment metadata preserved as the draft string,
// and the missing-session fallback returning null.

import 'dart:convert';
import 'dart:io';

import 'package:anima_control/features/chat/composer_draft_store.dart';
import 'package:flutter_test/flutter_test.dart';

Directory _storeDir(String name) =>
    Directory.systemTemp.createTempSync('nem042-$name-');

void _cleanup(Directory dir) {
  if (dir.existsSync()) dir.deleteSync(recursive: true);
}

void main() {
  group('ComposerDraftStore per-session drafts', () {
    test('write then read round-trips a session draft', () async {
      final dir = _storeDir('roundtrip');
      try {
        final store = ComposerDraftStore(storageDirectory: dir);
        await store.ready();
        store.write('session-a', 'hello draft');
        store.flush();
        expect(store.read('session-a'), 'hello draft');
      } finally {
        _cleanup(dir);
      }
    });

    test('empty text removes the draft entry', () async {
      final dir = _storeDir('clear');
      try {
        final store = ComposerDraftStore(storageDirectory: dir);
        await store.ready();
        store.write('session-a', 'hello draft');
        store.flush();
        expect(store.read('session-a'), 'hello draft');

        store.write('session-a', '');
        store.flush();
        expect(store.read('session-a'), isNull);
      } finally {
        _cleanup(dir);
      }
    });

    test('missing session falls back to null', () async {
      final dir = _storeDir('missing');
      try {
        final store = ComposerDraftStore(storageDirectory: dir);
        await store.ready();
        expect(store.read('never-written'), isNull);
        expect(store.read(''), isNull);
      } finally {
        _cleanup(dir);
      }
    });

    test('empty key holds a pre-session draft', () async {
      final dir = _storeDir('empty-key');
      try {
        final store = ComposerDraftStore(storageDirectory: dir);
        await store.ready();
        store.write('', 'typed before session exists');
        store.flush();
        expect(store.read(''), 'typed before session exists');
      } finally {
        _cleanup(dir);
      }
    });

    test('attachment metadata is preserved as the draft string', () async {
      final dir = _storeDir('attachments');
      try {
        final store = ComposerDraftStore(storageDirectory: dir);
        await store.ready();
        final metadata = jsonEncode(<String, dynamic>{
          'attachments': <String, dynamic>{
            'image-1': <String, dynamic>{
              'mime': 'image/png',
              'size': 12345,
            },
          },
        });
        store.write('session-a', metadata);
        store.flush();
        expect(store.read('session-a'), metadata);
        expect(jsonDecode(store.read('session-a')!),
            isA<Map<String, dynamic>>());
      } finally {
        _cleanup(dir);
      }
    });

    test('draft persists across store instances sharing a directory', () async {
      final dir = _storeDir('persist');
      try {
        final first = ComposerDraftStore(storageDirectory: dir);
        await first.ready();
        first.write('session-a', 'survives restart');
        first.flush();

        final second = ComposerDraftStore(storageDirectory: dir);
        await second.ready();
        expect(second.read('session-a'), 'survives restart');
      } finally {
        _cleanup(dir);
      }
    });
  });
}
