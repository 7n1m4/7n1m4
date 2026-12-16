// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for ModelCustomizer wired to
// MockDaemonServer, covering expression/motion capability labels, usable
// flags, outfit slots, and VFX keyword bindings.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/models/model_customizer_screen.dart';

import '../support/mock_daemon_server.dart';

Future<void> _settle(WidgetTester tester, {int steps = 6}) async {
  await tester.pump(const Duration(milliseconds: 100));
  for (var i = 0; i < steps; i++) {
    await tester.pump(const Duration(milliseconds: 20));
  }
}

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

Future<void> _seedStageModel(
  DaemonClient client,
  List<Map<String, dynamic>> catalog, {
  String selected = 'test-model',
}) async {
  await client.settingsSet('stage-model', {
    'selectedModelId': selected,
    'catalog': catalog,
  });
}

Finder _usable(String field, String key) =>
    find.byKey(ValueKey<String>('cap-usable-$field-$key'));
Finder _rename(String field, String key) =>
    find.byKey(ValueKey<String>('cap-rename-$field-$key'));

Future<void> _tapVisible(WidgetTester tester, Finder finder) async {
  await Scrollable.ensureVisible(tester.element(finder), alignment: 0.5);
  await tester.pump();
  await tester.tap(finder);
  await _settle(tester);
}

Future<void> _enterText(WidgetTester tester, Finder finder, String text) async {
  await Scrollable.ensureVisible(tester.element(finder), alignment: 0.5);
  await tester.pump();
  await tester.enterText(finder, text);
  await _settle(tester, steps: 3);
}

bool _settingsSetRecorded(MockDaemonServer server) =>
    server.recordedCalls.any(
      (c) => c.action == 'settings.set' && c.payload['section'] == 'stage-model',
    );

Map<String, dynamic> _expressionRow(
  String key, {
  String? label,
  bool usable = true,
}) =>
    <String, dynamic>{
      'rawKey': key,
      if (label != null) 'label': label,
      'usable': usable,
    };

Map<String, dynamic> _motionRow(String key, {bool usable = true}) =>
    <String, dynamic>{
      'rawKey': key,
      'usable': usable,
    };

List<Map<String, dynamic>> _catalog({
  required String modelId,
  required List<Map<String, dynamic>> expressions,
  required List<Map<String, dynamic>> motions,
  required List<Map<String, dynamic>> outfits,
  required Map<String, List<String>> vfx,
}) =>
    <Map<String, dynamic>>[
      <String, dynamic>{
        'id': modelId,
        'format': 'vrm',
        'expressionCapabilities': expressions,
        'motionCapabilities': motions,
        'outfits': outfits,
        'vfxMappings': vfx,
      },
    ];

