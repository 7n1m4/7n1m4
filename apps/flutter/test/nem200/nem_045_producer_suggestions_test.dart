// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/producer_suggestions.dart';

class _ProducerTestClient extends DaemonClient {
  _ProducerTestClient({
    required this.settings,
    this.card,
    this.llmResult,
  }) : super(transportFactory: () => throw StateError('no transport'));

  final Map<String, dynamic> settings;
  final Map<String, dynamic>? card;
  LlmCompleteResult? llmResult;
  int llmCalls = 0;
  List<List<Map<String, dynamic>>> sentMessages = <List<Map<String, dynamic>>>[];

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async => settings;

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async => card;

  @override
  Future<LlmCompleteResult> llmComplete({
    required List<Map<String, dynamic>> messages,
    String? providerId,
    String? model,
    Map<String, dynamic>? schema,
    String? responseFormat,
    double? temperature,
    int? maxTokens,
    int? timeoutMs,
  }) async {
    llmCalls++;
    sentMessages.add(messages);
    if (llmResult != null) return llmResult!;
    throw const DaemonClientException(
      kind: DaemonFailureKind.rpc,
      message: 'no llm result configured',
    );
  }
}

void main() {
  group('producerErrorMessage and defaults', () {
    test('producerErrorMessage is the fixed user-safe string', () {
      expect(
        producerErrorMessage,
        'Could not generate suggestions. Check your provider settings and retry.',
      );
    });

    test('default constants have expected values', () {
      expect(producerDefaultCount, 2);
      expect(producerDefaultContextDepth, 6);
      expect(producerDefaultShortReplies, isTrue);
      expect(producerTimeoutMs, 30000);
      expect(producerFallbackCharacterName, 'Companion');
    });

    test('defaultSystemPromptTemplate contains every token', () {
      expect(defaultSystemPromptTemplate, contains('{count}'));
      expect(defaultSystemPromptTemplate, contains('{characterName}'));
      expect(defaultSystemPromptTemplate, contains('{guidance}'));
      expect(defaultSystemPromptTemplate, contains('{lengthRule}'));
    });
  });

  group('ProducerChoice', () {
    test('is immutable and holds title and message', () {
      const choice = ProducerChoice(title: 'Playful', message: 'tell me more');
      expect(choice.title, 'Playful');
      expect(choice.message, 'tell me more');
    });
  });

  group('ProducerException', () {
    test('carries the fixed message and toString matches', () {
      const e = ProducerException();
      expect(e.message, producerErrorMessage);
      expect(e.toString(), producerErrorMessage);
    });
  });

  group('producerGuidanceText', () {
    test('null guidance is empty', () {
      expect(producerGuidanceText(null), '');
    });

    test('blank guidance is empty', () {
      expect(producerGuidanceText('   '), '');
    });

    test('non-empty guidance is quoted verbatim', () {
      expect(producerGuidanceText('cheeky'), 'The user wants suggestions that feel like: "cheeky"');
    });
  });

  group('producerLengthRule', () {
    test('short replies uses the short rule', () {
      expect(
        producerLengthRule(true),
        '- Keep each message under 2 sentences',
      );
    });

    test('long replies uses the detailed rule', () {
      expect(
        producerLengthRule(false),
        "- Match the user's typical response length and depth, "
        'generating detailed, paragraph-length options '
        '(multiple sentences and rich actions) rather than short dialogue snippets',
      );
    });
  });

  group('compileProducerPrompt', () {
    test('substitutes every token in Vue order', () {
      final compiled = compileProducerPrompt(
        '{count} {characterName} {guidance} {lengthRule}',
        count: 3,
        characterName: 'Mira',
        guidance: 'be cheeky',
        shortReplies: true,
      );
      expect(
        compiled,
        '3 Mira The user wants suggestions that feel like: "be cheeky" - Keep each message under 2 sentences',
      );
    });

    test('omits guidance line when guidance is null', () {
      final compiled = compileProducerPrompt(
        '[{guidance}]',
        count: 1,
        characterName: 'Mira',
        guidance: null,
        shortReplies: false,
      );
      expect(compiled, '[]');
    });

    test('does not mutate the source template', () {
      const template = '{count} {characterName}';
      compileProducerPrompt(template, count: 1, characterName: 'Mira', shortReplies: true);
      expect(template, '{count} {characterName}');
    });
  });

  group('sanitizeProducerContent', () {
    test('removes ACT tags and CRs, collapses whitespace, trims', () {
      expect(
        sanitizeProducerContent('<|ACT:emotion|> hello \r\n  world  '),
        'hello world',
      );
    });

    test('removes any <|...|> marker', () {
      expect(sanitizeProducerContent('a <|foo|> b'), 'a b');
    });

    test('removes [...] spans', () {
      expect(sanitizeProducerContent('a [stage direction] b'), 'a b');
    });

    test('leaves plain text trimmed', () {
      expect(sanitizeProducerContent('  just words  '), 'just words');
    });
  });

  group('buildProducerMessages', () {
    test('returns system then user message with sanitized history', () {
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: const <ProducerHistoryEntry>[
          ProducerHistoryEntry(role: 'user', text: 'hi <|ACT:x|> there'),
          ProducerHistoryEntry(role: 'assistant', text: 'hello [smile]'),
          ProducerHistoryEntry(role: 'system', text: 'ignored'),
        ],
        count: 2,
        contextDepth: 2,
        shortReplies: true,
      );

      expect(messages.length, 2);
      expect(messages[0]['role'], 'system');
      expect(messages[0]['content'], contains('Mira'));
      // {count} is substituted, so it should not appear; '2' should.
      expect(messages[0]['content'], isNot(contains('{count}')));
      expect(messages[0]['content'], contains('2'));
      expect(messages[1]['role'], 'user');
      expect(messages[1]['content'], contains('User: hi there'));
      expect(messages[1]['content'], contains('Mira: hello'));
      // non user/assistant entries are ignored
      expect(messages[1]['content'], isNot(contains('ignored')));
    });

    test('contextDepth 0 yields an empty window', () {
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: const <ProducerHistoryEntry>[
          ProducerHistoryEntry(role: 'user', text: 'only entry'),
        ],
        contextDepth: 0,
      );
      expect(messages[1]['content'], contains('Generate 2 options'));
      expect(messages[1]['content'], isNot(contains('only entry')));
    });

    test('uses defaults when optional args omitted', () {
      final messages = buildProducerMessages(
        characterName: 'Mira',
        history: const <ProducerHistoryEntry>[
          ProducerHistoryEntry(role: 'user', text: 'say something'),
        ],
      );
      expect(messages[0]['content'], contains('Output exactly 2 options'));
    });
  });

  group('producerResponseSchema', () {
    test('requires options array of title/message objects', () {
      final schema = producerResponseSchema();
      expect(schema['type'], 'object');
      expect(schema['required'], equals(<String>['options']));
      final options = schema['properties']['options'] as Map<String, dynamic>;
      expect(options['type'], 'array');
      final items = options['items'] as Map<String, dynamic>;
      expect(items['required'], equals(<String>['title', 'message']));
    });
  });

  group('parseProducerChoices', () {
    test('parses valid choices and trims them', () {
      final choices = parseProducerChoices(
        <String, dynamic>{
          'options': <Map<String, dynamic>>[
            <String, dynamic>{'title': '  A  ', 'message': '  msg a  '},
            <String, dynamic>{'title': 'B', 'message': 'msg b'},
          ],
        },
        count: 5,
      );
      expect(choices.length, 2);
      expect(choices[0].title, 'A');
      expect(choices[0].message, 'msg a');
      expect(choices[1].title, 'B');
      expect(choices[1].message, 'msg b');
    });

    test('caps results at count', () {
      final choices = parseProducerChoices(
        <String, dynamic>{
          'options': <Map<String, dynamic>>[
            <String, dynamic>{'title': '1', 'message': 'm1'},
            <String, dynamic>{'title': '2', 'message': 'm2'},
            <String, dynamic>{'title': '3', 'message': 'm3'},
          ],
        },
        count: 2,
      );
      expect(choices.length, 2);
      expect(choices[0].title, '1');
      expect(choices[1].title, '2');
    });

    test('skips invalid and blank entries', () {
      final choices = parseProducerChoices(
        <String, dynamic>{
          'options': <Object?>[
            <String, dynamic>{'title': '', 'message': 'blank title'},
            <String, dynamic>{'title': 'ok', 'message': '   '},
            'not a map',
            42,
            <String, dynamic>{'title': 'good', 'message': 'good msg'},
            <String, dynamic>{'title': 1, 'message': 'no'},
          ],
        },
        count: 5,
      );
      expect(choices.length, 1);
      expect(choices[0].title, 'good');
      expect(choices[0].message, 'good msg');
    });

    test('throws when options is missing or not a list', () {
      expect(
        () => parseProducerChoices(<String, dynamic>{}, count: 2),
        throwsA(isA<ProducerException>()),
      );
      expect(
        () => parseProducerChoices(
          <String, dynamic>{'options': 'not a list'},
          count: 2,
        ),
        throwsA(isA<ProducerException>()),
      );
      expect(
        () => parseProducerChoices('not a map', count: 2),
        throwsA(isA<ProducerException>()),
      );
    });

    test('throws when no valid choice survives', () {
      expect(
        () => parseProducerChoices(
          <String, dynamic>{'options': <Object?>[]},
          count: 2,
        ),
        throwsA(isA<ProducerException>()),
      );
    });
  });

  group('decodeProducerResponse', () {
    test('prefers the structured json map', () {
      const result = LlmCompleteResult(
        text: 'ignored',
        json: <String, dynamic>{'options': []},
        providerId: 'p',
        model: 'm',
      );
      expect(decodeProducerResponse(result), equals(<String, dynamic>{'options': []}));
    });

    test('falls back to decoding text when json is null', () {
      const result = LlmCompleteResult(
        text: '{"options": [{"title": "t", "message": "m"}]}',
        json: null,
        providerId: 'p',
        model: 'm',
      );
      final decoded = decodeProducerResponse(result);
      expect(decoded, isA<Map<String, dynamic>>());
      expect((decoded as Map)['options'], isA<List>());
    });

    test('throws when text is not valid JSON', () {
      const result = LlmCompleteResult(
        text: 'not json',
        json: 42,
        providerId: 'p',
        model: 'm',
      );
      expect(
        () => decodeProducerResponse(result),
        throwsA(isA<ProducerException>()),
      );
    });
  });

  group('resolveProducerCharacterName', () {
    test('returns the card name from activeCardId', () async {
      final client = _ProducerTestClient(
        settings: <String, dynamic>{'activeCardId': 'c1'},
        card: <String, dynamic>{'name': 'Mira'},
      );
      expect(await resolveProducerCharacterName(client), 'Mira');
    });

    test('reads nested data.name when top-level name is absent', () async {
      final client = _ProducerTestClient(
        settings: <String, dynamic>{'activeCardId': 'c1'},
        card: <String, dynamic>{
          'id': 'c1',
          'data': <String, dynamic>{'name': 'Data Name'},
        },
      );
      expect(await resolveProducerCharacterName(client), 'Data Name');
    });

    test('falls back when activeCardId is missing', () async {
      final client = _ProducerTestClient(
        settings: <String, dynamic>{},
        card: <String, dynamic>{'name': 'Mira'},
      );
      expect(await resolveProducerCharacterName(client), 'Companion');
    });

    test('falls back when card is missing', () async {
      final client = _ProducerTestClient(
        settings: <String, dynamic>{'activeCardId': 'c1'},
        card: null,
      );
      expect(await resolveProducerCharacterName(client), 'Companion');
    });

    test('falls back when the name is blank', () async {
      final client = _ProducerTestClient(
        settings: <String, dynamic>{'activeCardId': 'c1'},
        card: <String, dynamic>{'name': '   '},
      );
      expect(await resolveProducerCharacterName(client), 'Companion');
    });

    test('falls back when settingsGet throws', () async {
      final throwing = _ThrowingClient();
      expect(await resolveProducerCharacterName(throwing), 'Companion');
    });
  });

  group('generateProducerSuggestions', () {
    test('returns parsed choices on success', () async {
      final client = _ProducerTestClient(
        settings: <String, dynamic>{'activeCardId': 'c1'},
        card: <String, dynamic>{'name': 'Mira'},
        llmResult: const LlmCompleteResult(
          text: '{"options": [{"title": "t", "message": "m"}]}',
          json: <String, dynamic>{
            'options': <Map<String, dynamic>>[
              <String, dynamic>{'title': 't', 'message': 'm'},
            ],
          },
          providerId: 'daemon-picked',
          model: 'daemon-picked',
        ),
      );
      final choices = await generateProducerSuggestions(
        client: client,
        history: const <ProducerHistoryEntry>[
          ProducerHistoryEntry(role: 'user', text: 'hello'),
        ],
      );
      expect(choices.length, 1);
      expect(choices[0].title, 't');
      expect(choices[0].message, 'm');
      expect(client.llmCalls, 1);
      // 'Mira' appears in the system message (index 0), not the user message.
      expect(client.sentMessages.single[0]['content'], contains('Mira'));
    });

    test('surfaces every failure as ProducerException', () async {
      final client = _ProducerTestClient(
        settings: <String, dynamic>{'activeCardId': 'c1'},
        card: <String, dynamic>{'name': 'Mira'},
        llmResult: null, // llmComplete throws
      );
      expect(
        () => generateProducerSuggestions(
          client: client,
          history: const <ProducerHistoryEntry>[
            ProducerHistoryEntry(role: 'user', text: 'hello'),
          ],
        ),
        throwsA(isA<ProducerException>()),
      );
    });
  });
}

/// DaemonClient whose settingsGet throws, exercising the fallback path.
class _ThrowingClient extends DaemonClient {
  _ThrowingClient()
      : super(transportFactory: () => throw StateError('no transport'));

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async =>
      throw StateError('boom');

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async =>
      throw StateError('boom');

  @override
  Future<LlmCompleteResult> llmComplete({
    required List<Map<String, dynamic>> messages,
    String? providerId,
    String? model,
    Map<String, dynamic>? schema,
    String? responseFormat,
    double? temperature,
    int? maxTokens,
    int? timeoutMs,
  }) async =>
      throw StateError('boom');
}
