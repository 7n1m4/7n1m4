// SPDX-License-Identifier: MIT
//
// W240 TDD sweep for ModelCustomizerScreen branches not exercised by
// test/model_customizer_screen_test.dart: load failures and refresh
// recovery, missing/non-list catalog, every malformed-row validator leg,
// format-group tab visibility (live2d/spine/pmx/pmd/VRM/unknown), rename
// cancel and keyboard submit, renamed-only filtering, default-usable
// fallback, settings.set returning false, outfit cap/missing-list/empty
// rendering, VFX reset + duplicate/empty/missing-key guards + keyboard
// submit, and unmount-while-load/save guards.

import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/models/model_customizer_screen.dart';

import '../support/fakes.dart';

class _CustomizerClient extends FakeChatClient {
  _CustomizerClient({this.section});

  Map<String, dynamic>? section;
  Object? getError;
  Completer<Map<String, dynamic>>? deferredGet;
  Completer<bool>? deferredSet;
  bool setResult = true;
  Object? setError;
  int getCalls = 0;
  int setCalls = 0;
  final List<Map<String, dynamic>> writes = <Map<String, dynamic>>[];

  void setSection(Map<String, dynamic> newSection) => section = newSection;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    getCalls++;
    final error = getError;
    if (error != null) throw error;
    final deferred = deferredGet;
    if (deferred != null) return deferred.future;
    final current = this.section;
    if (current == null) return <String, dynamic>{};
    return jsonDecode(jsonEncode(current)) as Map<String, dynamic>;
  }

  @override
  Future<bool> settingsSet(String section, Map<String, dynamic> settings) async {
    setCalls++;
    writes.add(jsonDecode(jsonEncode(settings)) as Map<String, dynamic>);
    final error = setError;
    if (error != null) throw error;
    final deferred = deferredSet;
    if (deferred != null) return deferred.future;
    return setResult;
  }
}

