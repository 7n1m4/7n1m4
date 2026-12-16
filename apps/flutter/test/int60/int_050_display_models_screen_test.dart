// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for DisplayModelsScreen backed by
// MockDaemonServer (no real socket, no real daemon).
//
// Covers: listing the merged daemon catalog + client presets, selecting the
// active model (persisted via settings.set), opening the ModelCustomizerScreen
// affordance, free-text search + format filtering, empty state, and
// catalog error fallback (daemon note + presets still shown).

import 'package:flutter_test/flutter_test.dart';
// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/models/display_models_screen.dart';
import 'package:anima_control/features/models/model_customizer_screen.dart';

import '../support/mock_daemon_server.dart';

Future<({DaemonClient client, MockDaemonServer server})> _connectMock(
  WidgetTester tester, {
  bool allowActions = true,
}) async {
  final pair = await tester.runAsync(
    () => createConnectedMockClient(allowActions: allowActions),
  );
  addTearDown(() async {
    pair!.client.dispose();
  });
  return pair!;
}

Future<void> _settle(WidgetTester tester, {int steps = 6}) async {
  await tester.pump(const Duration(milliseconds: 100));
  for (var i = 0; i < steps; i++) {
    await tester.pump(const Duration(milliseconds: 20));
  }
}

Finder _tile(String id) => find.byKey(ValueKey<String>('display-model-$id'));
Finder _customize(String id) =>
    find.byKey(ValueKey<String>('display-model-customize-$id'));

void main() {
  group('DisplayModelsScreen (MockDaemonServer)', () {
    testWidgets(
      'lists the daemon catalog merged with bundled client presets',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        await tester.pumpWidget(
          MaterialApp(
            home: DisplayModelsScreen(client: client),
          ),
        );
        await _settle(tester);

        // Daemon entry 'vrm-default' ('Default VRM') is listed.
        expect(find.text('Default VRM'), findsOneWidget);
        expect(_tile('vrm-default'), findsOneWidget);
        // Bundled presets fill gaps (no daemon id conflict).
        expect(find.text('Live2D preset 1'), findsOneWidget);
        expect(find.text('VRM preset 1'), findsOneWidget);
        expect(find.text('VRM preset 2'), findsOneWidget);

        // The catalog was fetched.
        expect(
          server.recordedCalls.any((c) => c.action == 'display-model.list'),
          isTrue,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'selecting a model persists modelId via settings.set and shows status',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        await tester.pumpWidget(
          MaterialApp(
            home: DisplayModelsScreen(client: client),
          ),
        );
        await _settle(tester);

        await tester.tap(_tile('vrm-default'));
        await _settle(tester);

        // Status confirms selection.
        expect(find.text('Selected Default VRM.'), findsOneWidget);
        // Tile renders as selected.
        expect(find.byIcon(Icons.check), findsOneWidget);

        // settings.set wrote only modelId into stage-model (unknown keys
        // survive the re-read-then-write).
        final written = await tester.runAsync(
          () => client.settingsGet('stage-model'),
        );
        expect(written!['modelId'], 'vrm-default');
        expect(
          server.recordedCalls.any(
            (c) => c.action == 'settings.set' && c.payload['section'] == 'stage-model',
          ),
          isTrue,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'tapping customize opens ModelCustomizerScreen for the model',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: DisplayModelsScreen(client: client),
          ),
        );
        await _settle(tester);

        await tester.tap(_customize('vrm-default'));
        await _settle(tester);

        expect(find.byType(ModelCustomizerScreen), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'free-text search filters the visible model list',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: DisplayModelsScreen(client: client),
          ),
        );
        await _settle(tester);

        expect(find.text('Default VRM'), findsOneWidget);
        expect(find.text('Live2D preset 1'), findsOneWidget);

        final search = find.byKey(const Key('display-model-search'));
        await tester.tap(search);
        await tester.enterText(search, 'Default');
        await _settle(tester);

        expect(find.text('Default VRM'), findsOneWidget);
        expect(find.text('Live2D preset 1'), findsNothing);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'format filter chips narrow the visible list',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: DisplayModelsScreen(client: client),
          ),
        );
        await _settle(tester);

        // 'All' shows daemon + presets.
        expect(find.text('Default VRM'), findsOneWidget);

        await tester.tap(find.byKey(const ValueKey<String>('display-filter-vrm')));
        await _settle(tester);

        // VRM group: daemon vrm-default + preset-vrm-1/2.
        expect(find.text('Default VRM'), findsOneWidget);
        expect(find.text('VRM preset 1'), findsOneWidget);
        expect(find.text('VRM preset 2'), findsOneWidget);
        expect(find.text('Live2D preset 1'), findsNothing);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'empty state shows when nothing matches the filter',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        // Daemon catalog empty -> only presets remain; spine/mm d have none.
        server.overrideHandler('display-model.list', (_, __) => <String, dynamic>{
          'models': <Map<String, dynamic>>[],
        });

        await tester.pumpWidget(
          MaterialApp(
            home: DisplayModelsScreen(client: client),
          ),
        );
        await _settle(tester);

        await tester.tap(find.byKey(const ValueKey<String>('display-filter-spine')));
        await _settle(tester);

        expect(find.text('No display models match.'), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'display-model.list'),
          isTrue,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'catalog error shows daemon note while bundled presets remain',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        server.failNext(
          'display-model.list',
          'rpc_handler_timeout',
          'simulated timeout',
        );

        await tester.pumpWidget(
          MaterialApp(
            home: DisplayModelsScreen(client: client),
          ),
        );
        await _settle(tester);

        expect(find.byKey(const Key('display-daemon-note')), findsOneWidget);
        // Presets still shown despite catalog failure.
        expect(find.text('Live2D preset 1'), findsOneWidget);
        expect(find.text('VRM preset 1'), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'refresh reloads the catalog and clears prior error',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        server.failNext(
          'display-model.list',
          'rpc_handler_timeout',
          'simulated timeout',
        );

        await tester.pumpWidget(
          MaterialApp(
            home: DisplayModelsScreen(client: client),
          ),
        );
        await _settle(tester);

        expect(find.byKey(const Key('display-daemon-note')), findsOneWidget);

        // Refresh succeeds now (failNext was one-shot).
        await tester.tap(find.byKey(const Key('display-models-refresh')));
        await _settle(tester);

        expect(find.byKey(const Key('display-daemon-note')), findsNothing);
        expect(find.text('Default VRM'), findsOneWidget);
        expect(
          server.recordedCalls.where((c) => c.action == 'display-model.list'),
          hasLength(2),
        );
        expect(tester.takeException(), isNull);
      },
    );
  });
}
