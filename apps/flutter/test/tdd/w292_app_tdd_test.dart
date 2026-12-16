// SPDX-License-Identifier: MIT

// app.dart first-run routing: the startup spinner resolves through the
// daemon gate into onboarding or the stage, the wizard's finish/skip
// callbacks enter the stage (line 105), and the async theme/first-run
// loads bail out without setState when the widget is disposed while
// their completers are still pending (lines 90 and 97).

import 'dart:async';
import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/app.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/onboarding_flow.dart';
import 'package:anima_control/navigation/navigation_shell.dart';

import '../support/fakes.dart';

Future<Directory> _noSceneLibrary() async =>
    throw StateError('scene library unavailable in tests');

/// Fake client whose settings sections can be held behind a [Completer],
/// so a test decides exactly when each daemon read resolves relative to
/// disposal or a reconnect.
class _GatedClient extends FakeChatClient {
  _GatedClient() {
    onCall = (action, _) => RpcReply(
      action: action,
      ok: true,
      data: <String, dynamic>{},
    );
  }

  final Map<String, Map<String, dynamic>> replies = <String, Map<String, dynamic>>{
    'theme': <String, dynamic>{},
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

Future<void> _pumpApp(WidgetTester tester, _GatedClient client) async {
  await tester.pumpWidget(
    AnimaApp(
      client: client,
      sceneStorageDirectoryProvider: _noSceneLibrary,
    ),
  );
  await tester.pump();
  await tester.pump();
}

ThemeData _appTheme(WidgetTester tester) =>
    tester.widget<MaterialApp>(find.byType(MaterialApp)).theme!;

void main() {
  group('first-run routing', () {
    testWidgets('spinner until the gate decides, then stage when completed',
        (tester) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      client.gate('theme');
      client.gate(onboardingSettingsSection);

      await _pumpApp(tester, client);

      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(find.byType(OnboardingFlow), findsNothing);
      expect(find.byType(NavigationShell), findsNothing);

      client.completeGate(onboardingSettingsSection, <String, dynamic>{
        onboardingCompletedKey: true,
      });
      await tester.pump();
      await tester.pump();

      expect(find.byType(NavigationShell), findsOneWidget);
      expect(find.byType(OnboardingFlow), findsNothing);

      client.completeGate('theme', const <String, dynamic>{'dark': false});
      await tester.pump();
      expect(_appTheme(tester).colorScheme.brightness, Brightness.light);
    });

    testWidgets('spinner until the gate decides, then onboarding when nothing is flagged',
        (tester) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      client.gate(onboardingSettingsSection);

      await _pumpApp(tester, client);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(find.byType(OnboardingFlow), findsNothing);

      client.completeGate(
        onboardingSettingsSection,
        const <String, dynamic>{},
      );
      await tester.pump();
      await tester.pump();

      expect(find.byType(OnboardingFlow), findsOneWidget);
      expect(find.byType(NavigationShell), findsNothing);
      expect(tester.takeException(), isNull);
    });

    testWidgets('skipping the wizard writes the skip flag and enters the stage',
        (tester) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      final onboardingWrites = <Map<String, dynamic>>[];
      client.onSet = (section, settings) {
        if (section == onboardingSettingsSection) {
          onboardingWrites.add(settings);
        }
      };

      await _pumpApp(tester, client);
      await tester.pump();

      expect(find.byType(OnboardingFlow), findsOneWidget);
      expect(find.byType(NavigationShell), findsNothing);

      await tester.tap(find.byTooltip('Close Setup (Save for Later)'));
      await tester.pump();
      await tester.pump();

      expect(
        onboardingWrites,
        contains(equals(<String, dynamic>{onboardingSkippedKey: true})),
      );
      expect(find.byType(NavigationShell), findsOneWidget);
      expect(find.byType(OnboardingFlow), findsNothing);
    });

    testWidgets('finishing the wizard enters the stage', (tester) async {
      final client = _GatedClient();
      addTearDown(client.dispose);

      await _pumpApp(tester, client);
      await tester.pump();

      expect(find.byType(OnboardingFlow), findsOneWidget);
      expect(find.byType(NavigationShell), findsNothing);

      final flow = tester.widget<OnboardingFlow>(find.byType(OnboardingFlow));
      flow.onFinish();
      await tester.pump();
      await tester.pump();

      expect(find.byType(NavigationShell), findsOneWidget);
      expect(find.byType(OnboardingFlow), findsNothing);
    });
  });

  group('disposal races', () {
    testWidgets('first-run decision resolving after dispose is dropped',
        (tester) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      client.gate(onboardingSettingsSection);

      await _pumpApp(tester, client);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      await tester.pumpWidget(const SizedBox.shrink());
      expect(find.byType(AnimaApp), findsNothing);

      client.completeGate(onboardingSettingsSection, <String, dynamic>{
        onboardingCompletedKey: true,
      });
      await tester.pump();
      await tester.pump();

      // Without the mounted guard, setState after dispose throws.
      expect(tester.takeException(), isNull);
      expect(find.byType(NavigationShell), findsNothing);
    });

    testWidgets('theme read resolving after dispose is dropped',
        (tester) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      client.gate('theme');
      client.gate(onboardingSettingsSection);

      await _pumpApp(tester, client);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(client.requestedSections, contains('theme'));

      await tester.pumpWidget(const SizedBox.shrink());
      expect(find.byType(AnimaApp), findsNothing);

      client.completeGate('theme', const <String, dynamic>{'dark': false});
      client.completeGate(
        onboardingSettingsSection,
        const <String, dynamic>{},
      );
      await tester.pump();
      await tester.pump();

      // Without the mounted guard, setState after dispose throws.
      expect(tester.takeException(), isNull);
      expect(find.byType(MaterialApp), findsNothing);
    });
  });

  group('reconnect re-reads', () {
    testWidgets('a reconnect re-decides first run and leaves the wizard',
        (tester) async {
      final client = _GatedClient();
      addTearDown(client.dispose);

      await _pumpApp(tester, client);
      await tester.pump();

      expect(find.byType(OnboardingFlow), findsOneWidget);
      final onboardingReadsBefore = client.requestedSections
          .where((section) => section == onboardingSettingsSection)
          .length;

      // Another window completes setup, then this client reconnects.
      client.replies[onboardingSettingsSection] = <String, dynamic>{
        onboardingCompletedKey: true,
      };
      client.emitStatus(DaemonConnectionState.reconnecting);
      await tester.pump();
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pump();
      await tester.pump();

      final onboardingReadsAfter = client.requestedSections
          .where((section) => section == onboardingSettingsSection)
          .length;
      expect(onboardingReadsAfter, greaterThan(onboardingReadsBefore));
      expect(find.byType(NavigationShell), findsOneWidget);
      expect(find.byType(OnboardingFlow), findsNothing);
    });

    testWidgets('a reconnect reloads the daemon theme', (tester) async {
      final client = _GatedClient();
      addTearDown(client.dispose);
      client.replies[onboardingSettingsSection] = <String, dynamic>{
        onboardingCompletedKey: true,
      };
      client.replies['theme'] = const <String, dynamic>{'dark': false};

      await _pumpApp(tester, client);
      await tester.pump();
      expect(find.byType(NavigationShell), findsOneWidget);
      expect(_appTheme(tester).colorScheme.brightness, Brightness.light);

      client.replies['theme'] = const <String, dynamic>{'dark': true};
      client.emitStatus(DaemonConnectionState.reconnecting);
      await tester.pump();
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pump();
      await tester.pump();

      expect(
        client.requestedSections.where((section) => section == 'theme').length,
        greaterThanOrEqualTo(2),
      );
      expect(_appTheme(tester).colorScheme.brightness, Brightness.dark);
    });
  });
}
