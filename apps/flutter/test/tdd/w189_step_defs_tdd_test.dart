// SPDX-License-Identifier: MIT

// L19 TDD coverage for step_defs.dart uncovered lines/branches:
// every onboardingStepLabel/onboardingStepSubtitle switch arm (finale was
// uncovered), canonical order/module gating, and activeOnboardingSteps
// pruning: vessel special-case, null moduleKey, modules[key]==true strict
// check (missing/false/non-bool all hide), unknown keys ignored.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/onboarding/step_defs.dart';

/// Exact localized label per id (mirrors onboarding_strings.g.dart getters).
const Map<OnboardingStepId, String> expectedLabels = {
  OnboardingStepId.welcome: 'Welcome',
  OnboardingStepId.triage: 'Account',
  OnboardingStepId.appearance: 'Appearance',
  OnboardingStepId.experience: 'Experience',
  OnboardingStepId.profile: 'User Profile',
  OnboardingStepId.vessel: 'Physical Vessel',
  OnboardingStepId.consciousness: 'Consciousness',
  OnboardingStepId.persona: 'Soul & Persona',
  OnboardingStepId.hearing: 'Hearing',
  OnboardingStepId.speech: 'Speech',
  OnboardingStepId.thinking: 'Thinking',
  OnboardingStepId.emotions: 'Emotions',
  OnboardingStepId.vision: 'Vision',
  OnboardingStepId.screen: 'Screen',
  OnboardingStepId.proactivity: 'Proactivity',
  OnboardingStepId.artistry: 'Artistry',
  OnboardingStepId.memory: 'Memory',
  OnboardingStepId.tools: 'Tools',
  OnboardingStepId.finale: 'Stage Finale',
};

const Map<OnboardingStepId, String> expectedSubtitles = {
  OnboardingStepId.welcome: 'Private Companion Studio',
  OnboardingStepId.triage: 'Account Sign-In & Architecture',
  OnboardingStepId.appearance: 'Language, Theme & Accent',
  OnboardingStepId.experience: 'Interaction Archetype',
  OnboardingStepId.profile: 'Who Are You?',
  OnboardingStepId.vessel: 'Live2D / VRM Avatar Body',
  OnboardingStepId.consciousness: 'Reasoning Engine (LLM)',
  OnboardingStepId.persona: 'Personality Core',
  OnboardingStepId.hearing: 'Voice Transcription (STT)',
  OnboardingStepId.speech: 'Neural Voice Studio (TTS)',
  OnboardingStepId.thinking: 'Pacing & Subconscious Asides',
  OnboardingStepId.emotions: '2-Pass ACT Expression Bridge',
  OnboardingStepId.vision: 'Chat Photo & Image Analysis',
  OnboardingStepId.screen: 'Desktop Screen Watching',
  OnboardingStepId.proactivity: 'Daily Schedule & Heartbeats',
  OnboardingStepId.artistry: 'Image Journal (Deprecated)',
  OnboardingStepId.memory: 'Cognitive Memory Hierarchy',
  OnboardingStepId.tools: 'Automation & Desktop MCP',
  OnboardingStepId.finale: 'Pre-Flight Readiness & Launch',
};

/// The ungated (moduleKey == null) ids, in order, vessel included.
const List<OnboardingStepId> ungatedIds = [
  OnboardingStepId.welcome,
  OnboardingStepId.triage,
  OnboardingStepId.appearance,
  OnboardingStepId.experience,
  OnboardingStepId.profile,
  OnboardingStepId.vessel,
  OnboardingStepId.consciousness,
  OnboardingStepId.persona,
  OnboardingStepId.finale,
];

const List<String> gatedKeys = [
  'hearing',
  'speech',
  'thinking',
  'emotions',
  'vision',
  'screen',
  'proactivity',
  'artistry',
  'memory',
  'tools',
];

List<OnboardingStepId> idsOf(List<OnboardingStepDef> defs) =>
    defs.map((d) => d.id).toList();

