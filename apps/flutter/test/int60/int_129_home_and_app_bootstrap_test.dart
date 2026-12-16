// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for the AnimaApp bootstrap surface:
// the startup spinner, FirstRunGate routing (null -> OnboardingFlow vs
// NavigationShell), ConnectionBadge status transitions driven through the
// real DaemonClient + MockDaemonServer pair, daemon theme + general live
// re-apply over settings.changed, and locale fallback to `en` for tags the
// app never translated.

import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/app.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/first_run_gate.dart';
import 'package:anima_control/features/onboarding/onboarding_flow.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';
import 'package:anima_control/theme/app_theme.dart';
import 'package:anima_control/ui/status_bits.dart';

import '../support/fakes.dart';
import '../support/mock_daemon_server.dart';

/// Wide desktop surface: NavigationShell's NavigationBar lays out cleanly.
const _kDesktop = Size(1440, 960);

/// The scene library is a client-local directory in production; every test
/// here keeps it unavailable so no filesystem touch can make a run flaky.
Future<Directory> _noSceneLibrary() async =>
    throw StateError('scene library unavailable in tests');

/// Drain real async (mock RPC futures, microtask-scheduled event frames)
/// then pump frames until the tree settles.
Future<void> _settle(
  WidgetTester tester, {
  int steps = 10,
  Duration step = const Duration(milliseconds: 20),
}) async {
  await tester.runAsync(
    () => Future<void>.delayed(const Duration(milliseconds: 10)),
  );
  for (var i = 0; i < steps; i++) {
    await tester.pump(step);
  }
}

Future<({DaemonClient client, MockDaemonServer server})> _connectMock(
  WidgetTester tester, {
  bool allowActions = true,
}) async {
  final pair = await tester.runAsync(
    () => createConnectedMockClient(allowActions: allowActions),
  );
  addTearDown(pair!.client.dispose);
  addTearDown(pair.server.dispose);
  return pair;
}

Future<void> _setDesktopViewport(WidgetTester tester) async {
  tester.view.physicalSize = _kDesktop;
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

Future<void> _pumpApp(
  WidgetTester tester, {
  required DaemonClient client,
  FirstRunDecision? firstRunDecision,
  Directory? sceneStorageDirectory,
}) async {
  await tester.pumpWidget(
    AnimaApp(
      client: client,
      firstRunDecision: firstRunDecision,
      sceneStorageDirectory: sceneStorageDirectory,
      sceneStorageDirectoryProvider: _noSceneLibrary,
      hueDynamicTick: const Duration(seconds: 10),
    ),
  );
}

ThemeData _appTheme(WidgetTester tester) =>
    tester.widget<MaterialApp>(find.byType(MaterialApp)).theme!;

MaterialApp _materialApp(WidgetTester tester) =>
    tester.widget<MaterialApp>(find.byType(MaterialApp));

/// Gated daemon double: [onboardingSettingsSection] stays behind a
/// [Completer] so a test decides exactly when FirstRunGate resolves, and
/// every other section answers from [replies].
class _GatedBootstrapClient extends FakeChatClient {
  _GatedBootstrapClient() {
    onCall = (action, _) => RpcReply(
      action: action,
      ok: true,
      data: <String, dynamic>{},
    );
  }

  final Map<String, Map<String, dynamic>> replies =
      <String, Map<String, dynamic>>{
    'theme': <String, dynamic>{},
    'general': <String, dynamic>{},
    onboardingSettingsSection: <String, dynamic>{},
  };
  final List<String> requestedSections = <String>[];
  final Map<String, Completer<Map<String, dynamic>>> _gates =
      <String, Completer<Map<String, dynamic>>>{};

  void gate(String section) {
    _gates[section] = Completer<Map<String, dynamic>>();
  }

  void completeGate(String section, Map<String, dynamic> value) {
    _gates.remove(section)?.complete(value);
  }

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    requestedSections.add(section);
    final pending = _gates[section];
    if (pending != null) return pending.future;
    return replies[section] ?? const <String, dynamic>{};
  }
}

/// The NavigationShell host builds speech surfaces whose plugins have no
/// implementation in widget tests; stub their channels like every other
/// stage-hosting test.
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

