// SPDX-License-Identifier: MIT

/// In-flight first-run wizard draft, persisted in the daemon's
/// `settings/onboarding` section under `onboarding/v3-draft`.
///
/// The daemon owns the section: this store only reads and PATCHes it. Every
/// write sends the draft fields the wizard edited and leaves sibling fields
/// (including the completion flags) untouched, mirroring the recursive merge
/// `merged_section` performs for `settings/onboarding` in
/// `crates/anima-daemon/src/core.rs`. A failed round trip leaves the last good
/// draft in place instead of inventing a local copy.
library;

import '../../daemon_client/daemon_client.dart';
import '../providers/provider_policy.dart';

/// Daemon settings section holding the wizard draft and the first-run flags.
const String onboardingSettingsSection = 'onboarding';

/// Draft key inside [onboardingSettingsSection].
const String onboardingDraftKey = 'onboarding/v3-draft';

/// Explicit completion flag written only after the starter card is committed.
const String onboardingCompletedKey = 'onboarding/v3-completed';

/// Explicit "setup later" dismissal flag.
const String onboardingSkippedKey = 'onboarding/v3-skipped';

/// Module bundle toggles, mirroring `ModuleBundleConfig` in the Vue draft
/// store. `screen` and `proactivity` are separate from `vision`.
const List<String> onboardingModuleKeys = <String>[
  'hearing',
  'speech',
  'thinking',
  'emotions',
  'memory',
  'vision',
  'screen',
  'proactivity',
  'artistry',
  'tools',
];

/// Module bundle for one experience archetype.
///
/// Mirrors `onboarding_module_preset` in `crates/anima-core/src/settings.rs`
/// (itself a mirror of `ARCHETYPE_MODULE_PRESETS` in `useOnboardingV3Draft.ts`);
/// an unknown id uses the `casual` bundle.
Map<String, dynamic> onboardingModulePreset(String archetype) {
  final enabled = switch (archetype) {
    'quiet' => const {'memory', 'tools'},
    'muse' => const {
      'speech', 'thinking', 'emotions', 'memory', 'vision', 'artistry',
    },
    'copilot' => const {
      'hearing', 'speech', 'thinking', 'memory', 'proactivity', 'tools',
    },
    'roommate' => const {
      'speech', 'thinking', 'emotions', 'memory', 'proactivity',
    },
    'swiss-army' || 'performer' => const {
      'hearing', 'speech', 'thinking', 'emotions', 'memory', 'vision',
      'proactivity', 'artistry', 'tools',
    },
    _ => const {
      'hearing', 'speech', 'thinking', 'emotions', 'memory', 'vision',
    },
  };
  return <String, dynamic>{
    for (final key in onboardingModuleKeys) key: enabled.contains(key),
  };
}

/// The draft as the wizard edits it in memory.
///
/// Only the fields a step writes are present; everything else is left to the
/// daemon's factory defaults so a partial draft round-trips unchanged.
final class OnboardingDraft {
  OnboardingDraft([Map<String, dynamic>? values])
    : _values = <String, dynamic>{
        ...?values,
        'modules': <String, dynamic>{
          ...onboardingModulePreset(
            values?['experienceArchetype'] is String
                ? values!['experienceArchetype'] as String
                : 'casual',
          ),
          ...?values?['modules'] is Map<String, dynamic>
              ? values!['modules'] as Map<String, dynamic>
              : null,
        },
      };

  final Map<String, dynamic> _values;

  /// The edited fields, ready to PATCH into `onboarding/v3-draft`.
  Map<String, dynamic> get values => _values;

  /// Read one draft field.
  Object? operator [](String key) => _values[key];

  /// Write one draft field.
  void operator []=(String key, Object? value) {
    if (value == null) {
      _values.remove(key);
    } else {
      _values[key] = value;
    }
  }

  /// Shallow-overlay [patch] onto the draft; `null` values are ignored.
  void merge(Map<String, dynamic> patch) {
    patch.forEach((key, value) {
      if (value == null) return;
      if (key == 'modules' && value is Map<String, dynamic>) {
        _values['modules'] = <String, dynamic>{
          ..._values['modules'] is Map<String, dynamic>
              ? _values['modules'] as Map<String, dynamic>
              : const <String, dynamic>{},
          ...value,
        };
        return;
      }
      _values[key] = value;
    });
  }

  /// The module bundle, defaulted from the selected archetype.
  Map<String, dynamic> get modules => <String, dynamic>{
    ..._values['modules'] is Map<String, dynamic>
        ? _values['modules'] as Map<String, dynamic>
        : const <String, dynamic>{},
  };