Map<String, dynamic> allModulesOn() => {for (final k in gatedKeys) k: true};

void main() {
  group('canonical onboardingStepDefs', () {
    test('length matches enum and no duplicate ids', () {
      expect(onboardingStepDefs.length, OnboardingStepId.values.length);
      expect(onboardingStepDefs.length, 19);
      expect(idsOf(onboardingStepDefs).toSet().length, 19);
    });

    test('order is exactly enum declaration order', () {
      expect(idsOf(onboardingStepDefs), OnboardingStepId.values);
      expect(idsOf(onboardingStepDefs), [
        OnboardingStepId.welcome,
        OnboardingStepId.triage,
        OnboardingStepId.appearance,
        OnboardingStepId.experience,
        OnboardingStepId.profile,
        OnboardingStepId.vessel,
        OnboardingStepId.consciousness,
        OnboardingStepId.persona,
        OnboardingStepId.hearing,
        OnboardingStepId.speech,
        OnboardingStepId.thinking,
        OnboardingStepId.emotions,
        OnboardingStepId.vision,
        OnboardingStepId.screen,
        OnboardingStepId.proactivity,
        OnboardingStepId.artistry,
        OnboardingStepId.memory,
        OnboardingStepId.tools,
        OnboardingStepId.finale,
      ]);
    });

    test('boundaries: welcome first, finale last', () {
      expect(onboardingStepDefs.first.id, OnboardingStepId.welcome);
      expect(onboardingStepDefs.first.label, 'Welcome');
      expect(onboardingStepDefs.last.id, OnboardingStepId.finale);
      expect(onboardingStepDefs.last.label, 'Stage Finale');
      expect(onboardingStepDefs.last.subtitle,
          'Pre-Flight Readiness & Launch');
    });

    test('embedded label/subtitle fields equal localized getters for all', () {
      for (final def in onboardingStepDefs) {
        expect(def.label, expectedLabels[def.id], reason: '${def.id} label');
        expect(def.subtitle, expectedSubtitles[def.id],
            reason: '${def.id} subtitle');
      }
    });

    test('moduleKey is set exactly on the ten gated steps', () {
      final gated = onboardingStepDefs.where((d) => d.moduleKey != null);
      expect(gated.map((d) => d.moduleKey).toList(), gatedKeys);
      expect(gated.map((d) => d.moduleKey).toList(),
          gated.map((d) => d.id.name).toList());
    });

    test('ungated steps have null moduleKey, in expected order', () {
      final ungated =
          onboardingStepDefs.where((d) => d.moduleKey == null).toList();
      expect(idsOf(ungated), ungatedIds);
      expect(ungated.every((d) => d.moduleKey == null), isTrue);
    });

    test('vessel def is ungated by module but special-cased later', () {
      final vessel = onboardingStepDefs
          .singleWhere((d) => d.id == OnboardingStepId.vessel);
      expect(vessel.moduleKey, isNull);
      expect(vessel.label, 'Physical Vessel');
    });

    test('custom def: moduleKey defaults to null, fields stored verbatim', () {
      const def = OnboardingStepDef(
        id: OnboardingStepId.hearing,
        label: 'BOGUS LABEL',
        subtitle: 'BOGUS SUBTITLE',
      );
      expect(def.moduleKey, isNull);
      expect(def.label, 'BOGUS LABEL');
      expect(def.subtitle, 'BOGUS SUBTITLE');
      const gated = OnboardingStepDef(
        id: OnboardingStepId.hearing,
        label: 'x',
        subtitle: 'y',
        moduleKey: 'hearing',
      );
      expect(gated.moduleKey, 'hearing');
    });
  });

  group('onboardingStepLabel (all switch arms, incl. uncovered finale)', () {
    for (final entry in expectedLabels.entries) {
      test('label(${entry.key.name}) == "${entry.value}"', () {
        final def =
            onboardingStepDefs.singleWhere((d) => d.id == entry.key);
        expect(onboardingStepLabel(def), entry.value);
      });
    }

    test('dispatch is by id only, ignoring def label field', () {
      const bogus = OnboardingStepDef(
        id: OnboardingStepId.finale,
        label: 'NOT THE LABEL',
        subtitle: 'NOT THE SUBTITLE',
      );
      expect(onboardingStepLabel(bogus), 'Stage Finale');
      const bogusWelcome = OnboardingStepDef(
        id: OnboardingStepId.welcome,
        label: '',
        subtitle: '',
      );
      expect(onboardingStepLabel(bogusWelcome), 'Welcome');
    });
  });

  group('onboardingStepSubtitle (all switch arms, incl. uncovered tail)', () {
    for (final entry in expectedSubtitles.entries) {
      test('subtitle(${entry.key.name}) == "${entry.value}"', () {
        final def =
            onboardingStepDefs.singleWhere((d) => d.id == entry.key);
        expect(onboardingStepSubtitle(def), entry.value);
      });
    }

    test('dispatch is by id only, ignoring def subtitle field', () {
      const bogus = OnboardingStepDef(
        id: OnboardingStepId.tools,
        label: 'L',
        subtitle: 'NOT THE SUBTITLE',
      );
      expect(onboardingStepSubtitle(bogus), 'Automation & Desktop MCP');
      const bogusFinale = OnboardingStepDef(
        id: OnboardingStepId.finale,
        label: 'L',
        subtitle: '',
      );
      expect(onboardingStepSubtitle(bogusFinale),
          'Pre-Flight Readiness & Launch');
    });

    test('label+subtitle together for finale (previously uncovered lines)', () {
      final finale =
          onboardingStepDefs.singleWhere((d) => d.id == OnboardingStepId.finale);
      expect(onboardingStepLabel(finale), 'Stage Finale');
      expect(onboardingStepSubtitle(finale),
          'Pre-Flight Readiness & Launch');
    });
  });

  group('activeOnboardingSteps pruning', () {
    test('empty modules + vessel: only the 9 ungated steps, in order', () {
      final active = activeOnboardingSteps({}, hasNoVessel: false);
      expect(idsOf(active), ungatedIds);
      expect(active.length, 9);
    });

    test('empty modules + noVessel: vessel also drops (8 steps)', () {
      final active = activeOnboardingSteps({}, hasNoVessel: true);
      expect(idsOf(active), isNot(contains(OnboardingStepId.vessel)));
      expect(active.length, 8);
      expect(idsOf(active).first, OnboardingStepId.welcome);
      expect(idsOf(active).last, OnboardingStepId.finale);
    });

    test('all modules true + vessel: full canonical 19, order preserved', () {
      final active = activeOnboardingSteps(allModulesOn(), hasNoVessel: false);
      expect(idsOf(active), idsOf(onboardingStepDefs));
      expect(active.length, 19);
    });

    test('all modules true + noVessel: 18 steps, only vessel removed', () {
      final active = activeOnboardingSteps(allModulesOn(), hasNoVessel: true);
      expect(active.length, 18);
      expect(
        idsOf(active),
        idsOf(onboardingStepDefs)
            .where((id) => id != OnboardingStepId.vessel)
            .toList(),
      );
      // Neighbours of the removed vessel become adjacent.
      final idx = idsOf(active).indexOf(OnboardingStepId.profile);
      expect(idsOf(active)[idx + 1], OnboardingStepId.consciousness);
    });

    test('explicit false hides a gated step exactly like a missing key', () {
      final withFalse = activeOnboardingSteps(
        {for (final k in gatedKeys) k: false},
        hasNoVessel: false,
      );
      expect(idsOf(withFalse), ungatedIds);
      final mixed = allModulesOn()..['speech'] = false;
      expect(
        idsOf(activeOnboardingSteps(mixed, hasNoVessel: false)),
        isNot(contains(OnboardingStepId.speech)),
      );
    });

    test('each gated key alone enables exactly its own step', () {
      for (final key in gatedKeys) {
        final active = activeOnboardingSteps({key: true}, hasNoVessel: true);
        final expected = [...ungatedIds.where((i) => i != OnboardingStepId.vessel)];
        // insert gated step at its canonical position
        final canonical = idsOf(onboardingStepDefs);
        final gatedId = canonical.firstWhere((id) => id.name == key);
        final pos = canonical.indexOf(gatedId);
        expected.insert(
          expected.indexWhere((id) => canonical.indexOf(id) > pos),
          gatedId,
        );
        expect(idsOf(active), expected, reason: 'key=$key enables $gatedId');
        expect(idsOf(active), contains(gatedId), reason: key);
      }
    });

    test('non-bool truthy values do NOT enable (strict == true)', () {
      final modules = <String, dynamic>{
        for (final k in gatedKeys) k: 'true',
      };
      expect(
        idsOf(activeOnboardingSteps(modules, hasNoVessel: false)),
        ungatedIds,
      );
      expect(
        idsOf(activeOnboardingSteps(
          {for (final k in gatedKeys) k: 1},
          hasNoVessel: false,
        )),
        ungatedIds,
      );
      expect(
        idsOf(activeOnboardingSteps(
          {'hearing': null, 'speech': 0, 'vision': const []},
          hasNoVessel: false,
        )),
        ungatedIds,
      );
    });

    test('vessel ignores any modules[vessel] value; hasNoVessel decides', () {
      expect(
        idsOf(activeOnboardingSteps({'vessel': false}, hasNoVessel: false)),
        contains(OnboardingStepId.vessel),
      );
      expect(
        idsOf(activeOnboardingSteps({'vessel': true}, hasNoVessel: true)),
        isNot(contains(OnboardingStepId.vessel)),
      );
      expect(
        idsOf(activeOnboardingSteps({'vessel': 'yes'}, hasNoVessel: false)),
        contains(OnboardingStepId.vessel),
      );
    });

    test('unknown module keys are ignored, known ones still apply', () {
      final active = activeOnboardingSteps(
        {'bogus': true, 'hearing': true, '': true},
        hasNoVessel: false,
      );
      expect(idsOf(active), contains(OnboardingStepId.hearing));
      expect(active.length, ungatedIds.length + 1);
    });

    test('subset keeps canonical relative order (re-indexing)', () {
      final active = activeOnboardingSteps(
        {'tools': true, 'hearing': true, 'memory': true},
        hasNoVessel: true,
      );
      final positions = idsOf(active)
          .map((id) => OnboardingStepId.values.indexOf(id))
          .toList();
      final sorted = [...positions]..sort();
      expect(positions, sorted);
      expect(idsOf(active).sublist(idsOf(active).length - 4), [
        OnboardingStepId.hearing,
        OnboardingStepId.memory,
        OnboardingStepId.tools,
        OnboardingStepId.finale,
      ]);
    });

    test('input map is not mutated and result is a fresh fixed-length list', () {
      final modules = <String, dynamic>{'hearing': true};
      final snapshot = Map.of(modules);
      final a = activeOnboardingSteps(modules, hasNoVessel: false);
      final b = activeOnboardingSteps(modules, hasNoVessel: false);
      expect(modules, snapshot);
      expect(identical(a, b), isFalse);
      expect(idsOf(a), idsOf(b));
      // toList(growable: false) in prod.
      expect(
        () => a.add(onboardingStepDefs.first),
        throwsUnsupportedError,
      );
    });

    test('returned defs are the canonical instances', () {
      final active = activeOnboardingSteps(allModulesOn(), hasNoVessel: false);
      for (var i = 0; i < active.length; i++) {
        expect(identical(active[i], onboardingStepDefs[i]), isTrue,
            reason: 'index $i');
      }
    });
  });
}