void main() {
  Map<String, dynamic> baseSection({String format = 'vrm'}) {
    return <String, dynamic>{
      'sectionExtra': 'keep-section',
      'catalog': <dynamic>[
        <String, dynamic>{
          'id': 'm1',
          'format': format,
          'rowExtra': 'keep-row',
          'expressionCapabilities': <dynamic>[
            <String, dynamic>{
              'rawKey': 'Joy',
              'label': 'Happy Joy',
              'usable': true,
            },
            <String, dynamic>{
              'rawKey': 'Calm',
              'label': 'Calm',
              'usable': true,
            },
            <String, dynamic>{'rawKey': 'Sad', 'usable': false},
          ],
          'motionCapabilities': <dynamic>[
            <String, dynamic>{
              'rawKey': 'Wave',
              'label': 'Wave',
              'usable': true,
            },
          ],
          'outfits': <dynamic>[
            <String, dynamic>{
              'id': 'o1',
              'name': 'Casual',
              'tag': 'daily',
              'meshes': <String>['Body'],
              'defaultEnabled': true,
            },
          ],
          'vfxMappings': <String, dynamic>{
            'fire': <String>['rage'],
            'electric': <String>[],
            'magic': <String>['sparkle'],
            'verdant': <String>[],
          },
        },
      ],
    };
  }

  Map<String, dynamic> targetRow(Map<String, dynamic> section) =>
      (section['catalog'] as List<dynamic>).first as Map<String, dynamic>;

  Map<String, dynamic> writtenRow(_CustomizerClient client) =>
      (client.writes.last['catalog'] as List<dynamic>).first
          as Map<String, dynamic>;

  Future<void> pumpScreen(
    WidgetTester tester,
    _CustomizerClient client, {
    String modelId = 'm1',
  }) async {
    tester.view.physicalSize = const Size(1200, 2600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      MaterialApp(
        home: ModelCustomizerScreen(client: client, modelId: modelId),
      ),
    );
    await tester.pumpAndSettle();
  }

  Future<void> tap(WidgetTester tester, Finder finder) async {
    await tester.ensureVisible(finder);
    await tester.pumpAndSettle();
    await tester.tap(finder);
    await tester.pumpAndSettle();
  }

  Future<void> enter(
    WidgetTester tester,
    Finder finder,
    String value,
  ) async {
    await tester.ensureVisible(finder);
    await tester.pumpAndSettle();
    await tester.enterText(finder, value);
    await tester.pump();
  }

  String fieldText(WidgetTester tester, Finder finder) =>
      tester.widget<TextField>(finder).controller!.text;

  // --- Load failures, refresh recovery -------------------------------------

  testWidgets('load failure shows a safe error; refresh retries and recovers',
      (tester) async {
    final client = _CustomizerClient(section: baseSection())
      ..getError = const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        code: 'rpc_unknown_method',
        message: 'boom secret=hunter2',
      );
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    expect(
      find.byKey(const Key('model-customizer-load-error')),
      findsOneWidget,
    );
    expect(
      find.text('The daemon could not complete the request.'),
      findsOneWidget,
    );
    expect(find.textContaining('hunter2'), findsNothing);
    expect(find.byType(SegmentedButton<String>), findsNothing);

    // A different failure kind surfaces its own safe message on retry.
    client.getError = const DaemonClientException(
      kind: DaemonFailureKind.transport,
      message: 'socket down',
    );
    await tap(tester, find.byKey(const Key('model-customizer-refresh')));
    expect(
      find.text('Could not reach the daemon. Check the host and port, then retry.'),
      findsOneWidget,
    );
    expect(client.getCalls, 2);

    // Recovery: refresh with a healthy daemon loads the catalog.
    client.getError = null;
    await tap(tester, find.byKey(const Key('model-customizer-refresh')));
    expect(
      find.byKey(const Key('model-customizer-load-error')),
      findsNothing,
    );
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Joy')),
      findsOneWidget,
    );

    // A later refresh re-reads the section wholesale.
    final refreshed = baseSection();
    targetRow(refreshed)['expressionCapabilities'] = <dynamic>[
      <String, dynamic>{'rawKey': 'New', 'label': 'New', 'usable': true},
    ];
    client.setSection(refreshed);
    await tap(tester, find.byKey(const Key('model-customizer-refresh')));
    expect(client.getCalls, 4);
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-New')),
      findsOneWidget,
    );
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Joy')),
      findsNothing,
    );
  });

  testWidgets('unmounting during a pending load discards the reply',
      (tester) async {
    final client = _CustomizerClient(section: baseSection())
      ..deferredGet = Completer<Map<String, dynamic>>();
    addTearDown(client.dispose);
    tester.view.physicalSize = const Size(1200, 2600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      MaterialApp(home: ModelCustomizerScreen(client: client, modelId: 'm1')),
    );
    await tester.pump();

    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('model-customizer-refresh')))
          .onPressed,
      isNull,
    );

    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump();
    client.deferredGet!.complete(baseSection());
    await tester.pumpAndSettle();
    expect(find.byType(ModelCustomizerScreen), findsNothing);

    // Remounting the same client loads cleanly afterwards.
    client.deferredGet = null;
    await pumpScreen(tester, client);
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Joy')),
      findsOneWidget,
    );
  });

  testWidgets('unmounting during a pending load failure stays silent',
      (tester) async {
    final client = _CustomizerClient()
      ..deferredGet = Completer<Map<String, dynamic>>();
    addTearDown(client.dispose);
    tester.view.physicalSize = const Size(1200, 2600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      MaterialApp(home: ModelCustomizerScreen(client: client, modelId: 'm1')),
    );
    await tester.pump();
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump();
    client.deferredGet!.completeError(
      const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: 'down',
      ),
    );
    await tester.pumpAndSettle();
    expect(find.byType(ModelCustomizerScreen), findsNothing);
  });

  // --- Catalog shape --------------------------------------------------------

  final catalogCases = <(String, void Function(Map<String, dynamic>))>[
    ('missing catalog key', (section) => section.remove('catalog')),
    ('null catalog', (section) => section['catalog'] = null),
  ];
  for (final catalogCase in catalogCases) {
    testWidgets('${catalogCase.$1} renders the empty state', (tester) async {
      final section = baseSection();
      catalogCase.$2(section);
      final client = _CustomizerClient(section: section);
      addTearDown(client.dispose);
      await pumpScreen(tester, client);

      expect(find.byKey(const Key('model-customizer-empty')), findsOneWidget);
      expect(
        find.byKey(const Key('model-customizer-shape-error')),
        findsNothing,
      );
      expect(client.setCalls, 0);
    });
  }

  testWidgets('a non-list catalog fails closed with a shape error',
      (tester) async {
    final section = baseSection()..['catalog'] = 'oops-not-a-list';
    final client = _CustomizerClient(section: section);
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    expect(
      find.byKey(const Key('model-customizer-shape-error')),
      findsOneWidget,
    );
    expect(
      find.text('The stored model catalog is malformed. Nothing was changed.'),
      findsOneWidget,
    );
    expect(find.byType(SegmentedButton<String>), findsNothing);
    expect(client.setCalls, 0);
  });

  final malformedCases = <(String, void Function(Map<String, dynamic> row))>[
    (
      'expressionCapabilities not a list',
      (row) => row['expressionCapabilities'] = 'nope',
    ),
    (
      'capability row not a map',
      (row) => row['expressionCapabilities'] = <dynamic>[42],
    ),
    (
      'capability label not a string',
      (row) => row['expressionCapabilities'] = <dynamic>[
        <String, dynamic>{'rawKey': 'Joy', 'label': 7},
      ],
    ),
    (
      'capability usable not a bool',
      (row) => row['expressionCapabilities'] = <dynamic>[
        <String, dynamic>{'rawKey': 'Joy', 'usable': 'yes'},
      ],
    ),
    (
      'motionCapabilities not a list',
      (row) => row['motionCapabilities'] = 42,
    ),
    ('outfits not a list', (row) => row['outfits'] = 'nope'),
    (
      'outfit row not a map',
      (row) => row['outfits'] = <dynamic>['x'],
    ),
    (
      'outfit id not a string',
      (row) => row['outfits'] = <dynamic>[
        <String, dynamic>{'id': 7, 'name': 'Casual'},
      ],
    ),
    (
      'outfit name not a string',
      (row) => row['outfits'] = <dynamic>[
        <String, dynamic>{'name': 7},
      ],
    ),
    (
      'outfit tag not a string',
      (row) => row['outfits'] = <dynamic>[
        <String, dynamic>{'tag': 7},
      ],
    ),
    (
      'outfit icon not a string',
      (row) => row['outfits'] = <dynamic>[
        <String, dynamic>{'icon': 7},
      ],
    ),
    (
      'outfit defaultEnabled not a bool',
      (row) => row['outfits'] = <dynamic>[
        <String, dynamic>{'defaultEnabled': 'yes'},
      ],
    ),
    (
      'outfit meshes not a list',
      (row) => row['outfits'] = <dynamic>[
        <String, dynamic>{
          'meshes': 'Body',
        },
      ],
    ),
    (
      'outfit mesh entry not a string',
      (row) => row['outfits'] = <dynamic>[
        <String, dynamic>{
          'meshes': <dynamic>[1],
        },
      ],
    ),
    (
      'vfxMappings not a map',
      (row) => row['vfxMappings'] = <dynamic>['rage'],
    ),
    (
      'vfx keywords not a list',
      (row) => row['vfxMappings'] = <String, dynamic>{'fire': 'rage'},
    ),
    (
      'vfx keyword not a string',
      (row) => row['vfxMappings'] = <String, dynamic>{
        'fire': <dynamic>[1],
      },
    ),
  ];
  for (final malformed in malformedCases) {
    testWidgets('malformed row (${malformed.$1}) fails closed',
        (tester) async {
      final section = baseSection();
      malformed.$2(targetRow(section));
      final client = _CustomizerClient(section: section);
      addTearDown(client.dispose);
      await pumpScreen(tester, client);

      expect(
        find.byKey(const Key('model-customizer-shape-error')),
        findsOneWidget,
      );
      expect(
        find.textContaining('stored mappings are malformed'),
        findsOneWidget,
      );
      expect(find.byType(SegmentedButton<String>), findsNothing);
      expect(client.setCalls, 0);
    });
  }

  // --- Format groups --------------------------------------------------------

  final formatCases = <(String, bool outfits, bool vfx)>[
    ('VRM-1.0', true, true),
    ('Live2D-Cubism', false, false),
    ('spineboy', false, false),
    ('hero.PMX', false, true),
    ('hero.pmd', false, true),
  ];
  for (final formatCase in formatCases) {
    final format = formatCase.$1;
    final hasOutfits = formatCase.$2;
    final hasVfx = formatCase.$3;
    testWidgets('format $format shows the matching tabs', (tester) async {
      final client = _CustomizerClient(section: baseSection(format: format));
      addTearDown(client.dispose);
      await pumpScreen(tester, client);

      expect(find.textContaining('Emotions'), findsOneWidget);
      if (hasOutfits) {
        expect(find.text('Outfits (1)'), findsOneWidget);
      } else {
        expect(find.textContaining('Outfits'), findsNothing);
      }
      if (hasVfx) {
        expect(find.text('VFX & Auras (4)'), findsOneWidget);
        await tap(tester, find.text('VFX & Auras (4)'));
        expect(
          find.byKey(const ValueKey<String>('vfx-chip-fire-rage')),
          findsOneWidget,
        );
      } else {
        expect(find.textContaining('VFX & Auras'), findsNothing);
      }
      expect(client.setCalls, 0);
    });
  }

  testWidgets('an unknown format renders the empty state despite a row',
      (tester) async {
    final client = _CustomizerClient(section: baseSection(format: 'obj-mesh'));
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    expect(find.byKey(const Key('model-customizer-empty')), findsOneWidget);
    expect(
      find.text('No Creative Controls Available'),
      findsOneWidget,
    );
    expect(find.byType(SegmentedButton<String>), findsNothing);
  });

  // --- Rename: cancel, keyboard submit, defaults ---------------------------

  testWidgets('cancelling a rename discards the edit without writing',
      (tester) async {
    final client = _CustomizerClient(section: baseSection());
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-rename-expressionCapabilities-Joy',
      )),
    );
    expect(find.byKey(const Key('cap-edit-field')), findsOneWidget);
    await enter(tester, find.byKey(const Key('cap-edit-field')), 'Changed');
    await tap(tester, find.byKey(const Key('cap-edit-cancel')));

    expect(find.byKey(const Key('cap-edit-field')), findsNothing);
    expect(find.text('Happy Joy'), findsWidgets);
    expect(client.setCalls, 0);
  });

  testWidgets('submitting a rename from the keyboard persists the trimmed '
      'label', (tester) async {
    final client = _CustomizerClient(section: baseSection());
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-rename-expressionCapabilities-Joy',
      )),
    );
    await enter(
      tester,
      find.byKey(const Key('cap-edit-field')),
      '  Bright  ',
    );
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('cap-edit-field')), findsNothing);
    expect(find.text('Bright'), findsWidgets);
    expect(find.byKey(const Key('model-customizer-status')), findsOneWidget);
    expect(find.text('Model mappings saved.'), findsOneWidget);
    final caps = writtenRow(client)['expressionCapabilities'] as List<dynamic>;
    final joy = caps.firstWhere(
      (cap) => (cap as Map<String, dynamic>)['rawKey'] == 'Joy',
    ) as Map<String, dynamic>;
    expect(joy['label'], 'Bright');
  });

  testWidgets('a capability with no label or usable flag falls back to the '
      'raw key and usable=true', (tester) async {
    final section = baseSection();
    targetRow(section)['expressionCapabilities'] = <dynamic>[
      <String, dynamic>{'rawKey': 'Blink'},
    ];
    final client = _CustomizerClient(section: section);
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    expect(find.text('Emotions (1/1)'), findsOneWidget);
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Blink')),
      findsOneWidget,
    );

    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-usable-expressionCapabilities-Blink',
      )),
    );
    final caps = writtenRow(client)['expressionCapabilities'] as List<dynamic>;
    expect(
      (caps.first as Map<String, dynamic>)['usable'],
      isFalse,
    );
    // Usable-only filter now hides it; switching to All reveals it disabled.
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Blink')),
      findsNothing,
    );
    await tap(tester, find.byKey(const Key('cap-filter-all')));
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Blink')),
      findsOneWidget,
    );
    expect(
      tester
          .widget<IconButton>(find.byKey(const ValueKey<String>(
            'cap-usable-expressionCapabilities-Blink',
          )))
          .tooltip,
      'Disabled (tap to enable)',
    );
  });

  // --- Renamed-only filter --------------------------------------------------

  testWidgets('renamed-only filter hides unrenamed rows on both tabs',
      (tester) async {
    final client = _CustomizerClient(section: baseSection());
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(tester, find.byKey(const Key('cap-filter-renamed')));
    // Joy is renamed (Happy Joy), Calm is not.
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Joy')),
      findsOneWidget,
    );
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Calm')),
      findsNothing,
    );

    await tap(tester, find.text('Motions (1/1)'));
    expect(find.byKey(const Key('cap-empty-motions')), findsOneWidget);
    expect(find.text('No motions match filters'), findsOneWidget);

    await tap(tester, find.byKey(const Key('cap-filter-renamed')));
    expect(
      find.byKey(const ValueKey<String>('cap-motionCapabilities-Wave')),
      findsOneWidget,
    );
    expect(client.setCalls, 0);
  });

  testWidgets('empty and missing labels are not treated as renamed',
      (tester) async {
    final section = baseSection();
    targetRow(section)['expressionCapabilities'] = <dynamic>[
      <String, dynamic>{'rawKey': 'Joy', 'label': '', 'usable': true},
      <String, dynamic>{'rawKey': 'Blink', 'usable': true},
    ];
    final client = _CustomizerClient(section: section);
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Blink')),
      findsOneWidget,
    );
    await tap(tester, find.byKey(const Key('cap-filter-renamed')));
    expect(find.byKey(const Key('cap-empty-expressions')), findsOneWidget);
    expect(find.text('No expressions match filters'), findsOneWidget);
  });

  // --- Save-result branches -------------------------------------------------

  testWidgets('settings.set returning false reverts the optimistic toggle',
      (tester) async {
    final client = _CustomizerClient(section: baseSection())
      ..setResult = false;
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-usable-expressionCapabilities-Joy',
      )),
    );

    expect(client.setCalls, 1);
    final caps = writtenRow(client)['expressionCapabilities'] as List<dynamic>;
    final joy = caps.firstWhere(
      (cap) => (cap as Map<String, dynamic>)['rawKey'] == 'Joy',
    ) as Map<String, dynamic>;
    expect(joy['usable'], isFalse);
    expect(find.byKey(const Key('model-customizer-error')), findsOneWidget);
    expect(
      find.text('Model mappings were not saved.'),
      findsOneWidget,
    );
    expect(find.byKey(const Key('model-customizer-status')), findsNothing);
    // Reverted to usable=true, so Joy stays visible under usable-only.
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Joy')),
      findsOneWidget,
    );
    expect(
      tester
          .widget<IconButton>(find.byKey(const ValueKey<String>(
            'cap-usable-expressionCapabilities-Joy',
          )))
          .tooltip,
      'Usable (tap to disable)',
    );
  });

  testWidgets('controls disable while a save is in flight; unmounting '
      'mid-save drops the reply', (tester) async {
    final client = _CustomizerClient(section: baseSection())
      ..deferredSet = Completer<bool>();
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    // Show all rows first so the optimistically disabled Joy row stays
    // mounted (and its controls can be inspected) while the save flies.
    await tap(tester, find.byKey(const Key('cap-filter-all')));
    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-usable-expressionCapabilities-Joy',
      )),
    );
    expect(client.setCalls, 1);
    expect(
      tester
          .widget<IconButton>(find.byKey(const ValueKey<String>(
            'cap-usable-expressionCapabilities-Joy',
          )))
          .onPressed,
      isNull,
    );
    expect(
      tester
          .widget<IconButton>(
            find.byKey(const Key('model-customizer-refresh')),
          )
          .onPressed,
      isNull,
    );

    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump();
    client.deferredSet!.complete(true);
    await tester.pumpAndSettle();
    expect(find.byType(ModelCustomizerScreen), findsNothing);
    expect(client.writes, hasLength(1));
  });

  // --- Outfits --------------------------------------------------------------

  testWidgets('empty outfit guards write nothing; a valid add creates the '
      'list when outfits is absent and clears the fields', (tester) async {
    final section = baseSection();
    targetRow(section).remove('outfits');
    final client = _CustomizerClient(section: section);
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(tester, find.text('Outfits (0)'));
    expect(find.byKey(const Key('outfits-empty')), findsOneWidget);
    expect(find.text('No outfit slots yet.'), findsOneWidget);

    await tap(tester, find.byKey(const Key('outfit-add-button')));
    await enter(tester, find.byKey(const Key('outfit-name-field')), 'Party');
    await tap(tester, find.byKey(const Key('outfit-add-button')));
    await enter(tester, find.byKey(const Key('outfit-name-field')), '');
    await enter(
      tester,
      find.byKey(const Key('outfit-meshes-field')),
      'Body',
    );
    await tap(tester, find.byKey(const Key('outfit-add-button')));
    expect(client.setCalls, 0);

    await enter(tester, find.byKey(const Key('outfit-name-field')), ' Party ');
    await enter(tester, find.byKey(const Key('outfit-tag-field')), ' formal ');
    await enter(
      tester,
      find.byKey(const Key('outfit-meshes-field')),
      'Body, , Hat,',
    );
    await tap(tester, find.byKey(const Key('outfit-add-button')));

    expect(client.setCalls, 1);
    final outfits = writtenRow(client)['outfits'] as List<dynamic>;
    expect(outfits, hasLength(1));
    final added = outfits.first as Map<String, dynamic>;
    expect(added['name'], 'Party');
    expect(added['tag'], 'formal');
    expect(added['meshes'], <String>['Body', 'Hat']);
    expect(added['defaultEnabled'], isTrue);
    expect(added['icon'], 'i-solar:t-shirt-bold-duotone');
    expect((added['id'] as String).startsWith('outfit-'), isTrue);
    expect(find.text('Party'), findsOneWidget);
    expect(fieldText(tester, find.byKey(const Key('outfit-name-field'))), '');
    expect(fieldText(tester, find.byKey(const Key('outfit-tag-field'))), '');
    expect(fieldText(tester, find.byKey(const Key('outfit-meshes-field'))), '');
  });

  testWidgets('the eighth outfit slot blocks further adds with an error',
      (tester) async {
    final section = baseSection();
    targetRow(section)['outfits'] = <dynamic>[
      for (var i = 0; i < 8; i++)
        <String, dynamic>{
          'id': 'o$i',
          'name': 'Outfit $i',
          'meshes': <String>['M$i'],
          'defaultEnabled': true,
        },
    ];
    final client = _CustomizerClient(section: section);
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(tester, find.text('Outfits (8)'));
    await enter(tester, find.byKey(const Key('outfit-name-field')), 'Ninth');
    await enter(tester, find.byKey(const Key('outfit-meshes-field')), 'Body');
    await tap(tester, find.byKey(const Key('outfit-add-button')));

    expect(client.setCalls, 0);
    expect(find.byKey(const Key('model-customizer-error')), findsOneWidget);
    expect(
      find.text('Maximum 8 outfit slots reached.'),
      findsOneWidget,
    );
    expect(find.text('Outfits (8)'), findsOneWidget);
    expect(
      fieldText(tester, find.byKey(const Key('outfit-name-field'))),
      'Ninth',
    );
  });

  testWidgets('an outfit without a name renders Untitled with mesh count',
      (tester) async {
    final section = baseSection();
    targetRow(section)['outfits'] = <dynamic>[
      <String, dynamic>{
        'meshes': <String>['A', 'B'],
      },
    ];
    final client = _CustomizerClient(section: section);
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(tester, find.text('Outfits (1)'));
    expect(find.text('Untitled outfit'), findsOneWidget);
    expect(find.text('2 meshes'), findsOneWidget);
  });

  // --- VFX ------------------------------------------------------------------

  testWidgets('reset restores the default keywords for that aura',
      (tester) async {
    final client = _CustomizerClient(section: baseSection());
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(tester, find.text('VFX & Auras (4)'));
    await tap(
      tester,
      find.byKey(const ValueKey<String>('vfx-reset-fire')),
    );

    expect(client.setCalls, 1);
    final mappings = writtenRow(client)['vfxMappings'] as Map<String, dynamic>;
    expect(mappings['fire'], <String>[
      'angry',
      'anger',
      'rage',
      'furious',
      'fire',
      'burn',
    ]);
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-fire-angry')),
      findsOneWidget,
    );
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-fire-burn')),
      findsOneWidget,
    );
    expect(find.text('Model mappings saved.'), findsOneWidget);
    // Other auras are untouched by a fire reset.
    expect(mappings['magic'], <String>['sparkle']);
  });

  testWidgets('empty and duplicate VFX keywords write nothing; a unique one '
      'persists and clears the input', (tester) async {
    final client = _CustomizerClient(section: baseSection());
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(tester, find.text('VFX & Auras (4)'));
    await tap(tester, find.byKey(const ValueKey<String>('vfx-add-fire')));
    expect(client.setCalls, 0);

    await enter(
      tester,
      find.byKey(const ValueKey<String>('vfx-input-fire')),
      ' RAGE ',
    );
    await tap(tester, find.byKey(const ValueKey<String>('vfx-add-fire')));
    expect(client.setCalls, 0);
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-fire-rage')),
      findsOneWidget,
    );
    expect(
      fieldText(tester, find.byKey(const ValueKey<String>('vfx-input-fire'))),
      ' RAGE ',
    );

    await enter(
      tester,
      find.byKey(const ValueKey<String>('vfx-input-fire')),
      'Blaze',
    );
    await tap(tester, find.byKey(const ValueKey<String>('vfx-add-fire')));
    expect(client.setCalls, 1);
    final mappings = writtenRow(client)['vfxMappings'] as Map<String, dynamic>;
    expect(mappings['fire'], <String>['rage', 'blaze']);
    expect(
      fieldText(tester, find.byKey(const ValueKey<String>('vfx-input-fire'))),
      '',
    );
  });

  testWidgets('binding a keyword creates the list for a missing aura key',
      (tester) async {
    final section = baseSection();
    targetRow(section)['vfxMappings'] = <String, dynamic>{
      'electric': <String>['zappy'],
    };
    final client = _CustomizerClient(section: section);
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(tester, find.text('VFX & Auras (4)'));
    expect(find.text('Fire Boost'), findsOneWidget);
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-fire-rage')),
      findsNothing,
    );
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-electric-zappy')),
      findsOneWidget,
    );

    await enter(
      tester,
      find.byKey(const ValueKey<String>('vfx-input-magic')),
      'Spark',
    );
    await tap(tester, find.byKey(const ValueKey<String>('vfx-add-magic')));

    expect(client.setCalls, 1);
    final mappings = writtenRow(client)['vfxMappings'] as Map<String, dynamic>;
    expect(mappings['magic'], <String>['spark']);
    expect(mappings['electric'], <String>['zappy']);
    expect(mappings.containsKey('fire'), isFalse);
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-magic-spark')),
      findsOneWidget,
    );
  });

  testWidgets('submitting a VFX keyword from the keyboard binds it',
      (tester) async {
    final client = _CustomizerClient(section: baseSection());
    addTearDown(client.dispose);
    await pumpScreen(tester, client);

    await tap(tester, find.text('VFX & Auras (4)'));
    await enter(
      tester,
      find.byKey(const ValueKey<String>('vfx-input-verdant')),
      'bloom',
    );
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();

    expect(client.setCalls, 1);
    final mappings = writtenRow(client)['vfxMappings'] as Map<String, dynamic>;
    expect(mappings['verdant'], <String>['bloom']);
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-verdant-bloom')),
      findsOneWidget,
    );
  });
}
