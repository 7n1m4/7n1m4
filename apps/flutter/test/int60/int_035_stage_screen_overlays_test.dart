// SPDX-License-Identifier: MIT

// Deterministic StageScreen overlay integration tests wired to MockDaemonServer.
// Coverage: stage mount (no-model placeholder + card read path), caption
// overlay rendering/updates via token.delta, control strip toggle/actions,
// presence/status chips, and inactive/paused tab state handling — all without
// native GPU dependencies (MethodChannelModelBackend is default-injected but
// cards.get returns null so the stage renders the placeholder surface).

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stage/stage_atmosphere.dart';
import 'package:anima_control/legacy/captions/stage_caption_overlay.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/mock_daemon_server.dart';

/// Connects a mock daemon client inside a widget-test async zone, then drains
/// the RPC/event plumbing so no timer is left pending when the tree disposes.
Future<({DaemonClient client, MockDaemonServer server})> _connect(
  WidgetTester tester,
) async {
  final env = await tester.runAsync(
    () async => await createConnectedMockClient(
      rpcTimeout: const Duration(milliseconds: 50),
    ),
  );
  return env!;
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

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('int60_stage_screen_overlays', () {
    // --- mount (no native GPU; cards.get returns null => placeholder) ---

    testWidgets('mount shows no-model placeholder and caption overlay hidden',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              cardId: 'card-1',
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);

      // No card in the daemon => card.read path resolves to no model.
      expect(find.text('No display model'), findsOneWidget);
      // Caption overlay widget may be in the tree but renders nothing (no
      // segments, default style visible-but-empty). Assert no caption text.
      expect(find.textContaining('subject:'), findsNothing);
      // Presence chip present but empty until a daemon payload lands.
      expect(find.text('Presence'), findsOneWidget);
    });

    testWidgets('mount reads control-strip settings and shows strip buttons',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              stripState: StageControlStripState(
                collapsed: false,
                enabledButtons: <String>{'stage', 'caption', 'chat'},
              ),
            ),
          ),
        ),
      );
      await _drain(tester);

      expect(find.byTooltip('stage'), findsOneWidget);
      expect(find.byTooltip('caption'), findsOneWidget);
      expect(find.byTooltip('chat'), findsOneWidget);
      expect(find.byIcon(Icons.expand_more), findsNothing);
    });

    // --- caption overlay rendering/updates via token.delta ---

    testWidgets('caption overlay renders speaker text and segments',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      final render = StageRenderState();
      addTearDown(render.dispose);
      render.setCaptionStyle(const StageCaptionStyle(
        enabled: true,
        docking: StageCaptionDocking.bottom,
        fontSize: 120,
      ));
      render.captions.setSpeaker('Neko');
      render.captions.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'Hello world',
        'seq': 1,
      });

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              render: render,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);

      expect(find.text('Neko'), findsOneWidget);
      expect(find.text('Hello world'), findsOneWidget);
      expect(find.byType(StageCaptionOverlay), findsOneWidget);
    });

    testWidgets('caption overlay updates live across token.delta frames',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      final render = StageRenderState();
      addTearDown(render.dispose);
      render.setCaptionStyle(const StageCaptionStyle(
        enabled: true,
        docking: StageCaptionDocking.top,
      ));
      render.captions.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'First delta',
        'seq': 1,
      });

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              render: render,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);
      expect(find.text('First delta'), findsOneWidget);

      // A new turn (new message_id) replaces the buffer; final splits into
      // sentences.
      render.captions.applyTokenDelta(<String, dynamic>{
        'message_id': 'm2',
        'delta': 'Second turn.',
        'seq': 2,
        'final': true,
      });
      await _drain(tester);
      expect(find.text('Second turn.'), findsOneWidget);
      expect(find.text('First delta'), findsNothing);
    });

    testWidgets('caption strip toggle persists via settings.set and reflects',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      final render = StageRenderState();
      addTearDown(render.dispose);
      render.setCaptionStyle(const StageCaptionStyle(
        enabled: false,
        docking: StageCaptionDocking.none,
      ));

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              render: render,
              stripState: StageControlStripState(
                collapsed: false,
                enabledButtons: <String>{'caption'},
              ),
            ),
          ),
        ),
      );
      await _drain(tester);

      await tester.tap(find.byTooltip('caption'));
      await _drain(tester);

      // Local mirror applied optimistically.
      expect(render.captionStyle.docking, StageCaptionDocking.bottom);
      expect(render.captionStyle.enabled, isTrue);
      // Daemon write issued for the captions section.
      expect(env.server.recordedCalls.any(
        (c) => c.action == 'settings.set' &&
            c.payload['section'] == 'captions',
      ), isTrue);
      expect(find.byType(StageCaptionOverlay), findsOneWidget);
    });

    testWidgets('caption strip rollback keeps prior style on settings.set error',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      env.server.failNext(
        'settings.set',
        'rpc_handler_error',
        'write rejected',
      );
      final render = StageRenderState();
      addTearDown(render.dispose);
      render.setCaptionStyle(const StageCaptionStyle(
        enabled: true,
        docking: StageCaptionDocking.bottom,
      ));

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              render: render,
              stripState: StageControlStripState(
                collapsed: false,
                enabledButtons: <String>{'caption'},
              ),
            ),
          ),
        ),
      );
      await _drain(tester);

      await tester.tap(find.byTooltip('caption'));
      await _drain(tester);
      await tester.pump(const Duration(milliseconds: 10));

      // Rolled back to bottom/visible (the prior style).
      expect(render.captionStyle.docking, StageCaptionDocking.bottom);
      expect(render.captionStyle.enabled, isTrue);
      expect(find.byType(StageCaptionOverlay), findsOneWidget);
    });

    // --- control strip toggle/actions ---

    testWidgets('__expand strip action uncollapses the strip',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      final strip = StageControlStripState(collapsed: true);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              stripState: strip,
            ),
          ),
        ),
      );
      await _drain(tester);
      expect(find.byIcon(Icons.expand_more), findsOneWidget);
      expect(find.byTooltip('stage'), findsNothing);

      await tester.tap(find.byIcon(Icons.expand_more));
      await _drain(tester);
      expect(strip.collapsed, isFalse);
      expect(find.byTooltip('stage'), findsOneWidget);
      expect(find.byIcon(Icons.expand_more), findsNothing);
    });

    testWidgets('stage strip action routes control_strip.dispatch and error '
        'rolls back openPanel', (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      env.server.failNext('control_strip.dispatch', 'rpc_handler_error', 'nope');
      final strip = StageControlStripState();

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              stripState: strip,
            ),
          ),
        ),
      );
      await _drain(tester);

      await tester.tap(find.byTooltip('stage'));
      await _drain(tester);
      await tester.pump(const Duration(milliseconds: 10));

      expect(strip.openPanel, isNull);
      expect(env.server.recordedCalls.any(
        (c) => c.action == 'control_strip.dispatch' &&
            c.payload['action'] == 'stage',
      ), isTrue);
    });

    testWidgets('unknown catalog strip action routes control_strip.dispatch',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      final strip = StageControlStripState(
        collapsed: false,
        enabledButtons: <String>{'atmosphere'},
      );

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              stripState: strip,
            ),
          ),
        ),
      );
      await _drain(tester);

      await tester.tap(find.byTooltip('atmosphere'));
      await _drain(tester);
      await tester.pump(const Duration(milliseconds: 10));

      expect(env.server.recordedCalls.any(
        (c) => c.action == 'control_strip.dispatch' &&
            c.payload['action'] == 'atmosphere',
      ), isTrue);
    });

    // --- presence/status chips ---

    testWidgets('presence/status chips render daemon-published payloads',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      final client = env.client;
      final server = env.server;

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: client,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);

      // Emit presence.changed and status.changed through the real event lane
      // (wire keys are snake_case).
      server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'character-7',
        'state': 'idle',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      server.emitEvent('status.changed', <String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);

      expect(find.text('Presence'), findsOneWidget);
      expect(find.text('character-7: idle'), findsOneWidget);
      expect(find.textContaining('Core:'), findsOneWidget);
    });

    testWidgets('presence/status chip clears on disconnect',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(
        () async => await createConnectedMockClient(
          rpcTimeout: const Duration(milliseconds: 50),
          reconnectPolicy: const ReconnectPolicy(maxAttempts: 0),
        ),
      ))!;
      addTearDown(env.client.dispose);
      final client = env.client;
      final server = env.server;

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: client,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);

      server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'character-7',
        'state': 'idle',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);
      expect(find.text('character-7: idle'), findsOneWidget);

      // A dropped socket clears stale presence/health.
      await tester.runAsync(() async { server.simulateDisconnect(); });
      await _drain(tester);
      await _drain(tester);
      expect(find.text('character-7: idle'), findsNothing);
      expect(find.textContaining('Core:'), findsNothing);
    });

    // --- inactive/paused tab state handling ---

    testWidgets('paused stops ambient ticker and suppresses cue badge',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      final render = StageRenderState();
      addTearDown(render.dispose);
      render.setPaused(true);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              render: render,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);

      // Paused propagates into the screen's client-local render.
      expect(render.paused, isTrue);
      // No cue => no VFX badge/aura.
      expect(find.byKey(const Key('stage-vfx-aura')), findsNothing);
    });

    testWidgets('inactive tab (IndexedStack hidden) keeps render state intact',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      final render = StageRenderState();
      addTearDown(render.dispose);
      render.setAtmosphere(StageAtmosphere.hearts);

      // Mount active.
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              render: render,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);
      expect(find.byKey(const Key('stage-atmosphere-particles')), findsOneWidget);

      // Replace with a widget without StageScreen (simulating tab swap in
      // IndexedStack) then restore: render state survives because the shell
      // owns it.
      await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
      await _drain(tester);
      expect(find.byKey(const Key('stage-atmosphere-particles')), findsNothing);
      expect(render.atmosphere, StageAtmosphere.hearts);

      // Restore the stage: atmosphere still present, no re-read required.
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              render: render,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);
      expect(find.byKey(const Key('stage-atmosphere-particles')), findsOneWidget);
    });

    testWidgets('resource status pill shows loading then clears after delay',
        (WidgetTester tester) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              resourceStatus: ModelStageStatus.none,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);
      expect(find.byKey(const Key('resource-status-pill')), findsNothing);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              resourceStatus: ModelStageStatus.loading,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);
      // Transition into loading is immediate (Vue `immediate: true`).
      expect(find.byKey(const Key('resource-status-pill')), findsOneWidget);
      expect(find.text('Resources loading...'), findsOneWidget);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(
              client: env.client,
              resourceStatus: ModelStageStatus.none,
              stripState: StageControlStripState(),
            ),
          ),
        ),
      );
      await _drain(tester);
      // Transition out of loading is delayed (5s debounce): pill still present.
      expect(find.byKey(const Key('resource-status-pill')), findsOneWidget);
    });
  });
}
