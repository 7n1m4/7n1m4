// SPDX-License-Identifier: MIT

// Wave-4 P2 Red→Green regression test suite:
// - P2-3: Streamed `acp.event` `kind == "update"` frames must be dispatched via
//   `DaemonClient.onAcpUpdate` and rendered in `AcpStatusScreen`.
// - P2-5: StageScenes card mirror write (`cards.update`) failure must NOT leave
//   client-local `StageSceneStore` / `scenes.json` diverged from the card.

import 'dart:async';
import 'dart:io';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/modules/acp_status_screen.dart';
import 'package:anima_control/features/stage/stage_scene_manager.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';
// ignore: depend_on_referenced_packages
import 'package:audioplayers_platform_interface/audioplayers_platform_interface.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/mock_daemon_server.dart';

class _NoopPlayerPlatform extends Fake implements AudioplayersPlatformInterface {
  @override
  Future<void> create(String playerId) async {}

  @override
  Future<void> dispose(String playerId) async {}

  @override
  Future<void> stop(String playerId) async {}

  @override
  Future<void> release(String playerId) async {}

  @override
  Future<int?> getCurrentPosition(String playerId) async => null;

  @override
  Future<int?> getDuration(String playerId) async => null;

  @override
  Future<void> emitLog(String playerId, String message) async {}

  @override
  Future<void> emitError(String playerId, String code, String message) async {}

  @override
  Stream<AudioEvent> getEventStream(String playerId) => const Stream.empty();
}

class _NoopGlobalAudioPlatform extends GlobalAudioplayersPlatformInterface {
  @override
  Future<void> init() async {}

  @override
  Future<void> setGlobalAudioContext(AudioContext ctx) async {}

  @override
  Future<void> emitGlobalLog(String message) async {}

  @override
  Future<void> emitGlobalError(String code, String message) async {}

  @override
  Stream<GlobalAudioEvent> getGlobalEventStream() => const Stream.empty();
}

Future<void> _pumpAsync(WidgetTester tester, {int ticks = 6}) async {
  for (var i = 0; i < ticks; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 5)),
    );
    await tester.pump();
  }
}

Future<void> _until(
  WidgetTester tester,
  bool Function() condition, {
  String reason = 'condition',
}) async {
  for (var i = 0; i < 80 && !condition(); i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 5)),
    );
    await tester.pump();
  }
  expect(condition(), isTrue, reason: reason);
}

