// SPDX-License-Identifier: MIT

// TDD slice W293 for navigation_shell.dart: backdrop activation writes and
// their error banner, persisted-card resolution edge cases, malformed card
// extensions, scene-store swap/stale guards, and the settings hub's
// onOpenConnections shortcut. Harness conventions mirror
// stage_card_selection_test.dart and navigation_tab_activation_refresh_test.dart.

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/features/stage/stage_scene_manager.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';

import '../support/fakes.dart';

class _NavClient extends FakeChatClient {
  _NavClient({
    required this.cards,
    Map<String, Map<String, dynamic>?>? docs,
    this.emptyTruncatedFirst = false,
  }) : docs = docs ?? <String, Map<String, dynamic>?>{
         for (final card in cards) card['id'] as String: card,
       };

  List<Map<String, dynamic>> cards;
  final Map<String, Map<String, dynamic>?> docs;
  final bool emptyTruncatedFirst;

  final Map<String, Map<String, dynamic>> settingsBySection =
      <String, Map<String, dynamic>>{};
  bool throwCardsSettings = false;
  Object? settingsSetError;
  Object? updateError;
  Completer<RpcReply>? updateGate;
  Completer<RpcReply>? firstListGate;
  bool _listGated = false;

  final List<String> getIds = <String>[];
  final List<Map<String, dynamic>> updatePayloads =
      <Map<String, dynamic>>[];
  final List<String> settingsSetSections = <String>[];
  final List<Object?> listCursors = <Object?>[];
  int listCalls = 0;
  int updateCalls = 0;

  int get settingsSetCalls => settingsSetSections.length;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (section == 'cards' && throwCardsSettings) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'cards settings boom',
      );
    }
    return <String, dynamic>{
      ...(settingsBySection[section] ?? const <String, dynamic>{}),
    };
  }

  @override
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> settings,
  ) async {
    settingsSetSections.add(section);
    final error = settingsSetError;
    if (error != null) throw error;
    return true;
  }

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    switch (action) {
      case 'cards.list':
        listCalls++;
        listCursors.add(payload?['cursor']);
        if (!_listGated && firstListGate != null) {
          _listGated = true;
          return await firstListGate!.future;
        }
        if (emptyTruncatedFirst && payload?['cursor'] == null) {
          return RpcReply(
            action: action,
            ok: true,
            data: const <String, dynamic>{
              'cards': <Map<String, dynamic>>[],
              'truncated': true,
              'cursor': <String, dynamic>{'updatedAt': 1, 'rowId': 1},
            },
          );
        }
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'cards': cards, 'truncated': false},
        );
      case 'cards.get':
        final id = payload?['id'] as String? ?? '';
        getIds.add(id);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'card': docs[id]},
        );
      case 'cards.update':
        updateCalls++;
        updatePayloads.add(<String, dynamic>{
          'id': payload?['id'],
          'document': payload?['document'],
        });
        final error = updateError;
        if (error != null) throw error;
        final gate = updateGate;
        if (gate != null) await gate.future;
        final id = payload?['id'] as String? ?? '';
        final document = payload?['document'];
        if (document is Map<String, dynamic>) {
          docs[id] = document;
          final index = cards.indexWhere((card) => card['id'] == id);
          if (index >= 0) cards[index] = document;
        }
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'id': id,
            'name': '',
            'updated': true,
          },
        );
      case 'sessions.list':
        return RpcReply(
          action: action,
          ok: true,
          data: const <String, dynamic>{
            'sessions': <Map<String, dynamic>>[],
          },
        );
      case 'chat.history':
        return RpcReply(
          action: action,
          ok: true,
          data: const <String, dynamic>{
            'messages': <Map<String, dynamic>>[],
            'truncated': false,
          },
        );
      default:
        return RpcReply(action: action, ok: true, data: const <String, dynamic>{});
    }
  }
}

Map<String, dynamic> _card(String id, {String? name}) => <String, dynamic>{
  'id': id,
  if (name != null) 'name': name,
};

