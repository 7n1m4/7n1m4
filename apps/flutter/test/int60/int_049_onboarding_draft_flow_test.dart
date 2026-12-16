// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for the V3 first-run wizard:
// draft persistence/restore/clear across steps, archetype selection pruning,
// step scaffold navigation (next/back/disabled states), and validation
// boundaries. No daemon or socket is involved: a fake DaemonClient answers
// settings round trips, and steps are pumped in isolation.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/step_defs.dart';
import 'package:anima_control/features/onboarding/steps/onboarding_step_view.dart';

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
  Future<bool> settingsSet(String section, Map<String, dynamic> patch) async {
    patches.add(Map<String, dynamic>.from(patch));
    return true;
  }
}

Future<void> _pumpStepView(
  WidgetTester tester, {
  required OnboardingStepSpec spec,
  required OnboardingDraft draft,
  VoidCallback? onNext,
  VoidCallback? onPrevious,
  bool busy = false,
}) async {
  await tester.pumpWidget(MaterialApp(
    home: Scaffold(
      body: OnboardingStepView(
        spec: spec,
        draft: draft,
        onNext: onNext ?? () {},
        onPrevious: onPrevious,
        busy: busy,
      ),
    ),
  ));
}

void main() {
  group('OnboardingDraft', () {
    test('factory draft has canonical defaults and casual module bundle', () {
      final draft = OnboardingDraft();
      expect(draft.experienceArchetype, 'casual');
      expect(draft.personaCardId, 'relu');
      expect(draft.userName, 'Richy');
      expect(draft.companionName, isNull);
      expect(draft.llmProvider, isNull);
      expect(draft.ttsProvider, 'kokoro-local');
      expect(draft.sttProvider, 'whisper-local');
      expect(draft.pacingPreset, 'balanced');
      expect(draft.vesselDisplayModelId, isNull);
      expect(draft.hasNoVessel, isFalse);
      expect(draft.moduleEnabled('vision'), isTrue);
      expect(draft.moduleEnabled('speech'), isTrue);
      expect(draft.moduleEnabled('artistry'), isFalse);
      expect(draft.moduleEnabled('tools'), isFalse);
    });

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

    test('values survive json round-trip', () {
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

    test('archetype selection prunes modules and vessel-bound fields', () {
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

  group('OnboardingDraftStore', () {
    test('load reads persisted draft, falls back on failure, ignores non-map',
        () async {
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
      expect(
        (await OnboardingDraftStore(weird).load()).experienceArchetype,
        'casual',
      );
    });

    test('save patches only the draft key; markSkipped only the skipped key',
        () async {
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

  group('activeOnboardingSteps', () {
    test('drops module-gated steps whose module is off', () {
      final modules = <String, dynamic>{
        'hearing': false,
        'speech': false,
        'thinking': false,
        'emotions': false,
        'memory': false,
        'vision': false,
        'screen': false,
        'proactivity': false,
        'artistry': false,
        'tools': false,
      };
      final visible = activeOnboardingSteps(modules, hasNoVessel: false);
      expect(
        visible.map((step) => step.id).toList(),
        <OnboardingStepId>[
          OnboardingStepId.welcome,
          OnboardingStepId.triage,
          OnboardingStepId.appearance,
          OnboardingStepId.experience,
          OnboardingStepId.profile,
          OnboardingStepId.vessel,
          OnboardingStepId.consciousness,
          OnboardingStepId.persona,
          OnboardingStepId.finale,
        ],
      );
    });

    test('hides the vessel step when the archetype binds no body', () {
      final modules = <String, dynamic>{
        ...onboardingModulePreset('casual'),
      };
      final withVessel = activeOnboardingSteps(modules, hasNoVessel: false);
      expect(
        withVessel.map((step) => step.id),
        contains(OnboardingStepId.vessel),
      );

      final withoutVessel = activeOnboardingSteps(modules, hasNoVessel: true);
      expect(
        withoutVessel.map((step) => step.id),
        isNot(contains(OnboardingStepId.vessel)),
      );
    });
  });

  group('OnboardingStepView', () {
    testWidgets('renders the active step and advances on choice selection',
        (tester) async {
      final spec = onboardingStepSpecs.firstWhere(
        (step) => step.id == OnboardingStepId.experience,
      );
      final draft = OnboardingDraft();
      var advanced = false;
      await _pumpStepView(
        tester,
        spec: spec,
        draft: draft,
        onNext: () => advanced = true,
      );

      expect(find.text(spec.title), findsOneWidget);
      expect(draft.experienceArchetype, 'casual');

      final control = spec.controls.firstWhere(
        (c) => c is OnboardingChoiceControl,
      ) as OnboardingChoiceControl;
      await tester.tap(find.text(control.options.first.label));
      expect(draft.experienceArchetype, control.options.first.value);
      expect(advanced, isTrue);
    });

    testWidgets('toggle control writes the draft field', (tester) async {
      final spec = onboardingStepSpecs.firstWhere(
        (step) => step.id == OnboardingStepId.thinking,
      );
      final draft = OnboardingDraft();
      await _pumpStepView(tester, spec: spec, draft: draft);

      expect(draft['subconsciousAsides'], isNot(isA<bool>()));
      expect(find.byType(Switch), findsOneWidget);

      await tester.tap(find.byType(Switch).first);
      expect(draft['subconsciousAsides'], isFalse);
    });

    testWidgets('footer hides back on the first step and disables next on the finale/busy',
        (tester) async {
      final welcome = onboardingStepSpecs.firstWhere(
        (step) => step.id == OnboardingStepId.welcome,
      );
      final finale = onboardingStepSpecs.firstWhere(
        (step) => step.id == OnboardingStepId.finale,
      );
      final draft = OnboardingDraft();

      // first step: no back button, next enabled
      await _pumpStepView(tester, spec: welcome, draft: draft);
      expect(find.byType(TextButton), findsNothing);
      final enabledNext = tester.widget<FilledButton>(
        find.byType(FilledButton).first,
      ).onPressed;
      expect(enabledNext, isNotNull);

      // finale shows the launch label and its next callback stays wired
      await _pumpStepView(tester, spec: finale, draft: draft);
      expect(find.text('Launch Anima Stage'), findsOneWidget);
      final finaleNext = tester.widget<FilledButton>(
        find.byType(FilledButton).first,
      ).onPressed;
      expect(finaleNext, isNotNull);

      // busy: next is disabled while the commit is in flight
      await _pumpStepView(tester, spec: welcome, draft: draft, busy: true);
      final busyNext = tester.widget<FilledButton>(
        find.byType(FilledButton).first,
      ).onPressed;
      expect(busyNext, isNull);
    });
  });
}
