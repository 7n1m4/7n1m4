// SPDX-License-Identifier: MIT

// OnboardingFlow host + OnboardingSlidingStepper (w191):
// stepper window/prev/next/chip, open-all-steps sheet, flow navigation
// (Continue/Back/chips persist the draft), skip success/error/busy,
// finale commit success/error/busy/retry, and load/dispose mounted guards.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/onboarding_flow.dart';
import 'package:anima_control/features/onboarding/step_defs.dart';
import 'package:anima_control/features/onboarding/steps/onboarding_step_view.dart';

import '../support/fakes.dart';

/// Fake client driving the three daemon surfaces the flow consumes:
/// settings get/set (draft store) and onboarding.commit_starter.
class _FlowClient extends FakeChatClient {
  Map<String, dynamic> settingsToReturn = const <String, dynamic>{};
  Completer<Map<String, dynamic>>? settingsGate;

  final List<Map<String, dynamic>> settingsWrites = <Map<String, dynamic>>[];
  Object? skipError;
  bool rejectDraft = false;
  Completer<void>? skipGate;

  final List<({String name, Map<String, dynamic> document})> commitCalls =
      <({String name, Map<String, dynamic> document})>[];
  Object? commitError;
  Completer<CardWriteResult>? commitGate;
  CardWriteResult commitResult = const CardWriteResult(id: 'card-1', name: '');

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    final gate = settingsGate;
    if (gate != null) return gate.future;
    return settingsToReturn;
  }

  @override
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> settings,
  ) async {
    settingsWrites.add(settings);
    if (rejectDraft && settings.containsKey(onboardingDraftKey)) return false;
    if (settings.containsKey(onboardingSkippedKey)) {
      final gate = skipGate;
      if (gate != null) await gate.future;
      final error = skipError;
      if (error != null) throw error;
    }
    return true;
  }

  @override
  Future<CardWriteResult> onboardingCommitStarter({
    required String name,
    required Map<String, dynamic> document,
  }) async {
    commitCalls.add((name: name, document: document));
    final gate = commitGate;
    if (gate != null) return gate.future;
    final error = commitError;
    if (error != null) throw error;
    return CardWriteResult(id: commitResult.id, name: name);
  }

  int get draftWrites => settingsWrites
      .where((w) => w.containsKey(onboardingDraftKey))
      .length;

  int get skipWrites => settingsWrites
      .where((w) => w.containsKey(onboardingSkippedKey))
      .length;
}

Future<void> _pumpStepper(
  WidgetTester tester, {
  required int currentIndex,
  required ValueChanged<int> onSelect,
}) async {
  tester.view.physicalSize = const Size(1200, 2400);
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: OnboardingSlidingStepper(
          steps: onboardingStepDefs.take(7).toList(),
          currentIndex: currentIndex,
          onSelect: onSelect,
        ),
      ),
    ),
  );
  await tester.pump();
}

Future<void> _pumpFlow(
  WidgetTester tester,
  _FlowClient client, {
  VoidCallback? onFinish,
  VoidCallback? onSkip,
}) async {
  tester.view.physicalSize = const Size(1200, 2400);
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      home: OnboardingFlow(
        client: client,
        onFinish: onFinish ?? () {},
        onSkip: onSkip ?? () {},
      ),
    ),
  );
  await tester.pump();
  await tester.pump();
}

OnboardingStepId _currentStepId(WidgetTester tester) =>
    tester.widget<OnboardingStepView>(find.byType(OnboardingStepView)).spec.id;

/// Advances with the stepper next icon / finale chip until the finale shows.
Future<void> _goToFinale(WidgetTester tester) async {
  for (var i = 0; i < 25; i++) {
    if (_currentStepId(tester) == OnboardingStepId.finale) return;
    final next = find.byTooltip('Next step');
    if (next.evaluate().isNotEmpty) {
      await tester.ensureVisible(next);
      await tester.tap(next);
    } else {
      final finaleChip = find.text('Stage Finale');
      await tester.ensureVisible(finaleChip);
      await tester.tap(finaleChip);
    }
    await tester.pump();
    await tester.pump();
  }
}

