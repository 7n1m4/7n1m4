// SPDX-License-Identifier: MIT

// Archetype bubble styling is exposed here for the bubble-rendering call site.
// The style key is passed in explicitly by the session/persona; it is never
// derived from message text, sender names or a new wire field (airi-6anh).
export 'chat_archetype_style.dart'
    show ArchetypeStyle, ArchetypeStyledBubble, bubbleDecorationFor, styleFor;

/// Display-time cleanup for AIRI LLM markers.
///
/// Ported from `stripMarkers` in the deleted
/// `packages/stage-ui/src/composables/response-categoriser.ts`
/// (web-death C3, `f40c2d277`) so the Flutter bubble shows the same text
/// as the Vue stage. Only call this when rendering text: the raw
/// accumulated turn must stay intact for GenUI parsing.
final RegExp _closedMarker = RegExp(r'<\|[\s\S]*?\|[>}]');

// Strip attributed legacy markers before a later normalized marker can span
// across them. Keep the historical span behavior for bare `<|ACT>` tags.
final RegExp _legacyBodyMarker = RegExp(
  r'<\|(?:ACTOR|ACT|DELAY|STICKER)(?::|[ \t]+)[^\r\n|>]+>',
  caseSensitive: false,
);

// JSON markers may span lines even when a legacy model emits plain `>`.
final RegExp _legacyJsonMarker = RegExp(
  r'<\|(?:ACT|STICKER)(?::|\s+)\s*\{[\s\S]*?\}>',
  caseSensitive: false,
);

/// NOTICE: older AIRI card prompts taught some models to close ACT-family tags
/// with a plain `>` instead of `|>`. Strip those legacy markers too so they
/// never leak into the UI — kept in sync with the Vue helper's second pass.
final RegExp _legacyMarker = RegExp(
  r'<\|(?:ACTOR|ACT|DELAY|STICKER|llm_[\w:-])[^\r\n>]*>',
  caseSensitive: false,
);

/// Removes closed markers (including multiline JSON and normalized `|}`) and
/// legacy ACT-family tags, leaving every other character untouched.
String stripMarkers(String text) => text
    .replaceAll(_legacyJsonMarker, '')
    .replaceAll(_legacyBodyMarker, '')
    .replaceAll(_closedMarker, '')
    .replaceAll(_legacyMarker, '');
