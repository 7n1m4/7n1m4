// SPDX-License-Identifier: MIT

// TDD coverage for producer_suggestions.dart missed branches:
// ProducerException.toString(), the Object catch in
// resolveProducerCharacterName, and the null-card path in _cardName,
// plus complementary parse/decode/generate branches with distinct
// values from the existing producer tests.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/producer_suggestions.dart';

import '../support/fakes.dart';

LlmCompleteResult _result({Object? json, String text = '{}'}) =>
    LlmCompleteResult(text: text, json: json, providerId: 'p', model: 'm');

RpcReply _ok(String action, Map<String, dynamic> data) =>
    RpcReply(action: action, ok: true, data: data);

Matcher _throwsFixedProducer() => throwsA(
      isA<ProducerException>()
          .having((e) => e.message, 'message', producerErrorMessage)
          .having((e) => e.toString(), 'toString', producerErrorMessage),
    );

void main() {
  group('ProducerException.toString', () {
    test('default construction toString() equals the fixed message', () {
      const e = ProducerException();
      expect(e.message, producerErrorMessage);
      expect(e.toString(), producerErrorMessage);
      expect(e.toString(), e.message);
    });

    test('custom message is returned verbatim with no prefix', () {
      const e = ProducerException('Custom safe failure #42.');
      expect(e.message, 'Custom safe failure #42.');
      expect(e.toString(), 'Custom safe failure #42.');
    });

    test('empty message toString() is the empty string', () {
      const e = ProducerException('');
      expect(e.message, '');
      expect(e.toString(), '');
    });
  });

  group('parseProducerChoices distinct branches', () {
    test('well-formed payload keeps exact order and trims values', () {
      final choices = parseProducerChoices(<String, dynamic>{
        'options': <Object?>[
          <String, dynamic>{'title': '  Warm open ', 'message': ' hey! '},
          <String, dynamic>{'title': 'Bold ask', 'message': 'want to go?'},
          <String, dynamic>{'title': 'Third', 'message': 'never reached'},
        ],
      }, count: 3);
      expect(choices, hasLength(3));
      expect(choices[0].title, 'Warm open');
      expect(choices[0].message, 'hey!');
      expect(choices[1].title, 'Bold ask');
      expect(choices[1].message, 'want to go?');
      expect(choices[2].title, 'Third');
      expect(choices[2].message, 'never reached');
    });

    test('count caps at exactly one survivor', () {
      final choices = parseProducerChoices(<String, dynamic>{
        'options': <Object?>[
          <String, dynamic>{'title': 'First', 'message': 'one'},
          <String, dynamic>{'title': 'Second', 'message': 'two'},
        ],
      }, count: 1);
      expect(choices, hasLength(1));
      expect(choices.single.title, 'First');
      expect(choices.single.message, 'one');
    });

    test('malformed entries of many shapes are skipped, valid survive', () {
      final choices = parseProducerChoices(<String, dynamic>{
        'options': <Object?>[
          null,
          7,
          <String, dynamic>{'title': 'NoMessage'},
          <String, dynamic>{'message': 'NoTitle'},
          <String, dynamic>{'title': 9, 'message': 'bad title type'},
          <String, dynamic>{'title': 'OkTitle', 'message': 9},
          <String, dynamic>{'title': '  ', 'message': 'blank title'},
          <String, dynamic>{'title': 'Kept', 'message': '  kept message  '},
        ],
      }, count: 5);
      expect(choices, hasLength(1));
      expect(choices.single.title, 'Kept');
      expect(choices.single.message, 'kept message');
    });

    test('empty options list throws with toString equal to fixed message', () {
      expect(
        () => parseProducerChoices(
          <String, dynamic>{'options': <Object?>[]},
          count: 2,
        ),
        _throwsFixedProducer(),
      );
    });

    test('non-map json and non-list options throw the fixed exception', () {
      expect(
        () => parseProducerChoices(<Object?>['not', 'a', 'map'], count: 2),
        _throwsFixedProducer(),
      );
      expect(
        () => parseProducerChoices(<String, dynamic>{
          'options': <String, dynamic>{'title': 't', 'message': 'm'},
        }, count: 2),
        _throwsFixedProducer(),
      );
    });
  });

  group('decodeProducerResponse fallback branch', () {
    test('non-map json falls back to decoding text', () {
      final decoded = decodeProducerResponse(
        _result(
          json: 'structured-but-not-a-map',
          text: jsonEncode(<String, dynamic>{
            'options': <Object?>[
              <String, dynamic>{'title': 'TextTitle', 'message': 'from text'},
            ],
          }),
        ),
      );
      final choices = parseProducerChoices(decoded, count: 2);
      expect(choices.single.title, 'TextTitle');
      expect(choices.single.message, 'from text');
    });

    test('non-map json plus invalid text throws fixed safe exception', () {
      expect(
        () => decodeProducerResponse(
          _result(json: 42, text: 'secret raw model prose !!!'),
        ),
        _throwsFixedProducer(),
      );
    });

    test('valid JSON text decoding to a list is returned as-is shape', () {
      final decoded = decodeProducerResponse(_result(text: '["a","b"]'));
      expect(decoded, <String>['a', 'b']);
    });
  });

  group('resolveProducerCharacterName missed branches', () {
    test('null card from cards.get falls back to Companion (line 236)', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final seenCardIds = <Object?>[];
      client.onCall = (action, payload) {
        if (action == 'settings.get') {
          return _ok(action, <String, dynamic>{
            'settings': <String, dynamic>{'activeCardId': 'card-null-1'},
          });
        }
        if (action == 'cards.get') {
          seenCardIds.add(payload?['id']);
          // No 'card' key: DaemonClient.cardsGet returns null.
          return _ok(action, <String, dynamic>{});
        }
        return _ok(action, <String, dynamic>{});
      };
      expect(
        await resolveProducerCharacterName(client),
        producerFallbackCharacterName,
      );
      expect(seenCardIds, <Object?>['card-null-1']);
    });

    test('cards.get throwing is caught by on Object and falls back (line 230)', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) {
        if (action == 'settings.get') {
          return _ok(action, <String, dynamic>{
            'settings': <String, dynamic>{'active_card_id': 'card-throws'},
          });
        }
        if (action == 'cards.get') {
          throw const DaemonClientException(
            kind: DaemonFailureKind.rpc,
            message: 'cards backend exploded',
          );
        }
        return _ok(action, <String, dynamic>{});
      };
      expect(
        await resolveProducerCharacterName(client),
        producerFallbackCharacterName,
      );
    });

    test('card with non-string name and non-map data falls back', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) {
        if (action == 'settings.get') {
          return _ok(action, <String, dynamic>{
            'settings': <String, dynamic>{'activeCardId': 'card-weird'},
          });
        }
        if (action == 'cards.get') {
          return _ok(action, <String, dynamic>{
            'card': <String, dynamic>{'name': 7, 'data': 'not-a-map'},
          });
        }
        return _ok(action, <String, dynamic>{});
      };
      expect(
        await resolveProducerCharacterName(client),
        producerFallbackCharacterName,
      );
    });
  });

  group('generateProducerSuggestions failure wrapping', () {
    test('generic StateError from llm.complete is wrapped, secret hidden', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) {
        if (action == 'llm.complete') {
          throw StateError('raw transport secret xyz-789');
        }
        return _ok(action, <String, dynamic>{
          'settings': <String, dynamic>{},
        });
      };
      await expectLater(
        generateProducerSuggestions(
          client: client,
          history: const <ProducerHistoryEntry>[
            ProducerHistoryEntry(role: 'user', text: 'hi'),
          ],
        ),
        _throwsFixedProducer(),
      );
    });

    test(
      'null card plus invalid JSON text: companion name used, fixed error thrown',
      () async {
        final client = FakeChatClient();
        addTearDown(client.dispose);
        Map<String, dynamic>? llmPayload;
        client.onCall = (action, payload) {
          if (action == 'settings.get') {
            return _ok(action, <String, dynamic>{
              'settings': <String, dynamic>{'activeCardId': 'card-null-2'},
            });
          }
          if (action == 'cards.get') {
            return _ok(action, <String, dynamic>{'card': null});
          }
          if (action == 'llm.complete') {
            llmPayload = payload;
            return _ok(action, <String, dynamic>{
              'text': 'definitely not json',
              'providerId': 'p',
              'model': 'm',
            });
          }
          return _ok(action, <String, dynamic>{});
        };
        await expectLater(
          generateProducerSuggestions(
            client: client,
            history: const <ProducerHistoryEntry>[
              ProducerHistoryEntry(role: 'assistant', text: 'hello there'),
            ],
            count: 2,
          ),
          _throwsFixedProducer(),
        );
        final messages =
            (llmPayload!['messages'] as List).cast<Map<String, dynamic>>();
        expect(messages[0]['content'], contains('chatting with Companion.'));
        expect(messages[1]['content'], contains('Companion: hello there'));
      },
    );
  });

  group('buildProducerMessages contextDepth zero', () {
    test('contextDepth 0 yields an empty history block exactly', () {
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: const <ProducerHistoryEntry>[
          ProducerHistoryEntry(role: 'user', text: 'should not appear'),
        ],
        count: 4,
        contextDepth: 0,
      );
      expect(
        messages[1]['content'],
        'Here is the conversation history so far:\n\n\n'
        'Generate 4 options for what the User could say next.',
      );
      expect(messages[1]['content'], isNot(contains('should not appear')));
    });
  });
}