void main() {
  group('ModelCustomizerScreen (MockDaemonServer)', () {
    testWidgets(
      'renders expression capabilities with usable count in the tab',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);
        await _seedStageModel(
          client,
          _catalog(
            modelId: 'test-model',
            expressions: [
              _expressionRow('happy', label: 'Happy', usable: true),
              _expressionRow('angry', label: 'Angry', usable: false),
            ],
            motions: const [],
            outfits: const [],
            vfx: const <String, List<String>>{},
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        expect(find.text('Happy'), findsOneWidget);
        expect(find.text('Angry'), findsNothing);
        expect(find.text('Emotions (1/2)'), findsOneWidget);
        expect(
          server.recordedCalls.any(
            (c) => c.action == 'settings.get' &&
                c.payload['section'] == 'stage-model',
          ),
          isTrue,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'toggling a usable flag persists via settings.set and updates the count',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);
        await _seedStageModel(
          client,
          _catalog(
            modelId: 'test-model',
            expressions: [
              _expressionRow('happy', label: 'Happy', usable: true),
              _expressionRow('angry', label: 'Angry', usable: false),
            ],
            motions: const [],
            outfits: const [],
            vfx: const <String, List<String>>{},
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        expect(find.text('Emotions (1/2)'), findsOneWidget);

        // Reveal unusable rows via the "All" filter chip.
        await _tapVisible(
          tester,
          find.byKey(const Key('cap-filter-all')),
        );
        expect(find.text('Angry'), findsOneWidget);

        // Toggle Angry from unusable to usable.
        await _tapVisible(tester, _usable('expressionCapabilities', 'angry'));
        expect(_settingsSetRecorded(server), isTrue);

        expect(find.text('Emotions (2/2)'), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'renaming a capability label persists via settings.set',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);
        await _seedStageModel(
          client,
          _catalog(
            modelId: 'test-model',
            expressions: [
              _expressionRow('happy', label: 'Happy', usable: true),
            ],
            motions: const [],
            outfits: const [],
            vfx: const <String, List<String>>{},
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        expect(find.text('Happy'), findsOneWidget);
        expect(find.text('Joy'), findsNothing);

        await _tapVisible(tester, _rename('expressionCapabilities', 'happy'));
        await _enterText(
          tester,
          find.byKey(const Key('cap-edit-field')),
          'Joy',
        );
        await _tapVisible(
          tester,
          find.byKey(const Key('cap-edit-commit')),
        );

        expect(find.text('Joy'), findsOneWidget);
        expect(find.text('Happy'), findsNothing);
        expect(_settingsSetRecorded(server), isTrue);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'shows the motions tab and toggles motion usable flags',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);
        await _seedStageModel(
          client,
          _catalog(
            modelId: 'test-model',
            expressions: const [],
            motions: [
              _motionRow('wave', usable: true),
              _motionRow('clap', usable: false),
            ],
            outfits: const [],
            vfx: const <String, List<String>>{},
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        // Default tab is expressions; switch to motions.
        await _tapVisible(
          tester,
          find.descendant(
            of: find.byKey(const Key('model-customizer-tabs')),
            matching: find.text('Motions (1/2)'),
          ),
        );
        await _settle(tester);

        // Each capability row renders rawKey in the subtitle; with one usable
        // row only 'wave' shows under the usable-only filter.
        expect(
          find.byKey(const ValueKey<String>('cap-motionCapabilities-wave')),
          findsOneWidget,
        );
        expect(
          find.byKey(const ValueKey<String>('cap-motionCapabilities-clap')),
          findsNothing,
        );
        expect(find.text('Motions (1/2)'), findsOneWidget);

        // Reveal unusable motions via the "All" filter chip.
        await _tapVisible(
          tester,
          find.byKey(const Key('cap-filter-all')),
        );
        expect(
          find.byKey(const ValueKey<String>('cap-motionCapabilities-clap')),
          findsOneWidget,
        );

        // Toggle clap to usable.
        await _tapVisible(tester, _usable('motionCapabilities', 'clap'));
        expect(_settingsSetRecorded(server), isTrue);
        expect(find.text('Motions (2/2)'), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'outfits tab: add a slot then delete it, both persisting',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);
        await _seedStageModel(
          client,
          _catalog(
            modelId: 'test-model',
            expressions: const [],
            motions: const [],
            outfits: [
              <String, dynamic>{
                'id': 'outfit-1',
                'name': 'Casual',
                'tag': 'daily',
                'icon': 'i-solar:t-shirt-bold-duotone',
                'meshes': <String>['shirt'],
                'defaultEnabled': true,
              },
            ],
            vfx: const <String, List<String>>{},
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        // Switch to the outfits tab.
        await _tapVisible(
          tester,
          find.descendant(
            of: find.byKey(const Key('model-customizer-tabs')),
            matching: find.text('Outfits (1)'),
          ),
        );
        await _settle(tester);

        expect(find.text('Outfits (1)'), findsOneWidget);
        expect(find.text('Casual'), findsOneWidget);
        expect(find.byKey(const ValueKey<String>('outfit-row-0')), findsOneWidget);

        // Delete the only slot.
        await _tapVisible(
          tester,
          find.byKey(const ValueKey<String>('outfit-delete-0')),
        );
        expect(_settingsSetRecorded(server), isTrue);
        expect(find.text('No outfit slots yet.'), findsOneWidget);
        expect(find.text('Casual'), findsNothing);

        // Add a new slot.
        await _enterText(
          tester,
          find.byKey(const Key('outfit-name-field')),
          'Formal',
        );
        await _enterText(
          tester,
          find.byKey(const Key('outfit-meshes-field')),
          'jacket, pants',
        );
        await _tapVisible(
          tester,
          find.byKey(const Key('outfit-add-button')),
        );
        expect(_settingsSetRecorded(server), isTrue);
        expect(find.text('Formal'), findsOneWidget);
        expect(find.text('No outfit slots yet.'), findsNothing);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'VFX tab: add, remove, and reset keyword bindings persisting',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);
        await _seedStageModel(
          client,
          _catalog(
            modelId: 'test-model',
            expressions: const [],
            motions: const [],
            outfits: const [],
            vfx: <String, List<String>>{
              'fire': <String>['angry', 'fire'],
              'electric': <String>['spark'],
              'magic': <String>[],
              'verdant': <String>['calm'],
            },
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        // Switch to the VFX tab.
        await _tapVisible(
          tester,
          find.descendant(
            of: find.byKey(const Key('model-customizer-tabs')),
            matching: find.text('VFX & Auras (4)'),
          ),
        );
        await _settle(tester);

        expect(find.text('Fire Boost'), findsOneWidget);
        expect(
          find.byKey(const ValueKey<String>('vfx-chip-fire-angry')),
          findsOneWidget,
        );
        expect(find.byKey(const ValueKey<String>('vfx-chip-fire-fire')), findsOneWidget);

        // Add a keyword to fire.
        await _enterText(
          tester,
          find.byKey(const ValueKey<String>('vfx-input-fire')),
          'blaze',
        );
        await _tapVisible(
          tester,
          find.byKey(const ValueKey<String>('vfx-add-fire')),
        );
        expect(_settingsSetRecorded(server), isTrue);
        expect(
          find.byKey(const ValueKey<String>('vfx-chip-fire-blaze')),
          findsOneWidget,
        );

        // Remove the 'angry' chip via its delete icon (InputChip.onDeleted).
        await tester.tap(
          find.descendant(
            of: find.byKey(const ValueKey<String>('vfx-chip-fire-angry')),
            matching: find.byIcon(Icons.close),
          ),
        );
        await _settle(tester);
        expect(
          find.byKey(const ValueKey<String>('vfx-chip-fire-angry')),
          findsNothing,
        );

        // Reset fire to defaults.
        await _tapVisible(
          tester,
          find.byKey(const ValueKey<String>('vfx-reset-fire')),
        );
        expect(_settingsSetRecorded(server), isTrue);
        expect(
          find.byKey(const ValueKey<String>('vfx-chip-fire-angry')),
          findsOneWidget,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'missing model row shows empty state and writes nothing',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);

        await _seedStageModel(
          client,
          _catalog(
            modelId: 'other-model',
            expressions: [
              _expressionRow('happy', label: 'Happy', usable: true),
            ],
            motions: const [],
            outfits: const [],
            vfx: const <String, List<String>>{},
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        expect(find.text('No Creative Controls Available'), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'malformed capability row shows shape error and writes nothing',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);

        await _seedStageModel(
          client,
          _catalog(
            modelId: 'test-model',
            expressions: [
              <String, dynamic>{'rawKey': 123, 'usable': true},
            ],
            motions: const [],
            outfits: const [],
            vfx: const <String, List<String>>{},
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        expect(
          find.text(
            "This model's stored mappings are malformed. Nothing was changed.",
          ),
          findsOneWidget,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'settings.set failure surfaces an error and reverts the working copy',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);
        await _seedStageModel(
          client,
          _catalog(
            modelId: 'test-model',
            expressions: [
              _expressionRow('happy', label: 'Happy', usable: true),
              _expressionRow('angry', label: 'Angry', usable: false),
            ],
            motions: const [],
            outfits: const [],
            vfx: const <String, List<String>>{},
          ),
        );

        await tester.pumpWidget(
          MaterialApp(
            home: ModelCustomizerScreen(client: client, modelId: 'test-model'),
          ),
        );
        await _settle(tester);

        // Fault-inject the next settings.set.
        server.failNext('settings.set', 'rpc_handler_error', 'save failed');

        // Reveal unusable rows then toggle Angry; the write fails.
        await _tapVisible(
          tester,
          find.byKey(const Key('cap-filter-all')),
        );
        await _tapVisible(tester, _usable('expressionCapabilities', 'angry'));

        expect(find.textContaining('Connection failed'), findsOneWidget);
        expect(find.text('Emotions (1/2)'), findsOneWidget);
        expect(_settingsSetRecorded(server), isTrue);
        expect(tester.takeException(), isNull);
      },
    );
  });
}