void main() {
  group('OnboardingSlidingStepper window', () {
    testWidgets('at start: no prev, next present, first window, chip tap',
        (tester) async {
      final selected = <int>[];
      await _pumpStepper(tester, currentIndex: 0, onSelect: selected.add);

      expect(find.byTooltip('Previous step'), findsNothing);
      expect(find.byTooltip('Next step'), findsOneWidget);
      // Window of 5 from index 0: welcome..profile.
      expect(find.text('Welcome'), findsOneWidget);
      expect(find.text('User Profile'), findsOneWidget);
      expect(find.text('Physical Vessel'), findsNothing);
      final chips = tester
          .widgetList<ChoiceChip>(find.byType(ChoiceChip))
          .toList();
      expect(chips.map((c) => c.selected).toList(), <bool>[
        true,
        false,
        false,
        false,
        false,
      ]);

      await tester.tap(find.text('Appearance'));
      await tester.pump();
      await tester.tap(find.byTooltip('Next step'));
      await tester.pump();
      expect(selected, <int>[2, 1]);
    });

    testWidgets('at end: prev present, no next, window slides to tail',
        (tester) async {
      final selected = <int>[];
      await _pumpStepper(tester, currentIndex: 6, onSelect: selected.add);

      expect(find.byTooltip('Previous step'), findsOneWidget);
      expect(find.byTooltip('Next step'), findsNothing);
      // start clamped so the tail window shows indices 2..6.
      expect(find.text('Welcome'), findsNothing);
      expect(find.text('Appearance'), findsOneWidget);
      expect(find.text('Consciousness'), findsOneWidget);
      final chips = tester
          .widgetList<ChoiceChip>(find.byType(ChoiceChip))
          .toList();
      expect(chips.length, 5);
      expect(chips.last.selected, isTrue);

      await tester.tap(find.byTooltip('Previous step'));
      await tester.pump();
      await tester.tap(find.text('Experience'));
      await tester.pump();
      expect(selected, <int>[5, 3]);
    });

    testWidgets('in middle: both arrows, chips around current', (tester) async {
      final selected = <int>[];
      await _pumpStepper(tester, currentIndex: 3, onSelect: selected.add);

      expect(find.byTooltip('Previous step'), findsOneWidget);
      expect(find.byTooltip('Next step'), findsOneWidget);
      // Window 1..5 around index 3.
      expect(find.text('Welcome'), findsNothing);
      expect(find.text('Account'), findsOneWidget);
      expect(find.text('Physical Vessel'), findsOneWidget);
      expect(find.text('Consciousness'), findsNothing);
    });

    testWidgets('jump button opens all-steps sheet and selects a row',
        (tester) async {
      final selected = <int>[];
      await _pumpStepper(tester, currentIndex: 0, onSelect: selected.add);

      await tester.tap(find.byTooltip('Jump to any step'));
      await tester.pumpAndSettle();

      expect(find.text('All Onboarding Steps (7)'), findsOneWidget);
      expect(find.byType(ListTile), findsNWidgets(7));
      expect(
        find.widgetWithText(ListTile, 'Private Companion Studio'),
        findsOneWidget,
      );

      final profileTile = find.widgetWithText(ListTile, 'User Profile');
      await tester.ensureVisible(profileTile);
      await tester.pumpAndSettle();
      await tester.tap(profileTile);
      await tester.pumpAndSettle();

      expect(find.text('All Onboarding Steps (7)'), findsNothing);
      expect(selected, <int>[4]);
    });
  });

  group('OnboardingFlow load and navigation', () {
    testWidgets('spinner while draft loads, then welcome step', (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      client.settingsGate = Completer<Map<String, dynamic>>();

      await _pumpFlow(tester, client);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(find.byType(OnboardingStepView), findsNothing);
      expect(find.byType(OnboardingSlidingStepper), findsNothing);

      client.settingsGate!.complete(const <String, dynamic>{});
      client.settingsGate = null;
      await tester.pump();
      await tester.pump();

      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(_currentStepId(tester), OnboardingStepId.welcome);
      expect(find.text('Welcome to Anima'), findsOneWidget);
      // First step: no Back, Continue offered before any draft write.
      expect(find.text('Back'), findsNothing);
      expect(find.text('Continue'), findsOneWidget);
      expect(client.draftWrites, 0);
      expect(tester.takeException(), isNull);
    });

    testWidgets('draft load resolving after dispose is dropped silently',
        (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      client.settingsGate = Completer<Map<String, dynamic>>();

      await _pumpFlow(tester, client);
      await tester.pumpWidget(const SizedBox.shrink());

      client.settingsGate!.complete(const <String, dynamic>{});
      await tester.pump();
      await tester.pump();

      expect(tester.takeException(), isNull);
      expect(find.byType(OnboardingFlow), findsNothing);
    });

    testWidgets('Continue advances and persists, Back returns, chip jumps',
        (tester) async {
      final client = _FlowClient()
        ..settingsToReturn = {
          onboardingDraftKey: {
            'llmProvider': 'anthropic:old',
            'visionProvider': 'google',
            'ttsProvider': 'elevenlabs',
            'speechProvider': 'aws-polly-tts',
            'sttProvider': 'deepgram',
            'hearingProvider': 'browser',
            'userName': 'Mira',
          },
        }
        ..rejectDraft = true;
      addTearDown(client.dispose);
      await _pumpFlow(tester, client);
      expect(_currentStepId(tester), OnboardingStepId.welcome);
      await tester.tap(find.text('Continue'));
      await tester.pumpAndSettle();
      expect(_currentStepId(tester), OnboardingStepId.welcome);
      expect(find.textContaining('Could not save setup.'), findsOneWidget);
      expect(client.settingsWrites.single[onboardingDraftKey], {
        'userName': 'Mira',
        'modules': onboardingModulePreset('casual'),
      });
      client.settingsWrites.clear();
      client.rejectDraft = false;

      await tester.tap(find.text('Continue'));
      await tester.pump();
      await tester.pump();
      expect(_currentStepId(tester), OnboardingStepId.triage);
      expect(find.text('Account Sign-In & Architecture'), findsWidgets);
      expect(client.draftWrites, 1);
      expect(
        client.settingsWrites.single.keys,
        contains(onboardingDraftKey),
      );

      await tester.tap(find.text('Back'));
      await tester.pump();
      await tester.pump();
      expect(_currentStepId(tester), OnboardingStepId.welcome);
      expect(client.draftWrites, 2);

      // Chip tap through the host's stepper (window covers appearance).
      await tester.tap(find.text('Appearance'));
      await tester.pump();
      await tester.pump();
      expect(_currentStepId(tester), OnboardingStepId.appearance);
      expect(find.text('Language & Appearance'), findsOneWidget);
      expect(client.draftWrites, 3);
      expect(tester.takeException(), isNull);
    });

    testWidgets('stepper next/prev icons move the host step', (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      await _pumpFlow(tester, client);

      expect(find.byTooltip('Previous step'), findsNothing);
      await tester.tap(find.byTooltip('Next step'));
      await tester.pump();
      await tester.pump();
      expect(_currentStepId(tester), OnboardingStepId.triage);

      // Jump to a middle step via the all-steps sheet to surface prev icon.
      final jump = find.byTooltip('Jump to any step');
      await tester.ensureVisible(jump);
      await tester.tap(jump);
      await tester.pumpAndSettle();
      final experienceTile = find.widgetWithText(ListTile, 'Experience');
      await tester.ensureVisible(experienceTile);
      await tester.pumpAndSettle();
      await tester.tap(experienceTile);
      await tester.pumpAndSettle();
      expect(_currentStepId(tester), OnboardingStepId.experience);
      expect(find.byTooltip('Previous step'), findsOneWidget);

      await tester.tap(find.byTooltip('Previous step'));
      await tester.pump();
      await tester.pump();
      expect(_currentStepId(tester), OnboardingStepId.appearance);
      expect(client.draftWrites, greaterThanOrEqualTo(3));
      expect(tester.takeException(), isNull);
    });
  });

  group('OnboardingFlow skip', () {
    testWidgets('skip writes flag, fires onSkip once, busy gates re-entry',
        (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      client.skipGate = Completer<void>();
      var skipped = 0;
      await _pumpFlow(tester, client, onSkip: () => skipped++);

      final closeButton = find.byTooltip('Close Setup (Save for Later)');
      await tester.tap(closeButton);
      await tester.pump();

      // Busy while the write is gated: close disabled, one write in flight.
      final busyButton = tester.widget<IconButton>(
        find.widgetWithIcon(IconButton, Icons.close),
      );
      expect(busyButton.onPressed, isNull);
      expect(client.skipWrites, 1);
      expect(skipped, 0);

      client.skipGate!.complete();
      await tester.pump();
      await tester.pump();

      expect(skipped, 1);
      expect(
        client.settingsWrites.single,
        equals(<String, dynamic>{onboardingSkippedKey: true}),
      );
      expect(tester.takeException(), isNull);
    });

    testWidgets('skip error shows message, re-enables, retry succeeds',
        (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      client.skipError = StateError('daemon down');
      var skipped = 0;
      await _pumpFlow(tester, client, onSkip: () => skipped++);

      final closeButton = find.byTooltip('Close Setup (Save for Later)');
      await tester.tap(closeButton);
      await tester.pump();
      await tester.pump();

      expect(
        find.text('Could not save your setup choice. Please try again.'),
        findsOneWidget,
      );
      expect(skipped, 0);
      expect(
        tester
            .widget<IconButton>(
              find.widgetWithIcon(IconButton, Icons.close),
            )
            .onPressed,
        isNotNull,
      );

      client.skipError = null;
      await tester.tap(closeButton);
      await tester.pump();
      await tester.pump();

      expect(skipped, 1);
      expect(client.skipWrites, 2);
    });
  });

  group('OnboardingFlow finale commit', () {
    Map<String, dynamic> draftWithName() => <String, dynamic>{
      onboardingDraftKey: <String, dynamic>{
        'companionName': 'Momo',
        'personaCardId': 'relu',
      },
    };

    testWidgets('finale launch commits starter and fires onFinish once',
        (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      client.settingsToReturn = draftWithName();
      var finished = 0;
      await _pumpFlow(tester, client, onFinish: () => finished++);
      await _goToFinale(tester);
      expect(_currentStepId(tester), OnboardingStepId.finale);
      expect(find.text('Pre-Flight Honesty Matrix'), findsOneWidget);

      await tester.tap(find.text('Launch Anima Stage'));
      await tester.pump();
      await tester.pump();

      expect(finished, 1);
      expect(client.commitCalls.length, 1);
      final call = client.commitCalls.single;
      expect(call.name, 'Momo');
      expect(call.document['spec'], 'chara_card_v3');
      final data = call.document['data'] as Map<String, dynamic>;
      expect(data['name'], 'Momo');
      expect(tester.takeException(), isNull);
    });

    testWidgets('commit error shows message, stays on finale, retry works',
        (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      client.settingsToReturn = draftWithName();
      client.commitError = StateError('transaction failed');
      var finished = 0;
      await _pumpFlow(tester, client, onFinish: () => finished++);
      await _goToFinale(tester);

      await tester.tap(find.text('Launch Anima Stage'));
      await tester.pump();
      await tester.pump();

      expect(
        find.text('Could not create your companion. Please try again.'),
        findsOneWidget,
      );
      expect(finished, 0);
      expect(_currentStepId(tester), OnboardingStepId.finale);
      final launch = tester.widget<FilledButton>(
        find.widgetWithText(FilledButton, 'Launch Anima Stage'),
      );
      expect(launch.onPressed, isNotNull);

      client.commitError = null;
      await tester.tap(find.text('Launch Anima Stage'));
      await tester.pump();
      await tester.pump();

      expect(finished, 1);
      expect(client.commitCalls.length, 2);
    });

    testWidgets('busy commit disables launch and blocks a second commit',
        (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      client.settingsToReturn = draftWithName();
      client.commitGate = Completer<CardWriteResult>();
      var finished = 0;
      await _pumpFlow(tester, client, onFinish: () => finished++);
      await _goToFinale(tester);

      await tester.tap(find.text('Launch Anima Stage'));
      await tester.pump();

      // While busy the footer button swaps its label for a spinner.
      final busyLaunch = tester.widget<FilledButton>(find.byType(FilledButton));
      expect(busyLaunch.onPressed, isNull);
      expect(find.byType(CircularProgressIndicator), findsWidgets);
      expect(client.commitCalls.length, 1);
      expect(finished, 0);

      client.commitGate!.complete(
        const CardWriteResult(id: 'card-9', name: 'Momo'),
      );
      await tester.pump();
      await tester.pump();

      expect(finished, 1);
      expect(client.commitCalls.length, 1);
    });

    testWidgets('commit resolving after dispose does not fire onFinish',
        (tester) async {
      final client = _FlowClient();
      addTearDown(client.dispose);
      client.settingsToReturn = draftWithName();
      client.commitGate = Completer<CardWriteResult>();
      var finished = 0;
      await _pumpFlow(tester, client, onFinish: () => finished++);
      await _goToFinale(tester);

      await tester.tap(find.text('Launch Anima Stage'));
      await tester.pump();
      expect(client.commitCalls.length, 1);

      await tester.pumpWidget(const SizedBox.shrink());
      client.commitGate!.complete(
        const CardWriteResult(id: 'card-9', name: 'Momo'),
      );
      await tester.pump();
      await tester.pump();

      expect(finished, 0);
      expect(tester.takeException(), isNull);
    });
  });
}