  /// Whether [key] is enabled in the module bundle.
  bool moduleEnabled(String key) => modules[key] == true;

  /// Enable or disable one module.
  void setModule(String key, bool enabled) {
    final next = modules;
    next[key] = enabled;
    _values['modules'] = next;
  }

  /// The selected experience archetype, defaulted to `casual`.
  String get experienceArchetype => _values['experienceArchetype'] is String
      ? _values['experienceArchetype'] as String
      : 'casual';

  /// Select an archetype and reset the module bundle to its preset, mirroring
  /// `setExperienceArchetype` in the Vue draft store.
  void setExperienceArchetype(String archetype) {
    final normalized = archetype.isEmpty
        ? 'casual'
        : archetype == 'performer'
        ? 'swiss-army'
        : archetype;
    final preset = onboardingModulePreset(normalized);
    _values['experienceArchetype'] = normalized;
    _values['modules'] = preset;
    if (normalized == 'quiet') {
      _values['vesselDisplayModelId'] = '';
    } else if ((vesselDisplayModelId ?? '').isEmpty) {
      _values['vesselDisplayModelId'] = 'preset-live2d-2';
    }
    // Both legacy draft hints follow proactivity, not the separate screen step.
    final proactive = preset['proactivity'] == true;
    _values['screenWatcherEnabled'] = proactive;
    _values['heartbeatsEnabled'] = proactive;
  }

  /// The companion persona card id, defaulted to `relu`.
  String get personaCardId =>
      _values['personaCardId'] is String && _values['personaCardId'] != ''
      ? _values['personaCardId'] as String
      : 'relu';

  /// The user's display name, defaulted to `Richy`.
  String get userName =>
      _values['userName'] is String && _values['userName'] != ''
      ? _values['userName'] as String
      : 'Richy';

  /// The companion's display name, or `null` when it follows the persona.
  String? get companionName => _values['companionName'] is String
      ? _values['companionName'] as String
      : null;

  /// The LLM provider id, or `null` when the wizard has not chosen one.
  String? get llmProvider => _values['llmProvider'] is String
      ? _values['llmProvider'] as String
      : null;

  /// The LLM model id, or `null` when the wizard has not chosen one.
  String? get llmModel =>
      _values['llmModel'] is String ? _values['llmModel'] as String : null;

  /// The speech provider id, defaulted to `kokoro-local`.
  String get ttsProvider => _values['ttsProvider'] is String
      ? _values['ttsProvider'] as String
      : 'kokoro-local';

  /// The speech model id, or `null` when the provider default applies.
  String? get ttsModel =>
      _values['ttsModel'] is String ? _values['ttsModel'] as String : null;

  /// The speech voice id, or `null` when the companion default applies.
  String? get ttsVoiceId =>
      _values['ttsVoiceId'] is String ? _values['ttsVoiceId'] as String : null;

  /// The hearing provider id, defaulted to `whisper-local`.
  String get sttProvider => _values['sttProvider'] is String
      ? _values['sttProvider'] as String
      : 'whisper-local';

  /// The hearing model id, or `null` when the provider default applies.
  String? get sttModel =>
      _values['sttModel'] is String ? _values['sttModel'] as String : null;

  /// The display vessel model id, or `null` when no vessel is bound.
  String? get vesselDisplayModelId => _values['vesselDisplayModelId'] is String
      ? _values['vesselDisplayModelId'] as String
      : null;

  /// The selected pacing preset, defaulted to `balanced`.
  String get pacingPreset => _values['pacingPreset'] is String
      ? _values['pacingPreset'] as String
      : 'balanced';

  /// Selecting a different engine replaces dependent fields in the draft as
  /// one edit, before navigation persists them or the user revisits the step.
  void chooseAudioProvider(String field, String id) {
    final speech = field == 'ttsProvider';
    if (_values[field] == id) return;
    _values[field] = id;
    _values[speech ? 'ttsModel' : 'sttModel'] = providerModelDefault(id);
    if (speech) _values['ttsVoiceId'] = providerVoiceDefault(id);
  }

