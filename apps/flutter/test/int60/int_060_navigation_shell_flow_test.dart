// SPDX-License-Identifier: MIT

// int60: deterministic widget integration tests for NavigationShell wired to
// MockDaemonServer. Covers all 7 destinations, tab switching round trips,
// stage-active pause/resume signaling, and connection status updates.

import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/home/home_screen.dart';
import 'package:anima_control/features/settings/settings_screen.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';

import '../support/mock_daemon_server.dart';

const _kDesktop = Size(1440, 960);

const _kDestinations = <String>[
  'Control',
  'Chat',
  'Settings',
  'Connections',
  'About',
  'Stage',
  'Speech',
];

/// Connects a mock daemon client inside a widget-test async zone, then drains
/// the RPC/event plumbing so no timer is left pending when the tree disposes.
Future<({DaemonClient client, MockDaemonServer server, Directory sceneDir})>
_connect(WidgetTester tester) async {
  final sceneDir = Directory.systemTemp.createTempSync('int60_navigation_shell_');
  final env = await tester.runAsync(
    () async => await createConnectedMockClient(
      rpcTimeout: const Duration(milliseconds: 50),
      reconnectPolicy: const ReconnectPolicy(maxAttempts: 0),
    ),
  );
  final connected = env!;
  addTearDown(() {
    connected.client.dispose();
    connected.server.dispose();
    if (sceneDir.existsSync()) {
      sceneDir.deleteSync(recursive: true);
    }
  });
  return (client: connected.client, server: connected.server, sceneDir: sceneDir);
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

/// Drains the mock daemon's async RPC/event plumbing so no timer is left
/// pending when the widget tree is disposed. The mock replies immediately, but
/// `DaemonClient.call` registers a per-call timeout timer; pumping past it
/// lets FakeAsync flush any cancelled timers.
Future<void> _drain(WidgetTester tester) async {
  await tester.pumpAndSettle();
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 200)));
  await tester.pumpAndSettle();
}

/// Pumps past the reconnect backoff so the client reaches `Disconnected`
/// after `simulateDisconnect` (bounded reconnect retries exhausted).
Future<void> _settle(WidgetTester tester, {int steps = 12}) async {
  await _drain(tester);
  await tester.pump(const Duration(seconds: 1));
  await _drain(tester);
  await tester.pump(const Duration(seconds: 1));
  await _drain(tester);
}

Future<void> _pumpShell(
  WidgetTester tester, {
  required DaemonClient client,
  required MockDaemonServer server,
  required Directory sceneDir,
}) async {
  tester.view.physicalSize = _kDesktop;
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);

  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: NavigationShell(
        client: client,
        sceneStorageDirectory: sceneDir,
        sceneLibraryLoader: (store) async => store.load(),
      ),
    ),
  );
  await _drain(tester);
}

Future<void> _tapDestination(WidgetTester tester, String label) async {
  await tester.tap(
    find.descendant(
      of: find.byType(NavigationBar),
      matching: find.text(label),
    ),
  );
  await tester.pump();
  await _drain(tester);
}

StageRenderState? _renderOfStage(WidgetTester tester) {
  if (find.byType(StageScreen).evaluate().isEmpty) return null;
  final stage = tester.widget<StageScreen>(find.byType(StageScreen));
  return stage.render;
}

