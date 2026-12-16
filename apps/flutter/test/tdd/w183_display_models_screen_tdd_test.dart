// SPDX-License-Identifier: MIT

// Real consumer-visible coverage for DisplayModelsScreen (W183).
//
// The screen loads settings.get(stage-model) + display-model.list in
// initState, merges daemon rows over bundled client presets (R-019),
// offers format filter chips + free-text search, and persists a selection
// by re-reading stage-model, writing only modelId (unknown keys survive)
// via settings.set. Tests drive a FakeChatClient subclass that overrides
// the three typed calls directly, so gates/errors are deterministic and
// every assertion is on rendered text/state or the captured write payload.
// The customize button pushes the real ModelCustomizerScreen on the same
// fake client. There is no file picker, create or delete in this screen.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/models/display_models_screen.dart';

import '../support/fakes.dart';

const DaemonClientException _transportError = DaemonClientException(
  kind: DaemonFailureKind.transport,
  message: 'probe failed token=hunter2',
);

const String _safeTransportText =
    'Could not reach the daemon. Check the host and port, then retry.';

DisplayModelDescriptor _m(
  String id,
  String name,
  String format, {
  String source = 'Daemon catalog',
}) => DisplayModelDescriptor(
  id: id,
  name: name,
  format: format,
  source: source,
  file: '$id.bin',
  url: '',
);

/// Typed-call stub over FakeChatClient: settingsGet/settingsSet/
/// displayModelList are overridden (not routed through onCall) so errors
/// and Completer gates are exact per call.
class _StubClient extends FakeChatClient {
  Map<String, dynamic> settings = <String, dynamic>{};
  List<DisplayModelDescriptor> models = const <DisplayModelDescriptor>[];

  Object? settingsGetError;
  Object? listError;
  Object? settingsSetError;
  bool setOk = true;

  Completer<List<DisplayModelDescriptor>>? listGate;
  Completer<bool>? setGate;

  int settingsGetCount = 0;
  int listCount = 0;
  int setCount = 0;
  String? writtenSection;
  Map<String, dynamic>? writtenSettings;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    settingsGetCount++;
    final error = settingsGetError;
    if (error != null) throw error;
    return Map<String, dynamic>.from(settings);
  }

  @override
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> newSettings,
  ) async {
    setCount++;
    writtenSection = section;
    writtenSettings = Map<String, dynamic>.from(newSettings);
    final gate = setGate;
    if (gate != null) return gate.future;
    final error = settingsSetError;
    if (error != null) throw error;
    return setOk;
  }

  @override
  Future<List<DisplayModelDescriptor>> displayModelList() async {
    listCount++;
    final gate = listGate;
    if (gate != null) return gate.future;
    final error = listError;
    if (error != null) throw error;
    return models;
  }
}

Future<_StubClient> _pump(
  WidgetTester tester,
  _StubClient client,
) async {
  tester.view.physicalSize = const Size(800, 3000);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  addTearDown(client.dispose);
  await tester.pumpWidget(
    MaterialApp(home: DisplayModelsScreen(client: client)),
  );
  await tester.pump();
  return client;
}

Future<void> _settle(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 1));
}

Finder _tile(String id) => find.byKey(ValueKey<String>('display-model-$id'));