void main() {
  group('P2-3: Streamed acp.event kind=="update" dispatch & AcpStatusScreen UI', () {
    test(
      'DaemonClient.onAcpUpdate forwards kind=="update", skips permissions & malformed payloads, and unsubscribes',
      () async {
        final env = await createConnectedMockClient();
        final client = env.client;
        final server = env.server;
        addTearDown(client.dispose);

        final updates = <AcpEventData>[];
        final permissions = <AcpEventData>[];
        final unsubUpdate = client.onAcpUpdate(updates.add);
        final unsubPerm = client.onAcpPermission(permissions.add);
        addTearDown(unsubPerm);

        // 1. Valid update frame reaches onAcpUpdate only.
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'update',
          'sessionId': 'sess-u1',
          'updateKind': 'agent_message_chunk',
          'text': 'hello chunk',
        });
        // 2. Valid permission frame reaches onAcpPermission only.
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'permission',
          'sessionId': 'sess-u1',
          'requestId': 'req-1',
          'toolCall': <String, dynamic>{'title': 'read_file'},
          'options': <Map<String, dynamic>>[],
        });
        // 3. Malformed payload (missing sessionId) is skipped by both.
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'update',
          'updateKind': 'agent_message_chunk',
          'text': 'dropped-malformed',
        });
        await Future<void>.delayed(const Duration(milliseconds: 20));

        expect(updates, hasLength(1));
        expect(updates.single.kind, 'update');
        expect(updates.single.sessionId, 'sess-u1');
        expect(updates.single.updateKind, 'agent_message_chunk');
        expect(updates.single.text, 'hello chunk');
        expect(permissions, hasLength(1));
        expect(permissions.single.requestId, 'req-1');

        // 4. Unsubscribing stops further update delivery.
        unsubUpdate();
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'update',
          'sessionId': 'sess-u1',
          'updateKind': 'agent_message_chunk',
          'text': 'after-unsub',
        });
        await Future<void>.delayed(const Duration(milliseconds: 20));
        expect(updates, hasLength(1));
      },
    );

    testWidgets(
      'AcpStatusScreen renders streamed acp.event updates, hides when empty, bounds to 20, and unsubscribes on dispose',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        final env = (await tester.runAsync(createConnectedMockClient))!;
        final client = env.client;
        final server = env.server;
        addTearDown(client.dispose);

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await _pumpAsync(tester);

        // Empty-hidden before any update frames arrive.
        expect(find.textContaining('Updates ('), findsNothing);

        // Emit a textless update frame and a text update frame.
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'update',
          'sessionId': 'sess-stream-1',
          'updateKind': 'tool_call_started',
        });
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'update',
          'sessionId': 'sess-stream-1',
          'updateKind': 'agent_message_chunk',
          'text': 'Inspecting daemon gateway',
        });
        // Permission frames must NOT land in the Updates buffer.
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'permission',
          'sessionId': 'sess-stream-1',
          'requestId': 'perm-only-1',
          'toolCall': <String, dynamic>{'title': 'read_file', 'kind': 'read'},
          'options': <Map<String, dynamic>>[
            <String, dynamic>{
              'optionId': 'allow_once',
              'name': 'Allow once',
              'kind': 'allow_once',
            },
          ],
        });
        await _pumpAsync(tester);

        expect(find.text('Updates (2)'), findsOneWidget);
        expect(find.text('Pending permissions (1)'), findsOneWidget);
        expect(
          find.textContaining('agent_message_chunk: Inspecting daemon gateway'),
          findsOneWidget,
        );
        expect(find.text('tool_call_started'), findsOneWidget);
        expect(find.text('Session sess-stream-1'), findsNWidgets(2));

        // Emit 25 more updates -> bounded to most recent 20.
        for (var i = 0; i < 25; i++) {
          server.emitEvent('acp.event', <String, dynamic>{
            'kind': 'update',
            'sessionId': 'sess-stream-2',
            'updateKind': 'agent_message_chunk',
            'text': 'stream-chunk-$i',
          });
        }
        await _pumpAsync(tester);

        expect(find.text('Updates (20)'), findsOneWidget);
        expect(
          find.textContaining('agent_message_chunk: stream-chunk-24'),
          findsOneWidget,
        );
        expect(
          find.textContaining('stream-chunk-0'),
          findsNothing,
        );
        expect(find.text('tool_call_started'), findsNothing);

        // Dispose unsubscribes cleanly without throwing on subsequent frames.
        await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
        await tester.pump();
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'update',
          'sessionId': 'sess-after-dispose',
          'updateKind': 'agent_message_chunk',
          'text': 'post-dispose',
        });
        await _pumpAsync(tester);
        expect(tester.takeException(), isNull);
      },
    );
  });

  group('P2-5: StageScenes card mirror failure prevents local/card split-brain', () {
    late Directory temp;

    setUp(() {
      final prevPlayer = AudioplayersPlatformInterface.instance;
      final prevGlobal = GlobalAudioplayersPlatformInterface.instance;
      AudioplayersPlatformInterface.instance = _NoopPlayerPlatform();
      GlobalAudioplayersPlatformInterface.instance = _NoopGlobalAudioPlatform();
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(
        const MethodChannel('com.llfbandit.record/messages'),
        (call) async => null,
      );
      addTearDown(() {
        AudioplayersPlatformInterface.instance = prevPlayer;
        GlobalAudioplayersPlatformInterface.instance = prevGlobal;
        messenger.setMockMethodCallHandler(
          const MethodChannel('com.llfbandit.record/messages'),
          null,
        );
      });
      temp = Directory.systemTemp.createTempSync('p2-scene-sync-');
    });

    tearDown(() {
      if (temp.existsSync()) temp.deleteSync(recursive: true);
    });

    Future<({DaemonClient client, MockDaemonServer server, StageSceneStore store, String cardId, StageSceneEntry tintA, StageSceneEntry tintB})>
    setupStageWithTwoScenes(WidgetTester tester) async {
      final seed = StageSceneStore(storageDirectory: temp);
      final tintA = (await tester.runAsync(() => seed.add(tint: '#112233')))!;
      final tintB = (await tester.runAsync(() => seed.add(tint: '#445566')))!;

      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      // Seed card with tintA active on the daemon and select it.
      final created = (await tester.runAsync(
        () => client.cardsCreate(
          name: 'Scene Card',
          document: <String, dynamic>{
            'name': 'Scene Card',
            'extensions': <String, dynamic>{
              'airi': <String, dynamic>{
                'modules': <String, dynamic>{'activeBackgroundId': tintA.id},
                'active_state': <String, dynamic>{
                  'activeBackgroundId': tintA.id,
                },
              },
            },
          },
        ),
      ))!;
      final cardId = created.id;
      await tester.runAsync(() => seed.activate(tintA.id, cardId: cardId));
      await tester.runAsync(
        () => client.settingsSet('cards', <String, dynamic>{
          'activeCardId': cardId,
        }),
      );

      final loadedStore = Completer<StageSceneStore>();
      await tester.pumpWidget(
        MaterialApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: NavigationShell(
            client: client,
            sceneStorageDirectory: temp,
            sceneLibraryLoader: (store) async {
              await tester.runAsync(store.load);
              if (!loadedStore.isCompleted) loadedStore.complete(store);
            },
          ),
        ),
      );
      final store = await loadedStore.future;
      await _pumpAsync(tester, ticks: 10);

      // Open Stage tab.
      await tester.tap(
        find.descendant(
          of: find.byType(NavigationBar),
          matching: find.text('Stage'),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 500));
      await _pumpAsync(tester);

      expect(
        tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
        0xFF112233,
      );

      return (
        client: client,
        server: server,
        store: store,
        cardId: cardId,
        tintA: tintA,
        tintB: tintB,
      );
    }

    testWidgets(
      'failed cards.update on Activate preserves local store, scenes.json, and StageScreen backdrop; subsequent retry succeeds',
      (WidgetTester tester) async {
        final ctx = await setupStageWithTwoScenes(tester);

        await tester.tap(find.byTooltip('Manage scenes'));
        await tester.pumpAndSettle();

        // Fail the daemon card mirror write.
        ctx.server.failNext('cards.update', 'rpc_internal', 'disk full');

        await tester.tap(
          find.descendant(
            of: find.byKey(ValueKey<String>(ctx.tintB.id)),
            matching: find.text('Activate'),
          ),
        );
        await _until(
          tester,
          () => find
              .text('The scene selection could not be saved to the card.')
              .evaluate()
              .isNotEmpty,
          reason: 'failed cards.update must surface inline error on StageScenesScreen',
        );

        // Local store MUST still point at tintA (no split-brain).
        expect(ctx.store.activeForCard(ctx.cardId), ctx.tintA.id);

        // Fresh reload from scenes.json MUST also still point at tintA.
        final reloaded = StageSceneStore(storageDirectory: temp);
        await tester.runAsync(reloaded.load);
        expect(reloaded.activeForCard(ctx.cardId), ctx.tintA.id);

        // Daemon card document still has tintA.
        final cardAfterFail = (await tester.runAsync(
          () => ctx.client.cardsGet(ctx.cardId),
        ))!;
        expect(
          readCardActiveField(cardAfterFail, 'activeBackgroundId'),
          ctx.tintA.id,
        );

        // Returning to Stage shows tintA backdrop (matching card) and error banner.
        await tester.pageBack();
        await tester.pumpAndSettle();
        expect(
          tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
          0xFF112233,
        );
        expect(
          find.text('Connection failed. Check the daemon and retry.'),
          findsOneWidget,
        );

        // Now retry Activate on tintB when daemon succeeds -> both converge to tintB.
        await tester.tap(find.byTooltip('Manage scenes'));
        await tester.pumpAndSettle();
        await tester.tap(
          find.descendant(
            of: find.byKey(ValueKey<String>(ctx.tintB.id)),
            matching: find.text('Activate'),
          ),
        );
        await _until(
          tester,
          () =>
              ctx.store.activeForCard(ctx.cardId) == ctx.tintB.id &&
              tester
                      .widget<TextButton>(
                        find.widgetWithText(TextButton, 'Clear active'),
                      )
                      .onPressed !=
                  null,
          reason: 'retry cards.update must commit and persist tintB to disk',
        );
        await _pumpAsync(tester);
        await tester.pageBack();
        await tester.pumpAndSettle();

        expect(ctx.store.activeForCard(ctx.cardId), ctx.tintB.id);
        final reloadedAfterRetry = StageSceneStore(storageDirectory: temp);
        await tester.runAsync(reloadedAfterRetry.load);
        expect(reloadedAfterRetry.activeForCard(ctx.cardId), ctx.tintB.id);
        final cardAfterRetry = (await tester.runAsync(
          () => ctx.client.cardsGet(ctx.cardId),
        ))!;
        expect(
          readCardActiveField(cardAfterRetry, 'activeBackgroundId'),
          ctx.tintB.id,
        );
        expect(
          tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
          0xFF445566,
        );
        expect(
          find.text('Connection failed. Check the daemon and retry.'),
          findsNothing,
        );

        await tester.pumpWidget(const SizedBox.shrink());
        await _pumpAsync(tester);
      },
    );

    testWidgets(
      'failed cards.update on Clear active and Remove active scene keeps local selection and entry intact',
      (WidgetTester tester) async {
        final ctx = await setupStageWithTwoScenes(tester);

        await tester.tap(find.byTooltip('Manage scenes'));
        await tester.pumpAndSettle();

        // 1. Failed Clear active must keep tintA active locally and on disk.
        ctx.server.failNext('cards.update', 'rpc_internal', 'clear failed');
        await tester.tap(find.text('Clear active'));
        await _until(
          tester,
          () => find
              .text('The scene selection could not be saved to the card.')
              .evaluate()
              .isNotEmpty,
          reason: 'failed Clear active must surface inline error on StageScenesScreen',
        );

        expect(ctx.store.activeForCard(ctx.cardId), ctx.tintA.id);
        final reloaded1 = StageSceneStore(storageDirectory: temp);
        await tester.runAsync(reloaded1.load);
        expect(reloaded1.activeForCard(ctx.cardId), ctx.tintA.id);

        // 2. Failed Remove scene on active tintA must keep tintA in entries and active.
        ctx.server.failNext('cards.update', 'rpc_internal', 'remove failed');
        await tester.tap(
          find.descendant(
            of: find.byKey(ValueKey<String>(ctx.tintA.id)),
            matching: find.byTooltip('Remove scene'),
          ),
        );
        await _until(
          tester,
          () =>
              ctx.server.recordedCalls
                  .where((c) => c.action == 'cards.update')
                  .length >=
              2,
          reason: 'cards.update must be attempted on Remove active scene',
        );
        await _pumpAsync(tester);

        expect(ctx.store.entryFor(ctx.tintA.id), isNotNull);
        expect(ctx.store.activeForCard(ctx.cardId), ctx.tintA.id);
        final reloaded2 = StageSceneStore(storageDirectory: temp);
        await tester.runAsync(reloaded2.load);
        expect(reloaded2.entryFor(ctx.tintA.id), isNotNull);
        expect(reloaded2.activeForCard(ctx.cardId), ctx.tintA.id);

        await tester.pumpWidget(const SizedBox.shrink());
        await _pumpAsync(tester);
      },
    );
  });
}
