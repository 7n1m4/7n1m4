// SPDX-License-Identifier: GPL-3.0-or-later

// Composer parity: chat context settings load through the typed settings.get
// wrapper, image attachments cross on chat.send within the daemon bounds,
// and audio / oversized attachments are refused with the draft intact.

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';

import 'support/fakes.dart';

/// Appends a tag to string leaves only. Keys, numbers, bools, nulls and the
/// wire/tool literals listed in the fixture are preserved verbatim.
Object? _tagLeaves(Object? value, String tag, Set<String> protectedValues) {
  if (value is String) {
    return protectedValues.contains(value) ? value : '$value$tag';
  }
  if (value is List) {
    return value.map((item) => _tagLeaves(item, tag, protectedValues)).toList();
  }
  if (value is Map) {
    final tagged = <String, dynamic>{};
    value.forEach((key, item) {
      tagged[key as String] = _tagLeaves(item, tag, protectedValues);
    });
    return tagged;
  }
  return value;
}

/// Card reads that fail at the RPC boundary: the composer must still send a
/// legacy text-only turn rather than stranding the draft or the turn state.
class ThrowingCardClient extends FakeChatClient {
  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (section == 'cards') {
      throw const DaemonClientException(
        kind: DaemonFailureKind.notConnected,
        message: 'cards settings unavailable',
      );
    }
    return super.settingsGet(section);
  }

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    throw const DaemonClientException(
      kind: DaemonFailureKind.notConnected,
      message: 'cards.get unavailable',
    );
  }
}

/// Counting double: the active card can be flipped between sends while both
/// card-store reads are tallied. Persona leaves are keyed by card id so a stale
/// cache is observable on the wire as the wrong `systemPrompt`.
class CountingCardClient extends FakeChatClient {
  String activeCardId = 'card-1';
  int cardsSettingsCalls = 0;
  int cardsGetCalls = 0;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (section == 'cards') {
      cardsSettingsCalls++;
      return <String, dynamic>{'activeCardId': activeCardId};
    }
    return super.settingsGet(section);
  }

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    cardsGetCalls++;
    return <String, dynamic>{
      'systemPrompt': id == 'card-1' ? 'first' : 'second',
    };
  }
}

/// Counting double whose first card read can be held pending, so a persona
/// load for the previously selected card can complete after the selection
/// has already moved on.
class PendingCardClient extends CountingCardClient {
  Completer<Map<String, dynamic>?>? gate;
  Completer<void>? started;

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    if (gate != null && !started!.isCompleted) started!.complete();
    final pending = gate?.future;
    if (pending != null) await pending;
    return super.cardsGet(id);
  }
}

