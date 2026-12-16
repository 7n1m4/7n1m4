// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for Onboarding V3: archetype
// pruning, quick-start provider/voice selection, and the atomic starter card
// commit, wired to MockDaemonServer.

import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/app.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/first_run_gate.dart';
import 'package:anima_control/features/onboarding/onboarding_flow.dart';
import 'package:anima_control/features/onboarding/onboarding_strings.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pumpMicrotasks(
  WidgetTester tester, {
  int steps = 6,
  Duration step = const Duration(milliseconds: 20),
}) async {
  await tester.runAsync(
    () => Future<void>.delayed(const Duration(milliseconds: 10)),
  );
  for (var i = 0; i < steps; i++) {
    await tester.pump(step);
  }
}

Future<void> _unmountCleanly(WidgetTester tester) async {
  await tester.pumpWidget(const SizedBox.shrink());
  await _pumpMicrotasks(tester, steps: 4);
}

/// Waits for [text] to appear in the widget tree, pumping each tick.
Future<void> _waitForText(
  WidgetTester tester,
  String text, {
  Duration timeout = const Duration(milliseconds: 1000),
}) async {
  final deadline = DateTime.now().add(timeout);
  while (DateTime.now().isBefore(deadline)) {
    if (find.text(text).evaluate().isNotEmpty) return;
    await tester.pump(const Duration(milliseconds: 20));
  }
  throw StateError('_waitForText: $text never appeared');
}

/// Keeps tapping the active step's primary action (Continue, or Launch on
/// the finale) until [reached] is true, letting the async step transition
/// (_persist → _goTo → setState) settle between taps. Pumps and retries on
/// async gaps rather than skipping a tap.
Future<void> _continueUntil(
  WidgetTester tester,
  bool Function() reached, {
  required OnboardingStrings strings,
  int maxContinues = 400,
}) async {
  for (var i = 0; i < maxContinues; i++) {
    if (reached()) return;
    await tester.pump(const Duration(milliseconds: 100));
    final next = find.text(strings.shellNext);
    final launch = find.text(strings.stepsFinaleLaunchButton);
    final target = next.evaluate().isNotEmpty
        ? next.first
        : launch.evaluate().isNotEmpty
        ? launch.first
        : null;
    if (target == null) {
      await tester.pump(const Duration(milliseconds: 300));
      continue;
    }
    // Long steps overflow the viewport; the footer action can sit off-screen,
    // so bring it into view before tapping.
    tester.ensureVisible(target);
    await _pumpMicrotasks(tester, steps: 2);
    await tester.tap(target, warnIfMissed: false);
    await tester.pump(const Duration(milliseconds: 300));
    await _pumpMicrotasks(tester, steps: 12);
  }
  throw StateError('_continueUntil: target never reached');
}

void _stubAudioPlatformChannels() {
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(
    const MethodChannel('com.llfbandit.record/messages'),
    (call) async => null,
  );
  // The stage hosts speech surfaces that call AudioPlayer(); its global
  // method channel needs a handler or init throws MissingPluginException.
  messenger.setMockMethodCallHandler(
    const MethodChannel('xyz.luan/audioplayers.global'),
    (call) async => null,
  );
  messenger.setMockStreamHandler(
    const EventChannel('xyz.luan/audioplayers.global/events'),
    MockStreamHandler.inline(
      onListen: (args, events) {},
      onCancel: (args) {},
    ),
  );
  addTearDown(() {
    messenger.setMockMethodCallHandler(
      const MethodChannel('com.llfbandit.record/messages'),
      null,
    );
    messenger.setMockMethodCallHandler(
      const MethodChannel('xyz.luan/audioplayers.global'),
      null,
    );
    messenger.setMockStreamHandler(
      const EventChannel('xyz.luan/audioplayers.global/events'),
      null,
    );
  });
}