  /// Verified daemon preferences to apply after the atomic starter commit.
  /// Absent/empty choices leave existing settings alone. The daemon currently
  /// supports explicit dark/light only; a system theme has no boolean mapping.
  Map<String, Map<String, dynamic>> get preferenceSettings {
    String? text(String key) {
      final value = _values[key];
      if (value is! String) return null;
      final trimmed = value.trim();
      return trimmed.isEmpty ? null : trimmed;
    }

    final sections = <String, Map<String, dynamic>>{};
    final theme = text('themeMode');
    if (theme == 'dark' || theme == 'light') {
      sections['theme'] = <String, dynamic>{'dark': theme == 'dark'};
    }
    final language = text('language');
    if (language != null) {
      sections['general'] = <String, dynamic>{'language': language};
    }
    final speechProvider = text('ttsProvider') ?? text('speechProvider');
    final speechModel = text('ttsModel');
    final voice = text('ttsVoiceId');
    final speech = <String, dynamic>{
      if (speechProvider != null) 'activeProvider': speechProvider,
      if (speechModel != null || speechProvider != null)
        'activeModel': speechModel ?? providerModelDefault(speechProvider!),
      if (voice != null || speechProvider != null)
        'voice': voice ?? providerVoiceDefault(speechProvider!),
    };
    // Preserve obsolete choices in the draft only. Applying even the model
    // or voice could change a different provider already active in settings.
    if (speech.isNotEmpty &&
        (speechProvider == null || isProviderSelector(speechProvider))) {
      sections['speech'] = speech;
    }
    final hearingProvider = text('sttProvider') ?? text('hearingProvider');
    final hearingModel = text('sttModel');
    final hearing = <String, dynamic>{
      if (hearingProvider != null) 'activeProvider': hearingProvider,
      if (hearingModel != null || hearingProvider != null)
        'activeModel': hearingModel ?? providerModelDefault(hearingProvider!),
      if (hearingProvider != null && hearingProvider != 'whisper-local')
        'activeCustomModel': '',
    };
    if (hearing.isNotEmpty &&
        (hearingProvider == null || supportsTranscription(hearingProvider))) {
      sections['hearing'] = hearing;
    }
    return sections;
  }

  /// Whether the vessel is absent, which hides the vessel step.
  bool get hasNoVessel =>
      experienceArchetype == 'quiet' ||
      (vesselDisplayModelId ?? 'preset-live2d-2').isEmpty;
}

/// Reads and writes the daemon's `onboarding/v3-draft` blob.
final class OnboardingDraftStore {
  OnboardingDraftStore(this._client);

  final DaemonClient _client;
  static const _selectorKeys = {
    'llmProvider', 'visionProvider', 'ttsProvider', 'speechProvider',
    'sttProvider', 'hearingProvider',
  };
  final Map<String, dynamic> _savedSelectors = {};

  /// Load the persisted draft. An unreachable or unreadable section yields the
  /// factory draft so the wizard still opens; nothing is written back.
  Future<OnboardingDraft> load() async {
    try {
      final settings = await _client.settingsGet(onboardingSettingsSection);
      final values = _draftMap(settings);
      _savedSelectors.clear();
      for (final key in _selectorKeys) {
        if (values.containsKey(key)) _savedSelectors[key] = values[key];
      }
      return OnboardingDraft(values);
    } on Object {
      return OnboardingDraft();
    }
  }

  /// PATCH [draft] into `onboarding/v3-draft`.
  ///
  /// Sibling fields of the section — including `onboarding/v3-completed` and
  /// `onboarding/v3-skipped` — are never sent, so the daemon's recursive merge
  /// keeps them. Completion is written atomically with the starter card by
  /// the daemon's `onboarding.commit_starter` verb; the dismissal flag is
  /// written through [markSkipped].
  Future<void> save(OnboardingDraft draft) async {
    // The daemon validates every submitted selector. Omit untouched choices
    // so an obsolete saved account does not block editing other steps.
    final patch = <String, dynamic>{
      for (final entry in draft.values.entries)
        if (!_selectorKeys.contains(entry.key) ||
            _savedSelectors[entry.key] != entry.value)
          entry.key: entry.value,
    };
    await _patch(<String, dynamic>{onboardingDraftKey: patch});
    for (final key in _selectorKeys) {
      if (patch.containsKey(key)) _savedSelectors[key] = patch[key];
    }
  }

  /// Set the explicit dismissal flag.
  Future<void> markSkipped() =>
      _patch(<String, dynamic>{onboardingSkippedKey: true});

  Future<void> _patch(Map<String, dynamic> patch) async {
    if (!await _client.settingsSet(onboardingSettingsSection, patch)) {
      throw StateError('Setup settings were not saved.');
    }
  }

  static Map<String, dynamic> _draftMap(Map<String, dynamic> settings) {
    final raw = settings[onboardingDraftKey];
    return raw is Map<String, dynamic> ? raw : const <String, dynamic>{};
  }
}