void main() {
  group('AnimaApp bootstrap routing', () {
    testWidgets(
      'the startup spinner holds until FirstRunGate decides, then routes '
      'to OnboardingFlow when nothing is flagged',
      (tester) async {
        final client = _GatedBootstrapClient();
        addTearDown(client.dispose);
        client.gate(onboardingSettingsSection);

        await _pumpApp(tester, client: client);
        await tester.pump();

        expect(find.byType(CircularProgressIndicator), findsOneWidget);
        expect(find.byType(OnboardingFlow), findsNothing);
        expect(find.byType(NavigationShell), findsNothing);
        expect(client.requestedSections, contains(onboardingSettingsSection));

        client.completeGate(
          onboardingSettingsSection,
          const <String, dynamic>{},
        );
        await tester.pump();
        await tester.pump();

        expect(find.byType(OnboardingFlow), findsOneWidget);
        expect(find.byType(NavigationShell), findsNothing);
        expect(find.byType(CircularProgressIndicator), findsNothing);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'the gate routes to NavigationShell when onboarding is completed',
      (tester) async {
        _stubAudioPlatformChannels();
        await _setDesktopViewport(tester);
        final env = await _connectMock(tester);

        await _pumpApp(
          tester,
          client: env.client,
          firstRunDecision: FirstRunDecision.enterStage,
        );
        await _settle(tester);

        expect(find.byType(NavigationShell), findsOneWidget);
        expect(find.byType(OnboardingFlow), findsNothing);
        expect(find.byType(CircularProgressIndicator), findsNothing);
        // The daemon health snapshot arrives through the real client.
        expect(find.text('Control surface'), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'the gate routes to OnboardingFlow when the daemon flags nothing',
      (tester) async {
        final env = await _connectMock(tester);
        // The mock seeds onboarding.completed=false and never writes the V3
        // keys, so FirstRunGate must decide `onboard`.
        expect(env.client.snapshot.state, DaemonConnectionState.connected);

        await _pumpApp(tester, client: env.client);
        await _settle(tester);

        expect(find.byType(OnboardingFlow), findsOneWidget);
        expect(find.byType(NavigationShell), findsNothing);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'an injected firstRunDecision bypasses the daemon gate read',
      (tester) async {
        _stubAudioPlatformChannels();
        await _setDesktopViewport(tester);
        final env = await _connectMock(tester);
        await _pumpApp(
          tester,
          client: env.client,
          firstRunDecision: FirstRunDecision.onboard,
        );
        await _settle(tester);

        expect(find.byType(OnboardingFlow), findsOneWidget);
        expect(find.byType(NavigationShell), findsNothing);
        expect(tester.takeException(), isNull);
      },
    );
  });

  group('ConnectionBadge status transitions', () {
    testWidgets('the badge tracks the real client status stream',
        (tester) async {
      final client = _GatedBootstrapClient();
      addTearDown(client.dispose);
      client.gate(onboardingSettingsSection);
      // Drain pending broadcast events between transitions.
      Future<void> nextStatus() => tester.runAsync(
        () => Future<void>.delayed(Duration.zero),
      );

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: ConnectionBadge(client: client)),
        ),
      );
      // The fake starts disconnected; initialData renders immediately.
      await tester.pump();
      expect(find.text('Disconnected'), findsOneWidget);

      client.emitStatus(DaemonConnectionState.connecting);
      await nextStatus();
      await tester.pump();
      expect(find.text('Connecting'), findsOneWidget);
      expect(find.text('Disconnected'), findsNothing);

      client.emitStatus(DaemonConnectionState.authenticating);
      await nextStatus();
      await tester.pump();
      expect(find.text('Authenticating'), findsOneWidget);

      client.emitStatus(DaemonConnectionState.connected);
      await nextStatus();
      await tester.pump();
      expect(find.text('Connected'), findsOneWidget);

      client.emitStatus(DaemonConnectionState.reconnecting);
      await nextStatus();
      await tester.pump();
      expect(find.text('Reconnecting'), findsOneWidget);

      client.emitStatus(DaemonConnectionState.failed);
      await nextStatus();
      await tester.pump();
      expect(find.text('Failed'), findsOneWidget);

      client.emitStatus(DaemonConnectionState.disconnected);
      await nextStatus();
      await tester.pump();
      expect(find.text('Disconnected'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('a transport drop moves the badge through the real client',
        (tester) async {
      final env = await _connectMock(tester);
      final states = <DaemonConnectionState>[];
      final sub = env.client.statusStream.listen((s) => states.add(s.state));
      addTearDown(sub.cancel);

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ConnectionBadge(client: env.client))),
      );
      await tester.pump();
      expect(find.text('Connected'), findsOneWidget);

      env.server.simulateDisconnect();
      await _settle(tester, steps: 12);

      expect(states, contains(DaemonConnectionState.reconnecting));
      expect(find.text('Reconnecting'), findsOneWidget);
      expect(find.text('Connected'), findsNothing);
      expect(tester.takeException(), isNull);
    });
  });

  group('daemon theme and settings.changed live re-apply', () {
    testWidgets(
      'the theme section applies at startup and re-applies on a theme event',
      (tester) async {
        final env = await _connectMock(tester);

        await _pumpApp(
          tester,
          client: env.client,
          firstRunDecision: FirstRunDecision.onboard,
        );
        await _settle(tester);

        // The mock seeds theme {mode: dark, seedColor: #6750A4}; the parser
        // honours `dark` and falls back to the daemon hue default otherwise.
        expect(_appTheme(tester).colorScheme.brightness, Brightness.dark);

        env.server.emitEvent('settings.changed', <String, dynamic>{
          'section': 'theme',
        });
        await _settle(tester);

        expect(_appTheme(tester).colorScheme.brightness, Brightness.dark);

        // A daemon-side write flips the section; the settings.changed push
        // must make the app re-read it without any reconnect.
        await env.client.settingsSet('theme', <String, dynamic>{
          'dark': false,
          'hue': 130.0,
          'hueDynamic': false,
          'chromaMultiplier': 1.0,
        });
        await _settle(tester);

        final theme = _appTheme(tester);
        expect(theme.colorScheme.brightness, Brightness.light);
        final parsed = AppThemeSettings.fromSettings(
          await env.client.settingsGet('theme'),
        );
        expect(parsed.dark, isFalse);
        expect(parsed.hue, 130.0);
        expect(
          HSLColor.fromColor(AppTheme.seedColor(parsed.hue, 1.0)).hue,
          closeTo(130.0, 1.0),
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'a general event live-applies the daemon locale and falls back to en',
      (tester) async {
        final env = await _connectMock(tester);

        await _pumpApp(
          tester,
          client: env.client,
          firstRunDecision: FirstRunDecision.onboard,
        );
        await _settle(tester);
        // The mock seeds language 'en': the supported locale wins as-is.
        expect(_materialApp(tester).locale, const Locale('en'));

        env.server.emitEvent('settings.changed', <String, dynamic>{
          'section': 'general',
        });
        await _settle(tester);
        expect(_materialApp(tester).locale, const Locale('en'));

        // A supported-shaped but untranslated tag parses fully and still
        // falls back to English rendering.
        await env.client.settingsSet('general', <String, dynamic>{
          'language': 'fr-FR',
        });
        await _settle(tester);
        expect(_materialApp(tester).locale, const Locale.fromSubtags(
          languageCode: 'fr',
          countryCode: 'FR',
        ));
        expect(
          AppLocalizations.supportedLocales,
          <Locale>[const Locale('en')],
        );
        expect(
          _materialApp(tester).supportedLocales,
          <Locale>[const Locale('en')],
        );

        // A malformed tag parses to null and keeps the system default.
        await env.client.settingsSet('general', <String, dynamic>{
          'language': 'not a locale',
        });
        await _settle(tester);
        expect(_materialApp(tester).locale, isNull);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets('an unreachable daemon keeps the serde theme defaults',
      (tester) async {
        _stubAudioPlatformChannels();
        await _setDesktopViewport(tester);
        final client = _GatedBootstrapClient();
        addTearDown(client.dispose);
        client.onCall = (action, payload) => throw const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: 'daemon unreachable',
      );

      await _pumpApp(
        tester,
        client: client,
        firstRunDecision: FirstRunDecision.enterStage,
      );
      await _settle(tester);

      expect(_appTheme(tester).colorScheme.brightness, Brightness.dark);
      expect(_appTheme(tester).scaffoldBackgroundColor, AppTheme.canvas);
      expect(_materialApp(tester).locale, isNull);
      expect(find.byType(NavigationShell), findsOneWidget);
      expect(tester.takeException(), isNull);
    });
  });
}