Map<String, dynamic> _mirroredCard(String id) => <String, dynamic>{
  'id': id,
  'name': 'Card $id',
  'extensions': <String, dynamic>{
    'airi': <String, dynamic>{
      'modules': <String, dynamic>{'displayModelId': 'root-model'},
      'active_state': <String, dynamic>{'displayModelId': 'root-model'},
      'unrelatedRoot': 'keep',
    },
  },
  'data': <String, dynamic>{
    'spec': 'chara_card_v3',
    'extensions': <String, dynamic>{
      'airi': <String, dynamic>{
        'modules': <String, dynamic>{
          'consciousness': <String, dynamic>{'provider': 'kept'},
        },
        'active_state': <String, dynamic>{'displayModelId': 'nested-model'},
      },
    },
  },
};

Future<void> _flush(WidgetTester tester) async {
  for (var i = 0; i < 10; i++) {
    await tester.runAsync(() => Future<void>.delayed(Duration.zero));
    await tester.pump();
  }
  await tester.pump(const Duration(milliseconds: 100));
}

Future<void> _until(
  WidgetTester tester,
  bool Function() condition, {
  String reason = 'condition',
}) async {
  for (var i = 0; i < 60 && !condition(); i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 5)),
    );
    await tester.pump();
  }
  expect(condition(), isTrue, reason: reason);
}

Future<void> _pumpShell(
  WidgetTester tester,
  _NavClient client, {
  Directory? sceneStorageDirectory,
  SceneStorageDirectoryProvider? sceneStorageDirectoryProvider,
  SceneLibraryLoader? sceneLibraryLoader,
}) async {
  Future<void>? pendingDefaultLoad;
  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: NavigationShell(
        client: client,
        sceneStorageDirectory: sceneStorageDirectory,
        sceneStorageDirectoryProvider: sceneStorageDirectoryProvider,
        sceneLibraryLoader:
            sceneLibraryLoader ??
            ((store) {
              pendingDefaultLoad = tester.runAsync(store.load);
              return pendingDefaultLoad!;
            }),
      ),
    ),
  );
  await pendingDefaultLoad;
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 1));
}

Future<void> _tapNav(WidgetTester tester, String label) async {
  await tester.tap(
    find.descendant(
      of: find.byType(NavigationBar),
      matching: find.text(label),
    ),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 500));
  await tester.pump();
}

Future<void> _openStage(WidgetTester tester) => _tapNav(tester, 'Stage');

void _seedLibraryFile(
  Directory dir,
  int tint, {
  String label = 'Stored tint',
}) {
  File('${dir.path}/scenes.json').writeAsStringSync(
    jsonEncode(<String, dynamic>{
      'entries': <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 'bg-1',
          'kind': 'tint',
          'tint': tint,
          'label': label,
        },
      ],
      'activeId': 'bg-1',
    }),
  );
}

const String _genericWriteError =
    'Connection failed. Check the daemon and retry.';

