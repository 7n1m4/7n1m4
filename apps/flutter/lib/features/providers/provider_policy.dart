// SPDX-License-Identifier: MIT

// Mirror the daemon's account admission at the legacy picker boundary. Old
// selectors may remain in settings, drafts and favorites after an upgrade.
// Match the family only: instance labels and model names are user data.
String _family(String id) {
  final separator = id.indexOf(':');
  return (separator < 0 ? id : id.substring(0, separator)).trim();
}

/// Provider families that no longer have an adapter, including legacy aliases.
bool isRetiredProvider(String id) => const <String>{
  'amazon-bedrock',
  'aws-bedrock',
  'bedrock',
  'anthropic',
  'google',
  'google-gemini',
  'gemini',
  'google-generative-ai',
  'typesafe-ai',
  'elevenlabs',
  'elevenlabs-native',
  'minimax-speech',
  'mimo-audio-speech',
  'google-gemini-audio-speech',
  'aws-polly-tts',
  'microsoft-speech',
  'azure-speech',
  'deepgram-tts',
  'alibaba-cloud-model-studio',
  'volcengine',
  'deepgram',
  'deepgram-transcription',
  'aliyun',
  'aliyun-nls',
  'aliyun-nls-transcription',
  'browser',
  'browser-web-speech-api',
  'mimo-audio-transcription',
}.contains(_family(id).toLowerCase());

// As in selection_parts, the first colon is the only separator. A repeated
// family prefix is not an alias for another account; other colons are data.
bool _canonicalInstance(String family, String instance) =>
    instance == instance.trim() && !instance.startsWith('$family:');

/// A selector names one family or one explicit instance. Only `:*` may
/// address the default when the family has a different primary.
bool isProviderSelector(String id) {
  if (id.isEmpty || id != id.trim() || isRetiredProvider(id)) return false;
  final separator = id.indexOf(':');
  if (separator < 0) return true;
  if (separator == 0 || separator == id.length - 1) return false;
  final family = id.substring(0, separator);
  return family == family.trimRight() &&
      _canonicalInstance(family, id.substring(separator + 1));
}

/// A custom chat account can have an arbitrary name, but not an arbitrary kind.
bool supportsChatAccount(Object? id, Object? kind) =>
    (kind == 'open-ai-compatible' || kind == 'local-server') &&
    id is String &&
    !id.contains(':') &&
    isProviderSelector(id);

/// Only supported rows may feed account controls, deep links and setup defaults.
bool isChatAccount(Map<String, dynamic> row) {
  final id = row['id'];
  final instance = row['instanceId'] ?? row['instance_id'] ?? '';
  return id is String &&
      supportsChatAccount(id, row['kind']) &&
      instance is String &&
      instance != '*' &&
      _canonicalInstance(id, instance);
}

/// One-shot transcription. Local Whisper has no named remote accounts.
bool supportsTranscription(String id) =>
    id.trim() == 'whisper-local' ||
    (isProviderSelector(id) &&
        const <String>{
          'openai-audio-transcription',
          'openai-compatible-audio-transcription',
          'openrouter-audio-transcription',
          'xai-audio-transcription',
          'comet-api-transcription',
        }.contains(_family(id)));

/// Defaults for an explicit switch. In particular, do not send a local file
/// name as the new account's model, even when the old value was a factory hint.
String providerModelDefault(String id) => switch (_family(id)) {
  'openai-audio-transcription' => 'whisper-1',
  'openai-audio-speech' => 'tts-1',
  _ => '',
};

/// A local preset or a virtual profile ID is not a remote voice selection.
String providerVoiceDefault(String id) => switch (_family(id)) {
  'openai-audio-speech' => 'alloy',
  'kokoro-local' => 'af_bella',
  _ => '',
};

/// A settings save is a PATCH. Never reselect an untouched account (it
/// might no longer be available), or carry an old path, model or voice
/// across an account switch. Keep deliberate edits made in the same form.
void prepareProviderPatch(
  String section,
  Map<String, dynamic> saved,
  Map<String, dynamic> patch,
) {
  bool unchanged(String key) => patch[key] == (saved[key] ?? '').toString().trim();

  if (!patch.containsKey('activeProvider') ||
      patch['activeProvider'] == (saved['activeProvider'] ?? '')) {
    patch.remove('activeProvider');
    // Consciousness uses a nonempty custom model ahead of the chosen model.
    // Replaying the old override here would undo a model-only change.
    if (section == 'consciousness' &&
        patch.containsKey('activeModel') &&
        !unchanged('activeModel') &&
        unchanged('activeCustomModel')) {
      patch['activeCustomModel'] = '';
    }
    return;
  }
  final id = patch['activeProvider'] as String;
  for (final key in const ['activeModel', 'activeCustomModel', 'voice']) {
    if (!unchanged(key)) continue;
    patch[key] = switch (key) {
      'activeModel' => providerModelDefault(id),
      'voice' => providerVoiceDefault(id),
      _ => '',
    };
  }
}
