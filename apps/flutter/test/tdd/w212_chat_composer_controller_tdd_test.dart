// SPDX-License-Identifier: MIT

// ChatComposerController uncovered branches: attachment MIME inference and
// daemon-bound validation, clearError, the already-sending / not-connected
// send guards, DaemonClientException draft restore, early-frame dedup/replay,
// and disposed-controller no-ops. Drives the real controller against
// FakeChatClient (subclassed only to capture/block chat.send); no daemon,
// no platform channel (drafts go to a temp directory).

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/features/chat/composer_draft_store.dart';

import '../support/fakes.dart';

/// Captures the exact `chat.send` arguments the controller builds, and can
/// block the RPC on [gate] or fail it with [throwOnSend].
class _CaptureClient extends FakeChatClient {
  int sendCount = 0;
  String? lastContent;
  List<Map<String, dynamic>>? lastAttachments;
  Completer<ChatSendResult>? gate;
  Object? throwOnSend;

  @override
  Future<ChatSendResult> chatSend({
    required String sessionId,
    required String content,
    bool genUi = true,
    Map<String, dynamic>? persona,
    List<Map<String, dynamic>>? attachments,
    String? sceneHint,
    bool? toolsEnabled,
  }) async {
    sendCount++;
    lastContent = content;
    lastAttachments = attachments;
    final failure = throwOnSend;
    if (failure != null) throw failure;
    final pending = gate;
    if (pending != null) return pending.future;
    return const ChatSendResult(sessionId: 's1', messageId: 'm-1');
  }
}

Future<void> _until(bool Function() condition) async {
  for (var i = 0; i < 200 && !condition(); i++) {
    await Future<void>.value();
  }
}

