// SPDX-License-Identifier: MIT

// Producer v1 (plain prompt mode only): turns the recent transcript plus an
// optional user guidance draft into suggested next user replies.
//
// Ported from the retired Vue `use-producer.ts` (plain/non-cache-aligned
// branch): system template + one user history message, requested through
// the daemon's bounded `llm.complete` verb. The daemon resolves the
// provider/model from its own `chat-provider` settings, so this module
// never sends providerId/model hints or credentials and never blocks on a
// possibly-stale client mirror of the active selection.

import 'dart:convert';

import '../../daemon_client/daemon_client.dart';

/// One suggested next user reply.
class ProducerChoice {
  const ProducerChoice({required this.title, required this.message});

  final String title;
  final String message;
}

/// Raised when no usable suggestions could be produced. The message is a
/// fixed, user-safe string: raw daemon/transport/model text never leaks
/// into the UI through this exception.
class ProducerException implements Exception {
  const ProducerException([this.message = producerErrorMessage]);

  final String message;

  @override
  String toString() => message;
}

/// Fixed user-facing failure text for every producer failure mode.
const String producerErrorMessage =
    'Could not generate suggestions. Check your provider settings and retry.';

const int producerDefaultCount = 2;
const int producerDefaultContextDepth = 6;
const bool producerDefaultShortReplies = true;
const int producerTimeoutMs = 30000;

const String producerFallbackCharacterName = 'Companion';

/// Verbatim port of `DEFAULT_SYSTEM_PROMPT_TEMPLATE` from the retired Vue
/// `use-producer.ts`. Tokens are substituted by [compileProducerPrompt] in
/// Vue order: count, characterName, guidance, lengthRule.
const String defaultSystemPromptTemplate =
    '''You are a dialogue writing assistant for an interactive roleplay. 
Your job is to suggest {count} things the USER could say next, written in the user's natural, personal voice, please ensure you follow their style of capitalization and punctuation and the way they say things including action brackets and asterisks to imitate the user as closely as possible.

The conversation so far involves the user chatting with {characterName}.
{guidance}

Rules:
- Each suggestion must sound like something the user would naturally say, not a formal prompt
{lengthRule}
- No meta-commentary, no "(OOC)" notes, no quotation marks around the message text
- Output exactly {count} options matching the requested voice style.''';

/// Guidance line for a non-empty [guidance], else the empty string.
String producerGuidanceText(String? guidance) {
  final value = guidance?.trim() ?? '';
  return value.isEmpty
      ? ''
      : 'The user wants suggestions that feel like: "$value"';
}

/// Length rule line selected by [shortReplies].
String producerLengthRule(bool shortReplies) => shortReplies
    ? '- Keep each message under 2 sentences'
    : "- Match the user's typical response length and depth, generating detailed, paragraph-length options (multiple sentences and rich actions) rather than short dialogue snippets";

/// Substitute the template tokens in Vue order.
String compileProducerPrompt(
  String template, {
  required int count,
  required String characterName,
  String? guidance,
  required bool shortReplies,
}) {
  return template
      .replaceAll('{count}', count.toString())
      .replaceAll('{characterName}', characterName)
      .replaceAll('{guidance}', producerGuidanceText(guidance))
      .replaceAll('{lengthRule}', producerLengthRule(shortReplies));
}

/// Sanitize one transcript entry for the history block, in exact Vue order:
/// ACT tags, any `<|...|>` marker, `[...]` spans and CRs become a space,
/// whitespace collapses to single spaces, then trim.
String sanitizeProducerContent(String text) {
  return text
      .replaceAll(RegExp(r'<\|ACT:[^>]*\|>'), ' ')
      .replaceAll(RegExp(r'<\|[^>]+\|>'), ' ')
      .replaceAll(RegExp(r'\[[^\]]+\]'), ' ')
      .replaceAll('\r', ' ')
      .replaceAll(RegExp(r'\s+'), ' ')
      .trim();
}

/// One transcript entry as seen by the producer: [role] is `user` or
/// `assistant`; anything else is ignored by [buildProducerMessages].
class ProducerHistoryEntry {
  const ProducerHistoryEntry({required this.role, required this.text});

  final String role;
  final String text;
}

/// Build the plain-mode `[system, user]` message pair.
///
/// Takes the last [contextDepth] user/assistant entries, labels the user
/// `User` and the assistant [characterName], sanitizes each entry, and
/// joins them into the fixed history prompt.
List<Map<String, dynamic>> buildProducerMessages({
  required String characterName,
  required List<ProducerHistoryEntry> history,
  String? guidance,
  int count = producerDefaultCount,
  int contextDepth = producerDefaultContextDepth,
  bool shortReplies = producerDefaultShortReplies,
  String template = defaultSystemPromptTemplate,
}) {
  final relevant = history
      .where((entry) => entry.role == 'user' || entry.role == 'assistant')
      .toList();
  final window = contextDepth <= 0
      ? const <ProducerHistoryEntry>[]
      : relevant.length > contextDepth
      ? relevant.sublist(relevant.length - contextDepth)
      : relevant;
  final chatHistoryText = window
      .map((entry) {
        final speaker = entry.role == 'user' ? 'User' : characterName;
        return '$speaker: ${sanitizeProducerContent(entry.text)}';
      })
      .join('\n');
  final compiledPrompt = compileProducerPrompt(
    template,
    count: count,
    characterName: characterName,
    guidance: guidance,
    shortReplies: shortReplies,
  );
  return <Map<String, dynamic>>[
    <String, dynamic>{'role': 'system', 'content': compiledPrompt},
    <String, dynamic>{
      'role': 'user',
      'content':
          'Here is the conversation history so far:\n$chatHistoryText\n\nGenerate $count options for what the User could say next.',
    },
  ];
}