void main() {
  test(
    'context settings load through the typed settings.get wrapper',
    () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.settingsToLoad = <String, dynamic>{'sendMode': 'ctrl-enter'};
      final controller = ChatComposerController(client: client);
      await controller.loadContextSettings();
      expect(controller.contextSettings['sendMode'], 'ctrl-enter');
    },
  );

  test(
    'sending with an image attachment carries descriptors on chat.send',
    () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final sends = <Map<String, dynamic>?>[];
      client.onCall = (action, payload) {
        if (action == 'chat.send') sends.add(payload);
        return RpcReply(
          action: action,
          ok: true,
          data: action == 'chat.send'
              ? <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'}
              : <String, dynamic>{},
        );
      };
      client.emitStatus(DaemonConnectionState.connected);
      final controller = ChatComposerController(client: client);
      var committed = false;
      controller.onMessageCommitted = (_) => committed = true;
      controller.addAttachment(
        'image',
        '/tmp/a.png',
        bytes: Uint8List.fromList(utf8.encode('hello')),
        fileName: 'a.png',
      );
      controller.input.text = 'hi';

      expect(await controller.handleSend(), 'm-1');
      expect(controller.error, isNull);
      expect(controller.attachments, isEmpty);
      expect(controller.input.text, isEmpty);
      expect(committed, isTrue);
      expect(sends, hasLength(1));
      final payload = sends.single!;
      expect(payload['content'], 'hi');
      final attachments = (payload['attachments'] as List)
          .cast<Map<String, dynamic>>();
      expect(attachments, hasLength(1));
      expect(attachments.single.keys.toList(), [
        'mimeType',
        'data',
        'fileName',
        'url',
      ]);
      expect(attachments.single['mimeType'], 'image/png');
      expect(attachments.single['fileName'], 'a.png');
      expect(attachments.single['url'], '/tmp/a.png');
      expect(
        base64.decode(attachments.single['data'] as String),
        utf8.encode('hello'),
      );
    },
  );

  test(
    'sending with an audio attachment warns and keeps the draft intact',
    () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final sends = <Map<String, dynamic>?>[];
      client.onCall = (action, payload) {
        if (action == 'chat.send') sends.add(payload);
        return RpcReply(
          action: action,
          ok: true,
          data: action == 'chat.send'
              ? <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'}
              : <String, dynamic>{},
        );
      };
      client.emitStatus(DaemonConnectionState.connected);
      final controller = ChatComposerController(client: client);
      var committed = false;
      controller.onMessageCommitted = (_) => committed = true;
      controller.addAttachment(
        'audio',
        'asset://x.mp3',
        bytes: Uint8List.fromList(utf8.encode('audio')),
        mimeType: 'audio/mpeg',
        fileName: 'x.mp3',
      );
      controller.input.text = 'hi';

      expect(await controller.handleSend(), isNull);
      expect(controller.error, isNotNull);
      expect(controller.error, contains('attachment'));
      expect(controller.attachments.map((a) => a.url), ['asset://x.mp3']);
      expect(controller.input.text, 'hi');
      expect(controller.isComposing, isFalse);
      expect(sends, isEmpty);
      expect(committed, isFalse);
    },
  );

  test('sending with no attachments still commits the draft', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => RpcReply(
      action: action,
      ok: true,
      data: action == 'chat.send'
          ? <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'}
          : <String, dynamic>{},
    );
    client.emitStatus(DaemonConnectionState.connected);
    final controller = ChatComposerController(client: client);
    controller.input.text = 'hi';

    expect(await controller.handleSend(), 'm-1');
    expect(controller.attachments, isEmpty);
    expect(controller.input.text, isEmpty);
  });

  test(
    'chat.send leaves daemon-owned provider/model selection out of the payload',
    () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      Map<String, dynamic>? sentPayload;
      client.onCall = (action, payload) {
        if (action == 'settings.get' &&
            payload?['section'] == 'chat-provider') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'settings': <String, dynamic>{
                'activeProvider': 'chosen',
                'activeModel': 'picked-model',
              },
            },
          );
        }
        if (action == 'chat.send') {
          sentPayload = payload;
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      client.emitStatus(DaemonConnectionState.connected);
      final controller = ChatComposerController(client: client);
      await controller.loadContextSettings();
      expect(controller.activeProvider, 'chosen');
      expect(controller.activeModel, 'picked-model');
      controller.input.text = 'hi';
      expect(await controller.handleSend(), 'm-1');
      expect(sentPayload, isNotNull);
      final payload = sentPayload!;
      expect(payload, isNot(contains('activeProvider')));
      expect(payload, isNot(contains('activeModel')));
      expect(payload['sessionId'], '');
      expect(payload['content'], 'hi');
    },
  );

  test('chat.send carries the active card persona sections', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final card = <String, dynamic>{
      'systemPrompt': 'sys',
      'nickname': 'Nova',
      'description': 'desc',
      'personality': 'pers',
      'scenario': 'cafe',
      'greetings': <String>['hi', 'hello'],
      'extensions': <String, dynamic>{
        'airi': <String, dynamic>{
          'acting': <String, dynamic>{
            'modelExpressionPrompt': 'model expr',
            'speechExpressionPrompt': 'speech expr',
            'speechMannerismPrompt': 'mannerism expr',
            'stickerDirectivesPrompt': 'sticker expr',
          },
          'artistry': <String, dynamic>{'widgetInstruction': 'art instr'},
          'textJournal': <String, dynamic>{
            'widgetInstruction': 'journal instr',
          },
          'sandbox': <String, dynamic>{'widgetInstruction': 'sandbox instr'},
          'generation': <String, dynamic>{
            'known': <String, dynamic>{
              'allowedTools': <String>['image_journal', 'text_journal', 'bash'],
            },
          },
        },
      },
    };
    Map<String, dynamic>? sentPayload;
    client.onCall = (action, payload) {
      if (action == 'settings.get' && payload?['section'] == 'cards') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{'activeCardId': 'card-1'},
          },
        );
      }
      if (action == 'cards.get' && payload?['id'] == 'card-1') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'card': card},
        );
      }
      if (action == 'chat.send') {
        sentPayload = payload;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    client.emitStatus(DaemonConnectionState.connected);
    final controller = ChatComposerController(client: client);
    controller.input.text = 'hi';

    expect(await controller.handleSend(), 'm-1');
    expect(sentPayload, isNotNull);
    final persona = sentPayload!['persona'] as Map<String, dynamic>?;
    expect(persona, isNotNull);
    expect(persona!['systemPrompt'], 'sys');
    expect(persona['nickname'], 'Nova');
    expect(persona['description'], 'desc');
    expect(persona['personality'], 'pers');
    expect(persona['scenario'], 'cafe');
    expect(persona['greetings'], <String>['hi', 'hello']);
    expect(persona['actingDirectives'], <String>[
      'model expr',
      'speech expr',
      'mannerism expr',
      'sticker expr',
    ]);
    expect(persona['artistryInstruction'], 'art instr');
    expect(persona['textJournalInstruction'], 'journal instr');
    expect(persona['sandboxInstruction'], 'sandbox instr');
  });

  test(
    'persona-cache: reuse the active card persona until the card changes',
    () async {
      final client = CountingCardClient();
      addTearDown(client.dispose);
      final personas = <Object?>[];
      client.onCall = (action, payload) {
        if (action == 'chat.send') {
          personas.add((payload ?? const <String, dynamic>{})['persona']);
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      client.emitStatus(DaemonConnectionState.connected);
      final controller = ChatComposerController(client: client);

      controller.input.text = 'one';
      expect(await controller.handleSend(), 'm-1');
      controller.finishTurn();
      controller.input.text = 'two';
      expect(await controller.handleSend(), 'm-1');
      controller.finishTurn();

      // Same card id: one card-store read, both sends carry the first persona.
      // settings.get('cards') stays per-send: it is how a card change is seen.
      expect(client.cardsGetCalls, 1);
      expect(client.cardsSettingsCalls, 2);
      expect(personas.length, 2);
      expect((personas[0] as Map<String, dynamic>)['systemPrompt'], 'first');
      expect((personas[1] as Map<String, dynamic>)['systemPrompt'], 'first');

      client.activeCardId = 'card-2';
      controller.input.text = 'three';
      expect(await controller.handleSend(), 'm-1');

      // Flipped card: exactly one more read and the new persona on the wire.
      expect(client.cardsGetCalls, 2);
      expect(client.cardsSettingsCalls, 3);
      expect(personas.length, 3);
      expect((personas[2] as Map<String, dynamic>)['systemPrompt'], 'second');
    },
  );

  test('pending context load respects latest persona', () async {
    final client = PendingCardClient()
      ..gate = Completer<Map<String, dynamic>?>()
      ..started = Completer<void>();
    addTearDown(client.dispose);
    final sends = <Map<String, dynamic>?>[];
    client.onCall = (action, payload) {
      if (action == 'chat.send') sends.add(payload);
      return RpcReply(
        action: action,
        ok: true,
        data: action == 'chat.send'
            ? <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'}
            : <String, dynamic>{},
      );
    };
    client.emitStatus(DaemonConnectionState.connected);
    final controller = ChatComposerController(client: client);

    // Load starts for card A (card-1); its card read stays pending.
    controller.input.text = 'one';
    final firstSend = controller.handleSend();
    await client.started!.future;

    // Selection moves to B while A is still in flight, then A completes.
    client.activeCardId = 'card-2';
    final gate = client.gate!;
    client.gate = null;
    gate.complete(null);
    expect(await firstSend, 'm-1');
    controller.finishTurn();

    controller.input.text = 'hi';
    expect(await controller.handleSend(), 'm-1');

    expect(sends, hasLength(2));
    expect(sends.last!['content'], 'hi');
    final persona = sends.last!['persona'] as Map<String, dynamic>;
    expect(persona['systemPrompt'], 'second');
  });

  test('chat.send normalizes ccv3 first_mes into greeting bullets', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    Map<String, dynamic>? sentPayload;
    client.onCall = (action, payload) {
      if (action == 'settings.get' && payload?['section'] == 'cards') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{'activeCardId': 'ccv3-1'},
          },
        );
      }
      if (action == 'cards.get' && payload?['id'] == 'ccv3-1') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'card': <String, dynamic>{
              'data': <String, dynamic>{
                'first_mes': 'Hello!',
                'alternate_greetings': <String>['Yo'],
                'system_prompt': 'SYS',
              },
            },
          },
        );
      }
      if (action == 'chat.send') {
        sentPayload = payload;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    client.emitStatus(DaemonConnectionState.connected);
    final controller = ChatComposerController(client: client);
    controller.input.text = 'hi';

    expect(await controller.handleSend(), 'm-1');
    expect(sentPayload, isNotNull);
    final persona = sentPayload!['persona'] as Map<String, dynamic>?;
    expect(persona, isNotNull);
    expect(persona!['systemPrompt'], 'SYS');
    // Daemon join emits `- Hello!` and `- Yo` from these two sections.
    expect(persona['greetings'], <String>['Hello!', 'Yo']);
    expect((persona['greetings'] as List).length, 2);
  });

  test('throwing card reads still send one legacy chat.send', () async {
    final client = ThrowingCardClient();
    addTearDown(client.dispose);
    final sends = <Map<String, dynamic>?>[];
    client.onCall = (action, payload) {
      if (action == 'chat.send') {
        sends.add(payload);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    client.emitStatus(DaemonConnectionState.connected);
    final controller = ChatComposerController(client: client);
    controller.input.text = 'hi';

    expect(await controller.handleSend(), 'm-1');
    expect(sends.length, 1);
    expect(sends.single, isNot(contains('persona')));
    expect(controller.error, isNull);
    // A successful ack leaves the turn streaming; Stop/final closes it.
    controller.finishTurn();
    expect(controller.isComposing, isFalse);
  });

  test('daemon-owned keys in a card never enter the persona payload', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    Map<String, dynamic>? sentPayload;
    client.onCall = (action, payload) {
      if (action == 'settings.get' && payload?['section'] == 'cards') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{'activeCardId': 'inject-1'},
          },
        );
      }
      if (action == 'cards.get' && payload?['id'] == 'inject-1') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'card': <String, dynamic>{
              'systemPrompt': 'sys',
              'system': 'DAEMON-OWNED SYSTEM',
              'a2ui': 'DAEMON-OWNED A2UI',
              'grounding': 'DAEMON-OWNED GROUNDING',
              'genUi': true,
              'extensions': <String, dynamic>{'airi': <String, dynamic>{}},
            },
          },
        );
      }
      if (action == 'chat.send') {
        sentPayload = payload;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    client.emitStatus(DaemonConnectionState.connected);
    final controller = ChatComposerController(client: client);
    controller.input.text = 'hi';

    expect(await controller.handleSend(), 'm-1');
    expect(sentPayload, isNotNull);
    final persona = sentPayload!['persona'] as Map<String, dynamic>;
    expect(persona['systemPrompt'], 'sys');
    for (final key in <String>['system', 'a2ui', 'grounding', 'genUi']) {
      expect(persona, isNot(contains(key)));
    }
    expect(sentPayload!['genUi'], isTrue);
  });

  test(
    'chat.send gates persona instructions by generation.known.allowedTools',
    () async {
      Future<Map<String, dynamic>> sendWithTools(List<String>? tools) async {
        final client = FakeChatClient();
        addTearDown(client.dispose);
        Map<String, dynamic>? sentPayload;
        client.onCall = (action, payload) {
          if (action == 'settings.get' && payload?['section'] == 'cards') {
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{
                'settings': <String, dynamic>{'activeCardId': 'gated'},
              },
            );
          }
          if (action == 'cards.get' && payload?['id'] == 'gated') {
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{
                'card': <String, dynamic>{
                  'systemPrompt': 'sys',
                  'extensions': <String, dynamic>{
                    'airi': <String, dynamic>{
                      'artistry': <String, dynamic>{
                        'widgetInstruction': 'art instr',
                      },
                      'textJournal': <String, dynamic>{
                        'widgetInstruction': 'journal instr',
                      },
                      'sandbox': <String, dynamic>{
                        'widgetInstruction': 'sandbox instr',
                      },
                      if (tools != null)
                        'generation': <String, dynamic>{
                          'known': <String, dynamic>{'allowedTools': tools},
                        },
                    },
                  },
                },
              },
            );
          }
          if (action == 'chat.send') {
            sentPayload = payload;
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
            );
          }
          return RpcReply(action: action, ok: true, data: <String, dynamic>{});
        };
        client.emitStatus(DaemonConnectionState.connected);
        final controller = ChatComposerController(client: client);
        controller.input.text = 'hi';
        expect(await controller.handleSend(), 'm-1');
        return sentPayload!;
      }

      final imageOnly = await sendWithTools(<String>['image_journal']);
      final imagePersona = imageOnly['persona'] as Map<String, dynamic>;
      expect(imagePersona, contains('artistryInstruction'));
      expect(imagePersona, isNot(contains('textJournalInstruction')));
      expect(imagePersona, isNot(contains('sandboxInstruction')));

      final bashOnly = await sendWithTools(<String>['bash']);
      final bashPersona = bashOnly['persona'] as Map<String, dynamic>;
      expect(bashPersona, isNot(contains('artistryInstruction')));
      expect(bashPersona, isNot(contains('textJournalInstruction')));
      expect(bashPersona, contains('sandboxInstruction'));
    },
  );

  test('chat.send omits persona for a zero-prompt state cartridge', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    Map<String, dynamic>? sentPayload;
    client.onCall = (action, payload) {
      if (action == 'settings.get' && payload?['section'] == 'cards') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{'activeCardId': 'zero-prompt'},
          },
        );
      }
      if (action == 'cards.get' && payload?['id'] == 'zero-prompt') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'card': <String, dynamic>{
              'systemPrompt': 'sys',
              'extensions': <String, dynamic>{
                'airi': <String, dynamic>{
                  'rwkv': <String, dynamic>{'zeroPromptVerified': true},
                },
              },
            },
          },
        );
      }
      if (action == 'chat.send') {
        sentPayload = payload;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    client.emitStatus(DaemonConnectionState.connected);
    final controller = ChatComposerController(client: client);
    controller.input.text = 'hi';

    expect(await controller.handleSend(), 'm-1');
    expect(sentPayload, isNotNull);
    // The cartridge bakes persona into h0 weights, so no sections cross.
    expect(sentPayload!, isNot(contains('persona')));
  });

  test(
    'chat.send omits persona for legacy clients with no active card',
    () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      Map<String, dynamic>? sentPayload;
      client.onCall = (action, payload) {
        if (action == 'chat.send') {
          sentPayload = payload;
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      client.emitStatus(DaemonConnectionState.connected);
      final controller = ChatComposerController(client: client);
      controller.input.text = 'hi';

      expect(await controller.handleSend(), 'm-1');
      expect(sentPayload, isNotNull);
      expect(sentPayload!, isNot(contains('persona')));
    },
  );

  test('invalid attachment adds are ignored', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final controller = ChatComposerController(client: client);
    controller.addAttachment('video', 'asset://x');
    controller.addAttachment('image', ' ');
    controller.removeAttachmentAt(3);
    expect(controller.attachments, isEmpty);
  });

  test('chat.send carries only present sections of a partial card', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    Map<String, dynamic>? sentPayload;
    client.onCall = (action, payload) {
      if (action == 'settings.get' && payload?['section'] == 'cards') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{'activeCardId': 'partial-card'},
          },
        );
      }
      if (action == 'cards.get' && payload?['id'] == 'partial-card') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'card': <String, dynamic>{
              'description': 'desc only',
              'personality': '',
              'extensions': <String, dynamic>{
                'airi': <String, dynamic>{
                  'acting': <String, dynamic>{
                    'modelExpressionPrompt': '',
                    'speechExpressionPrompt': 'speech expr',
                  },
                },
              },
            },
          },
        );
      }
      if (action == 'chat.send') {
        sentPayload = payload;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    client.emitStatus(DaemonConnectionState.connected);
    final controller = ChatComposerController(client: client);
    addTearDown(controller.dispose);
    controller.input.text = 'hi';

    expect(await controller.handleSend(), 'm-1');
    expect(sentPayload, isNotNull);
    expect(sentPayload!['persona'], <String, dynamic>{
      'description': 'desc only',
      'actingDirectives': <String>['speech expr'],
    });
  });

  // Wave52 L1: the frozen JSON (restored from pre-web-death
  // stage-ui at C3, frozen) drives personaFromCardDocument here, with
  // identical tag expansion on both sides.
  test('shared PersonaPrompt fixture expands tagged cases across TS and Dart', () {
    const fixtureRelative =
        'apps/flutter/test/fixtures/persona-prompt.fixtures.json';
    final cwd = Directory.current.path.replaceAll(r'\', '/');
    final repoRoot = cwd.endsWith('/apps/flutter')
        ? cwd.substring(0, cwd.length - '/apps/flutter'.length)
        : cwd;
    final candidates = <File>[
      File('$repoRoot/$fixtureRelative'),
      File('../../$fixtureRelative'),
      File(fixtureRelative),
    ];
    final fixtureFile = candidates.firstWhere(
      (file) => file.existsSync(),
      orElse: () => throw StateError(
        'persona-prompt.fixtures.json not found; tried: ${candidates.map((f) => f.path).join(', ')}',
      ),
    );
    final decoded =
        jsonDecode(fixtureFile.readAsStringSync()) as Map<String, dynamic>;
    final meta = decoded['meta'] as Map<String, dynamic>;
    final tags = (meta['tags'] as List<dynamic>).cast<String>();
    final protectedValues = (meta['protectedLiterals'] as List<dynamic>)
        .cast<String>()
        .toSet();
    final cases = decoded['cases'] as List<dynamic>;

    final generated = <Map<String, dynamic>>[];
    for (final entry in cases) {
      final fixtureCase = entry as Map<String, dynamic>;
      for (final tag in tags) {
        generated.add(<String, dynamic>{
          'label': '${fixtureCase['id']}/$tag',
          'input': _tagLeaves(fixtureCase['input'], tag, protectedValues),
          'expected': _tagLeaves(fixtureCase['expected'], tag, protectedValues),
        });
      }
    }

    expect(generated.length >= 500, isTrue, reason: 'tagged case count');
    final distinctInputs = <String>{
      for (final item in generated) jsonEncode(item['input']),
    };
    expect(
      distinctInputs.length >= 600,
      isTrue,
      reason: 'distinct tagged inputs',
    );
    for (final item in generated) {
      final label = item['label'] as String;
      final actual = personaFromCardDocument(
        item['input'] as Map<String, dynamic>,
      );
      final expected = item['expected'];
      if (expected == null) {
        expect(actual, isNull, reason: label);
      } else {
        expect(actual, equals(expected), reason: label);
      }
    }
  });
}
