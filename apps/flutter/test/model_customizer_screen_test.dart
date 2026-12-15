// SPDX-License-Identifier: GPL-3.0-or-later

// Round-trip coverage for the model customizer screen
// (lib/features/models/model_customizer_screen.dart). The screen reads the
// daemon `stage-model` catalog (the same rows `display-model.resolve`
// returns), renders expression/motion/outfit/VFX tabs per the TS
// ModelCustomizer visibility rules, and persists each edit whole-section
// via settings.set with unknown keys preserved. A malformed target row
// fails closed: nothing is written.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/models/model_customizer_screen.dart';

import 'support/fakes.dart';

void main() {
  Map<String, dynamic> vrmSection() => <String, dynamic>{
    'modelId': 'vrm-1',
    'sectionExtra': 'keep-section',
    'catalog': <Map<String, dynamic>>[
      <String, dynamic>{
        'id': 'vrm-1',
        'name': 'Avatar One',
        'format': 'vrm',
        'source': 'daemon',
        'file': 'avatar.vrm',
        'url': '',
        'rowExtra': 'keep-row',
        'expressionCapabilities': <Map<String, dynamic>>[
          <String, dynamic>{
            'rawKey': 'Joy',
            'label': 'Joy',
            'usable': true,
            'capExtra': 'keep-cap',
          },
          <String, dynamic>{'rawKey': 'Fcl_ALL_Angry', 'usable': false},
        ],
        'motionCapabilities': <Map<String, dynamic>>[
          <String, dynamic>{
            'rawKey': 'Wave',
            'label': 'Wave',
            'usable': true,
          },
        ],
        'outfits': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'o1',
            'name': 'Casual',
            'tag': 'outfit',
            'icon': 'i-solar:t-shirt-outline',
            'meshes': <String>['Body_1'],
            'defaultEnabled': true,
            'outfitExtra': 'keep-outfit',
          },
        ],
        'vfxMappings': <String, dynamic>{
          'fire': <String>['rage'],
          'electric': <String>[],
          'magic': <String>[],
          'verdant': <String>[],
        },
      },
      <String, dynamic>{
        'id': 'vrm-2',
        'name': 'Avatar Two',
        'format': 'vrm',
        'source': 'daemon',
        'file': 'two.vrm',
        'url': '',
      },
    ],
  };

  Future<FakeChatClient> pumpCustomizer(
    WidgetTester tester, {
    required Map<String, dynamic> section,
    required Map<String, Map<String, dynamic>> writes,
    String modelId = 'vrm-1',
    bool failSet = false,
  }) async {
    tester.view.physicalSize = const Size(1200, 2600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final client = FakeChatClient()
      ..onCall = (action, payload) {
        if (action == 'settings.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{'settings': section},
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      }
      ..onSet = failSet
          ? null
          : (cleared, settings) {
              writes[cleared] = settings;
            };
    if (failSet) {
      client.onSet = (_, _) =>
          throw const DaemonClientException(
            kind: DaemonFailureKind.rpc,
            code: 'rpc_unknown_method',
            message: 'boom',
          );
    }
    addTearDown(client.dispose);

    await tester.pumpWidget(
      MaterialApp(
        home: ModelCustomizerScreen(client: client, modelId: modelId),
      ),
    );
    await tester.pumpAndSettle();
    return client;
  }

  Map<String, dynamic> writtenRow(Map<String, Map<String, dynamic>> writes) {
    final catalog = writes['stage-model']!['catalog'] as List;
    return catalog.firstWhere(
      (row) => (row as Map<String, dynamic>)['id'] == 'vrm-1',
    ) as Map<String, dynamic>;
  }

  Future<void> tap(WidgetTester tester, Finder finder) async {
    await tester.ensureVisible(finder);
    await tester.pumpAndSettle();
    await tester.tap(finder);
    await tester.pumpAndSettle();
  }

  testWidgets('expressions tab enumerates daemon capabilities', (tester) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: vrmSection(), writes: writes);

    expect(find.text('Emotions (1/2)'), findsOneWidget);
    expect(find.text('Joy'), findsWidgets);
    expect(
      find.byKey(const ValueKey<String>(
        'cap-expressionCapabilities-Joy',
      )),
      findsOneWidget,
    );
    // Usable-only is the TS default filter: the disabled row stays hidden.
    expect(
      find.byKey(const ValueKey<String>(
        'cap-expressionCapabilities-Fcl_ALL_Angry',
      )),
      findsNothing,
    );
    expect(writes, isEmpty);
  });

  testWidgets('usable toggle persists and preserves unknown keys', (
    tester,
  ) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: vrmSection(), writes: writes);

    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-usable-expressionCapabilities-Joy',
      )),
    );

    final row = writtenRow(writes);
    final caps = row['expressionCapabilities'] as List;
    final joy = caps.firstWhere(
      (cap) => (cap as Map<String, dynamic>)['rawKey'] == 'Joy',
    ) as Map<String, dynamic>;
    expect(joy['usable'], isFalse);
    expect(joy['label'], 'Joy');
    expect(joy['capExtra'], 'keep-cap');
    expect(row['rowExtra'], 'keep-row');
    expect(writes['stage-model']!['modelId'], 'vrm-1');
    expect(writes['stage-model']!['sectionExtra'], 'keep-section');
    final sibling = (writes['stage-model']!['catalog'] as List).last;
    expect((sibling as Map<String, dynamic>)['id'], 'vrm-2');
  });

  testWidgets('rename persists the new label; blank falls back to rawKey', (
    tester,
  ) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: vrmSection(), writes: writes);

    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-rename-expressionCapabilities-Joy',
      )),
    );
    await tester.enterText(find.byKey(const Key('cap-edit-field')), 'Happy');
    await tap(tester, find.byKey(const Key('cap-edit-commit')));
    expect(
      ((writtenRow(writes)['expressionCapabilities'] as List).first
          as Map<String, dynamic>)['label'],
      'Happy',
    );

    writes.clear();
    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-rename-expressionCapabilities-Joy',
      )),
    );
    await tester.enterText(find.byKey(const Key('cap-edit-field')), '   ');
    await tap(tester, find.byKey(const Key('cap-edit-commit')));
    expect(
      ((writtenRow(writes)['expressionCapabilities'] as List).first
          as Map<String, dynamic>)['label'],
      'Joy',
    );
  });

  testWidgets('motions tab needs capability rows; shows usable counts', (
    tester,
  ) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: vrmSection(), writes: writes);

    final motionsTab = find.text('Motions (1/1)');
    expect(motionsTab, findsOneWidget);
    await tap(tester, motionsTab);
    expect(find.text('Wave'), findsWidgets);
    expect(
      find.byKey(const ValueKey<String>(
        'cap-motionCapabilities-Wave',
      )),
      findsOneWidget,
    );
  });

  testWidgets('filters switch between usable and all rows', (tester) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: vrmSection(), writes: writes);

    await tap(tester, find.byKey(const Key('cap-filter-all')));
    expect(
      find.byKey(const ValueKey<String>(
        'cap-expressionCapabilities-Fcl_ALL_Angry',
      )),
      findsOneWidget,
    );

    await tap(tester, find.byKey(const Key('cap-filter-usable')));
    expect(
      find.byKey(const ValueKey<String>(
        'cap-expressionCapabilities-Fcl_ALL_Angry',
      )),
      findsNothing,
    );
  });

  testWidgets('outfit add and delete persist through the catalog row', (
    tester,
  ) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: vrmSection(), writes: writes);

    await tap(tester, find.text('Outfits (1)'));
    expect(find.text('Casual'), findsOneWidget);

    await tester.enterText(find.byKey(const Key('outfit-name-field')), 'Party');
    await tester.enterText(
      find.byKey(const Key('outfit-meshes-field')),
      'Body_1, Hair',
    );
    await tap(tester, find.byKey(const Key('outfit-add-button')));

    var outfits = writtenRow(writes)['outfits'] as List;
    expect(outfits, hasLength(2));
    final added = outfits.last as Map<String, dynamic>;
    expect(added['name'], 'Party');
    expect(added['meshes'], <String>['Body_1', 'Hair']);
    expect(added['defaultEnabled'], isTrue);
    expect(
      (outfits.first as Map<String, dynamic>)['outfitExtra'],
      'keep-outfit',
    );

    writes.clear();
    await tap(
      tester,
      find.byKey(const ValueKey<String>('outfit-delete-0')),
    );
    outfits = writtenRow(writes)['outfits'] as List;
    expect(outfits, hasLength(1));
    expect((outfits.first as Map<String, dynamic>)['name'], 'Party');
  });

  testWidgets('VFX keyword bind and remove persist', (tester) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: vrmSection(), writes: writes);

    await tap(tester, find.text('VFX & Auras (4)'));
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-fire-rage')),
      findsOneWidget,
    );

    await tester.enterText(
      find.byKey(const ValueKey<String>('vfx-input-fire')),
      'Inferno',
    );
    await tap(
      tester,
      find.byKey(const ValueKey<String>('vfx-add-fire')),
    );
    var mappings = writtenRow(writes)['vfxMappings'] as Map<String, dynamic>;
    expect(mappings['fire'], <String>['rage', 'inferno']);

    writes.clear();
    await tap(
      tester,
      find.byKey(const ValueKey<String>('vfx-chip-fire-rage')),
    );
    // InputChip delete is its delete icon surface.
    final chip = tester.widget<InputChip>(
      find.byKey(const ValueKey<String>('vfx-chip-fire-rage')),
    );
    chip.onDeleted!();
    await tester.pumpAndSettle();
    mappings = writtenRow(writes)['vfxMappings'] as Map<String, dynamic>;
    expect(mappings['fire'], <String>['inferno']);
  });

  testWidgets('absent vfxMappings seeds the TS defaults on first write', (
    tester,
  ) async {
    final section = vrmSection();
    final rows = section['catalog'] as List<Map<String, dynamic>>;
    rows.first.remove('vfxMappings');
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: section, writes: writes);

    await tap(tester, find.text('VFX & Auras (4)'));
    expect(
      find.byKey(const ValueKey<String>('vfx-chip-fire-angry')),
      findsOneWidget,
    );

    await tap(tester, find.text('Emotions (1/2)'));

    await tap(
      tester,
      find.byKey(const ValueKey<String>('cap-usable-expressionCapabilities-Joy')),
    );
    final mappings = writtenRow(writes)['vfxMappings'] as Map<String, dynamic>;
    expect(mappings['fire'], contains('rage'));
    expect(mappings['verdant'], contains('calm'));
  });

  testWidgets('malformed capability rows fail closed with no write', (
    tester,
  ) async {
    final section = vrmSection();
    final rows = section['catalog'] as List<Map<String, dynamic>>;
    rows.first['expressionCapabilities'] = <Map<String, dynamic>>[
      <String, dynamic>{'rawKey': 42, 'label': 'Joy', 'usable': true},
    ];
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: section, writes: writes);

    expect(
      find.byKey(const Key('model-customizer-shape-error')),
      findsOneWidget,
    );
    expect(writes, isEmpty);
  });

  testWidgets('unsupported capability mixed with a valid expression '
      'fails closed', (tester) async {
    final section = vrmSection();
    final rows = section['catalog'] as List<Map<String, dynamic>>;
    rows.first['expressionCapabilities'] = <Map<String, dynamic>>[
      <String, dynamic>{'rawKey': 'Joy', 'label': 'Joy', 'usable': true},
      <String, dynamic>{'rawKey': 42, 'label': 'Bad', 'usable': true},
    ];
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(tester, section: section, writes: writes);

    expect(
      find.byKey(const Key('model-customizer-shape-error')),
      findsOneWidget,
    );
  });

  testWidgets('unknown model id renders the TS empty state', (tester) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(
      tester,
      section: vrmSection(),
      writes: writes,
      modelId: 'missing-model',
    );

    expect(find.byKey(const Key('model-customizer-empty')), findsOneWidget);
    expect(writes, isEmpty);
  });

  testWidgets('switching models refreshes mapped capabilities', (tester) async {
    final writes = <String, Map<String, dynamic>>{};
    final section = vrmSection();
    final catalog = section['catalog'] as List<Map<String, dynamic>>;
    catalog[1]['expressionCapabilities'] = <Map<String, dynamic>>[
      <String, dynamic>{'rawKey': 'Bravo', 'label': 'Bravo', 'usable': true},
    ];
    await pumpCustomizer(tester, section: section, writes: writes);

    await tap(
      tester,
      find.byKey(
        const ValueKey<String>('cap-usable-expressionCapabilities-Joy'),
      ),
    );
    expect(
      ((writtenRow(writes)['expressionCapabilities'] as List).first
          as Map<String, dynamic>)['usable'],
      isFalse,
    );

    // Switching models pushes a fresh customizer route in production;
    // unmounting first forces a fresh state for model B.
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();
    await pumpCustomizer(
      tester,
      section: writes['stage-model']!,
      writes: writes,
      modelId: 'vrm-2',
    );

    expect(
      find.byKey(
        const ValueKey<String>('cap-expressionCapabilities-Bravo'),
      ),
      findsOneWidget,
    );
    expect(find.text('Bravo'), findsWidgets);
    expect(find.text('Emotions (1/1)'), findsOneWidget);
    expect(
      find.byKey(const ValueKey<String>('cap-expressionCapabilities-Joy')),
      findsNothing,
    );
    expect(find.text('Joy'), findsNothing);
  });

  testWidgets('a failed save reverts the optimistic edit', (tester) async {
    final writes = <String, Map<String, dynamic>>{};
    await pumpCustomizer(
      tester,
      section: vrmSection(),
      writes: writes,
      failSet: true,
    );

    await tap(
      tester,
      find.byKey(const ValueKey<String>(
        'cap-usable-expressionCapabilities-Joy',
      )),
    );

    expect(find.byKey(const Key('model-customizer-error')), findsOneWidget);
    expect(find.text('Joy'), findsWidgets);
    // The revert restored usable=true, so Joy renders under the default
    // usable-only filter.
  });
}
