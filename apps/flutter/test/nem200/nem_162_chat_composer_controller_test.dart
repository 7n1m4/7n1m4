// SPDX-License-Identifier: MIT

// Deterministic edge-case coverage for `ChatComposerController`:
// attachments, draft state, submission guards, error/clear/dispose edge cases.
// No socket, no daemon, no wall-clock waits.

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/legacy/settings/chat_values.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/features/chat/composer_draft_store.dart';

/// Deterministic DaemonClient double driving the composer's RPC surface.
class _ComposerTestClient extends DaemonClient {
  _ComposerTestClient({this.chatSendError})
      : super(transportFactory: () => throw StateError('no transport'));

  final Object? chatSendError;

  int chatSendCalls = 0;
  final List<String> cancelledSessions = <String>[];
  Completer<Map<String, dynamic>>? _deferred;

  @override
  DaemonStatus get snapshot => const DaemonStatus(
        state: DaemonConnectionState.connected,
      );

  void completeSettings([Map<String, dynamic>? value]) {
    _deferred?.complete(value ?? const <String, dynamic>{});
  }

  void deferSettings() => _deferred = Completer<Map<String, dynamic>>();

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (_deferred != null) return _deferred!.future;
    return const <String, dynamic>{};
  }

  @override
  Future<ChatSendResult> chatSend({
    required String sessionId,
    required String content,
    bool genUi = true,
    Map<String, dynamic>? persona,
    List<Map<String, dynamic>>? attachments,
    bool? toolsEnabled,
    String? sceneHint,
  }) async {
    chatSendCalls++;
    if (chatSendError != null) throw chatSendError!;
    return const ChatSendResult(sessionId: 's-ack', messageId: 'm-ack');
  }

  @override
  Future<bool> cancelChat(String sessionId) async {
    cancelledSessions.add(sessionId);
    return true;
  }

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async => null;
}

Future<ComposerDraftStore> _freshStore() async =>
    ComposerDraftStore(
      storageDirectory: await Directory.systemTemp.createTemp('nem162_'),
    );