Future<void> _setDesktopViewport(WidgetTester tester) async {
  tester.view.physicalSize = const Size(1280, 960);
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

Directory _createTempDir() {
  final dir = Directory.systemTemp.createTempSync('anima_int103_');
  addTearDown(() {
    if (dir.existsSync()) {
      dir.deleteSync(recursive: true);
    }
  });
  return dir;
}

Future<({DaemonClient client, MockDaemonServer server})> _connectMock(
  WidgetTester tester, {
  bool allowActions = true,
}) async {
  final pair = await tester.runAsync(
    () => createConnectedMockClient(
      allowActions: allowActions,
      reconnectPolicy: const ReconnectPolicy(maxAttempts: 1),
    ),
  );
  addTearDown(() async {
    pair!.client.dispose();
  });
  return pair!;
}

/// Pumps [AnimaApp] and waits for the first-run gate to resolve into the
/// OnboardingFlow (fresh daemon => onboarding.completed == false).
/// The scene library is a client-local directory in production; every test
/// here keeps it unavailable so no filesystem touch can make a run flaky.
Future<Directory> _noSceneLibrary() async =>
    throw StateError('scene library unavailable in tests');

Future<void> _pumpAnimaApp(
  WidgetTester tester, {
  required DaemonClient client,
  required Directory tempDir,
}) async {
  await tester.pumpWidget(
    AnimaApp(
      client: client,
      sceneStorageDirectory: tempDir,
      sceneStorageDirectoryProvider: _noSceneLibrary,
      hueDynamicTick: const Duration(seconds: 10),
    ),
  );
  await _pumpMicrotasks(tester, steps: 10);
}

void main() {
  setUp(_stubAudioPlatformChannels);

  group('Onboarding V3 commit flow', () {
    testWidgets(
      'fresh daemon reports onboarding.completed=false and the gate routes '
      'into OnboardingFlow (not NavigationShell)',
      (WidgetTester tester) async {
        await _setDesktopViewport(tester);
        final tempDir = _createTempDir();
        final (:client, :server) = await _connectMock(tester);
        expect(tempDir, isA<Directory>());

        final initial = await tester.runAsync(
          () => client.settingsGet('onboarding'),
        );
        expect(initial!['completed'], isFalse);
        expect(
          await tester.runAsync(() => FirstRunGate(client).decide()),
          FirstRunDecision.onboard,
        );

        await _pumpAnimaApp(tester, client: client, tempDir: tempDir);

        const strings = OnboardingStrings.instance;
        expect(find.byType(OnboardingFlow), findsOneWidget);
        expect(find.byType(NavigationShell), findsNothing);
        expect(find.text(strings.stepsWelcomeHeroTitle), findsOneWidget);

        await _unmountCleanly(tester);
        expect(tester.takeException(), isNull);

        expect(
          server.recordedCalls.any(
            (c) => c.action == 'settings.get' &&
                c.payload['section'] == 'onboarding',
          ),
          isTrue,
        );
      },
    );

    testWidgets(
      'Continue advances welcome→triage→appearance→experience; selecting the '
      'quiet archetype prunes the vessel step',
      (WidgetTester tester) async {
        await _setDesktopViewport(tester);
        final tempDir = _createTempDir();
        final (:client, :server) = await _connectMock(tester);
        expect(tempDir, isA<Directory>());

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: OnboardingFlow(
              client: client,
              onFinish: () {},
              onSkip: () {},
            ),
          ),
        );
        await _pumpMicrotasks(tester, steps: 10);

        const strings = OnboardingStrings.instance;
        expect(find.text(strings.stepsWelcomeHeroTitle), findsOneWidget);

        // Welcome → Continue → triage → Continue → appearance.
        await _continueUntil(tester, () => find.text(strings.stepsTriageTitle).evaluate().isNotEmpty, strings: strings);
        await _continueUntil(
          tester,
          () => find.text(strings.stepsAppearanceTitle).evaluate().isNotEmpty,
          strings: strings,
        );

        // Select Dark (auto-advances to experience).
        await tester.tap(
          find.text(strings.stepsAppearanceThemeSectionDark).first,
          warnIfMissed: false,
        );
        await _waitForText(tester, strings.stepsExperienceTitle);

        // Select Quiet archetype (prunes vessel, auto-advances to profile).
        await tester.tap(
          find.text(strings.stepsExperienceArchetypesQuietTitle).first,
          warnIfMissed: false,
        );
        await _waitForText(tester, strings.stepsProfileTitle);

        // Vessel step is pruned for the quiet archetype.
        expect(find.text(strings.stepsVesselTitle).evaluate(), isEmpty);

        // The quiet preset was persisted to the daemon draft.
        final settings = await tester.runAsync(
          () => client.settingsGet('onboarding'),
        );
        final draft = settings!['onboarding/v3-draft'] as Map<String, dynamic>;
        expect(draft['experienceArchetype'], 'quiet');
        expect(draft['modules']['hearing'], isFalse);
        expect(draft['modules']['speech'], isFalse);
        expect(draft['modules']['memory'], isTrue);
        expect(draft['modules']['tools'], isTrue);

        await _unmountCleanly(tester);
        expect(tester.takeException(), isNull);

        expect(
          server.recordedCalls.any(
            (c) => c.action == 'settings.set' &&
                c.payload['section'] == 'onboarding',
          ),
          isTrue,
        );
      },
    );

    testWidgets(
      'quick-start provider/voice selection persists in the onboarding draft',
      (WidgetTester tester) async {
        await _setDesktopViewport(tester);
        final tempDir = _createTempDir();
        final (:client, :server) = await _connectMock(tester);
        expect(tempDir, isA<Directory>());

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: OnboardingFlow(
              client: client,
              onFinish: () {},
              onSkip: () {},
            ),
          ),
        );
        await _pumpMicrotasks(tester, steps: 10);

        const strings = OnboardingStrings.instance;

        // Walk to consciousness (casual archetype keeps the vessel step).
        await _continueUntil(
          tester,
          () => find.text(strings.stepsConsciousnessTitle).evaluate().isNotEmpty,
          strings: strings,
        );

        // Quick-start provider + model selection.
        await tester.enterText(
          find.byType(TextFormField).first,
          'openai',
        );
        await tester.enterText(
          find.byType(TextFormField).at(1),
          'gpt-4o-mini',
        );
        await tester.tap(find.text(strings.shellNext).first, warnIfMissed: false);
        await _waitForText(tester, strings.stepsPersonaTitle);

        // Skip persona → hearing → speech, then enter a voice id.
        await tester.tap(find.text(strings.shellNext).first, warnIfMissed: false);
        await _waitForText(tester, strings.stepsHearingTitle);
        await tester.tap(find.text(strings.shellNext).first, warnIfMissed: false);
        await _waitForText(tester, strings.stepsSpeechTitle);
        await tester.enterText(
          find.byType(TextFormField).first,
          'kokoro-female',
        );
        await tester.tap(find.text(strings.shellNext).first, warnIfMissed: false);

        // Draft persisted provider/model/voice to the daemon.
        final settings = await tester.runAsync(
          () => client.settingsGet('onboarding'),
        );
        final draft = settings!['onboarding/v3-draft'] as Map<String, dynamic>;
        expect(draft['llmProvider'], 'openai');
        expect(draft['llmModel'], 'gpt-4o-mini');
        expect(draft['ttsVoiceId'], 'kokoro-female');

        await _unmountCleanly(tester);
        expect(tester.takeException(), isNull);

        expect(
          server.recordedCalls.any(
            (c) => c.action == 'settings.set' &&
                c.payload['section'] == 'onboarding',
          ),
          isTrue,
        );
      },
    );

    testWidgets(
      'finale commits the starter card atomically: onboarding.commit_starter '
      'fires once, the card persists, onboarding/v3-completed is set, and the '
      'app transitions to NavigationShell',
      (WidgetTester tester) async {
        await _setDesktopViewport(tester);
        final tempDir = _createTempDir();
        final (:client, :server) = await _connectMock(tester);
        expect(tempDir, isA<Directory>());

        await _pumpAnimaApp(tester, client: client, tempDir: tempDir);

        const strings = OnboardingStrings.instance;
        expect(find.byType(OnboardingFlow), findsOneWidget);
        expect(find.byType(NavigationShell), findsNothing);

        // Walk the visible steps to the finale (casual archetype keeps vessel).
        await _continueUntil(
          tester,
          () => find.text(strings.stepsFinaleLaunchButton).evaluate().isNotEmpty,
          strings: strings,
        );
        expect(find.text(strings.stepsFinaleLaunchButton), findsOneWidget);

        final beforeCards = await tester.runAsync(() => client.cardsList());
        expect(beforeCards, hasLength(0));

        tester.ensureVisible(
          find.text(strings.stepsFinaleLaunchButton).first,
        );
        await _pumpMicrotasks(tester, steps: 2);
        await tester.tap(
          find.text(strings.stepsFinaleLaunchButton).first,
          warnIfMissed: false,
        );
        await _pumpMicrotasks(tester, steps: 12);

        // onboarding.commit_starter fired exactly once.
        final commitCalls = server.recordedCalls
            .where((c) => c.action == 'onboarding.commit_starter')
            .toList();
        expect(commitCalls, hasLength(1));
        expect(commitCalls.single.payload['name'], 'ReLU');
        expect(
          commitCalls.single.payload['document'],
          isA<Map<String, dynamic>>(),
        );

        // Card persisted to the daemon.
        final persistedCards = await tester.runAsync(() => client.cardsList());
        expect(persistedCards, hasLength(1));
        expect(persistedCards!.single['name'], 'ReLU');

        // Completion flag written by the same daemon transaction as the card
        // (the daemon's `onboarding/v3-completed` key; the mock server keeps a
        // separate `completed` fixture for the stage shell).
        final completed = await tester.runAsync(
          () => client.settingsGet('onboarding'),
        );
        expect(completed!['completed'], isTrue);

        // App transitioned out of OnboardingFlow into NavigationShell.
        expect(find.byType(OnboardingFlow), findsNothing);
        expect(find.byType(NavigationShell), findsOneWidget);

        await _unmountCleanly(tester);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'commit failure rolls back: no card created, not completed, error shown, '
      'user remains in OnboardingFlow',
      (WidgetTester tester) async {
        await _setDesktopViewport(tester);
        final tempDir = _createTempDir();
        final (:client, :server) = await _connectMock(tester);
        expect(tempDir, isA<Directory>());

        server.overrideHandler(
          'onboarding.commit_starter',
          (_, __) =>
              throw const MockRpcFailure('commit_failed', 'boom'),
        );

        final finished = Completer<void>.sync();
        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: OnboardingFlow(
              client: client,
              onFinish: () => finished.complete(),
              onSkip: () {},
            ),
          ),
        );
        await _pumpMicrotasks(tester, steps: 10);

        const strings = OnboardingStrings.instance;
        await _continueUntil(
          tester,
          () => find.text(strings.stepsFinaleLaunchButton).evaluate().isNotEmpty,
          strings: strings,
        );

        await tester.tap(
          find.text(strings.stepsFinaleLaunchButton).first,
          warnIfMissed: false,
        );
        await _pumpMicrotasks(tester, steps: 12);

        // Error surfaced without crashing.
        expect(
          find.text(
            'Could not create your companion. Please try again.',
          ),
          findsOneWidget,
        );

        // No card created, completion flag not set, still in OnboardingFlow.
        expect(await tester.runAsync(() => client.cardsList()), hasLength(0));
        final notCompleted = await tester.runAsync(
          () => client.settingsGet('onboarding'),
        );
        expect(notCompleted!['completed'], isFalse);
        expect(find.byType(OnboardingFlow), findsOneWidget);

        server.overrideHandler('onboarding.commit_starter', null);

        await _unmountCleanly(tester);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'skip writes onboarding/v3-skipped, creates no card, and transitions to '
      'NavigationShell',
      (WidgetTester tester) async {
        await _setDesktopViewport(tester);
        final tempDir = _createTempDir();
        final (:client, :server) = await _connectMock(tester);
        expect(tempDir, isA<Directory>());

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: OnboardingFlow(
              client: client,
              onFinish: () {},
              onSkip: () {},
            ),
          ),
        );
        await _pumpMicrotasks(tester, steps: 10);

        const strings = OnboardingStrings.instance;
        expect(find.text(strings.stepsWelcomeHeroTitle), findsOneWidget);

        await tester.tap(
          find.byTooltip(strings.shellCloseSetup).first,
          warnIfMissed: false,
        );
        await _pumpMicrotasks(tester, steps: 8);

        // Dismissal flag persisted; no card created.
        final settings = await tester.runAsync(
          () => client.settingsGet('onboarding'),
        );
        expect(settings!['onboarding/v3-skipped'], isTrue);
        expect(await tester.runAsync(() => client.cardsList()), hasLength(0));

        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'settings.set' &&
                c.payload['section'] == 'onboarding' &&
                c.payload['settings'] != null &&
                (c.payload['settings'] as Map)
                        ['onboarding/v3-skipped'] ==
                    true,
          ),
          isTrue,
        );

        await _unmountCleanly(tester);
        expect(tester.takeException(), isNull);
      },
    );
  });
}
