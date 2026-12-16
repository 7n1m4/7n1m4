// SPDX-License-Identifier: MIT

// Real cross-screen stateful Flutter E2E journeys backed by MockDaemonServer:
// - Journey 1: First-Run Onboarding -> Starter Card Commit -> Chat Ready
// - Journey 2: Provider Setup -> Validation -> Model Picker -> Chat Streaming & Cancel
// - Journey 3: Reconnect & Event Dedup + Trust Gate (allowActions: false) UX

import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/app.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/features/onboarding/first_run_gate.dart';
import 'package:anima_control/features/onboarding/onboarding_flow.dart';
import 'package:anima_control/features/onboarding/onboarding_strings.dart';
import 'package:anima_control/features/providers/providers_screen.dart';
import 'package:anima_control/features/settings/settings_screen.dart';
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

Finder _verticalScrollable({Finder? within}) {
  final predicate = find.byWidgetPredicate(
    (widget) =>
        widget is Scrollable && widget.axisDirection == AxisDirection.down,
  );
  if (within != null) {
    return find.descendant(of: within, matching: predicate).first;
  }
  return predicate.last;
}

Future<void> _tapVisible(
  WidgetTester tester,
  Finder finder, {
  double scrollDelta = 300,
  Finder? scrollable,
}) async {
  if (finder.evaluate().isEmpty) {
    final targetScrollable = scrollable ?? _verticalScrollable();
    if (targetScrollable.evaluate().isNotEmpty) {
      await tester.scrollUntilVisible(
        finder,
        scrollDelta,
        scrollable: targetScrollable,
      );
    }
  }
  await Scrollable.ensureVisible(
    tester.element(finder),
    alignment: 0.5,
  );
  await tester.pump();
  await tester.tap(finder);
  await _pumpMicrotasks(tester);
}

void _stubAudioPlatformChannels() {
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(
    const MethodChannel('com.llfbandit.record/messages'),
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
  final dir = Directory.systemTemp.createTempSync('anima_e2e_core_');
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
  ReconnectPolicy reconnectPolicy = const ReconnectPolicy(maxAttempts: 1),
}) async {
  final pair = await tester.runAsync(
    () => createConnectedMockClient(
      allowActions: allowActions,
      reconnectPolicy: reconnectPolicy,
    ),
  );
  addTearDown(() async {
    pair!.client.dispose();
  });
  return pair!;
}

