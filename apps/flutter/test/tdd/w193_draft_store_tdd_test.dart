// SPDX-License-Identifier: MIT
// TDD coverage for OnboardingDraft / OnboardingDraftStore (draft_store.dart).

import 'dart:convert';

import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fakes.dart';

class _FailingClient extends FakeChatClient {
  _FailingClient({this.failGet = false, this.failSet = false});

  final bool failGet;
  final bool failSet;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (failGet) throw StateError('daemon down');
    return super.settingsGet(section);
  }

  @override
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> settings,
  ) async {
    if (failSet) throw StateError('write failed');
    return super.settingsSet(section, settings);
  }
}

void main() {
  group('onboardingModulePreset archetype pruning', () {
    test('quiet keeps only memory and tools', () {
      expect(onboardingModulePreset('quiet'), <String, dynamic>{
        'hearing': false,
        'speech': false,
        'thinking': false,
        'emotions': false,
        'memory': true,
        'vision': false,
        'screen': false,
        'proactivity': false,
        'artistry': false,
        'tools': true,
      });
    });

    test('muse enables speech/thinking/emotions/memory/vision/artistry', () {
      expect(onboardingModulePreset('muse'), <String, dynamic>{
        'hearing': false,
        'speech': true,
        'thinking': true,
        'emotions': true,
        'memory': true,
        'vision': true,
        'screen': false,
        'proactivity': false,
        'artistry': true,
        'tools': false,
      });
    });

    test('copilot enables hearing/speech/thinking/memory/proactivity/tools', () {
      expect(onboardingModulePreset('copilot'), <String, dynamic>{
        'hearing': true,
        'speech': true,
        'thinking': true,
        'emotions': false,
        'memory': true,
        'vision': false,
        'screen': false,
        'proactivity': true,
        'artistry': false,
        'tools': true,
      });
    });

    test('roommate enables speech/thinking/emotions/memory/proactivity', () {
      expect(onboardingModulePreset('roommate'), <String, dynamic>{
        'hearing': false,
        'speech': true,
        'thinking': true,
        'emotions': true,
        'memory': true,
        'vision': false,
        'screen': false,
        'proactivity': true,
        'artistry': false,
        'tools': false,
      });
    });

    test('swiss-army and performer enable everything except screen', () {
      const expected = <String, dynamic>{
        'hearing': true,
        'speech': true,
        'thinking': true,
        'emotions': true,
        'memory': true,
        'vision': true,
        'screen': false,
        'proactivity': true,
        'artistry': true,
        'tools': true,
      };
      expect(onboardingModulePreset('swiss-army'), expected);
      expect(onboardingModulePreset('performer'), expected);
    });

    test('default (casual/unknown/empty) enables core six only', () {
      const expected = <String, dynamic>{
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
      };
      expect(onboardingModulePreset('casual'), expected);
      expect(onboardingModulePreset('no-such-archetype'), expected);
      expect(onboardingModulePreset(''), expected);
      // Preset keys match the declared module key list exactly.
      expect(onboardingModulePreset('casual').keys.toSet(),
          onboardingModuleKeys.toSet());
      expect(onboardingModuleKeys, <String>[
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
      ]);
    });
  });

  group('OnboardingDraft constructor defaults', () {
    test('null values yields casual preset and casual archetype', () {
      final draft = OnboardingDraft();
      expect(draft.experienceArchetype, 'casual');
      expect(draft.modules, onboardingModulePreset('casual'));
    });

    test('string archetype seeds preset; explicit modules overlay it', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'experienceArchetype': 'quiet',
        'modules': <String, dynamic>{'vision': true, 'speech': true},
      });
      expect(draft.experienceArchetype, 'quiet');
      expect(draft.modules['vision'], isTrue); // overlaid onto quiet preset
      expect(draft.modules['speech'], isTrue);
      expect(draft.modules['hearing'], isFalse); // quiet preset retained
      expect(draft.modules['memory'], isTrue);
    });

    test('non-string archetype and non-map modules fall back to casual', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'experienceArchetype': 42,
        'modules': 'not-a-map',
      });
      expect(draft.experienceArchetype, 'casual');
      expect(draft.modules, onboardingModulePreset('casual'));
    });
  });

  group('operator [] and []=', () {
    test('[]= sets, reads back, and null removes the key', () {
      final draft = OnboardingDraft(<String, dynamic>{'userName': 'Ada'});
      expect(draft['userName'], 'Ada');
      draft['userName'] = 'Grace';
      expect(draft['userName'], 'Grace');
      expect(draft.values['userName'], 'Grace');
      draft['userName'] = null;
      expect(draft['userName'], isNull);
      expect(draft.values.containsKey('userName'), isFalse);
      // Removing an absent key is a no-op, not an error.
      draft['never-present'] = null;
      expect(draft.values.containsKey('never-present'), isFalse);
    });

    test('values exposes the live edited fields', () {
      final draft = OnboardingDraft();
      draft['pacingPreset'] = 'fast';
      expect(draft.values['pacingPreset'], 'fast');
      expect(draft.pacingPreset, 'fast');
    });
  });

  group('merge', () {
    test('modules patch deep-merges and preserves sibling modules', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'experienceArchetype': 'muse',
      });
      draft.merge(<String, dynamic>{
        'modules': <String, dynamic>{'tools': true, 'hearing': true},
      });
      expect(draft.moduleEnabled('tools'), isTrue);
      expect(draft.moduleEnabled('hearing'), isTrue);
      expect(draft.moduleEnabled('vision'), isTrue); // muse sibling kept
      expect(draft.moduleEnabled('speech'), isTrue);
      expect(draft.moduleEnabled('proactivity'), isFalse);
    });

    test('null patch values are skipped, not removal', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'userName': 'Ada',
        'modules': <String, dynamic>{'vision': false},
      });
      draft.merge(<String, dynamic>{
        'userName': null,
        'modules': null,
        'pacingPreset': 'calm',
      });
      expect(draft['userName'], 'Ada');
      expect(draft.moduleEnabled('vision'), isFalse);
      expect(draft['pacingPreset'], 'calm');
    });

    test('non-modules keys overwrite; non-map modules replaces bundle', () {
      final draft = OnboardingDraft();
      draft.merge(<String, dynamic>{'userName': 'Ada'});
      draft.merge(<String, dynamic>{'userName': 'Grace'});
      expect(draft['userName'], 'Grace');
      draft.merge(<String, dynamic>{'modules': 'bogus'});
      expect(draft['modules'], 'bogus');
      // modules getter tolerates a non-map bundle.
      expect(draft.modules, isEmpty);
      expect(draft.moduleEnabled('vision'), isFalse);
    });

    test('modules deep-merge over a non-map existing bundle starts empty', () {
      final draft = OnboardingDraft();
      draft['modules'] = 'bogus';
      draft.merge(<String, dynamic>{
        'modules': <String, dynamic>{'tools': true},
      });
      expect(draft.modules, <String, dynamic>{'tools': true});
    });
  });

  group('moduleEnabled / setModule', () {
    test('only literal true counts as enabled', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'modules': <String, dynamic>{'vision': true, 'screen': 1},
      });
      expect(draft.moduleEnabled('vision'), isTrue);
      expect(draft.moduleEnabled('screen'), isFalse); // non-bool
      expect(draft.moduleEnabled('missing'), isFalse);
    });

    test('setModule toggles one key and preserves the rest', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'experienceArchetype': 'quiet',
      });
      draft.setModule('vision', true);
      draft.setModule('memory', false);
      draft.setModule('custom-key', true);
      expect(draft.moduleEnabled('vision'), isTrue);
      expect(draft.moduleEnabled('memory'), isFalse);
      expect(draft.moduleEnabled('custom-key'), isTrue);
      expect(draft.moduleEnabled('tools'), isTrue); // quiet preset kept
    });

    test('modules getter returns a copy isolated from the draft', () {
      final draft = OnboardingDraft();
      final copy = draft.modules..['vision'] = false;
      expect(copy['vision'], isFalse);
      expect(draft.moduleEnabled('vision'), isTrue);
    });
  });

  group('setExperienceArchetype', () {
    test('empty normalizes to casual with screen/heartbeats off', () {
      final draft = OnboardingDraft();
      draft.setExperienceArchetype('');
      expect(draft.experienceArchetype, 'casual');
      expect(draft.modules, onboardingModulePreset('casual'));
      expect(draft['screenWatcherEnabled'], isFalse);
      expect(draft['heartbeatsEnabled'], isFalse);
      expect(draft['vesselDisplayModelId'], 'preset-live2d-2');
    });

    test('performer normalizes to swiss-army with screen/heartbeats on', () {
      final draft = OnboardingDraft();
      draft.setExperienceArchetype('performer');
      expect(draft.experienceArchetype, 'swiss-army');
      expect(draft.modules, onboardingModulePreset('swiss-army'));
      expect(draft['screenWatcherEnabled'], isTrue);
      expect(draft['heartbeatsEnabled'], isTrue);
    });

    test('quiet prunes vessel, screen watcher and heartbeats', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'vesselDisplayModelId': 'preset-vrm-1',
        'screenWatcherEnabled': true,
        'heartbeatsEnabled': true,
      });
      draft.setExperienceArchetype('quiet');
      expect(draft.experienceArchetype, 'quiet');
      expect(draft.modules, onboardingModulePreset('quiet'));
      expect(draft['vesselDisplayModelId'], '');
      expect(draft['screenWatcherEnabled'], isFalse);
      expect(draft['heartbeatsEnabled'], isFalse);
      expect(draft.hasNoVessel, isTrue);
    });

    test('copilot and roommate turn screen watcher and heartbeats on', () {
      for (final archetype in <String>['copilot', 'roommate']) {
        final draft = OnboardingDraft();
        draft.setExperienceArchetype(archetype);
        expect(draft['screenWatcherEnabled'], isTrue, reason: archetype);
        expect(draft['heartbeatsEnabled'], isTrue, reason: archetype);
        expect(draft.modules, onboardingModulePreset(archetype));
      }
      final muse = OnboardingDraft()..setExperienceArchetype('muse');
      expect(muse['screenWatcherEnabled'], isFalse);
      expect(muse['heartbeatsEnabled'], isFalse);
    });

    test('unknown archetype keeps its id, default preset, screen off', () {
      final draft = OnboardingDraft();
      draft.setExperienceArchetype('chaos');
      expect(draft.experienceArchetype, 'chaos');
      expect(draft.modules, onboardingModulePreset('chaos'));
      expect(draft['screenWatcherEnabled'], isFalse);
      expect(draft['heartbeatsEnabled'], isFalse);
    });

    test('vessel fallback fills absent/empty/non-string for non-quiet', () {
      final absent = OnboardingDraft()..setExperienceArchetype('muse');
      expect(absent['vesselDisplayModelId'], 'preset-live2d-2');
      final empty = OnboardingDraft(<String, dynamic>{
        'vesselDisplayModelId': '',
      })..setExperienceArchetype('muse');
      expect(empty['vesselDisplayModelId'], 'preset-live2d-2');
      final nonString = OnboardingDraft(<String, dynamic>{
        'vesselDisplayModelId': 42,
      })..setExperienceArchetype('muse');
      expect(nonString['vesselDisplayModelId'], 'preset-live2d-2');
    });

    test('vessel fallback preserves an existing non-empty vessel', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'vesselDisplayModelId': 'preset-vrm-7',
      })..setExperienceArchetype('copilot');
      expect(draft['vesselDisplayModelId'], 'preset-vrm-7');
    });
  });

  group('typed getters: string / non-string / absent', () {
    test('personaCardId and userName default on absent/empty/non-string', () {
      final absent = OnboardingDraft();
      expect(absent.personaCardId, 'relu');
      expect(absent.userName, 'Richy');
      final empty = OnboardingDraft(<String, dynamic>{
        'personaCardId': '',
        'userName': '',
      });
      expect(empty.personaCardId, 'relu');
      expect(empty.userName, 'Richy');
      final nonString = OnboardingDraft(<String, dynamic>{
        'personaCardId': 1,
        'userName': true,
      });
      expect(nonString.personaCardId, 'relu');
      expect(nonString.userName, 'Richy');
      final set = OnboardingDraft(<String, dynamic>{
        'personaCardId': 'yuki',
        'userName': 'Ada',
      });
      expect(set.personaCardId, 'yuki');
      expect(set.userName, 'Ada');
    });

    test('nullable string getters return null for absent/non-string', () {
      final absent = OnboardingDraft();
      expect(absent.companionName, isNull);
      expect(absent.llmProvider, isNull);
      expect(absent.llmModel, isNull);
      expect(absent.ttsModel, isNull);
      expect(absent.ttsVoiceId, isNull);
      expect(absent.sttModel, isNull);
      expect(absent.vesselDisplayModelId, isNull);
      final nonString = OnboardingDraft(<String, dynamic>{
        'companionName': 3,
        'llmProvider': false,
        'llmModel': 1.5,
        'ttsModel': 2,
        'ttsVoiceId': 4,
        'sttModel': 5,
        'vesselDisplayModelId': 6,
      });
      expect(nonString.companionName, isNull);
      expect(nonString.llmProvider, isNull);
      expect(nonString.llmModel, isNull);
      expect(nonString.ttsModel, isNull);
      expect(nonString.ttsVoiceId, isNull);
      expect(nonString.sttModel, isNull);
      expect(nonString.vesselDisplayModelId, isNull);
    });

    test('nullable getters preserve strings including empty companion', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'companionName': '',
        'llmProvider': 'openai',
        'llmModel': 'gpt-x',
        'ttsModel': 'kokoro-v1',
        'ttsVoiceId': 'voice-9',
        'sttModel': 'whisper-large',
        'vesselDisplayModelId': '',
      });
      expect(draft.companionName, '');
      expect(draft.llmProvider, 'openai');
      expect(draft.llmModel, 'gpt-x');
      expect(draft.ttsModel, 'kokoro-v1');
      expect(draft.ttsVoiceId, 'voice-9');
      expect(draft.sttModel, 'whisper-large');
      expect(draft.vesselDisplayModelId, '');
    });

    test('tts/stt providers default for absent/non-string, keep strings', () {
      final absent = OnboardingDraft();
      expect(absent.ttsProvider, 'kokoro-local');
      expect(absent.sttProvider, 'whisper-local');
      final nonString = OnboardingDraft(<String, dynamic>{
        'ttsProvider': 1,
        'sttProvider': false,
      });
      expect(nonString.ttsProvider, 'kokoro-local');
      expect(nonString.sttProvider, 'whisper-local');
      final set = OnboardingDraft(<String, dynamic>{
        'ttsProvider': 'piper-local',
        'sttProvider': 'openai-whisper',
        'pacingPreset': 'snappy',
      });
      expect(set.ttsProvider, 'piper-local');
      expect(set.sttProvider, 'openai-whisper');
      expect(set.pacingPreset, 'snappy');
    });

    test('pacingPreset defaults to balanced for absent/non-string', () {
      expect(OnboardingDraft().pacingPreset, 'balanced');
      expect(
        OnboardingDraft(<String, dynamic>{'pacingPreset': 7}).pacingPreset,
        'balanced',
      );
    });

    test('hasNoVessel: quiet, empty vessel, absent vessel, real vessel', () {
      expect(
        OnboardingDraft(<String, dynamic>{
          'experienceArchetype': 'quiet',
          'vesselDisplayModelId': 'preset-vrm-1',
        }).hasNoVessel,
        isTrue,
      );
      expect(
        OnboardingDraft(<String, dynamic>{
          'experienceArchetype': 'muse',
          'vesselDisplayModelId': '',
        }).hasNoVessel,
        isTrue,
      );
      // Absent vessel falls back to the default preset id => has a vessel.
      expect(
        OnboardingDraft(<String, dynamic>{
          'experienceArchetype': 'muse',
        }).hasNoVessel,
        isFalse,
      );
      expect(
        OnboardingDraft(<String, dynamic>{
          'experienceArchetype': 'muse',
          'vesselDisplayModelId': 'preset-vrm-1',
        }).hasNoVessel,
        isFalse,
      );
    });
  });

  group('roundtrip', () {
    test('values survive a JSON roundtrip into a new draft', () {
      final draft = OnboardingDraft(<String, dynamic>{
        'experienceArchetype': 'muse',
        'personaCardId': 'yuki',
        'userName': 'Ada',
        'pacingPreset': 'calm',
        'modules': <String, dynamic>{'tools': true},
      });
      final decoded =
          jsonDecode(jsonEncode(draft.values)) as Map<String, dynamic>;
      final restored = OnboardingDraft(decoded);
      expect(restored.experienceArchetype, 'muse');
      expect(restored.personaCardId, 'yuki');
      expect(restored.userName, 'Ada');
      expect(restored.pacingPreset, 'calm');
      expect(restored.moduleEnabled('tools'), isTrue);
      expect(restored.moduleEnabled('vision'), isTrue); // muse preset
      expect(restored.values, decoded);
    });

    test('constructor copies top-level values (later mutation isolated)', () {
      final source = <String, dynamic>{'userName': 'Ada'};
      final draft = OnboardingDraft(source);
      source['userName'] = 'Grace';
      expect(draft['userName'], 'Ada');
    });
  });

  group('OnboardingDraftStore', () {
    late FakeChatClient client;
    late OnboardingDraftStore store;

    setUp(() {
      client = FakeChatClient();
      store = OnboardingDraftStore(client);
    });

    tearDown(() => client.dispose());

    test('section and key constants are the documented wire names', () {
      expect(onboardingSettingsSection, 'onboarding');
      expect(onboardingDraftKey, 'onboarding/v3-draft');
      expect(onboardingCompletedKey, 'onboarding/v3-completed');
      expect(onboardingSkippedKey, 'onboarding/v3-skipped');
    });

    test('load hydrates the persisted draft blob', () async {
      client.settingsToLoad = <String, dynamic>{
        onboardingDraftKey: <String, dynamic>{
          'experienceArchetype': 'copilot',
          'personaCardId': 'yuki',
          'modules': <String, dynamic>{'vision': true},
        },
        onboardingCompletedKey: false,
      };
      final draft = await store.load();
      expect(client.settingsLoads, 1);
      expect(draft.experienceArchetype, 'copilot');
      expect(draft.personaCardId, 'yuki');
      expect(draft.moduleEnabled('vision'), isTrue); // explicit overlay
      expect(draft.moduleEnabled('hearing'), isTrue); // copilot preset
      expect(draft.moduleEnabled('emotions'), isFalse);
    });

    test('load with absent or non-map draft key yields factory draft', () async {
      client.settingsToLoad = <String, dynamic>{'unrelated': 1};
      var draft = await store.load();
      expect(draft.experienceArchetype, 'casual');
      expect(draft.modules, onboardingModulePreset('casual'));
      expect(draft.personaCardId, 'relu');

      client.settingsToLoad = <String, dynamic>{
        onboardingDraftKey: 'not-a-map',
      };
      draft = await store.load();
      expect(draft.experienceArchetype, 'casual');
      expect(draft.modules, onboardingModulePreset('casual'));
    });

    test('load failure yields factory draft and writes nothing', () async {
      final failing = _FailingClient(failGet: true);
      addTearDown(failing.dispose);
      final draft = await OnboardingDraftStore(failing).load();
      expect(draft.experienceArchetype, 'casual');
      expect(draft.modules, onboardingModulePreset('casual'));
      expect(draft.userName, 'Richy');
      expect(failing.lastSettingsWritten, isNull);
    });

    test('save patches only the draft key into the onboarding section', () async {
      String? seenSection;
      Map<String, dynamic>? seenSettings;
      client.onSet = (section, settings) {
        seenSection = section;
        seenSettings = settings;
      };
      final draft = OnboardingDraft(<String, dynamic>{'userName': 'Ada'});
      await store.save(draft);
      expect(seenSection, onboardingSettingsSection);
      expect(seenSettings, <String, dynamic>{
        onboardingDraftKey: draft.values,
      });
      expect(client.lastSettingsWritten, seenSettings);
      // Completion/skipped siblings are never sent by save.
      expect(seenSettings!.containsKey(onboardingCompletedKey), isFalse);
      expect(seenSettings!.containsKey(onboardingSkippedKey), isFalse);
    });

    test('markSkipped patches only the skipped flag', () async {
      String? seenSection;
      client.onSet = (section, settings) => seenSection = section;
      await store.markSkipped();
      expect(seenSection, onboardingSettingsSection);
      expect(client.lastSettingsWritten, <String, dynamic>{
        onboardingSkippedKey: true,
      });
    });

    test('save failure propagates instead of swallowing', () async {
      final failing = _FailingClient(failSet: true);
      addTearDown(failing.dispose);
      await expectLater(
        OnboardingDraftStore(failing).save(OnboardingDraft()),
        throwsStateError,
      );
      await expectLater(
        OnboardingDraftStore(failing).markSkipped(),
        throwsStateError,
      );
    });
  });
}
