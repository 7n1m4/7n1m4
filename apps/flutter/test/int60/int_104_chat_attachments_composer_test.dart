// SPDX-License-Identifier: MIT

// Deterministic controller integration tests for the chat composer:
// per-session drafts, attachments add/remove/size bounds, and send-state
// gating. Wired to MockDaemonServer so no real daemon or network is involved.

import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/features/chat/composer_draft_store.dart';

import '../support/mock_daemon_server.dart';

Future<({
  DaemonClient client,
  MockDaemonServer server,
  ComposerDraftStore drafts,
  TextEditingController input,
})> _connectMockWithStore() async {
  final dir = await Directory.systemTemp.createTemp('int104_composer_');
  final drafts = ComposerDraftStore(storageDirectory: dir);
  await drafts.ready();
  final pair = await createConnectedMockClient();
  final input = TextEditingController();
  return (
    client: pair.client,
    server: pair.server,
    drafts: drafts,
    input: input,
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('int60_chat_attachments_composer', () {
    test('typed draft is persisted per session in the store', () async {
      final env = await _connectMockWithStore();

      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      controller.input.text = 'hello world';

      expect(controller.input.text, 'hello world');
      // No session yet => draft lives under the empty key.
      expect(env.drafts.read(''), 'hello world');

      controller.dispose();
      env.input.dispose();
    });

    test('session switch parks draft and restores it on return', () async {
      final env = await _connectMockWithStore();

      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      controller.input.text = 'draft-a';

      expect(env.drafts.read(''), 'draft-a');

      controller.sessionId = 's1';
      // restoreDraft() is async; flush the microtask so the parked draft lands
      // under '' and the (empty) draft under 's1' restores.
      await Future.microtask(() {});
      expect(controller.input.text, '');
      expect(env.drafts.read(''), 'draft-a');

      controller.input.text = 'draft-b';
      expect(env.drafts.read('s1'), 'draft-b');

      controller.sessionId = '';
      await Future.microtask(() {});
      expect(controller.input.text, 'draft-a');
      expect(env.drafts.read(''), 'draft-a');

      controller.dispose();
      env.input.dispose();
    });

    test('attachments add and remove, invalid index is a no-op', () async {
      final env = await _connectMockWithStore();

      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      expect(controller.attachments, isEmpty);

      controller.addAttachment(
        'image',
        'file:///a.png',
        bytes: Uint8List(8),
        mimeType: 'image/png',
        fileName: 'a.png',
      );
      expect(controller.attachments, hasLength(1));

      controller.addAttachment(
        'image',
        'file:///b.png',
        bytes: Uint8List(8),
        mimeType: 'image/png',
        fileName: 'b.png',
      );
      expect(controller.attachments, hasLength(2));

      controller.removeAttachmentAt(0);
      expect(controller.attachments, hasLength(1));
      expect(controller.attachments.first.fileName, 'b.png');

      controller.removeAttachmentAt(-1);
      controller.removeAttachmentAt(99);
      expect(controller.attachments, hasLength(1));

      controller.removeAttachmentAt(0);
      expect(controller.attachments, isEmpty);

      controller.dispose();
      env.input.dispose();
    });

    test('more than maxAttachmentCount images is refused on send', () async {
      final env = await _connectMockWithStore();

      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      controller.sessionId = 's1';
      for (var i = 0;
          i < ChatComposerController.maxAttachmentCount + 1;
          i++) {
        controller.addAttachment(
          'image',
          'file:///a$i.png',
          bytes: Uint8List(8),
          mimeType: 'image/png',
          fileName: 'a$i.png',
        );
      }
      controller.input.text = 'text';

      expect(await controller.handleSend(), isNull);
      expect(controller.error, contains('Too many attachments'));
      expect(controller.attachments, hasLength(5));
      expect(controller.isComposing, isFalse);

      controller.dispose();
      env.input.dispose();
    });

    test('attachment over maxAttachmentBytes is refused', () async {
      final env = await _connectMockWithStore();

      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      controller.sessionId = 's1';
      controller.addAttachment(
        'image',
        'file:///big.png',
        bytes: Uint8List(ChatComposerController.maxAttachmentBytes + 1),
        mimeType: 'image/png',
        fileName: 'big.png',
      );
      controller.input.text = 'text';

      expect(await controller.handleSend(), isNull);
      expect(controller.error, contains('too large'));
      expect(controller.attachments, hasLength(1));
      expect(controller.isComposing, isFalse);

      controller.dispose();
      env.input.dispose();
    });

    test('total attachment bytes over bound is refused', () async {
      final env = await _connectMockWithStore();

      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      controller.sessionId = 's1';
      // Each attachment is under the per-attachment cap, but four of them
      // exceed the 3 * maxAttachmentBytes total cap.
      for (var i = 0; i < 4; i++) {
        controller.addAttachment(
          'image',
          'file:///t$i.png',
          bytes: Uint8List(100000),
          mimeType: 'image/png',
          fileName: 't$i.png',
        );
      }
      controller.input.text = 'text';

      expect(await controller.handleSend(), isNull);
      expect(controller.error, contains('too large'));
      expect(controller.attachments, hasLength(4));
      expect(controller.isComposing, isFalse);

      controller.dispose();
      env.input.dispose();
    });

    test('non-image attachment is refused locally', () async {
      final env = await _connectMockWithStore();

      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      controller.sessionId = 's1';
      controller.addAttachment(
        'audio',
        'file:///a.mp3',
        bytes: Uint8List(8),
        mimeType: 'audio/mpeg',
        fileName: 'a.mp3',
      );
      controller.input.text = 'text';

      expect(await controller.handleSend(), isNull);
      expect(controller.error, isNotNull);
      expect(controller.attachments, hasLength(1));
      expect(controller.isComposing, isFalse);

      controller.dispose();
      env.input.dispose();
    });

    test(
        'send-state gating: busy send rejected, success clears draft and '
        'attachments, stop cancels the turn',
        () async {
      final env = await _connectMockWithStore();

      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      controller.sessionId = 's1';
      controller.addAttachment(
        'image',
        'file:///a.png',
        bytes: Uint8List(8),
        mimeType: 'image/png',
        fileName: 'a.png',
      );
      controller.input.text = 'send me';

      expect(env.client.snapshot.isConnected, isTrue);
      final mid = await controller.handleSend();
      expect(mid, isNotNull);
      expect(controller.isComposing, isTrue);
      expect(controller.input.text, isEmpty);
      expect(env.drafts.read(''), isNull);
      expect(controller.attachments, isEmpty);

      // While composing, a second send is refused.
      controller.input.text = 'retry';
      expect(await controller.handleSend(), isNull);
      expect(controller.isComposing, isTrue);

      expect(await controller.stopGeneration(), isTrue);
      expect(controller.isComposing, isFalse);
      controller.finishTurn();
      expect(controller.isComposing, isFalse);

      controller.dispose();
      env.input.dispose();
    });

    test('failed send puts the draft back and keeps attachments', () async {
      final env = await _connectMockWithStore();

      env.server.failNext('chat.send', 'rpc', 'send failed');
      final controller = ChatComposerController(
        client: env.client,
        draftStore: env.drafts,
      );

      controller.sessionId = 's1';
      controller.addAttachment(
        'image',
        'file:///a.png',
        bytes: Uint8List(8),
        mimeType: 'image/png',
        fileName: 'a.png',
      );
      controller.input.text = 'original';

      expect(await controller.handleSend(), isNull);
      expect(controller.error, isNotNull);
      expect(controller.isComposing, isFalse);
      expect(controller.input.text, 'original');
      expect(controller.attachments, hasLength(1));

      controller.dispose();
      env.input.dispose();
    });
  });
}