void main() {
  group('ChatComposerController', () {
    test('defaults: safe send/suggest modes, attachment bounds, idle state',
        () {
      final client = _ComposerTestClient();
      final controller = ChatComposerController(client: client);
      expect(controller.sendMode, ChatComposerController.defaultSendMode);
      expect(controller.sendMode, 'enter');
      expect(controller.suggestMode, 'double-enter');
      expect(
        chatSendModes,
        <String>{'enter', 'ctrl-enter', 'double-enter'},
      );
      expect(
        chatSuggestModes,
        <String>{'enter', 'ctrl-enter', 'double-enter', 'disabled'},
      );
      expect(ChatComposerController.maxAttachmentCount, 4);
      expect(ChatComposerController.maxAttachmentBytes, 128 * 1024);
      expect(
        ChatComposerController.allowedAttachmentMimeTypes,
        <String>{
          'image/png',
          'image/jpeg',
          'image/webp',
          'image/gif',
        },
      );
      expect(controller.isComposing, isFalse);
      expect(controller.canStop, isFalse);
      expect(controller.error, isNull);
      expect(controller.attachments, isEmpty);
      expect(controller.sessionId, isNull);
      expect(controller.input.text, isEmpty);
    });

    test('empty text with no attachments is refused without error', () async {
      final client = _ComposerTestClient();
      final controller = ChatComposerController(client: client);
      final mid = await controller.handleSend();
      expect(mid, isNull);
      expect(controller.isComposing, isFalse);
      expect(controller.error, isNull);
      expect(client.chatSendCalls, 0);
    });

    test('text-only send commits, clears draft/input, returns message id',
        () async {
      final client = _ComposerTestClient();
      final committed = <String>[];
      final controller = ChatComposerController(
        client: client,
        onMessageCommitted: committed.add,
        draftStore: await _freshStore(),
      );
      controller.input.text = 'hello';
      final mid = await controller.handleSend();
      expect(mid, 'm-ack');
      expect(committed, ['hello']);
      expect(controller.input.text, isEmpty);
      // The ack is early: the turn is still streaming until finishTurn.
      expect(controller.isComposing, isTrue);
      expect(controller.error, isNull);
      expect(client.chatSendCalls, 1);
      controller.finishTurn(turnId: 'm-ack');
      expect(controller.isComposing, isFalse);
    });

    test('send while already composing is refused', () async {
      final client = _ComposerTestClient();
      final controller = ChatComposerController(
        client: client,
        draftStore: await _freshStore(),
      );
      controller.input.text = 'hello';
      client.deferSettings();
      final first = controller.handleSend();
      expect(controller.isComposing, isTrue);
      final second = await controller.handleSend();
      expect(second, isNull);
      client.completeSettings();
      await first;
      expect(controller.isComposing, isTrue);
      controller.finishTurn();
      expect(controller.isComposing, isFalse);
    });

    test('failed send restores text, sets error, files draft; clearError idempotent',
        () async {
      final client = _ComposerTestClient(
        chatSendError: const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'upstream gone',
        ),
      );
      final committed = <String>[];
      final store = await _freshStore();
      final controller = ChatComposerController(
        client: client,
        onMessageCommitted: committed.add,
        draftStore: store,
      );
      controller.input.text = 'hello';
      final mid = await controller.handleSend();
      expect(mid, isNull);
      expect(committed, ['hello']);
      expect(controller.input.text, 'hello');
      expect(controller.error, 'upstream gone');
      expect(controller.isComposing, isFalse);
      expect(store.read(''), 'hello');
      controller.clearError();
      expect(controller.error, isNull);
      controller.clearError(); // idempotent when already clear
      expect(controller.error, isNull);
    });

    test('non-image audio attachment is refused; draft and attachments stay',
        () async {
      final client = _ComposerTestClient();
      final controller = ChatComposerController(
        client: client,
        draftStore: await _freshStore(),
      );
      controller.input.text = 'send this';
      controller.addAttachment(
        'audio',
        'file:///tmp/voice.ogg',
        bytes: Uint8List.fromList(<int>[1, 2, 3]),
        mimeType: 'audio/ogg',
        fileName: 'voice.ogg',
      );
      expect(controller.attachments, hasLength(1));
      final mid = await controller.handleSend();
      expect(mid, isNull);
      expect(controller.error, isNotNull);
      expect(controller.isComposing, isFalse);
      expect(controller.input.text, 'send this');
      expect(controller.attachments, hasLength(1));
      expect(client.chatSendCalls, 0);
    });

    test('oversized image attachment is refused without truncation',
        () async {
      final client = _ComposerTestClient();
      final controller = ChatComposerController(
        client: client,
        draftStore: await _freshStore(),
      );
      final oversized = Uint8List.fromList(
        List.filled(ChatComposerController.maxAttachmentBytes + 1, 0),
      );
      controller.addAttachment(
        'image',
        'file:///tmp/big.png',
        bytes: oversized,
        mimeType: 'image/png',
        fileName: 'big.png',
      );
      final mid = await controller.handleSend();
      expect(mid, isNull);
      expect(controller.error, 'Attachment is too large to send.');
      expect(controller.attachments, hasLength(1));
      expect(controller.input.text, isEmpty);
      expect(client.chatSendCalls, 0);
    });

    test('more than maxAttachmentCount images is refused', () async {
      final client = _ComposerTestClient();
      final controller = ChatComposerController(
        client: client,
        draftStore: await _freshStore(),
      );
      for (var i = 0;
          i < ChatComposerController.maxAttachmentCount + 1;
          i++) {
        controller.addAttachment(
          'image',
          'file:///tmp/img$i.png',
          bytes: Uint8List.fromList(<int>[i]),
          mimeType: 'image/png',
          fileName: 'img$i.png',
        );
      }
      final mid = await controller.handleSend();
      expect(mid, isNull);
      expect(
        controller.error,
        'Too many attachments. Send at most ${ChatComposerController.maxAttachmentCount} images.',
      );
      expect(controller.attachments,
          hasLength(ChatComposerController.maxAttachmentCount + 1));
      expect(client.chatSendCalls, 0);
    });

    test('session switch parks outgoing draft under old key and restores',
        () async {
      final store = await _freshStore();
      final client = _ComposerTestClient();
      final controller = ChatComposerController(
        client: client,
        sessionId: 'old',
        draftStore: store,
      );
      controller.input.text = 'draft in old';
      controller.sessionId = 'new';
      expect(store.read('old'), 'draft in old');
      expect(controller.input.text, isEmpty);
      expect(controller.sessionId, 'new');

      controller.input.text = 'draft in new';
      controller.sessionId = 'old';
      await Future<void>.delayed(Duration.zero);
      expect(store.read('new'), 'draft in new');
      expect(controller.input.text, 'draft in old');
      expect(controller.sessionId, 'old');
    });

    test('recall previous then next round-trips the draft', () async {
      final client = _ComposerTestClient();
      final controller = ChatComposerController(
        client: client,
        draftStore: await _freshStore(),
      );
      controller.input.text = 'sent earlier';
      await controller.handleSend();
      expect(controller.recallPrevious(), isTrue);
      expect(controller.input.text, 'sent earlier');
      expect(controller.recallNext(), isTrue);
      expect(controller.input.text, isEmpty);
      expect(controller.recallNext(), isFalse); // already at empty
    });
  });
}