void main() {
  late Directory temp;

  setUp(() async {
    temp = await Directory.systemTemp.createTemp('w212-composer-test-');
  });

  tearDown(() async {
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  _CaptureClient makeClient({bool connected = true}) {
    final client = _CaptureClient();
    addTearDown(client.dispose);
    if (connected) client.emitStatus(DaemonConnectionState.connected);
    return client;
  }

  ChatComposerController makeController(
    FakeChatClient client, {
    bool autoDispose = true,
  }) {
    final controller = ChatComposerController(
      client: client,
      sessionId: 's1',
      draftStore: ComposerDraftStore(storageDirectory: temp),
    );
    if (autoDispose) addTearDown(controller.dispose);
    return controller;
  }

  Uint8List smallBytes() => Uint8List.fromList(<int>[1, 2, 3]);

  // --- MIME inference from fileName (lines 259-263) ----------------------

  const mimeCases = <String, String>{
    'photo.png': 'image/png',
    'photo.jpg': 'image/jpeg',
    'photo.jpeg': 'image/jpeg',
    'photo.webp': 'image/webp',
    'photo.gif': 'image/gif',
    'PHOTO.JPG': 'image/jpeg',
    'PHOTO.PnG': 'image/png',
  };
  for (final entry in mimeCases.entries) {
    test('infers ${entry.value} from "${entry.key}" and sends it', () async {
      final client = makeClient();
      final controller = makeController(client);
      controller.input.text = 'look';
      controller.addAttachment(
        'image',
        'file:///picked/${entry.key}',
        bytes: smallBytes(),
        fileName: entry.key,
      );

      final mid = await controller.handleSend();

      expect(mid, 'm-1');
      expect(client.sendCount, 1);
      final sent = client.lastAttachments!;
      expect(sent, hasLength(1));
      expect(sent.single['mimeType'], entry.value);
      expect(sent.single['data'], base64Encode(<int>[1, 2, 3]));
      expect(sent.single['fileName'], entry.key);
      expect(sent.single['url'], 'file:///picked/${entry.key}');
      expect(controller.attachments, isEmpty);
      expect(controller.error, isNull);
    });
  }

  test('explicit uppercase MIME is lowercased and allowlisted', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'look';
    controller.addAttachment(
      'image',
      'file:///picked/x.JPG',
      bytes: smallBytes(),
      mimeType: 'IMAGE/JPEG',
      fileName: 'x.JPG',
    );

    expect(await controller.handleSend(), 'm-1');
    expect(client.lastAttachments!.single['mimeType'], 'image/jpeg');
  });

  test('fileName without a known extension is refused, draft intact', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    controller.addAttachment(
      'image',
      'file:///picked/noext',
      bytes: smallBytes(),
      fileName: 'noext',
    );

    expect(await controller.handleSend(), isNull);

    expect(client.sendCount, 0);
    expect(controller.error, contains('not supported'));
    expect(controller.input.text, 'keep me');
    expect(controller.attachments, hasLength(1));
    expect(controller.isComposing, isFalse);
  });

  test('disallowed explicit MIME is refused even with a .png name', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    controller.addAttachment(
      'image',
      'file:///picked/x.png',
      bytes: smallBytes(),
      mimeType: 'image/bmp',
      fileName: 'x.png',
    );

    expect(await controller.handleSend(), isNull);
    expect(client.sendCount, 0);
    expect(controller.error, contains('not supported'));
    expect(controller.input.text, 'keep me');
  });

  test('audio attachment is refused locally with the daemon error', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    controller.addAttachment(
      'audio',
      'file:///picked/a.mp3',
      bytes: smallBytes(),
      mimeType: 'audio/mpeg',
      fileName: 'a.mp3',
    );

    expect(await controller.handleSend(), isNull);
    expect(client.sendCount, 0);
    expect(controller.error, contains('not supported'));
    expect(controller.input.text, 'keep me');
    expect(controller.attachments, hasLength(1));
  });

  test('image attachment without bytes is refused', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    controller.addAttachment(
      'image',
      'file:///picked/x.png',
      fileName: 'x.png',
    );

    expect(await controller.handleSend(), isNull);
    expect(client.sendCount, 0);
    expect(controller.error, contains('not supported'));
  });

  // --- Attachment bounds (lines 694, 720, 725, 731, 735) -----------------

  test('more than maxAttachmentCount attachments is refused', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    for (var i = 0; i < ChatComposerController.maxAttachmentCount + 1; i++) {
      controller.addAttachment(
        'image',
        'file:///picked/$i.png',
        bytes: smallBytes(),
        fileName: '$i.png',
      );
    }

    expect(await controller.handleSend(), isNull);

    expect(client.sendCount, 0);
    expect(
      controller.error,
      'Too many attachments. Send at most '
      '${ChatComposerController.maxAttachmentCount} images.',
    );
    expect(controller.input.text, 'keep me');
    expect(
      controller.attachments,
      hasLength(ChatComposerController.maxAttachmentCount + 1),
    );
  });

  test('a single attachment over maxAttachmentBytes is refused', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    controller.addAttachment(
      'image',
      'file:///picked/big.png',
      bytes: Uint8List(ChatComposerController.maxAttachmentBytes + 1),
      fileName: 'big.png',
    );

    expect(await controller.handleSend(), isNull);

    expect(client.sendCount, 0);
    expect(controller.error, 'Attachment is too large to send.');
    expect(controller.input.text, 'keep me');
  });

  test('attachments over the total byte cap are refused', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    // Each fits the single cap; together they exceed the total cap.
    for (var i = 0; i < ChatComposerController.maxAttachmentCount; i++) {
      controller.addAttachment(
        'image',
        'file:///picked/$i.png',
        bytes: Uint8List(ChatComposerController.maxAttachmentBytes),
        fileName: '$i.png',
      );
    }

    expect(await controller.handleSend(), isNull);

    expect(client.sendCount, 0);
    expect(controller.error, 'Attachments are too large to send.');
    expect(controller.input.text, 'keep me');
  });

  test('fileName over the UTF-8 byte cap is refused', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    // 129 two-byte runes + ".png" = 262 UTF-8 bytes (133 chars).
    final longName = '${'é' * 129}.png';
    expect(
      utf8.encode(longName).length,
      greaterThan(ChatComposerController.maxAttachmentFileNameBytes),
    );
    controller.addAttachment(
      'image',
      'file:///picked/x.png',
      bytes: smallBytes(),
      mimeType: 'image/png',
      fileName: longName,
    );

    expect(await controller.handleSend(), isNull);

    expect(client.sendCount, 0);
    expect(controller.error, 'Attachment file name is too long.');
    expect(controller.input.text, 'keep me');
  });

  test('URL over the byte cap is refused', () async {
    final client = makeClient();
    final controller = makeController(client);
    controller.input.text = 'keep me';
    final longUrl = 'file:///${'a' * 2050}';
    expect(
      utf8.encode(longUrl).length,
      greaterThan(ChatComposerController.maxAttachmentUrlBytes),
    );
    controller.addAttachment(
      'image',
      longUrl,
      bytes: smallBytes(),
      mimeType: 'image/png',
      fileName: 'x.png',
    );

    expect(await controller.handleSend(), isNull);

    expect(client.sendCount, 0);
    expect(controller.error, 'Attachment URL is too long.');
    expect(controller.input.text, 'keep me');
  });

  // --- clearError (lines 376-379) ----------------------------------------

  test('clearError clears the error once and notifies only on change', () async {
    final client = makeClient(connected: false);
    final controller = makeController(client);
    controller.input.text = 'hi';
    expect(await controller.handleSend(), isNull);
    expect(controller.error, 'Not connected to the daemon.');

    var notifications = 0;
    controller.addListener(() => notifications++);

    controller.clearError();
    expect(controller.error, isNull);
    expect(notifications, 1);

    controller.clearError();
    expect(controller.error, isNull);
    expect(notifications, 1);
  });

  // --- Send guards (lines 761, 772) --------------------------------------

  test('send while disconnected fails without calling chat.send', () async {
    final client = makeClient(connected: false);
    final controller = makeController(client);
    controller.input.text = 'draft text';

    expect(await controller.handleSend(), isNull);

    expect(client.sendCount, 0);
    expect(controller.error, 'Not connected to the daemon.');
    expect(controller.input.text, 'draft text');
    expect(controller.isComposing, isFalse);
  });

  test('second send while one is in flight returns null, no double RPC',
      () async {
    final client = makeClient();
    client.gate = Completer<ChatSendResult>();
    final controller = makeController(client);
    final committed = <String>[];
    controller.onMessageCommitted = committed.add;
    controller.input.text = 'hello';

    final first = controller.handleSend();
    await _until(() => client.sendCount == 1);
    expect(client.sendCount, 1);
    expect(controller.isComposing, isTrue);
    expect(committed, <String>['hello']);

    expect(await controller.handleSend(), isNull);
    expect(client.sendCount, 1);
    expect(committed, <String>['hello']);

    client.gate!.complete(
      const ChatSendResult(sessionId: 's1', messageId: 'm-1'),
    );
    expect(await first, 'm-1');
    expect(controller.input.text, isEmpty);
  });

  // --- DaemonClientException in the send path (lines 891-894, 907) -------

  test('DaemonClientException on send sets error and restores the draft',
      () async {
    final client = makeClient();
    client.throwOnSend = const DaemonClientException(
      kind: DaemonFailureKind.rpc,
      message: 'daemon exploded',
    );
    final controller = makeController(client);
    controller.input.text = 'restore me';
    controller.addAttachment(
      'image',
      'file:///picked/x.png',
      bytes: smallBytes(),
      fileName: 'x.png',
    );

    expect(await controller.handleSend(), isNull);

    expect(controller.error, 'daemon exploded');
    expect(controller.input.text, 'restore me');
    expect(controller.attachments, hasLength(1));
    expect(controller.isComposing, isFalse);
    // The failed text was rolled back out of recall history.
    expect(controller.recallPrevious(), isFalse);
  });

  test('non-daemon send failure surfaces as "Could not send message"', () async {
    final client = makeClient();
    client.throwOnSend = StateError('socket gone');
    final controller = makeController(client);
    controller.input.text = 'restore me too';

    expect(await controller.handleSend(), isNull);

    expect(controller.error, contains('Could not send message'));
    expect(controller.input.text, 'restore me too');
    expect(controller.isComposing, isFalse);
  });

  // --- addAttachment guards (lines 623-624) ------------------------------

  test('addAttachment ignores unknown types and blank urls without notify',
      () async {
    final client = makeClient();
    final controller = makeController(client);
    var notifications = 0;
    controller.addListener(() => notifications++);

    controller.addAttachment('file', 'file:///picked/x.png');
    controller.addAttachment('image', '   ');
    controller.addAttachment('image', '');

    expect(controller.attachments, isEmpty);
    expect(notifications, 0);

    controller.addAttachment('image', 'file:///picked/x.png');
    expect(controller.attachments, hasLength(1));
    expect(notifications, 1);

    controller.removeAttachmentAt(5);
    controller.removeAttachmentAt(-1);
    expect(controller.attachments, hasLength(1));
    expect(notifications, 1);

    controller.removeAttachmentAt(0);
    expect(controller.attachments, isEmpty);
    expect(notifications, 2);
  });

  // --- Early-frame buffer: stamp dedup + ordered replay (571-572, 590) ---

  test('pre-ack frames dedup by stamp and replay in wire order', () async {
    final client = makeClient();
    client.gate = Completer<ChatSendResult>();
    final controller = makeController(client);
    controller.input.text = 'hi';
    final replayed = <Map<String, dynamic>>[];
    controller.onEarlyFrame = replayed.add;

    final pending = controller.handleSend();
    await _until(() => client.sendCount == 1);

    expect(
      controller.bufferEarlyFrame('m-1', <String, dynamic>{
        'delta': 'a',
        'seq': 2,
        'index': 1,
      }),
      isTrue,
    );
    // Exact bus replay of the same stamp: refused, consumes no slot.
    expect(
      controller.bufferEarlyFrame('m-1', <String, dynamic>{
        'delta': 'a',
        'seq': 2,
        'index': 1,
      }),
      isFalse,
    );
    expect(
      controller.bufferEarlyFrame('m-1', <String, dynamic>{
        'delta': 'b',
        'seq': 1,
        'index': 0,
      }),
      isTrue,
    );
    // A stale turn's frame is buffered but discarded at flush.
    expect(
      controller.bufferEarlyFrame('other-turn', <String, dynamic>{
        'delta': 'stale',
        'seq': 9,
        'index': 9,
      }),
      isTrue,
    );
    expect(
      controller.bufferEarlyFrame('m-1', <String, dynamic>{
        'delta': '',
        'final': true,
        'seq': 3,
        'index': 2,
      }),
      isTrue,
    );

    client.gate!.complete(
      const ChatSendResult(sessionId: 's1', messageId: 'm-1'),
    );
    expect(await pending, 'm-1');

    final deltas = replayed.map((f) => f['delta']).toList();
    expect(deltas, <Object?>['b', 'a', '']);
    expect(replayed.last['final'], isTrue);
    expect(controller.isActiveTurn('m-1'), isTrue);
    expect(controller.isActiveTurn('other-turn'), isFalse);

    // A mismatched turnId cannot finish the owning turn.
    controller.finishTurn(turnId: 'other-turn');
    expect(controller.isComposing, isTrue);
    controller.finishTurn(turnId: 'm-1');
    expect(controller.isComposing, isFalse);
  });

  // --- restoreDraft on an empty store (line 869 branch) ------------------

  test('restoreDraft with no stored draft leaves the input empty, silent',
      () async {
    final client = makeClient();
    final controller = makeController(client);
    var notifications = 0;
    controller.addListener(() => notifications++);

    await controller.restoreDraft();

    expect(controller.input.text, isEmpty);
    expect(notifications, 0);
  });

  // --- Disposed controller no-ops (lines 848, 879-882, 923) --------------

  test('handleSend after dispose never reaches chat.send', () async {
    final client = makeClient();
    final controller = makeController(client, autoDispose: false);
    controller.input.text = 'hi';
    controller.dispose();

    expect(await controller.handleSend(), isNull);
    expect(client.sendCount, 0);
    expect(controller.bufferEarlyFrame('m-1', <String, dynamic>{'delta': 'x'}),
        isFalse);
  });

  test('disposing mid-send: late ack returns the id but notifies nobody',
      () async {
    final client = makeClient();
    client.gate = Completer<ChatSendResult>();
    final controller = makeController(client, autoDispose: false);
    controller.input.text = 'hi';

    final pending = controller.handleSend();
    await _until(() => client.sendCount == 1);
    expect(controller.isComposing, isTrue);

    var notifications = 0;
    controller.addListener(() => notifications++);
    controller.dispose();
    final atDispose = notifications;

    client.gate!.complete(
      const ChatSendResult(sessionId: 's1', messageId: 'm-1'),
    );
    expect(await pending, 'm-1');
    expect(notifications, atDispose);
    expect(controller.error, isNull);
  });
}
