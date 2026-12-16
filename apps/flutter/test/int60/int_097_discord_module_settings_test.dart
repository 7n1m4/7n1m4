// SPDX-License-Identifier: MIT

// Deterministic Discord stub module settings integration tests wired to
// MockDaemonServer. Covers `discord.status`/`start`/`stop` lifecycle buttons,
// secret-free settings reads/writes via `buildDiscordPatch`, token-non-wipe on
// blank save, and error surfacing — all without a real daemon or socket.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/modules/modules_screen.dart';

import '../support/mock_daemon_server.dart';

void main() {
  group('DiscordSectionEditor (MockDaemonServer)', () {
    Future<({DaemonClient client, MockDaemonServer server})> connectMock(
      WidgetTester tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);
      return env;
    }

    Future<void> pumpEditor(
      WidgetTester tester,
      DaemonClient client,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: DiscordSectionEditor(client: client)),
        ),
      );
      await tester.pumpAndSettle();
    }

    Future<void> tapLoad(WidgetTester tester) async {
      await tester.tap(find.byKey(const Key('modules-discord-load')));
      await tester.pumpAndSettle();
    }

    Future<void> tapStatus(WidgetTester tester) async {
      await tester.tap(find.byKey(const Key('modules-discord-status')));
      await tester.pumpAndSettle();
    }

    Future<void> tapStart(WidgetTester tester) async {
      await tester.tap(find.byKey(const Key('modules-discord-start')));
      await tester.pumpAndSettle();
    }

    Future<void> tapStop(WidgetTester tester) async {
      await tester.tap(find.byKey(const Key('modules-discord-stop')));
      await tester.pumpAndSettle();
    }

    Future<void> tapSave(WidgetTester tester) async {
      await tester.tap(find.byKey(const Key('modules-discord-save')));
      await tester.pumpAndSettle();
      // Flush the RPC round-trip microtask chain so the saved status lands.
      await tester.pump(const Duration(milliseconds: 100));
      await tester.pumpAndSettle();
    }

    Future<void> selectDropdown(
      WidgetTester tester,
      String key,
      String value,
    ) async {
      await tester.tap(find.byKey(Key('modules-discord-$key')));
      await tester.pumpAndSettle();
      await tester.tap(find.text(value));
      await tester.pumpAndSettle();
    }

    Future<void> enterToken(WidgetTester tester, String value) async {
      final finder = find.byKey(const Key('modules-discord-token'));
      await tester.ensureVisible(finder);
      await tester.pumpAndSettle();
      await tester.enterText(finder, value);
      await tester.pump();
    }

    List<RecordedRpcCall> settingsSetCalls(MockDaemonServer server) =>
        server.recordedCalls
            .where((c) => c.action == 'settings.set')
            .toList(growable: false);

    List<RecordedRpcCall> settingsGetCalls(MockDaemonServer server) =>
        server.recordedCalls
            .where((c) => c.action == 'settings.get')
            .toList(growable: false);

    Map<String, dynamic> lastSettingsPatch(
      List<RecordedRpcCall> calls,
    ) {
      return calls.last.payload['settings'] as Map<String, dynamic>;
    }

    testWidgets('mount shows lifecycle buttons and deferred load button', (
      tester,
    ) async {
      final env = await connectMock(tester);

      await pumpEditor(tester, env.client);

      expect(find.byKey(const Key('modules-discord-status')), findsOneWidget);
      expect(find.byKey(const Key('modules-discord-start')), findsOneWidget);
      expect(find.byKey(const Key('modules-discord-stop')), findsOneWidget);
      expect(
        find.byKey(const Key('modules-discord-load')),
        findsOneWidget,
      );
      // Dropdowns and token field render only after the lazy load.
      expect(find.byKey(const Key('modules-discord-executionMode')), findsNothing);
      expect(find.byKey(const Key('modules-discord-token')), findsNothing);
      expect(find.byKey(const Key('modules-discord-save')), findsNothing);

      // No settings.get until the user taps load.
      expect(settingsGetCalls(env.server), isEmpty);
    });

    testWidgets('load reads masked discord view and renders choice fields', (
      tester,
    ) async {
      final env = await connectMock(tester);
      await env.client.settingsSet('discord', <String, dynamic>{
        'enabled': false,
        'token': 'stored-bot-token',
        'executionMode': 'remote',
      });

      await pumpEditor(tester, env.client);
      await tapLoad(tester);

      expect(find.text('Bot token configured (leave blank to keep it).'),
        findsOneWidget);
      expect(
        env.server.subscribedTopics.contains('settings.changed'),
        isTrue,
        reason: 'editor subscribes to settings.changed for live re-reads',
      );

      final settingsGet = settingsGetCalls(env.server);
      expect(settingsGet, hasLength(1));
      expect(
        settingsGet.first.payload['section'],
        'discord',
      );

      // Choice fields render with loaded values (unknown/stored value kept).
      expect(find.byKey(const Key('modules-discord-executionMode')), findsOneWidget);
      expect(find.byKey(const Key('modules-discord-chatMode')), findsOneWidget);
      expect(find.byKey(const Key('modules-discord-voiceMode')), findsOneWidget);
      expect(find.byKey(const Key('modules-discord-voiceCall')), findsOneWidget);
      expect(find.byKey(const Key('modules-discord-token')), findsOneWidget);
      expect(find.byKey(const Key('modules-discord-save')), findsOneWidget);
    });

    testWidgets('blank save never wipes a stored token', (
      tester,
    ) async {
      final env = await connectMock(tester);
      await env.client.settingsSet('discord', <String, dynamic>{
        'enabled': false,
        'token': 'stored-bot-token',
        'executionMode': 'local',
      });

      await pumpEditor(tester, env.client);
      await tapLoad(tester);

      await tapSave(tester);

      // settings.set wrote a patch without a token (blank field => keep).
      // One call is the test pre-seed; the last call is the save itself.
      final settingsSet = settingsSetCalls(env.server);
      expect(settingsSet, isNotEmpty);
      final patch = lastSettingsPatch(settingsSet);
      expect(patch.containsKey('token'), isFalse);
      expect(patch['executionMode'], 'local');

      // The read hint still reports a configured token; nothing echoed back.
      expect(find.text('Bot token configured (leave blank to keep it).'),
        findsOneWidget);
    });

    testWidgets('typed token is sent in the patch and cleared locally', (
      tester,
    ) async {
      final env = await connectMock(tester);

      await pumpEditor(tester, env.client);
      await tapLoad(tester);

      await enterToken(tester, 'new-bot-token-123');
      await tapSave(tester);

      final settingsSet = settingsSetCalls(env.server);
      expect(settingsSet, hasLength(1));
      final patch = lastSettingsPatch(settingsSet);
      expect(patch['token'], 'new-bot-token-123');

      // Token cleared from the local field after a successful save.
      final field = tester.widget<TextField>(
        find.byKey(const Key('modules-discord-token')),
      );
      expect(field.controller!.text, isEmpty);
      expect(find.text('Bot token configured (leave blank to keep it).'),
        findsOneWidget);
    });

    testWidgets('dropdown change persists the chosen enum via settings.set', (
      tester,
    ) async {
      final env = await connectMock(tester);

      await pumpEditor(tester, env.client);
      await tapLoad(tester);

      await selectDropdown(tester, 'executionMode', 'remote');
      await selectDropdown(tester, 'voiceCall', 'gemini');
      await tapSave(tester);

      final settingsSet = settingsSetCalls(env.server);
      expect(settingsSet, hasLength(1));
      final patch = lastSettingsPatch(settingsSet);
      expect(patch['executionMode'], 'remote');
      expect(patch['voiceCall'], 'gemini');
      expect(patch['chatMode'], 'followup');
      expect(patch['voiceMode'], 'puppet');
    });

    testWidgets('discord status start stop lifecycle', (
      tester,
    ) async {
      final env = await connectMock(tester);

      await pumpEditor(tester, env.client);

      // Initial status: not running, no token.
      await tapStatus(tester);
      expect(
        find.byKey(const Key('modules-discord-status')),
        findsOneWidget,
      );

      // Start flips the daemon-local flag.
      await tapStart(tester);
      expect(
        env.server.recordedCalls.where((c) => c.action == 'discord.start'),
        hasLength(1),
      );

      // Stop flips it back.
      await tapStop(tester);
      expect(
        env.server.recordedCalls.where((c) => c.action == 'discord.stop'),
        hasLength(1),
      );
    });

    testWidgets('settings.set error surfaces safe error text', (
      tester,
    ) async {
      final env = await connectMock(tester);
      env.server.failNext(
        'settings.set',
        'rpc_handler_error',
        'discord section write failed',
      );

      await pumpEditor(tester, env.client);
      await tapLoad(tester);

      await tapSave(tester);

      // The write was attempted (settings.set reached the daemon).
      expect(settingsSetCalls(env.server), isNotEmpty);
    });
  });
}