void main() {
  group('loading and initial load', () {
    testWidgets('shows a spinner and disables refresh while loading', (
      tester,
    ) async {
      final client = _StubClient();
      client.listGate = Completer<List<DisplayModelDescriptor>>();
      await _pump(tester, client);

      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(find.text('Display Models'), findsOneWidget);
      expect(_tile('preset-vrm-1'), findsNothing);
      final refresh = tester.widget<IconButton>(
        find.byKey(const Key('display-models-refresh')),
      );
      expect(refresh.onPressed, isNull);

      client.listGate!.complete(const <DisplayModelDescriptor>[]);
      await _settle(tester);

      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text('VRM preset 1'), findsOneWidget);
      // Re-query: `refresh` above is the pre-load widget instance.
      final refreshed = tester.widget<IconButton>(
        find.byKey(const Key('display-models-refresh')),
      );
      expect(refreshed.onPressed, isNotNull);
    });

    testWidgets('daemon rows win over same-id presets; presets fill gaps', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-vrm-1'}
        ..models = <DisplayModelDescriptor>[
          _m('preset-vrm-1', 'Daemon VRM One', 'vrm'),
          _m('daemon-spine', 'Spine Hero', 'spine'),
        ];
      await _pump(tester, client);
      await _settle(tester);

      expect(find.text('Daemon VRM One'), findsOneWidget);
      expect(find.text('VRM preset 1'), findsNothing);
      expect(find.text('Spine Hero'), findsOneWidget);
      expect(find.text('VRM preset 2'), findsOneWidget);
      expect(find.text('Live2D preset 1'), findsOneWidget);
      // Daemon rows show their source; presets are labelled as such.
      expect(find.text('VRM · Daemon catalog'), findsOneWidget);
      expect(find.text('VRM · Client preset'), findsOneWidget);
      expect(find.text('Spine · Daemon catalog'), findsOneWidget);
      // The persisted id is checked, even on the shadowing daemon row.
      final tile = tester.widget<ListTile>(_tile('preset-vrm-1'));
      expect(tile.selected, isTrue);
      expect(
        find.descendant(
          of: _tile('preset-vrm-1'),
          matching: find.byIcon(Icons.check),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: _tile('preset-vrm-2'),
          matching: find.byIcon(Icons.check),
        ),
        findsNothing,
      );
      expect(find.byKey(const Key('display-model-error')), findsNothing);
      expect(find.byKey(const Key('display-model-status')), findsNothing);
    });

    testWidgets('empty daemon catalog still lists all bundled presets', (
      tester,
    ) async {
      final client = _StubClient();
      await _pump(tester, client);
      await _settle(tester);

      for (final name in <String>[
        'Live2D preset 1',
        'Live2D preset 2',
        'VRM preset 1',
        'VRM preset 2',
      ]) {
        expect(find.text(name), findsOneWidget, reason: name);
      }
      expect(find.text('Live2D · Client preset'), findsNWidgets(2));
      expect(find.text('VRM · Client preset'), findsNWidgets(2));
      expect(find.text('No display models match.'), findsNothing);
    });

    testWidgets('missing modelId selects nothing and shows no check', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'unrelated': 7};
      await _pump(tester, client);
      await _settle(tester);

      expect(find.byIcon(Icons.check), findsNothing);
      expect(find.byKey(const Key('display-model-error')), findsNothing);
    });

    testWidgets('empty and non-string modelId select nothing', (tester) async {
      for (final raw in <Object?>['', 42]) {
        final client = _StubClient()
          ..settings = <String, dynamic>{'modelId': raw};
        await _pump(tester, client);
        await _settle(tester);

        expect(find.byIcon(Icons.check), findsNothing, reason: '$raw');
        expect(find.text('VRM preset 1'), findsOneWidget, reason: '$raw');
        await tester.pumpWidget(const SizedBox.shrink());
        await _settle(tester);
      }
      expect(tester.takeException(), isNull);
    });

    testWidgets('a persisted id absent from the catalog selects nothing', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'ghost-model'};
      await _pump(tester, client);
      await _settle(tester);

      expect(find.byIcon(Icons.check), findsNothing);
      expect(find.text('VRM preset 1'), findsOneWidget);
      expect(find.byKey(const Key('display-model-error')), findsNothing);
    });
  });

  group('load errors', () {
    testWidgets('settings failure shows a safe error; catalog still loads', (
      tester,
    ) async {
      final client = _StubClient()
        ..settingsGetError = _transportError
        ..models = <DisplayModelDescriptor>[_m('d1', 'Alpha VRM', 'vrm')];
      await _pump(tester, client);
      await _settle(tester);

      final error = tester.widget<Text>(
        find.byKey(const Key('display-model-error')),
      );
      expect(error.data, _safeTransportText);
      expect(error.data, isNot(contains('hunter2')));
      expect(find.text('Alpha VRM'), findsOneWidget);
      expect(find.byIcon(Icons.check), findsNothing);
      expect(find.byKey(const Key('display-daemon-note')), findsNothing);
    });

    testWidgets('catalog failure keeps presets and shows the daemon note', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-live2d-2'}
        ..listError = _transportError;
      await _pump(tester, client);
      await _settle(tester);

      final note = tester.widget<Text>(
        find.byKey(const Key('display-daemon-note')),
      );
      expect(
        note.data,
        'Daemon catalog unavailable: $_safeTransportText '
        'Showing bundled presets only.',
      );
      expect(note.data, isNot(contains('hunter2')));
      expect(find.text('Live2D preset 2'), findsOneWidget);
      expect(find.byKey(const Key('display-model-error')), findsNothing);
      expect(
        find.descendant(
          of: _tile('preset-live2d-2'),
          matching: find.byIcon(Icons.check),
        ),
        findsOneWidget,
      );
    });

    testWidgets('both failures show the error and the note together', (
      tester,
    ) async {
      final client = _StubClient()
        ..settingsGetError = _transportError
        ..listError = _transportError;
      await _pump(tester, client);
      await _settle(tester);

      expect(
        tester
            .widget<Text>(find.byKey(const Key('display-model-error')))
            .data,
        _safeTransportText,
      );
      expect(find.byKey(const Key('display-daemon-note')), findsOneWidget);
      expect(find.text('VRM preset 1'), findsOneWidget);
    });

    testWidgets('refresh reloads the catalog and clears the failure note', (
      tester,
    ) async {
      final client = _StubClient()..listError = _transportError;
      await _pump(tester, client);
      await _settle(tester);
      expect(find.byKey(const Key('display-daemon-note')), findsOneWidget);

      client.listError = null;
      client.listCount = 0;
      client.models = <DisplayModelDescriptor>[
        _m('fresh', 'Fresh Model', 'vrm'),
      ];
      await tester.tap(find.byKey(const Key('display-models-refresh')));
      await _settle(tester);

      expect(client.listCount, 1);
      expect(find.text('Fresh Model'), findsOneWidget);
      expect(find.byKey(const Key('display-daemon-note')), findsNothing);
    });
  });

  group('format filters, search and format labels', () {
    _StubClient richClient() => _StubClient()
      ..models = <DisplayModelDescriptor>[
        _m('d-vrm', 'Alpha Vrm', 'VRM'),
        _m('d-live', 'Beta Live', 'live2d-directory'),
        _m('d-spine', 'Gamma Spine', 'Spine 2.0'),
        _m('d-pmx', 'Delta Pmx', 'pmx'),
        _m('d-pmd', 'Epsilon Pmd', 'PMD'),
        _m('d-fbx', 'Zeta Fbx', 'fbx'),
      ];

    Future<void> tapChip(WidgetTester tester, String group) async {
      await tester.tap(
        find.byKey(ValueKey<String>('display-filter-$group')),
      );
      await tester.pump();
    }

    bool chipSelected(WidgetTester tester, String group) =>
        tester
            .widget<ChoiceChip>(
              find.byKey(ValueKey<String>('display-filter-$group')),
            )
            .selected;

    testWidgets('each chip keeps only its format group', (tester) async {
      final client = richClient();
      await _pump(tester, client);
      await _settle(tester);

      expect(chipSelected(tester, 'all'), isTrue);

      await tapChip(tester, 'vrm');
      expect(chipSelected(tester, 'vrm'), isTrue);
      expect(chipSelected(tester, 'all'), isFalse);
      expect(find.text('Alpha Vrm'), findsOneWidget);
      expect(find.text('VRM preset 1'), findsOneWidget);
      expect(find.text('Beta Live'), findsNothing);
      expect(find.text('Live2D preset 1'), findsNothing);

      await tapChip(tester, 'live2d');
      expect(find.text('Beta Live'), findsOneWidget);
      expect(find.text('Live2D preset 2'), findsOneWidget);
      expect(find.text('Alpha Vrm'), findsNothing);
      expect(find.text('VRM preset 1'), findsNothing);

      await tapChip(tester, 'spine');
      expect(find.text('Gamma Spine'), findsOneWidget);
      expect(find.text('Beta Live'), findsNothing);

      await tapChip(tester, 'mmd');
      expect(find.text('Delta Pmx'), findsOneWidget);
      expect(find.text('Epsilon Pmd'), findsOneWidget);
      expect(find.text('Gamma Spine'), findsNothing);

      await tapChip(tester, 'all');
      expect(chipSelected(tester, 'all'), isTrue);
      expect(find.text('Alpha Vrm'), findsOneWidget);
      expect(find.text('Zeta Fbx'), findsOneWidget);
    });

    testWidgets('format labels and icons cover every group incl. unknown', (
      tester,
    ) async {
      final client = richClient();
      await _pump(tester, client);
      await _settle(tester);

      expect(find.text('VRM · Daemon catalog'), findsOneWidget);
      expect(find.text('Live2D · Daemon catalog'), findsOneWidget);
      expect(find.text('Spine · Daemon catalog'), findsOneWidget);
      expect(find.text('MMD · Daemon catalog'), findsNWidgets(2));
      // Unknown formats keep their raw wire value as the label.
      expect(find.text('fbx · Daemon catalog'), findsOneWidget);

      IconData iconFor(String id) =>
          tester
              .widget<Icon>(
                find
                    .descendant(of: _tile(id), matching: find.byType(Icon))
                    .first,
              )
              .icon!;
      expect(iconFor('d-vrm'), Icons.view_in_ar_outlined);
      expect(iconFor('d-live'), Icons.face_outlined);
      expect(iconFor('d-spine'), Icons.animation_outlined);
      expect(iconFor('d-pmx'), Icons.music_note_outlined);
      expect(iconFor('d-fbx'), Icons.category_outlined);
    });

    testWidgets('search matches name and id, case- and space-insensitively', (
      tester,
    ) async {
      final client = richClient();
      await _pump(tester, client);
      await _settle(tester);
      final search = find.byKey(const Key('display-model-search'));

      await tester.enterText(search, 'ALPHA');
      await tester.pump();
      expect(find.text('Alpha Vrm'), findsOneWidget);
      expect(find.text('Beta Live'), findsNothing);
      expect(find.text('VRM preset 1'), findsNothing);

      await tester.enterText(search, '  d-spine  ');
      await tester.pump();
      expect(find.text('Gamma Spine'), findsOneWidget);
      expect(find.text('Alpha Vrm'), findsNothing);

      await tester.enterText(search, 'preset 2');
      await tester.pump();
      expect(find.text('VRM preset 2'), findsOneWidget);
      expect(find.text('Live2D preset 2'), findsOneWidget);
      expect(find.text('Gamma Spine'), findsNothing);

      await tester.enterText(search, '');
      await tester.pump();
      expect(find.text('Alpha Vrm'), findsOneWidget);
      expect(find.text('VRM preset 1'), findsOneWidget);

      await tester.enterText(search, 'no-such-model');
      await tester.pump();
      expect(find.text('No display models match.'), findsOneWidget);
      expect(find.text('Alpha Vrm'), findsNothing);
    });

    testWidgets('filter and search combine (AND) to an empty list', (
      tester,
    ) async {
      final client = richClient();
      await _pump(tester, client);
      await _settle(tester);

      await tapChip(tester, 'vrm');
      await tester.enterText(
        find.byKey(const Key('display-model-search')),
        'beta',
      );
      await tester.pump();

      expect(find.text('No display models match.'), findsOneWidget);
      expect(find.text('Beta Live'), findsNothing);
      expect(find.text('Alpha Vrm'), findsNothing);
    });
  });

  group('selection', () {
    testWidgets('selecting re-reads settings, preserves keys, writes id', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{
          'modelId': 'preset-vrm-1',
          'extra': 'keep-me',
          'scale': 1.5,
        };
      await _pump(tester, client);
      await _settle(tester);
      final getsAfterLoad = client.settingsGetCount;

      await tester.ensureVisible(_tile('preset-live2d-1'));
      await tester.tap(_tile('preset-live2d-1'));
      await _settle(tester);

      expect(client.settingsGetCount, getsAfterLoad + 1);
      expect(client.setCount, 1);
      expect(client.writtenSection, 'stage-model');
      expect(client.writtenSettings, <String, dynamic>{
        'modelId': 'preset-live2d-1',
        'extra': 'keep-me',
        'scale': 1.5,
      });
      final status = tester.widget<Text>(
        find.byKey(const Key('display-model-status')),
      );
      expect(status.data, 'Selected Live2D preset 1.');
      expect(find.byKey(const Key('display-model-error')), findsNothing);
      expect(tester.widget<ListTile>(_tile('preset-live2d-1')).selected, isTrue);
      expect(
        find.descendant(
          of: _tile('preset-live2d-1'),
          matching: find.byIcon(Icons.check),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: _tile('preset-vrm-1'),
          matching: find.byIcon(Icons.check),
        ),
        findsNothing,
      );
    });

    testWidgets('a refused write keeps the old selection and errors', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-vrm-1'}
        ..setOk = false;
      await _pump(tester, client);
      await _settle(tester);

      await tester.tap(_tile('preset-live2d-1'));
      await _settle(tester);

      expect(client.setCount, 1);
      expect(client.writtenSettings?['modelId'], 'preset-live2d-1');
      expect(
        tester
            .widget<Text>(find.byKey(const Key('display-model-error')))
            .data,
        'The display model was not saved.',
      );
      expect(find.byKey(const Key('display-model-status')), findsNothing);
      expect(
        find.descendant(
          of: _tile('preset-vrm-1'),
          matching: find.byIcon(Icons.check),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: _tile('preset-live2d-1'),
          matching: find.byIcon(Icons.check),
        ),
        findsNothing,
      );
    });

    testWidgets('a throwing write shows a safe error and keeps selection', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-vrm-1'}
        ..settingsSetError = _transportError;
      await _pump(tester, client);
      await _settle(tester);

      await tester.tap(_tile('preset-live2d-1'));
      await _settle(tester);

      final error = tester.widget<Text>(
        find.byKey(const Key('display-model-error')),
      );
      expect(error.data, _safeTransportText);
      expect(error.data, isNot(contains('hunter2')));
      expect(find.byKey(const Key('display-model-status')), findsNothing);
      expect(
        find.descendant(
          of: _tile('preset-vrm-1'),
          matching: find.byIcon(Icons.check),
        ),
        findsOneWidget,
      );
      // Busy cleared: refresh is enabled again.
      expect(
        tester
            .widget<IconButton>(
              find.byKey(const Key('display-models-refresh')),
            )
            .onPressed,
        isNotNull,
      );
    });

    testWidgets('a throwing re-read aborts before any write', (tester) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-vrm-1'};
      await _pump(tester, client);
      await _settle(tester);

      client.settingsGetError = _transportError;
      await tester.tap(_tile('preset-live2d-1'));
      await _settle(tester);

      expect(client.setCount, 0);
      expect(client.writtenSettings, isNull);
      expect(
        tester
            .widget<Text>(find.byKey(const Key('display-model-error')))
            .data,
        _safeTransportText,
      );
      expect(
        find.descendant(
          of: _tile('preset-vrm-1'),
          matching: find.byIcon(Icons.check),
        ),
        findsOneWidget,
      );
    });

    testWidgets('while a select is in flight tiles and refresh are inert', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-vrm-1'}
        ..setGate = Completer<bool>();
      await _pump(tester, client);
      await _settle(tester);
      final listsAfterLoad = client.listCount;

      await tester.tap(_tile('preset-live2d-1'));
      await tester.pump();
      await tester.pump();
      expect(client.setCount, 1);
      expect(
        tester
            .widget<IconButton>(
              find.byKey(const Key('display-models-refresh')),
            )
            .onPressed,
        isNull,
      );
      expect(find.byKey(const Key('display-model-status')), findsNothing);

      // Tapping another tile under busy must not write again.
      await tester.tap(_tile('preset-vrm-2'), warnIfMissed: false);
      await tester.pump();
      expect(client.setCount, 1);

      client.setGate!.complete(true);
      await _settle(tester);

      expect(client.listCount, listsAfterLoad);
      expect(
        tester
            .widget<Text>(find.byKey(const Key('display-model-status')))
            .data,
        'Selected Live2D preset 1.',
      );
      expect(
        tester
            .widget<IconButton>(
              find.byKey(const Key('display-models-refresh')),
            )
            .onPressed,
        isNotNull,
      );
    });

    testWidgets('selecting the already-selected model still reports it', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-vrm-1'};
      await _pump(tester, client);
      await _settle(tester);

      await tester.tap(_tile('preset-vrm-1'));
      await _settle(tester);

      expect(client.writtenSettings?['modelId'], 'preset-vrm-1');
      expect(
        tester
            .widget<Text>(find.byKey(const Key('display-model-status')))
            .data,
        'Selected VRM preset 1.',
      );
    });
  });

  group('customize navigation', () {
    testWidgets('tune button opens the customizer for that model', (
      tester,
    ) async {
      final client = _StubClient()
        ..models = <DisplayModelDescriptor>[_m('d1', 'Alpha VRM', 'vrm')];
      await _pump(tester, client);
      await _settle(tester);

      await tester.tap(
        find.byKey(const ValueKey<String>('display-model-customize-d1')),
      );
      // Let the push route transition finish: the outgoing page is still
      // in the tree (find.text default skipOffstage counts it) until then.
      await tester.pumpAndSettle();

      expect(find.text('Model Customizer'), findsOneWidget);
      expect(find.text('No Creative Controls Available'), findsOneWidget);
      expect(find.text('Display Models'), findsNothing);

      await tester.pageBack();
      await tester.pumpAndSettle();

      expect(find.text('Model Customizer'), findsNothing);
      expect(find.text('Alpha VRM'), findsOneWidget);
      expect(find.text('Display Models'), findsOneWidget);
    });

    testWidgets('customize works for a bundled preset row too', (
      tester,
    ) async {
      final client = _StubClient();
      await _pump(tester, client);
      await _settle(tester);

      await tester.tap(
        find.byKey(
          const ValueKey<String>('display-model-customize-preset-live2d-1'),
        ),
      );
      await _settle(tester);

      expect(find.text('Model Customizer'), findsOneWidget);
      expect(client.settingsGetCount, greaterThanOrEqualTo(2));
      await tester.pageBack();
      await _settle(tester);
      expect(find.text('Live2D preset 1'), findsOneWidget);
    });
  });

  group('unmount guards', () {
    testWidgets('unmounting during the initial load is harmless', (
      tester,
    ) async {
      final client = _StubClient();
      client.listGate = Completer<List<DisplayModelDescriptor>>();
      await _pump(tester, client);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      await tester.pumpWidget(const SizedBox.shrink());
      client.listGate!.complete(<DisplayModelDescriptor>[
        _m('late', 'Late Model', 'vrm'),
      ]);
      await _settle(tester);

      expect(tester.takeException(), isNull);
      expect(find.text('Late Model'), findsNothing);
    });

    testWidgets('unmounting mid-select drops the result without errors', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-vrm-1'}
        ..setGate = Completer<bool>();
      await _pump(tester, client);
      await _settle(tester);

      await tester.tap(_tile('preset-live2d-1'));
      await tester.pump();
      await tester.pump();
      expect(client.setCount, 1);

      await tester.pumpWidget(const SizedBox.shrink());
      client.setGate!.complete(true);
      await _settle(tester);

      expect(tester.takeException(), isNull);
      expect(find.text('Selected Live2D preset 1.'), findsNothing);
    });

    testWidgets('unmounting mid-select that then fails is harmless', (
      tester,
    ) async {
      final client = _StubClient()
        ..settings = <String, dynamic>{'modelId': 'preset-vrm-1'}
        ..setGate = Completer<bool>();
      await _pump(tester, client);
      await _settle(tester);

      await tester.tap(_tile('preset-live2d-1'));
      await tester.pump();
      await tester.pump();
      expect(client.setCount, 1);

      await tester.pumpWidget(const SizedBox.shrink());
      client.setGate!.completeError(_transportError);
      await _settle(tester);

      expect(tester.takeException(), isNull);
    });
  });
}