/// Structured-output schema sent with the request: an object requiring
/// `options`, an array of objects with required title/message strings.
Map<String, dynamic> producerResponseSchema() => <String, dynamic>{
  'type': 'object',
  'properties': <String, dynamic>{
    'options': <String, dynamic>{
      'type': 'array',
      'items': <String, dynamic>{
        'type': 'object',
        'properties': <String, dynamic>{
          'title': <String, dynamic>{'type': 'string'},
          'message': <String, dynamic>{'type': 'string'},
        },
        'required': <String>['title', 'message'],
        'additionalProperties': false,
      },
    },
  },
  'required': <String>['options'],
  'additionalProperties': false,
};

/// Parse a decoded producer response into choices.
///
/// Invalid or blank entries are skipped, survivors are trimmed and capped
/// at [count]. Throws a fixed [ProducerException] when the shape is wrong
/// or no valid choice survives.
List<ProducerChoice> parseProducerChoices(dynamic json, {required int count}) {
  if (json is! Map || json['options'] is! List) {
    throw const ProducerException();
  }
  final choices = <ProducerChoice>[];
  for (final raw in json['options'] as List) {
    if (raw is! Map) continue;
    final title = raw['title'];
    final message = raw['message'];
    if (title is! String || message is! String) continue;
    final trimmedTitle = title.trim();
    final trimmedMessage = message.trim();
    if (trimmedTitle.isEmpty || trimmedMessage.isEmpty) continue;
    choices.add(ProducerChoice(title: trimmedTitle, message: trimmedMessage));
    if (choices.length >= count) break;
  }
  if (choices.isEmpty) throw const ProducerException();
  return choices;
}

/// Decode the response body: prefer the structured `json` map, falling
/// back to decoding `text` only when `json` is null or not a map.
dynamic decodeProducerResponse(LlmCompleteResult result) {
  if (result.json is Map) return result.json;
  try {
    return jsonDecode(result.text);
  } on Object {
    throw const ProducerException();
  }
}

/// Resolve the active character's display name from the daemon card store.
///
/// Best-effort: any failure, missing selection, or blank name falls back to
/// [producerFallbackCharacterName] and never blocks generation.
Future<String> resolveProducerCharacterName(DaemonClient client) async {
  try {
    final settings = await client.settingsGet('cards');
    final id = settings['activeCardId'] ?? settings['active_card_id'];
    if (id is! String || id.isEmpty) return producerFallbackCharacterName;
    final card = await client.cardsGet(id);
    final name = _cardName(card);
    if (name == null || name.isEmpty) return producerFallbackCharacterName;
    return name;
  } on Object {
    return producerFallbackCharacterName;
  }
}

String? _cardName(Map<String, dynamic>? card) {
  if (card == null) return null;
  final direct = card['name'];
  if (direct is String && direct.trim().isNotEmpty) return direct.trim();
  final data = card['data'];
  if (data is Map<String, dynamic>) {
    final nested = data['name'];
    if (nested is String && nested.trim().isNotEmpty) return nested.trim();
  }
  return null;
}

/// Generate suggestions for [history] (oldest-first transcript entries).
///
/// Resolves the character name best-effort, then calls the daemon's
/// `llm.complete` with plain-mode messages and no provider/model hints.
/// Every failure surfaces as a fixed [ProducerException]; the raw
/// daemon/transport error is never propagated to the caller.
Future<List<ProducerChoice>> generateProducerSuggestions({
  required DaemonClient client,
  required List<ProducerHistoryEntry> history,
  String? guidance,
  int count = producerDefaultCount,
  int contextDepth = producerDefaultContextDepth,
  bool shortReplies = producerDefaultShortReplies,
}) async {
  try {
    final characterName = await resolveProducerCharacterName(client);
    final messages = buildProducerMessages(
      characterName: characterName,
      history: history,
      guidance: guidance,
      count: count,
      contextDepth: contextDepth,
      shortReplies: shortReplies,
    );
    final result = await client.llmComplete(
      messages: messages,
      schema: producerResponseSchema(),
      responseFormat: 'json',
      timeoutMs: producerTimeoutMs,
    );
    return parseProducerChoices(decodeProducerResponse(result), count: count);
  } on ProducerException {
    rethrow;
  } on Object {
    throw const ProducerException();
  }
}
