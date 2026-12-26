// SPDX-License-Identifier: MIT

/// Draft rules for the legacy Flutter editor of `settings/chat`.
library;

/// Value-free error text. Raw field values are never echoed back, so a
/// hand-edited blob cannot leak secrets or confuse the user.
const String chatInvalidValuesError =
    'Chat settings contain invalid values. Check each field and try again.';

/// Persisted fields in wire order, with serde defaults for absent values.
const Map<String, dynamic> chatDefaults = <String, dynamic>{
  'sendMode': 'enter',
  'suggestMode': 'double-enter',
  'streamIdleTimeoutMs': 600000,
};

/// Validate exactly the fields supplied by the defaults, in the same order.
final Iterable<String> chatPersistedKeys = chatDefaults.keys;

/// The TS store migrated users from 30s to the daemon's 10min default.
/// Migrate on read so the next unrelated save cannot rewrite the old value.
const int chatLegacyStreamIdleTimeoutMs = 30000;

const Set<String> chatSendModes = <String>{
  'enter',
  'ctrl-enter',
  'double-enter',
};

const Set<String> chatSuggestModes = <String>{...chatSendModes, 'disabled'};

/// Outcome of checking a chat draft before it is PATCHed.
class ChatValidation {
  const ChatValidation._(this.error);

  /// A sanitized message when invalid, or `null` when the draft is safe.
  final String? error;

  bool get isValid => error == null;

  static const ChatValidation valid = ChatValidation._(null);
  static const ChatValidation invalid = ChatValidation._(
    chatInvalidValuesError,
  );
}

/// Fail closed on any *present* field that cannot deserialize into
/// `ChatSettings`. Absent fields are left to the daemon's serde defaults.
ChatValidation validateChat(Map<String, dynamic> values) {
  for (final key in chatPersistedKeys) {
    if (!values.containsKey(key)) continue;
    final value = values[key];
    switch (key) {
      case 'sendMode':
      case 'suggestMode':
        final modes = key == 'sendMode' ? chatSendModes : chatSuggestModes;
        if (value is! String || !modes.contains(value)) {
          return ChatValidation.invalid;
        }
      case 'streamIdleTimeoutMs':
        // u64 on the wire: a double, a string or a BigInt beyond Dart's int
        // range would fail to deserialize.
        if (value is! int || value.isNegative) return ChatValidation.invalid;
    }
  }
  return ChatValidation.valid;
}

/// Fill only absent persisted fields with daemon defaults. Present values —
/// valid or not — are copied unchanged so [validateChat] still fails closed,
/// and unknown keys survive the round-trip untouched.
Map<String, dynamic> normalizeChat(Map<String, dynamic> values) {
  final timeout = values['streamIdleTimeoutMs'];
  return <String, dynamic>{
    ...chatDefaults,
    ...values,
    // Dart considers 30000.0 == 30000, but serde rejects floats for u64.
    if (timeout is int && timeout == chatLegacyStreamIdleTimeoutMs)
      'streamIdleTimeoutMs': chatDefaults['streamIdleTimeoutMs'],
  };
}