void main() {
  setUp(_stubAudioPlatformChannels);

  group('NavigationShell flow (MockDaemonServer)', () {
    testWidgets('renders all seven destinations in fixed order', (
      tester,
    ) async {
      final (:client, :server, :sceneDir) = await _connect(tester);
      await _pumpShell(
        tester,
        client: client,
        server: server,
        sceneDir: sceneDir,
      );

      final bar = tester.widget<NavigationBar>(find.byType(NavigationBar));
      expect(bar.destinations.length, 7);

      for (var i = 0; i < _kDestinations.length; i++) {
        expect(
          find.descendant(
            of: find.byType(NavigationBar),
            matching: find.text(_kDestinations[i]),
          ),
          findsOneWidget,
          reason: 'destination $i (${_kDestinations[i]}) must be present',
        );
      }
    });

    testWidgets('opens on destination 0 (Control/HomeScreen)', (
      tester,
    ) async {
      final (:client, :server, :sceneDir) = await _connect(tester);
      await _pumpShell(
        tester,
        client: client,
        server: server,
        sceneDir: sceneDir,
      );

      final bar = tester.widget<NavigationBar>(find.byType(NavigationBar));
      expect(bar.selectedIndex, 0);
      expect(find.byType(HomeScreen), findsOneWidget);
    });

    testWidgets('switches through all seven tabs and returns without crash', (
      tester,
    ) async {
      final (:client, :server, :sceneDir) = await _connect(tester);
      await _pumpShell(
        tester,
        client: client,
        server: server,
        sceneDir: sceneDir,
      );

      // Forward pass through every destination.
      for (var i = 0; i < _kDestinations.length; i++) {
        await _tapDestination(tester, _kDestinations[i]);
        expect(
          tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex,
          i,
          reason: 'tapping ${_kDestinations[i]} must select index $i',
        );
      }

      // Return pass in reverse order.
      for (var i = _kDestinations.length - 1; i >= 0; i--) {
        await _tapDestination(tester, _kDestinations[i]);
        expect(
          tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex,
          i,
          reason: 'returning to ${_kDestinations[i]} must select index $i',
        );
      }

      // Final state is back on destination 0.
      expect(
        tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex,
        0,
      );
    });

    testWidgets('stage tab signals pause/resume on tab switch', (
      tester,
    ) async {
      final (:client, :server, :sceneDir) = await _connect(tester);
      await _pumpShell(
        tester,
        client: client,
        server: server,
        sceneDir: sceneDir,
      );

      // First enter Stage: stage render should resume (not paused).
      await _tapDestination(tester, 'Stage');
      expect(find.byType(StageScreen), findsOneWidget);
      expect(
        _renderOfStage(tester)?.paused,
        isFalse,
        reason: 'Stage tab resumes stage',
      );

      // Off-stage: stage render should be paused if StageScreen remains in the tree.
      await _tapDestination(tester, 'Control');
      final offStageRender = _renderOfStage(tester);
      if (offStageRender != null) {
        expect(offStageRender.paused, isTrue, reason: 'Control tab pauses stage');
      }

      // Back to stage: resumed again.
      await _tapDestination(tester, 'Stage');
      expect(
        _renderOfStage(tester)?.paused,
        isFalse,
        reason: 're-entering Stage tab resumes stage',
      );

      // Off-stage again: paused once more if StageScreen remains in the tree.
      await _tapDestination(tester, 'Speech');
      final offStageRender2 = _renderOfStage(tester);
      if (offStageRender2 != null) {
        expect(offStageRender2.paused, isTrue, reason: 'Speech tab pauses stage');
      }
    });

    testWidgets('connection status badge shows Connected initially', (
      tester,
    ) async {
      final (:client, :server, :sceneDir) = await _connect(tester);
      await _pumpShell(
        tester,
        client: client,
        server: server,
        sceneDir: sceneDir,
      );

      expect(client.snapshot.isConnected, isTrue);
      expect(find.text('Connected'), findsOneWidget);
    });

    testWidgets('connection status updates after daemon disconnect', (
      tester,
    ) async {
      final (:client, :server, :sceneDir) = await _connect(tester);
      await _pumpShell(
        tester,
        client: client,
        server: server,
        sceneDir: sceneDir,
      );

      expect(client.snapshot.isConnected, isTrue);
      expect(find.text('Connected'), findsOneWidget);

      server.simulateDisconnect();
      await _settle(tester, steps: 12);

      expect(client.snapshot.isConnected, isFalse);
      expect(find.text('Failed'), findsOneWidget);
    });

    testWidgets('settings tab triggers cards and captions loads', (
      tester,
    ) async {
      final (:client, :server, :sceneDir) = await _connect(tester);
      await _pumpShell(
        tester,
        client: client,
        server: server,
        sceneDir: sceneDir,
      );

      await _tapDestination(tester, 'Settings');

      final settingsSections = <String>{};
      for (final call in server.recordedCalls) {
        if (call.action == 'settings.get') {
          settingsSections.add(call.payload['section'] as String? ?? '');
        }
      }
      expect(settingsSections, contains('captions'));
      expect(find.byType(SettingsScreen), findsOneWidget);
    });
  });
}