void main() {
  late Directory temp;

  setUp(() async {
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(
      const MethodChannel('com.llfbandit.record/messages'),
      (call) async => null,
    );
    messenger.setMockStreamHandler(
      const EventChannel('xyz.luan/audioplayers.global/events'),
      MockStreamHandler.inline(onListen: (args, events) {}, onCancel: (args) {}),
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
    temp = Directory.systemTemp.createTempSync('w293-nav-shell-');
  });

  tearDown(() {
    if (temp.existsSync()) temp.deleteSync(recursive: true);
  });

  // --- Pure card-field helpers: malformed shapes (lines 59-65, 86-90) ---

  test('readCardActiveField skips non-map mirrors and empty values', () {
    expect(
      readCardActiveField(<String, dynamic>{
        'extensions': 'junk',
        'data': 'junk',
      }, 'activeBackgroundId'),
      isNull,
    );
    expect(
      readCardActiveField(<String, dynamic>{
        'extensions': <String, dynamic>{'airi': 'junk'},
        'data': <String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'active_state': 'junk',
              'modules': <String, dynamic>{'activeBackgroundId': ''},
            },
          },
        },
      }, 'activeBackgroundId'),
      isNull,
    );
    // Root non-map airi must not hide a valid nested value.
    expect(
      readCardActiveField(<String, dynamic>{
        'extensions': <String, dynamic>{'airi': 'junk'},
        'data': <String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'modules': <String, dynamic>{
                'activeBackgroundId': 'bg-nested',
              },
            },
          },
        },
      }, 'activeBackgroundId'),
      'bg-nested',
    );
    // Root wins over nested when both carry a value.
    expect(
      readCardActiveField(<String, dynamic>{
        'extensions': <String, dynamic>{
          'airi': <String, dynamic>{
            'active_state': <String, dynamic>{
              'activeBackgroundId': 'bg-root',
            },
          },
        },
        'data': <String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'active_state': <String, dynamic>{
                'activeBackgroundId': 'bg-nested',
              },
            },
          },
        },
      }, 'activeBackgroundId'),
      'bg-root',
    );
  });

  test('withCardActiveField replaces non-map airi and preserves input', () {
    final card = <String, dynamic>{
      'id': 'card-1',
      'extensions': 'junk',
      'data': <String, dynamic>{
        'spec': 'chara_card_v3',
        'extensions': <String, dynamic>{'airi': 'junk'},
      },
    };
    final written = withCardActiveField(card, 'activeBackgroundId', 'bg-new');

    Map<String, dynamic> airiOf(Map<String, dynamic> entry) =>
        (entry['extensions'] as Map<String, dynamic>)['airi']
            as Map<String, dynamic>;
    for (final entry in <Map<String, dynamic>>[
      written,
      written['data'] as Map<String, dynamic>,
    ]) {
      final airi = airiOf(entry);
      expect(
        (airi['modules'] as Map<String, dynamic>)['activeBackgroundId'],
        'bg-new',
      );
      expect(
        (airi['active_state'] as Map<String, dynamic>)['activeBackgroundId'],
        'bg-new',
      );
    }
    expect(
      (written['data'] as Map<String, dynamic>)['spec'],
      'chara_card_v3',
    );
    // Neither the root nor nested `data` envelope may be mutated in place.
    expect(card['extensions'], 'junk');
    expect(
      ((card['data'] as Map<String, dynamic>)['extensions']
          as Map<String, dynamic>)['airi'],
      'junk',
    );
    expect(identical(written, card), isFalse);
    expect(identical(written['data'], card['data']), isFalse);

    // No data envelope at all: only the root mirror is written.
    final rootOnly = withCardActiveField(
      <String, dynamic>{'id': 'card-2'},
      'activeBackgroundId',
      'bg-root',
    );
    expect(rootOnly.containsKey('data'), isFalse);
    expect(
      (airiOf(rootOnly)['modules'] as Map<String, dynamic>)['activeBackgroundId'],
      'bg-root',
    );
  });

  test('withCardActiveField deep-clones modified path and never mutates input', () {
    final card = _mirroredCard('card-imm');
    final before = jsonEncode(card);

    final written = withCardActiveField(card, 'activeBackgroundId', 'bg-imm');

    expect(jsonEncode(card), before);
    expect(identical(written, card), isFalse);
    expect(identical(written['extensions'], card['extensions']), isFalse);
    expect(identical(written['data'], card['data']), isFalse);
    expect(
      identical(
        (written['data'] as Map<String, dynamic>)['extensions'],
        (card['data'] as Map<String, dynamic>)['extensions'],
      ),
      isFalse,
    );
    expect(
      readCardActiveField(written, 'activeBackgroundId'),
      'bg-imm',
    );
    expect(
      readCardActiveField(card, 'activeBackgroundId'),
      isNull,
    );
  });


  // --- Persisted card resolution (lines 40-45, 422-431 branches) ---

  testWidgets('snake_case active_card_id restores the persisted card', (
    tester,
  ) async {
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-1', name: 'One'),
      _card('card-2', name: 'Two'),
    ]);
    addTearDown(client.dispose);
    client.settingsBySection['cards'] = <String, dynamic>{
      'active_card_id': 'card-2',
    };

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);

    expect(tester.widget<StageScreen>(find.byType(StageScreen)).cardId, 'card-2');
  });

  testWidgets('an unreadable cards settings section falls back to card one', (
    tester,
  ) async {
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-1', name: 'One'),
      _card('card-2', name: 'Two'),
    ])..throwCardsSettings = true;
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);

    expect(tester.widget<StageScreen>(find.byType(StageScreen)).cardId, 'card-1');
    expect(find.textContaining('cards settings boom'), findsNothing);
  });

  testWidgets('a card without a name is labelled by its id in the picker', (
    tester,
  ) async {
    final client = _NavClient(cards: <Map<String, dynamic>>[_card('card-9')]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);

    expect(tester.widget<StageScreen>(find.byType(StageScreen)).cardId, 'card-9');
    expect(find.text('card-9'), findsOneWidget);
  });

  testWidgets('an empty truncated first page stops paging and selects none', (
    tester,
  ) async {
    final client = _NavClient(
      cards: <Map<String, dynamic>>[_card('card-1', name: 'One')],
      emptyTruncatedFirst: true,
    );
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);

    expect(tester.widget<StageScreen>(find.byType(StageScreen)).cardId, isNull);
    expect(client.listCalls, greaterThanOrEqualTo(1));
    expect(client.listCursors.where((c) => c != null), isEmpty);
  });

  // --- Backdrop activation: success, null card, write failure (475-497, 646-652, 706-709) ---

  testWidgets('activating a backdrop writes both card mirrors', (tester) async {
    final seed = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => seed.add(tint: '#654321')))!;
    final client = _NavClient(
      cards: <Map<String, dynamic>>[_card('card-1', name: 'One')],
      docs: <String, Map<String, dynamic>?>{'card-1': _mirroredCard('card-1')},
    );
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);
    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();

    await tester.tap(
      find.descendant(
        of: find.byKey(ValueKey<String>(entry.id)),
        matching: find.text('Activate'),
      ),
    );
    await _until(tester, () => client.updateCalls >= 1,
        reason: 'backdrop activation must call cards.update');
    await tester.pageBack();
    await tester.pumpAndSettle();

    expect(client.updateCalls, 1);
    final document =
        client.updatePayloads.single['document'] as Map<String, dynamic>;
    Map<String, dynamic> airiOf(Map<String, dynamic> entryMap) =>
        (entryMap['extensions'] as Map<String, dynamic>)['airi']
            as Map<String, dynamic>;
    for (final airi in <Map<String, dynamic>>[
      airiOf(document),
      airiOf(document['data'] as Map<String, dynamic>),
    ]) {
      expect(
        (airi['modules'] as Map<String, dynamic>)['activeBackgroundId'],
        entry.id,
      );
      expect(
        (airi['active_state'] as Map<String, dynamic>)['activeBackgroundId'],
        entry.id,
      );
    }
    expect(airiOf(document)['unrelatedRoot'], 'keep');
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFF654321,
    );
    expect(find.text(_genericWriteError), findsNothing);
  });

  testWidgets('clearing the backdrop writes the none sentinel to the card', (
    tester,
  ) async {
    final seed = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => seed.add(tint: '#123456')))!;
    await tester.runAsync(() => seed.activate(entry.id, cardId: 'card-1'));
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-1', name: 'One'),
    ]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);
    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Clear active'));
    await _until(tester, () => client.updateCalls >= 1,
        reason: 'clearing must mirror to the card');
    await tester.pageBack();
    await tester.pumpAndSettle();

    final document =
        client.updatePayloads.single['document'] as Map<String, dynamic>;
    final airi =
        (document['extensions'] as Map<String, dynamic>)['airi']
            as Map<String, dynamic>;
    expect(
      (airi['modules'] as Map<String, dynamic>)['activeBackgroundId'],
      'none',
    );
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.kind,
      StageBackgroundKind.none,
    );
  });

  testWidgets('a backdrop write for a vanished card surfaces the write error', (
    tester,
  ) async {
    final seed = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => seed.add(tint: '#654321')))!;
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-1', name: 'One'),
    ]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);
    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();
    // The card vanishes between opening the manager and activating.
    client.docs['card-1'] = null;
    await tester.tap(
      find.descendant(
        of: find.byKey(ValueKey<String>(entry.id)),
        matching: find.text('Activate'),
      ),
    );
    await _until(
      tester,
      () => find
          .text(_genericWriteError, skipOffstage: false)
          .evaluate()
          .isNotEmpty,
      reason: 'a null card on backdrop write must show the write banner',
    );
    await tester.pageBack();
    await tester.pumpAndSettle();

    expect(client.updateCalls, 0);
    expect(find.text(_genericWriteError), findsOneWidget);
    expect(find.textContaining('no longer available'), findsNothing);
  });

  testWidgets('a failed backdrop write banners, then a retry clears it', (
    tester,
  ) async {
    final seed = StageSceneStore(storageDirectory: temp);
    final first = (await tester.runAsync(() => seed.add(tint: '#111111')))!;
    final second = (await tester.runAsync(() => seed.add(tint: '#222222')))!;
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-1', name: 'One'),
    ])
      ..updateError = const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'update boom https://secret.example',
      );
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);
    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();
    await tester.tap(
      find.descendant(
        of: find.byKey(ValueKey<String>(first.id)),
        matching: find.text('Activate'),
      ),
    );
    await _until(tester, () => client.updateCalls >= 1);
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(find.text(_genericWriteError), findsOneWidget);
    expect(find.textContaining('update boom'), findsNothing);
    expect(find.textContaining('secret.example'), findsNothing);

    client.updateError = null;
    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();
    await tester.tap(
      find.descendant(
        of: find.byKey(ValueKey<String>(second.id)),
        matching: find.text('Activate'),
      ),
    );
    await _until(tester, () => client.updateCalls >= 2);
    await tester.pageBack();
    await tester.pumpAndSettle();
    await tester.pump();

    expect(client.updateCalls, 2);
    expect(find.text(_genericWriteError), findsNothing);
  });

  testWidgets('choosing a card surfaces a failed persist, then clears it', (
    tester,
  ) async {
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-1', name: 'One'),
      _card('card-2', name: 'Two'),
    ])
      ..settingsSetError = const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'persist boom',
      );
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);

    await tester.tap(find.byType(DropdownButton<String?>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Two').last);
    await _until(
      tester,
      () => find.text(_genericWriteError).evaluate().isNotEmpty,
      reason: 'a failed active-card persist must show the write banner',
    );
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-2',
    );
    expect(find.textContaining('persist boom'), findsNothing);

    client.settingsSetError = null;
    await tester.tap(find.byType(DropdownButton<String?>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('One').last);
    await _until(tester, () => client.settingsSetCalls >= 2);
    await tester.pumpAndSettle();

    expect(find.text(_genericWriteError), findsNothing);
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-1',
    );
  });

  testWidgets('with no card selected, scene activation writes no card', (
    tester,
  ) async {
    final seed = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => seed.add(tint: '#654321')))!;
    final client = _NavClient(cards: const <Map<String, dynamic>>[]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);
    expect(tester.widget<StageScreen>(find.byType(StageScreen)).cardId, isNull);

    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();
    await tester.tap(
      find.descendant(
        of: find.byKey(ValueKey<String>(entry.id)),
        matching: find.text('Activate'),
      ),
    );
    await _flush(tester);
    await tester.pageBack();
    await tester.pumpAndSettle();

    expect(client.updateCalls, 0);
    expect(find.text(_genericWriteError), findsNothing);
  });

  testWidgets('manage-scenes stays disabled until the library is ready', (
    tester,
  ) async {
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-1', name: 'One'),
    ]);
    addTearDown(client.dispose);
    final loaderGate = Completer<void>();
    addTearDown(() {
      if (!loaderGate.isCompleted) loaderGate.complete();
    });

    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) => loaderGate.future,
    );
    await _openStage(tester);

    final button = tester.widget<IconButton>(
      find.widgetWithIcon(IconButton, Icons.landscape_outlined),
    );
    expect(button.onPressed, isNull);
    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();
    expect(find.text('Scenes'), findsNothing);
  });

  // --- Scene store lifecycle: default loader, swap, stale guards (121, 325-365) ---

  testWidgets('the default scene loader loads the library at startup', (
    tester,
  ) async {
    _seedLibraryFile(temp, 0xFF345678);
    final client = _NavClient(cards: const <Map<String, dynamic>>[]);
    addTearDown(client.dispose);

    await tester.pumpWidget(
      MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: NavigationShell(client: client, sceneStorageDirectory: temp),
      ),
    );
    await _openStage(tester);
    await _until(
      tester,
      () =>
          tester
              .widget<StageScreen>(find.byType(StageScreen))
              .background
              ?.tint ==
          0xFF345678,
      reason: 'default scene loader must load tint from scenes.json',
    );
  });

  testWidgets('changing the storage provider reloads; same provider does not', (
    tester,
  ) async {
    final dirA = Directory.systemTemp.createTempSync('w293-prova-');
    final dirB = Directory.systemTemp.createTempSync('w293-provb-');
    addTearDown(() => dirA.deleteSync(recursive: true));
    addTearDown(() => dirB.deleteSync(recursive: true));
    _seedLibraryFile(dirA, 0xFF111111);
    _seedLibraryFile(dirB, 0xFF222222);

    final client = _NavClient(cards: const <Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    var loadsA = 0;
    var loadsB = 0;
    Future<Directory> providerA() async => dirA;
    Future<Directory> providerB() async => dirB;

    final loadedA = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectoryProvider: providerA,
      sceneLibraryLoader: (store) async {
        loadsA++;
        await tester.runAsync(store.load);
        if (!loadedA.isCompleted) loadedA.complete();
      },
    );
    await loadedA.future;
    await _flush(tester);
    await _openStage(tester);
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFF111111,
    );
    expect(loadsA, 1);

    // Rebuild with the identical provider instance: no reload.
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectoryProvider: providerA,
      sceneLibraryLoader: (store) async {
        loadsA++;
        await tester.runAsync(store.load);
      },
    );
    await _flush(tester);
    expect(loadsA, 1);

    // A different provider closure triggers didUpdateWidget's reload.
    final loadedB = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectoryProvider: providerB,
      sceneLibraryLoader: (store) async {
        loadsB++;
        await tester.runAsync(store.load);
        if (!loadedB.isCompleted) loadedB.complete();
      },
    );
    await loadedB.future;
    await _flush(tester);
    expect(loadsB, 1);
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFF222222,
    );
  });

  testWidgets('a stale scene load cannot overwrite the swapped store', (
    tester,
  ) async {
    final dirA = Directory.systemTemp.createTempSync('w293-stalea-');
    final dirB = Directory.systemTemp.createTempSync('w293-staleb-');
    addTearDown(() => dirA.deleteSync(recursive: true));
    addTearDown(() => dirB.deleteSync(recursive: true));
    _seedLibraryFile(dirA, 0xFF111111);
    _seedLibraryFile(dirB, 0xFF222222);

    final client = _NavClient(cards: const <Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    final staleGate = Completer<void>();
    addTearDown(() {
      if (!staleGate.isCompleted) staleGate.complete();
    });

    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: dirA,
      sceneLibraryLoader: (store) => staleGate.future,
    );
    await _openStage(tester);

    // Swap directories while the first load is still pending.
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: dirB,
    );
    await _flush(tester);
    await _openStage(tester);
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFF222222,
    );

    staleGate.complete();
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFF222222,
    );
    expect(find.textContaining('could not be loaded'), findsNothing);
  });

  testWidgets('scene provider and loader failures after dispose stay silent', (
    tester,
  ) async {
    final client = _NavClient(cards: const <Map<String, dynamic>>[]);
    addTearDown(client.dispose);

    // Provider fails after unmount: the catch must not setState.
    final providerGate = Completer<Directory>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectoryProvider: () => providerGate.future,
      sceneLibraryLoader: (store) async {},
    );
    await tester.pumpWidget(const MaterialApp(home: SizedBox()));
    await tester.pump();
    providerGate.completeError(StateError('provider boom'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 1));
    expect(tester.takeException(), isNull);

    // Loader fails after unmount: the stale-store guard must not setState.
    final loaderGate = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) => loaderGate.future,
    );
    await tester.pump();
    await tester.pumpWidget(const MaterialApp(home: SizedBox()));
    await tester.pump();
    loaderGate.completeError(StateError('loader boom'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 1));
    expect(tester.takeException(), isNull);
  });

  testWidgets('a backdrop write finishing after dispose stays silent', (
    tester,
  ) async {
    final seed = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => seed.add(tint: '#654321')))!;
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-1', name: 'One'),
    ]);
    addTearDown(client.dispose);
    final updateGate = Completer<RpcReply>();
    addTearDown(() {
      if (!updateGate.isCompleted) {
        updateGate.complete(
          const RpcReply(action: 'cards.update', ok: true, data: <String, dynamic>{'updated': true}),
        );
      }
    });
    client.updateGate = updateGate;

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _openStage(tester);
    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();
    await tester.tap(
      find.descendant(
        of: find.byKey(ValueKey<String>(entry.id)),
        matching: find.text('Activate'),
      ),
    );
    await _until(tester, () => client.updateCalls >= 1);

    await tester.pumpWidget(const MaterialApp(home: SizedBox()));
    await tester.pump();
    updateGate.complete(
      const RpcReply(
        action: 'cards.update',
        ok: true,
        data: <String, dynamic>{'updated': true},
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 1));
    expect(tester.takeException(), isNull);
  });

  // --- Stale card list generation (382/392/406 guards) ---

  testWidgets('a stale cards.list reply cannot replace a newer selection', (
    tester,
  ) async {
    final client = _NavClient(cards: <Map<String, dynamic>>[
      _card('card-new', name: 'New'),
    ]);
    addTearDown(client.dispose);
    final staleGate = Completer<RpcReply>();
    client.firstListGate = staleGate;

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await tester.pump();
    // Re-entering the stage starts a newer read that resolves immediately.
    await _openStage(tester);
    await _flush(tester);
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-new',
    );

    staleGate.complete(
      RpcReply(
        action: 'cards.list',
        ok: true,
        data: <String, dynamic>{
          'cards': <Map<String, dynamic>>[_card('card-old', name: 'Old')],
          'truncated': false,
        },
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-new',
    );
    expect(find.textContaining('The stage card list could not be loaded'), findsNothing);
  });

  // --- Settings hub shortcut (556) ---

  testWidgets('the settings connection entry opens the connections tab', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1200, 2400);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final client = _NavClient(cards: const <Map<String, dynamic>>[]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _flush(tester);
    await _tapNav(tester, 'Settings');
    expect(SettingsSearchShortcut.instance.activeDestinationIndex, 2);

    // Offstage destinations must not make the shortcut unreachable: drive the
    // real search field the shell binds, as settings_search_test does.
    final field = find.byKey(const Key('settings-search-field'));
    await tester.tap(field);
    await tester.enterText(field, 'connection');
    await tester.pumpAndSettle();

    final result = find.byKey(
      const ValueKey<String>('settings-search-result-sys-connection'),
    );
    expect(result, findsOneWidget);
    await tester.tap(result);
    await tester.pumpAndSettle();

    expect(
      tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex,
      3,
    );
    expect(SettingsSearchShortcut.instance.activeDestinationIndex, 3);
  });
}
