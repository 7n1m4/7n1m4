// SPDX-License-Identifier: MIT
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';

class _DraftClient extends DaemonClient {
  _DraftClient({required this.settings, this.error})
      : super(transportFactory: () => throw StateError('no transport'));

  final Map<String, dynamic> settings;
  final Object? error;
  final List<Map<String, dynamic>> patches = <Map<String, dynamic>>[];

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (error != null) throw error!;
    return settings;
  }

  @override
  Future<bool> settingsSet(String section, Map<String, dynamic> settings) async {
    patches.add(Map<String, dynamic>.from(settings));
    return true;
  }
}

void main() {
  group('OnboardingDraft defaults', () {
    test('factory draft has canonical defaults and casual module bundle', () {
      final draft = OnboardingDraft();
      expect(draft.experienceArchetype, 'casual');
      expect(draft.personaCardId, 'relu');
      expect(draft.userName, 'Richy');
      expect(draft.companionName, isNull);
      expect(draft.llmProvider, isNull);
      expect(draft.llmModel, isNull);
      expect(draft.ttsProvider, 'kokoro-local');
      expect(draft.ttsModel, isNull);
      expect(draft.ttsVoiceId, isNull);
      expect(draft.sttProvider, 'whisper-local');
      expect(draft.sttModel, isNull);
      expect(draft.vesselDisplayModelId, isNull);
      expect(draft.pacingPreset, 'balanced');
      expect(draft.hasNoVessel, isFalse);
      expect(draft.moduleEnabled('vision'), isTrue);
      expect(draft.moduleEnabled('speech'), isTrue);
      expect(draft.moduleEnabled('artistry'), isFalse);
      expect(draft.moduleEnabled('tools'), isFalse);
      expect(draft.values, <String, dynamic>{
        'modules': <String, dynamic>{
          'hearing': true,
          'speech': true,
          'thinking': true,
          'emotions': true,
          'memory': true,
          'vision': true,
          'screen': false,
          'proactivity': false,
          'artistry': false,
          'tools': false,
        },
      });
    });
  });

  group('OnboardingDraft mutators', () {
    test('set, remove, merge and toggle modules', () {
      final draft = OnboardingDraft();

      draft['userName'] = 'Ada';
      expect(draft.userName, 'Ada');

      draft['llmProvider'] = 'gemini';
      expect(draft.llmProvider, 'gemini');

      // writing null removes the key
      draft['llmProvider'] = null;
      expect(draft.llmProvider, isNull);

      draft.merge(<String, dynamic>{
        'userName': 'Ada',
        'personaCardId': 'custom',
        'modules': <String, dynamic>{'artistry': true},
        'ignoredNull': null,
      });
      expect(draft.userName, 'Ada');
      expect(draft.personaCardId, 'custom');
      expect(draft.moduleEnabled('artistry'), isTrue);
      // modules merge shallowly: non-mentioned casual preset keys survive
      expect(draft.moduleEnabled('vision'), isTrue);
      // null patch values are ignored
      expect(draft['ignoredNull'], isNull);

      draft.setModule('artistry', false);
      expect(draft.moduleEnabled('artistry'), isFalse);
    });
  });

  group('OnboardingDraft JSON round-trip', () {
    test('values survive jsonEncode/jsonDecode and rebuild an equivalent draft', () {
      final draft = OnboardingDraft()
        ..['userName'] = 'Ada'
        ..['llmProvider'] = 'gemini'
        ..setModule('artistry', true);

      final restored = OnboardingDraft(
        jsonDecode(jsonEncode(draft.values)) as Map<String, dynamic>,
      );
      expect(restored.userName, 'Ada');
      expect(restored.llmProvider, 'gemini');
      expect(restored.moduleEnabled('artistry'), isTrue);
      expect(restored.moduleEnabled('vision'), isTrue);
      expect(restored.experienceArchetype, 'casual');
    });
  });

  group('OnboardingDraft archetype updates', () {
    test('setExperienceArchetype resets modules and prunes quiet-only fields', () {
      final draft = OnboardingDraft();

      draft.setExperienceArchetype('quiet');
      expect(draft.experienceArchetype, 'quiet');
      expect(draft.moduleEnabled('memory'), isTrue);
      expect(draft.moduleEnabled('speech'), isFalse);
      expect(draft['vesselDisplayModelId'], '');
      expect(draft['screenWatcherEnabled'], false);
      expect(draft['heartbeatsEnabled'], false);
      expect(draft.hasNoVessel, isTrue);

      // empty string normalizes to casual
      draft.setExperienceArchetype('');
      expect(draft.experienceArchetype, 'casual');
      expect(draft.hasNoVessel, isFalse);

      // performer maps to swiss-army (all modules on, vessel bound)
      draft.setExperienceArchetype('performer');
      expect(draft.experienceArchetype, 'swiss-army');
      expect(draft.moduleEnabled('artistry'), isTrue);
      expect(draft.moduleEnabled('tools'), isTrue);
      expect(draft['vesselDisplayModelId'], 'preset-live2d-2');
      expect(draft['screenWatcherEnabled'], isTrue);
      expect(draft['heartbeatsEnabled'], isTrue);
    });
  });

  group('OnboardingDraftStore load', () {
    test('reads persisted draft, falls back to factory on failure, ignores non-map draft', () async {
      // reads the persisted draft blob
      final good = _DraftClient(settings: {
        onboardingDraftKey: <String, dynamic>{'userName': 'Ada'},
      });
      expect((await OnboardingDraftStore(good).load()).userName, 'Ada');

      // unreachable daemon -> factory draft, nothing written back
      final bad = _DraftClient(
        settings: const <String, dynamic>{},
        error: StateError('daemon unreachable'),
      );
      final factory = await OnboardingDraftStore(bad).load();
      expect(factory.experienceArchetype, 'casual');
      expect(factory.userName, 'Richy');

      // non-map draft blob -> empty draft
      final weird = _DraftClient(settings: {
        onboardingDraftKey: 'not-a-map',
      });
      expect((await OnboardingDraftStore(weird).load()).experienceArchetype, 'casual');
    });
  });

  group('OnboardingDraftStore writes', () {
    test('save patches only the draft key; markSkipped patches only the skipped key', () async {
      final client = _DraftClient(settings: const <String, dynamic>{});
      final store = OnboardingDraftStore(client);

      final draft = OnboardingDraft()..['userName'] = 'Ada';
      await store.save(draft);

      expect(client.patches, hasLength(1));
      expect(client.patches.first.keys, contains(onboardingDraftKey));
      expect(client.patches.first[onboardingDraftKey]['userName'], 'Ada');
      expect(client.patches.first.containsKey(onboardingSkippedKey), isFalse);

      await store.markSkipped();

      expect(client.patches, hasLength(2));
      expect(client.patches.last.keys, contains(onboardingSkippedKey));
      expect(client.patches.last[onboardingSkippedKey], isTrue);
      expect(client.patches.last.containsKey(onboardingDraftKey), isFalse);
    });
  });
}
