// SPDX-License-Identifier: MIT

// Producer v1 pure-logic parity with the retired Vue `use-producer.ts`
// plain branch: prompt compilation, history sanitization, message build,
// response parsing, and character-name fallback. No widget, no transport.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/producer_suggestions.dart';

import 'support/fakes.dart';

void main() {
  group('compileProducerPrompt', () {
    test('substitutes count, character name, guidance and short rule', () {
      final prompt = compileProducerPrompt(
        defaultSystemPromptTemplate,
        count: 2,
        characterName: 'Mira',
        guidance: 'playful teasing',
        shortReplies: true,
      );
      expect(prompt, contains('suggest 2 things'));
      expect(prompt, contains('chatting with Mira.'));
      expect(
        prompt,
        contains(
          'The user wants suggestions that feel like: "playful teasing"',
        ),
      );
      expect(prompt, contains('- Keep each message under 2 sentences'));
      expect(prompt, contains('Output exactly 2 options'));
    });

    test('long replies use the paragraph-length rule', () {
      final prompt = compileProducerPrompt(
        defaultSystemPromptTemplate,
        count: 3,
        characterName: 'Mira',
        shortReplies: false,
      );
      expect(
        prompt,
        contains(
          "- Match the user's typical response length and depth, generating detailed, paragraph-length options (multiple sentences and rich actions) rather than short dialogue snippets",
        ),
      );
      expect(prompt, isNot(contains('under 2 sentences')));
    });

    test('missing or blank guidance compiles to the empty guidance line', () {
      for (final guidance in <String?>[null, '', '   ']) {
        final prompt = compileProducerPrompt(
          defaultSystemPromptTemplate,
          count: 2,
          characterName: 'Mira',
          guidance: guidance,
          shortReplies: true,
        );
        expect(prompt, isNot(contains('wants suggestions that feel like')));
      }
      expect(producerGuidanceText(null), '');
      expect(producerGuidanceText(' hi '), contains('"hi"'));
    });
  });

  group('sanitizeProducerContent', () {
    test('strips ACT markers, generic markers, brackets and collapses ws', () {
      expect(
        sanitizeProducerContent(
          'a <|ACT:emotion=happy|> b <|ACTOR|> c [stage direction] d\r\n  e\tf',
        ),
        'a b c d e f',
      );
    });

    test('ACT with colon args is removed before the generic marker pass', () {
      expect(sanitizeProducerContent('<|ACT:motion=wave,loop|>hey'), 'hey');
      expect(sanitizeProducerContent('x<|something|>[note]y'), 'x y');
    });
  });

  group('buildProducerMessages', () {
    test('builds system + user with labels and the exact user template', () {
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: const <ProducerHistoryEntry>[
          ProducerHistoryEntry(role: 'user', text: 'hi there'),
          ProducerHistoryEntry(role: 'assistant', text: 'hello!'),
        ],
        count: 2,
      );
      expect(messages, hasLength(2));
      expect(messages[0]['role'], 'system');
      expect(messages[0]['content'], contains('chatting with Mira.'));
      expect(messages[1]['role'], 'user');
      expect(
        messages[1]['content'],
        'Here is the conversation history so far:\n'
        'User: hi there\n'
        'Mira: hello!\n\n'
        'Generate 2 options for what the User could say next.',
      );
    });

    test('takes only the last 6 entries and ignores other roles', () {
      final history = <ProducerHistoryEntry>[
        for (var i = 0; i < 8; i++)
          ProducerHistoryEntry(role: 'user', text: 'u$i'),
        const ProducerHistoryEntry(role: 'system', text: 'IGNORED'),
        const ProducerHistoryEntry(role: 'assistant', text: 'a-last'),
      ];
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: history,
      );
      final user = messages[1]['content'] as String;
      expect(user, isNot(contains('u0')));
      expect(user, isNot(contains('u1')));
      expect(user, isNot(contains('u2')));
      expect(user, isNot(contains('IGNORED')));
      expect(user, contains('User: u3'));
      expect(user, contains('Mira: a-last'));
    });

    test('empty history still builds the fixed user prompt', () {
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: const <ProducerHistoryEntry>[],
      );
      expect(
        messages[1]['content'],
        'Here is the conversation history so far:\n\n\n'
        'Generate 2 options for what the User could say next.',
      );
    });

    test('history content is sanitized in the built prompt', () {
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: const <ProducerHistoryEntry>[
          ProducerHistoryEntry(
            role: 'assistant',
            text: '<|ACT:x|>hi [waves] there',
          ),
        ],
      );
      expect(messages[1]['content'], contains('Mira: hi there'));
      expect(messages[1]['content'], isNot(contains('<|ACT')));
    });

    test('guidance reaches the compiled system prompt', () {
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: const <ProducerHistoryEntry>[],
        guidance: 'bold',
      );
      expect(
        messages[0]['content'],
        contains('The user wants suggestions that feel like: "bold"'),
      );
    });
  });

  group('parseProducerChoices', () {
    test('trims, skips invalid/blank entries and caps at count', () {
      final choices = parseProducerChoices(<String, dynamic>{
        'options': <Object?>[
          <String, dynamic>{'title': '  Playful ', 'message': ' hi '},
          <String, dynamic>{'title': '', 'message': 'x'},
          <String, dynamic>{'title': 'Blank', 'message': '  '},
          'not a map',
          <String, dynamic>{'title': 42, 'message': 'y'},
          <String, dynamic>{'title': 'Bold', 'message': 'second'},
          <String, dynamic>{'title': 'Extra', 'message': 'third'},
        ],
      }, count: 2);
      expect(choices, hasLength(2));
      expect(choices[0].title, 'Playful');
      expect(choices[0].message, 'hi');
      expect(choices[1].title, 'Bold');
    });

    test('throws the fixed exception on malformed or empty responses', () {
      for (final bad in <Object?>[
        null,
        'text',
        <String, dynamic>{'nope': 1},
        <String, dynamic>{'options': 'nope'},
        <String, dynamic>{'options': <Object?>[]},
        <String, dynamic>{
          'options': <Object?>[
            <String, dynamic>{'title': ' ', 'message': ' '},
          ],
        },
      ]) {
        expect(
          () => parseProducerChoices(bad, count: 2),
          throwsA(
            isA<ProducerException>().having(
              (e) => e.message,
              'message',
              producerErrorMessage,
            ),
          ),
        );
      }
    });
  });

  group('decodeProducerResponse', () {
    LlmCompleteResult result({Object? json, String text = '{}'}) =>
        LlmCompleteResult(text: text, json: json, providerId: 'p', model: 'm');

    test('prefers the structured json map', () {
      final decoded = decodeProducerResponse(
        result(
          json: <String, dynamic>{'options': <Object?>[]},
          text: '{"options":[{"title":"t","message":"m"}]}',
        ),
      );
      expect(decoded, <String, dynamic>{'options': <Object?>[]});
    });

    test('falls back to decoding text when json is null', () {
      final choices = parseProducerChoices(
        decodeProducerResponse(
          result(text: '{"options":[{"title":"t","message":"m"}]}'),
        ),
        count: 2,
      );
      expect(choices.single.message, 'm');
    });

    test('non-JSON text throws the fixed exception without leaking it', () {
      expect(
        () => decodeProducerResponse(result(text: 'raw model prose')),
        throwsA(
          isA<ProducerException>().having(
            (e) => e.message,
            'message',
            producerErrorMessage,
          ),
        ),
      );
    });
  });

  group('resolveProducerCharacterName', () {
    test('reads the active card name (top-level or data envelope)', () async {
      final top = FakeChatClient();
      addTearDown(top.dispose);
      top.onCall = (action, payload) {
        if (action == 'settings.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'settings': <String, dynamic>{'activeCardId': 'c1'},
            },
          );
        }
        if (action == 'cards.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'card': <String, dynamic>{'name': '  Mira  '},
            },
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      expect(await resolveProducerCharacterName(top), 'Mira');

      final nested = FakeChatClient();
      addTearDown(nested.dispose);
      nested.onCall = (action, payload) {
        if (action == 'settings.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'settings': <String, dynamic>{'active_card_id': 'c1'},
            },
          );
        }
        if (action == 'cards.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'card': <String, dynamic>{
                'data': <String, dynamic>{'name': 'Nested'},
              },
            },
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      expect(await resolveProducerCharacterName(nested), 'Nested');
    });

    test('falls back to Companion on any failure or blank name', () async {
      final failing = FakeChatClient();
      addTearDown(failing.dispose);
      failing.onCall = (action, payload) => throw const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'boom',
      );
      expect(
        await resolveProducerCharacterName(failing),
        producerFallbackCharacterName,
      );

      final blank = FakeChatClient();
      addTearDown(blank.dispose);
      blank.onCall = (action, payload) {
        if (action == 'settings.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'settings': <String, dynamic>{'activeCardId': 'c1'},
            },
          );
        }
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'card': <String, dynamic>{'name': '   '},
          },
        );
      };
      expect(
        await resolveProducerCharacterName(blank),
        producerFallbackCharacterName,
      );

      final none = FakeChatClient();
      addTearDown(none.dispose);
      none.onCall = (action, payload) => RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'settings': <String, dynamic>{}},
      );
      expect(
        await resolveProducerCharacterName(none),
        producerFallbackCharacterName,
      );
    });
  });

  group('generateProducerSuggestions', () {
    test(
      'sends schema/responseFormat/timeout with no provider hints',
      () async {
        final client = FakeChatClient();
        addTearDown(client.dispose);
        Map<String, dynamic>? llmPayload;
        client.onCall = (action, payload) {
          if (action == 'settings.get') {
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{
                'settings': <String, dynamic>{'activeCardId': 'c1'},
              },
            );
          }
          if (action == 'cards.get') {
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{
                'card': <String, dynamic>{'name': 'Mira'},
              },
            );
          }
          if (action == 'llm.complete') {
            llmPayload = payload;
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{
                'text': jsonEncode(<String, dynamic>{
                  'options': <Object?>[
                    <String, dynamic>{'title': 'A', 'message': 'one'},
                  ],
                }),
                'json': <String, dynamic>{
                  'options': <Object?>[
                    <String, dynamic>{'title': 'A', 'message': 'one'},
                  ],
                },
                'providerId': 'p',
                'model': 'm',
              },
            );
          }
          return RpcReply(action: action, ok: true, data: <String, dynamic>{});
        };

        final choices = await generateProducerSuggestions(
          client: client,
          history: const <ProducerHistoryEntry>[
            ProducerHistoryEntry(role: 'user', text: 'hi'),
          ],
          guidance: 'warm',
        );
        expect(choices.single.message, 'one');
        final payload = llmPayload!;
        expect(payload.containsKey('providerId'), isFalse);
        expect(payload.containsKey('model'), isFalse);
        expect(payload.containsKey('maxTokens'), isFalse);
        expect(payload.containsKey('temperature'), isFalse);
        expect(payload['responseFormat'], 'json');
        expect(payload['timeoutMs'], producerTimeoutMs);
        expect(payload['schema'], producerResponseSchema());
        final messages = payload['messages'] as List;
        expect(messages, hasLength(2));
        expect(
          (messages[0] as Map)['content'],
          contains('chatting with Mira.'),
        );
        expect(
          (messages[0] as Map)['content'],
          contains('The user wants suggestions that feel like: "warm"'),
        );
      },
    );

    test('wraps transport failures in the fixed safe exception', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) {
        if (action == 'llm.complete') {
          throw const DaemonClientException(
            kind: DaemonFailureKind.rpc,
            message: 'raw daemon secret detail',
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      await expectLater(
        generateProducerSuggestions(
          client: client,
          history: const <ProducerHistoryEntry>[],
        ),
        throwsA(
          isA<ProducerException>().having(
            (e) => e.message,
            'message',
            producerErrorMessage,
          ),
        ),
      );
    });
  });
}