void main() {
  setUp(_stubAudioPlatformChannels);

  group('E2E Journey 1: First-Run Onboarding -> Starter Card Commit -> Chat Ready', () {
    testWidgets(
      'FirstRunGate routes onboarding.completed=false into OnboardingFlow, '
      'commits starter card, and transitions into NavigationShell ready for chat',
      (WidgetTester tester) async {
        await _setDesktopViewport(tester);
        final tempDir = _createTempDir();
        final (:client, :server) = await _connectMock(tester);

        // Precondition: fresh mock daemon has onboarding.completed == false.
        final initialOnboarding = await tester.runAsync(
          () => client.settingsGet('onboarding'),
        );
        expect(initialOnboarding!['completed'], isFalse);
        expect(
          await tester.runAsync(() => FirstRunGate(client).decide()),
          FirstRunDecision.onboard,
        );

        await tester.pumpWidget(
          AnimaApp(
            client: client,
            sceneStorageDirectory: tempDir,
          ),
        );
        await _pumpMicrotasks(tester, steps: 10);

        // FirstRunGate must present OnboardingFlow and withhold NavigationShell.
        expect(find.byType(OnboardingFlow), findsOneWidget);
        expect(find.byType(NavigationShell), findsNothing);

        const strings = OnboardingStrings.instance;
        expect(find.text(strings.stepsWelcomeHeroTitle), findsOneWidget);

        // Step 1: Welcome -> Continue
        await _tapVisible(tester, find.text(strings.shellNext));
        // Step 2: Account (triage) -> Continue
        expect(find.text(strings.stepsTriageTitle), findsWidgets);
        await _tapVisible(tester, find.text(strings.shellNext));
        // Step 3: Appearance -> select Dark (auto-advances to Experience)
        await _tapVisible(
          tester,
          find.text(strings.stepsAppearanceThemeSectionDark),
        );
        // Step 4: Experience -> select Quiet archetype (prunes optional steps
        // and auto-advances to User Profile).
        await _tapVisible(
          tester,
          find.text(strings.stepsExperienceArchetypesQuietTitle),
        );
        // Step 5: User Profile -> fill userName and advance.
        // The 'quiet' archetype sets hasNoVessel=true, pruning Physical Vessel.
        expect(find.text(strings.stepsProfileTitle), findsOneWidget);
        await tester.enterText(find.byType(TextFormField).first, 'Alice');
        await _tapVisible(tester, find.text(strings.shellNext));
        expect(find.text(strings.stepsVesselTitle), findsNothing);
        // Step 6: Consciousness -> Continue
        expect(find.text(strings.stepsConsciousnessTitle), findsOneWidget);
        await _tapVisible(tester, find.text(strings.shellNext));
        // Step 8: Soul & Persona -> enter custom companion name and Continue
        expect(find.text(strings.stepsPersonaTitle), findsOneWidget);
        await tester.enterText(find.byType(TextFormField).first, 'Airi Star');
        await _tapVisible(tester, find.text(strings.shellNext));
        // Step 9: Memory -> Continue
        expect(find.text(strings.stepsMemoryTitle), findsOneWidget);
        await _tapVisible(tester, find.text(strings.shellNext));
        // Step 10: Tools -> Continue
        expect(find.text(strings.stepsToolsTitle), findsOneWidget);
        await _tapVisible(tester, find.text(strings.shellNext));

        // Finale: Launch button commits starter card atomically.
        expect(
          find.text(strings.stepsFinaleLaunchButton),
          findsOneWidget,
        );
        await _tapVisible(tester, find.text(strings.stepsFinaleLaunchButton));
        // Allow NavigationShell scene loader (real filesystem IO) to finish.
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 60)),
        );
        await _pumpMicrotasks(tester, steps: 10);

        // Verify onboarding.commit_starter RPC and persisted server state.
        final commitCalls = server.recordedCalls
            .where((c) => c.action == 'onboarding.commit_starter')
            .toList();
        expect(commitCalls, hasLength(1));
        expect(commitCalls.single.payload['name'], 'Airi Star');
        expect(commitCalls.single.payload['document'], isA<Map<String, dynamic>>());

        final persistedCards = await tester.runAsync(client.cardsList);
        expect(persistedCards, hasLength(1));
        expect(persistedCards!.single['name'], 'Airi Star');

        final completedOnboarding = await tester.runAsync(
          () => client.settingsGet('onboarding'),
        );
        expect(completedOnboarding!['completed'], isTrue);
        expect(completedOnboarding['starterCardId'], persistedCards.single['id']);

        // Verify app transitioned out of OnboardingFlow into NavigationShell.
        expect(find.byType(OnboardingFlow), findsNothing);
        expect(find.byType(NavigationShell), findsOneWidget);

        // Create a chat session and switch to the Chat tab to verify chat is ready
        // and sees the newly committed starter card.
        final createdSession = await tester.runAsync(
          () => client.sessionsCreate(title: 'First Chat'),
        );
        await tester.tap(find.text('Chat'));
        await _pumpMicrotasks(tester, steps: 10);

        expect(find.byType(ChatScreen), findsOneWidget);
        // Starter card should be auto-selected in the character dropdown.
        final dropdown = tester.widget<DropdownButton<String?>>(
          find.byKey(const Key('chat-character-dropdown')),
        );
        expect(dropdown.value, persistedCards.single['id']);

        // Open the session from the Sessions panel and send a greeting.
        await tester.tap(find.byKey(const Key('chat-sessions-button')));
        await _pumpMicrotasks(tester);
        await tester.tap(find.text('First Chat'));
        await _pumpMicrotasks(tester);

        server.nextChatReply = 'Welcome aboard, Alice!';
        await tester.enterText(
          find.widgetWithText(TextField, 'Message'),
          'Hi Airi Star!',
        );
        await tester.tap(find.byIcon(Icons.send));
        await _pumpMicrotasks(tester, steps: 10);

        expect(find.textContaining('Hi Airi Star!'), findsOneWidget);
        expect(find.textContaining('Welcome aboard, Alice!'), findsOneWidget);

        final history = await tester.runAsync(
          () => client.chatHistoryPage(createdSession!.sessionId),
        );
        expect(history!.items.length, 2);
        expect(tester.takeException(), isNull);

        await _unmountCleanly(tester);
      },
    );
  });

  group(
    'E2E Journey 2: Provider Setup -> Validation -> Model Picker -> Chat Streaming & Cancel',
    () {
      testWidgets(
        'ProvidersScreen saves & validates provider with secret redaction, '
        'selects model, then ChatScreen streams ACT-stripped reply, persists '
        'history, and cancels mid-stream',
        (WidgetTester tester) async {
          await _setDesktopViewport(tester);
          final tempDir = _createTempDir();
          final (:client, :server) = await _connectMock(tester);

          final session = await tester.runAsync(
            () => client.sessionsCreate(title: 'Provider E2E Session'),
          );

          final scenesLoaded = Completer<void>();
          await tester.pumpWidget(
            MaterialApp(
              localizationsDelegates: AppLocalizations.localizationsDelegates,
              supportedLocales: AppLocalizations.supportedLocales,
              home: NavigationShell(
                client: client,
                sceneStorageDirectory: tempDir,
                sceneLibraryLoader: (store) async {
                  await tester.runAsync(store.load);
                  if (!scenesLoaded.isCompleted) scenesLoaded.complete();
                },
              ),
            ),
          );
          await scenesLoaded.future;
          await _pumpMicrotasks(tester, steps: 8);

          // Navigate: Control -> Settings -> Inference Providers (ProvidersScreen).
          await tester.tap(find.text('Settings'));
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.byType(SettingsScreen), findsOneWidget);

          await _tapVisible(tester, find.text('Inference Providers'));
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.byType(ProvidersScreen), findsOneWidget);

          // Browse registry definitions and pick OpenAI to set provider kind.
          await _tapVisible(tester, find.text('Browse definitions'));
          await _pumpMicrotasks(tester, steps: 6);
          expect(
            server.recordedCalls.any((c) => c.action == 'providers.registry'),
            isTrue,
          );

          await _tapVisible(
            tester,
            find.byType(DropdownButtonFormField<String>).first,
          );
          await tester.tap(find.text('OpenAI').last);
          await _pumpMicrotasks(tester);

          // Fill in a new provider with a write-only secret API key.
          const secretKey = 'sk-e2e-write-only-secret-999';
          await tester.enterText(
            find.widgetWithText(TextField, 'Provider ID'),
            'acme-llm',
          );
          await tester.enterText(
            find.widgetWithText(TextField, 'Model'),
            'gpt-4o-mini',
          );
          await tester.enterText(
            find.widgetWithText(TextField, 'Base URL'),
            'https://acme.example.invalid/v1',
          );
          await tester.enterText(
            find.widgetWithText(TextField, 'API key (write-only)'),
            secretKey,
          );

          await _tapVisible(
            tester,
            find.widgetWithText(FilledButton, 'Save'),
          );
          await _pumpMicrotasks(tester, steps: 10);

          // Verify providers.save landed and status surfaced.
          expect(find.text('Saved provider acme-llm'), findsOneWidget);
          final saveCall = server.recordedCalls.lastWhere(
            (c) => c.action == 'providers.save',
          );
          expect(saveCall.payload['id'], 'acme-llm');
          expect(saveCall.payload['apiKey'], secretKey);

          // Verify secret stripping on reload: neither widget tree nor
          // providers.list response leaks the API key.
          expect(find.textContaining(secretKey), findsNothing);
          final listedProviders = await tester.runAsync(client.providersList);
          final acmeRow = listedProviders!.firstWhere(
            (row) => row['id'] == 'acme-llm',
          );
          final acmeConfig = acmeRow['config'] as Map<String, dynamic>;
          expect(acmeConfig.containsKey('apiKey'), isFalse);
          expect(acmeConfig.containsKey('api_key'), isFalse);
          expect(acmeRow.toString(), isNot(contains(secretKey)));

          // Validate the newly saved provider through the UI.
          final providersScroll = _verticalScrollable(
            within: find.byType(ProvidersScreen),
          );
          await _tapVisible(
            tester,
            find.byKey(const Key('validate-acme-llm')),
            scrollable: providersScroll,
          );
          await _pumpMicrotasks(tester, steps: 8);
          expect(
            server.recordedCalls.any(
              (c) =>
                  c.action == 'providers.validate' &&
                  c.payload['definitionId'] == 'acme-llm',
            ),
            isTrue,
          );
          expect(find.textContaining('Validation: valid'), findsOneWidget);

          // Model Picker: pick acme-llm and gpt-4o-mini, then save active selection.
          final providerDropdown = find.widgetWithText(
            DropdownButtonFormField<String>,
            'Provider for chat',
          );
          await _tapVisible(
            tester,
            providerDropdown,
            scrollDelta: -300,
            scrollable: providersScroll,
          );
          await tester.tap(find.text('acme-llm').last);
          await _pumpMicrotasks(tester, steps: 8);

          final modelDropdown = find.widgetWithText(
            DropdownButtonFormField<String>,
            'Model for chat',
          );
          await _tapVisible(
            tester,
            modelDropdown,
            scrollDelta: -300,
            scrollable: providersScroll,
          );
          await tester.tap(find.text('gpt-4o-mini').last);
          await _pumpMicrotasks(tester);

          await _tapVisible(
            tester,
            find.widgetWithText(FilledButton, 'Use for chat'),
            scrollable: providersScroll,
          );
          await _pumpMicrotasks(tester, steps: 8);
          await tester.scrollUntilVisible(
            find.text('Chat provider: acme-llm · gpt-4o-mini'),
            -300,
            scrollable: providersScroll,
          );
          expect(
            find.text('Chat provider: acme-llm · gpt-4o-mini'),
            findsOneWidget,
          );
          final chatProviderSettings = await tester.runAsync(
            () => client.settingsGet('chat-provider'),
          );
          expect(chatProviderSettings!['activeProvider'], 'acme-llm');
          expect(chatProviderSettings['activeModel'], 'gpt-4o-mini');

          // Return from ProvidersScreen back to NavigationShell and open Chat tab.
          await tester.pageBack();
          await _pumpMicrotasks(tester, steps: 6);
          await tester.tap(
            find.descendant(
              of: find.byType(NavigationBar),
              matching: find.text('Chat'),
            ),
          );
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.byType(ChatScreen), findsOneWidget);

          // Open the session from the Sessions panel.
          await tester.tap(find.byKey(const Key('chat-sessions-button')));
          await _pumpMicrotasks(tester);
          await tester.tap(find.text('Provider E2E Session'));
          await _pumpMicrotasks(tester, steps: 6);

          // Stream a real turn containing <|ACT:joy|> and <|ACT:emotion:happy:0.9|>
          // markers; verify markers are stripped in transcript display while the
          // full reply persists in chat.history.
          server.nextChatReply =
              '<|ACT:joy|>Sunlight fills the studio! '
              '<|ACT:emotion:happy:0.9|>Ready to build.';
          await tester.enterText(
            find.widgetWithText(TextField, 'Message'),
            'How is the studio today?',
          );
          await tester.tap(find.byIcon(Icons.send));
          await _pumpMicrotasks(tester, steps: 10);

          expect(
            server.recordedCalls.any(
              (c) =>
                  c.action == 'chat.send' &&
                  c.payload['content'] == 'How is the studio today?',
            ),
            isTrue,
          );
          expect(find.textContaining('How is the studio today?'), findsOneWidget);
          expect(
            find.textContaining('Sunlight fills the studio! Ready to build.'),
            findsOneWidget,
          );
          expect(find.textContaining('<|ACT:'), findsNothing);

          final history = await tester.runAsync(
            () => client.chatHistoryPage(session!.sessionId),
          );
          expect(history!.items.length, 2);
          expect(history.items[0]['role'], 'user');
          expect(history.items[0]['content'], 'How is the studio today?');
          expect(history.items[1]['role'], 'assistant');
          expect(
            history.items[1]['content'],
            contains('Sunlight fills the studio!'),
          );

          // Now verify mid-stream chat.cancel: hold a turn open after a partial
          // delta, tap Stop, and confirm chat.cancel unlocks the composer and
          // discards the cancelled partial bubble.
          server.overrideHandler('chat.send', (action, payload) {
            final sid = payload['sessionId'] as String;
            scheduleMicrotask(() {
              server.emitEvent('token.delta', <String, dynamic>{
                'session_id': sid,
                'message_id': 'msg-cancel-e2e',
                'delta': 'Partial stream in progress...',
                'index': 0,
                'final': false,
              });
            });
            return <String, dynamic>{
              'sessionId': sid,
              'messageId': 'msg-cancel-e2e',
              'accepted': true,
            };
          });

          await tester.enterText(
            find.widgetWithText(TextField, 'Message'),
            'Tell me an endless tale',
          );
          await tester.tap(find.byIcon(Icons.send));
          await _pumpMicrotasks(tester, steps: 8);

          // Stream is live: partial text visible and Stop button active.
          expect(
            find.textContaining('Partial stream in progress...'),
            findsOneWidget,
          );
          expect(find.byIcon(Icons.stop), findsOneWidget);

          // Tap Stop to trigger chat.cancel directly against MockDaemonServer.
          await tester.tap(find.byIcon(Icons.stop));
          await _pumpMicrotasks(tester, steps: 8);

          server.overrideHandler('chat.send', null);

          expect(
            server.recordedCalls.any(
              (c) =>
                  c.action == 'chat.cancel' &&
                  c.payload['session_id'] == session!.sessionId,
            ),
            isTrue,
          );
          // Composer is unlocked immediately (Stop -> Send), the user's message
          // stays in the transcript, and a follow-up turn can stream cleanly.
          expect(find.byIcon(Icons.send), findsOneWidget);
          expect(find.byIcon(Icons.stop), findsNothing);
          expect(find.textContaining('Tell me an endless tale'), findsOneWidget);

          // Verify a daemon-cancelled terminal frame for an active turn also
          // discards that turn's partial bubble cleanly.
          server.overrideHandler('chat.send', (action, payload) {
            final sid = payload['sessionId'] as String;
            scheduleMicrotask(() {
              server.emitEvent('token.delta', <String, dynamic>{
                'session_id': sid,
                'message_id': 'msg-aborted-e2e',
                'delta': 'Aborted fragment',
                'index': 0,
                'final': false,
              });
            });
            return <String, dynamic>{
              'sessionId': sid,
              'messageId': 'msg-aborted-e2e',
              'accepted': true,
            };
          });
          await tester.enterText(
            find.widgetWithText(TextField, 'Message'),
            'Will abort on daemon side',
          );
          await tester.tap(find.byIcon(Icons.send));
          await _pumpMicrotasks(tester, steps: 8);
          expect(find.textContaining('Aborted fragment'), findsOneWidget);

          server.emitEvent('token.delta', <String, dynamic>{
            'session_id': session!.sessionId,
            'message_id': 'msg-aborted-e2e',
            'delta': '',
            'index': 1,
            'final': true,
            'reason': 'cancelled',
          });
          await _pumpMicrotasks(tester, steps: 6);
          server.overrideHandler('chat.send', null);

          expect(find.textContaining('Aborted fragment'), findsNothing);
          expect(find.byIcon(Icons.send), findsOneWidget);
          expect(tester.takeException(), isNull);

          await _unmountCleanly(tester);
        },
      );
    },
  );

  group('E2E Journey 3: Reconnect & Event Dedup + Trust Gate (allowActions: false)', () {
    testWidgets(
      'Disconnect/reconnect deduplicates replayed token.delta seqs and '
      'allowActions=false surfaces clean errors on mutating actions without crashing',
      (WidgetTester tester) async {
        await _setDesktopViewport(tester);
        final (:client, :server) = await _connectMock(
          tester,
          reconnectPolicy: const ReconnectPolicy(
            initialDelay: Duration(milliseconds: 20),
            maxDelay: Duration(milliseconds: 40),
            maxAttempts: 5,
          ),
        );

        final session = await tester.runAsync(
          () => client.sessionsCreate(title: 'Reconnect Session'),
        );
        final sid = session!.sessionId;

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: ChatScreen(client: client, initialSessionId: sid),
          ),
        );
        await _pumpMicrotasks(tester, steps: 8);

        // Hold an active streaming turn so we can test duplicate seqs across a
        // real disconnect/reconnect cycle.
        server.overrideHandler('chat.send', (action, payload) {
          return <String, dynamic>{
            'sessionId': sid,
            'messageId': 'msg-dedup-1',
            'accepted': true,
          };
        });

        await tester.enterText(
          find.widgetWithText(TextField, 'Message'),
          'Check dedup across reconnect',
        );
        await tester.tap(find.byIcon(Icons.send));
        await _pumpMicrotasks(tester, steps: 6);

        // First delta (seq 100, index 0).
        expect(
          server.emitEvent('token.delta', <String, dynamic>{
            'session_id': sid,
            'message_id': 'msg-dedup-1',
            'delta': 'Alpha ',
            'index': 0,
            'seq': 100,
            'final': false,
          }),
          isTrue,
        );
        await _pumpMicrotasks(tester);

        // Duplicate seq 100 and lower stale seq 99 must be dropped.
        server.emitEvent('token.delta', <String, dynamic>{
          'session_id': sid,
          'message_id': 'msg-dedup-1',
          'delta': 'Alpha ',
          'index': 0,
          'seq': 100,
          'final': false,
        });
        server.emitEvent('token.delta', <String, dynamic>{
          'session_id': sid,
          'message_id': 'msg-dedup-1',
          'delta': 'STALE ',
          'index': 0,
          'seq': 99,
          'final': false,
        });
        await _pumpMicrotasks(tester);

        expect(find.textContaining('Alpha'), findsOneWidget);
        expect(find.textContaining('Alpha Alpha'), findsNothing);
        expect(find.textContaining('STALE'), findsNothing);

        // Simulate unexpected transport disconnect and wait for automatic reconnect.
        server.simulateDisconnect();
        await _pumpMicrotasks(tester, steps: 2);
        expect(client.snapshot.isConnected, isFalse);

        await tester.runAsync(() async {
          final deadline = DateTime.now().add(const Duration(seconds: 2));
          while (!client.snapshot.isConnected &&
              DateTime.now().isBefore(deadline)) {
            await Future<void>.delayed(const Duration(milliseconds: 15));
          }
          // Let post-auth event.subscribe settle.
          await Future<void>.delayed(const Duration(milliseconds: 20));
        });
        await _pumpMicrotasks(tester, steps: 6);

        expect(client.snapshot.isConnected, isTrue);
        expect(server.subscribedTopics, contains('token.delta'));

        // Replay duplicate seq 100 after reconnect, then deliver final seq 101.
        server.emitEvent('token.delta', <String, dynamic>{
          'session_id': sid,
          'message_id': 'msg-dedup-1',
          'delta': 'Alpha ',
          'index': 0,
          'seq': 100,
          'final': false,
        });
        server.emitEvent('token.delta', <String, dynamic>{
          'session_id': sid,
          'message_id': 'msg-dedup-1',
          'delta': 'Omega.',
          'index': 1,
          'seq': 101,
          'final': true,
          'reason': 'complete',
        });
        // Replay late delta after finalization must also be ignored.
        server.emitEvent('token.delta', <String, dynamic>{
          'session_id': sid,
          'message_id': 'msg-dedup-1',
          'delta': 'DUPLICATE-AFTER-FINAL',
          'index': 2,
          'seq': 102,
          'final': false,
        });
        await _pumpMicrotasks(tester, steps: 6);

        expect(find.textContaining('Alpha Omega.'), findsOneWidget);
        expect(find.textContaining('Alpha Alpha'), findsNothing);
        expect(find.textContaining('DUPLICATE-AFTER-FINAL'), findsNothing);
        expect(find.byIcon(Icons.send), findsOneWidget);

        server.overrideHandler('chat.send', null);

        // Trust Gate: disable gateway actions and verify mutating chat.send
        // surfaces clean error feedback, restores draft, and never crashes UI.
        server.setAllowActions(false);

        await tester.enterText(
          find.widgetWithText(TextField, 'Message'),
          'Blocked while read-only',
        );
        await tester.tap(find.byIcon(Icons.send));
        await _pumpMicrotasks(tester, steps: 8);

        expect(find.textContaining('actions are disabled'), findsOneWidget);
        expect(find.byIcon(Icons.send), findsOneWidget);
        expect(find.byIcon(Icons.stop), findsNothing);
        // Composer restores unsent draft after rejection.
        final composerField = tester.widget<TextField>(
          find.widgetWithText(TextField, 'Message'),
        );
        expect(composerField.controller?.text, 'Blocked while read-only');
        expect(tester.takeException(), isNull);

        // Also verify Trust Gate on SettingsScreen (mutating settings.set)
        // surfaces clean error feedback without crashing, and recovers once
        // allowActions is re-enabled.
        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: Scaffold(
              body: SettingsScreen(
                client: client,
                onOpenConnections: () {},
              ),
            ),
          ),
        );
        await _pumpMicrotasks(tester, steps: 10);

        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Save general'),
        );
        await _pumpMicrotasks(tester, steps: 8);

        // Save fails cleanly with user-safe error feedback (never throws).
        expect(find.text('General Preferences settings saved.'), findsNothing);
        expect(
          find.text(
            'The daemon refused this action. Ask the operator to enable it.',
          ),
          findsOneWidget,
        );
        expect(tester.takeException(), isNull);

        // Re-enable actions and verify saving succeeds cleanly.
        server.setAllowActions(true);
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Save general'),
        );
        await _pumpMicrotasks(tester, steps: 8);

        expect(
          find.text('General Preferences settings saved.'),
          findsOneWidget,
        );
        expect(tester.takeException(), isNull);

        await _unmountCleanly(tester);
      },
    );
  });
}
