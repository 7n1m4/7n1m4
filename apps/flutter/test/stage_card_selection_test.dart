// SPDX-License-Identifier: MIT

// The stage destination must receive a card id loaded from the daemon and
// refresh that choice when the user returns to the tab. No native renderer is
// involved: cards here name no display model, so the assertions stay on the
// card id actually handed to StageScreen and on the cards.get read behind it.

import 'dart:convert';
import 'dart:async';
import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/legacy/captions/stage_caption_overlay.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_scene_manager.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';

import 'support/fakes.dart';

class _DeferredReply implements Exception {
  const _DeferredReply(this.future);
  final Future<RpcReply> future;
}

class _CardClient extends FakeChatClient {
  List<Map<String, dynamic>> cards;
  final List<String> getIds = <String>[];
  int listCalls = 0;
  int updateCalls = 0;
  bool listFails = false;
  bool paginated = false;
  List<Map<String, dynamic>> secondPageCards = <Map<String, dynamic>>[];
  bool secondPageFails = false;
  final List<Object?> listCursors = <Object?>[];

  _CardClient(this.cards);
  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    final handler = onCall;
    if (handler != null) {
      try {
        return handler(action, payload);
      } on _DeferredReply catch (deferred) {
        return await deferred.future;
      }
    }
    switch (action) {
      case 'cards.list':
        listCalls++;
        listCursors.add(payload?['cursor']);
        if (listFails) {
          throw const DaemonClientException(
            kind: DaemonFailureKind.rpc,
            message: 'cards.list unavailable',
          );
        }
        if (paginated) {
          if (payload?['cursor'] != null) {
            if (secondPageFails) {
              throw const DaemonClientException(
                kind: DaemonFailureKind.rpc,
                message: 'cards.list page 2 unavailable',
              );
            }
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{
                'cards': secondPageCards,
                'truncated': false,
              },
            );
          }
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'cards': cards,
              'truncated': true,
              'cursor': const <String, dynamic>{
                'updatedAt': 100,
                'rowId': 9,
              },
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
        final found = <Map<String, dynamic>>[
          ...cards,
          if (paginated) ...secondPageCards,
        ].where((card) => card['id'] == id);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'card': found.isEmpty ? null : found.first},
        );
      case 'cards.update':
        updateCalls++;
        final id = payload?['id'] as String? ?? '';
        final document = payload?['document'];
        if (document is Map<String, dynamic>) {
          final index = cards.indexWhere((card) => card['id'] == id);
          if (index >= 0) cards[index] = document;
        }
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'id': id,
            'name':
                document is Map<String, dynamic> && document['name'] is String
                ? document['name']
                : '',
            'updated': true,
          },
        );
      case 'settings.get':
        if (handler != null) {
          try {
            return handler(action, payload);
          } on _DeferredReply catch (deferred) {
            return await deferred.future;
          }
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      default:
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    }
  }
}

Map<String, dynamic> _card(String id) => <String, dynamic>{
  'id': id,
  'name': 'Card $id',
};

Future<void> _pumpShell(
  WidgetTester tester,
  _CardClient client, {
  Directory? sceneStorageDirectory,
  SceneStorageDirectoryProvider? sceneStorageDirectoryProvider,
  SceneLibraryLoader? sceneLibraryLoader,
}) async {
  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: NavigationShell(
        client: client,
        sceneStorageDirectory: sceneStorageDirectory,
        sceneStorageDirectoryProvider: sceneStorageDirectoryProvider,
        sceneLibraryLoader:
            sceneLibraryLoader ?? ((store) => tester.runAsync(store.load)),
      ),
    ),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 1));
}

Future<void> _openStage(WidgetTester tester) async {
  await tester.tap(find.text('Stage'));
  await tester.pumpAndSettle();
}

Future<void> _leaveStage(WidgetTester tester) async {
  await tester.tap(find.text('Control'));
  await tester.pumpAndSettle();
}

/// A card document carrying the Vue per-card backdrop field.
Map<String, dynamic> _cardWithBackground(String id, String backgroundId) =>
    <String, dynamic>{
      ..._card(id),
      'extensions': <String, dynamic>{
        'airi': <String, dynamic>{
          'modules': <String, dynamic>{'activeBackgroundId': backgroundId},
        },
      },
    };

/// A Vue-shaped card whose only backdrop record is `active_state`, under the
/// CCv3 `data.extensions` envelope.
Map<String, dynamic> _cardWithActiveStateBackground(
  String id,
  String backgroundId,
) => <String, dynamic>{
  ..._card(id),
  'data': <String, dynamic>{
    'extensions': <String, dynamic>{
      'airi': <String, dynamic>{
        'active_state': <String, dynamic>{'activeBackgroundId': backgroundId},
      },
    },
  },
};

/// A card with independent values in both extension mirrors, so the write
/// test proves it writes both locations without dropping neighbouring state.
Map<String, dynamic> _cardWithMirroredExtensionState(String id) =>
    <String, dynamic>{
      ..._card(id),
      'extensions': <String, dynamic>{
        'airi': <String, dynamic>{
          'modules': <String, dynamic>{'displayModelId': 'root-model'},
          'active_state': <String, dynamic>{
            'displayModelId': 'root-model',
            'active_expressions': <String, dynamic>{'Happy': 1},
          },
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

void main() {
  late Directory temp;

  setUp(() async {
    // NavigationShell mounts SpeechPlaygroundScreen, whose production ports
    // construct RecordMicInput -> AudioRecorder (fires `create` on the record
    // channel from its constructor) and an audioplayers-backed TTS sink
    // (listens on the global events channel). Mock both so unhandled
    // MissingPluginExceptions cannot land after tearDown.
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
    temp = await Directory.systemTemp.createTemp('stage-card-selection-test-');
  });

  tearDown(() async {
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  testWidgets('no cards means no selected id and the no-model placeholder', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(stage.cardId, isNull);
    expect(client.getIds, isEmpty);
    expect(find.text('No display model'), findsOneWidget);
    expect(find.text('No card'), findsOneWidget);
  });

  testWidgets('one imported card is selected and read through cards.get', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(stage.cardId, 'card-1');
    expect(client.getIds, contains('card-1'));
  });

  testWidgets('returning to the tab refreshes the card list and selection', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-1',
    );
    final callsAfterFirstVisit = client.listCalls;

    await _leaveStage(tester);
    client.cards = <Map<String, dynamic>>[_card('card-2')];
    await _openStage(tester);

    expect(client.listCalls, greaterThan(callsAfterFirstVisit));
    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(stage.cardId, 'card-2');
    expect(client.getIds, contains('card-2'));
  });

  testWidgets('a selected card removed during refresh clears the selection', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);
    await _leaveStage(tester);
    client.cards = <Map<String, dynamic>>[];
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      isNull,
    );
  });

  testWidgets('a cards.list failure keeps the placeholder and reports it', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')])
      ..listFails = true;
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(stage.cardId, isNull);
    expect(find.textContaining('cards.list unavailable'), findsOneWidget);
    expect(find.text('No display model'), findsOneWidget);
  });

  testWidgets('the user can choose "No card" explicitly', (tester) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    await tester.tap(find.byType(DropdownButton<String?>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('No card').last);
    await tester.pumpAndSettle();

    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(stage.cardId, isNull);
    expect(find.text('No display model'), findsOneWidget);
  });

  testWidgets('an explicit "No card" survives returning to the tab', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')]);
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    await tester.tap(find.byType(DropdownButton<String?>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('No card').last);
    await tester.pumpAndSettle();

    await _leaveStage(tester);
    client.cards = <Map<String, dynamic>>[_card('card-1'), _card('card-2')];
    await _openStage(tester);

    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(stage.cardId, isNull);
    expect(find.text('No display model'), findsOneWidget);
  });

  testWidgets('the stage pauses its ticker when the tab is hidden', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).paused,
      isFalse,
    );
    await _leaveStage(tester);
    final stageContext = tester.element(
      find.byType(StageScreen, skipOffstage: false),
    );
    expect(TickerMode.valuesOf(stageContext).enabled, isFalse);
  });

  testWidgets('the stage uses the active scene for the selected card', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')]);
    addTearDown(client.dispose);
    final store = StageSceneStore(storageDirectory: temp);
    final entry = await tester.runAsync(() => store.add(tint: '#123456'));
    await tester.runAsync(() => store.activate(entry!.id, cardId: 'card-1'));

    final loaded = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) async {
        await tester.runAsync(store.load);
        loaded.complete();
      },
    );
    await loaded.future;
    await tester.pump();
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFF123456,
    );
  });

  testWidgets('daemon caption settings reach the stage', (tester) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')]);
    addTearDown(client.dispose);
    client.onCall = (action, payload) {
      if (action == 'settings.get' && payload?['section'] == 'captions') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{
              'enabled': false,
              'fontSize': 150,
              'opacity': 20,
              'docking': 'top',
            },
          },
        );
      }
      final found = client.cards.where((card) => card['id'] == payload?['id']);
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'card': found.isEmpty ? null : found.first,
          'cards': client.cards,
        },
      );
    };

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(stage.captionStyle?.enabled, isFalse);
    expect(stage.captionStyle?.scale, 1.5);
    expect(stage.captionStyle?.alpha, closeTo(0.2, 1e-9));
    expect(stage.captionStyle?.docking, StageCaptionDocking.top);
    expect(find.byType(StageCaptionOverlay), findsNothing);
  });

  testWidgets('caption settings are refreshed when re-entering the stage', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    var captured = <String, dynamic>{'docking': 'bottom'};
    client.onCall = (action, payload) {
      if (action == 'settings.get' && payload?['section'] == 'captions') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'settings': captured},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);
    captured = <String, dynamic>{'docking': 'top', 'enabled': true};
    await _leaveStage(tester);
    await _openStage(tester);

    expect(
      tester
          .widget<StageScreen>(find.byType(StageScreen))
          .captionStyle
          ?.docking,
      StageCaptionDocking.top,
    );
  });

  testWidgets('captions stay hidden when settings.get fails', (tester) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    client.onCall = (action, payload) {
      if (action == 'settings.get') {
        throw const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'settings unavailable',
        );
      }
      if (action == 'cards.get') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'card': null},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    final style = tester
        .widget<StageScreen>(find.byType(StageScreen))
        .captionStyle;
    expect(style?.docking, StageCaptionDocking.none);
    expect(style?.isVisible, isFalse);
  });

  testWidgets('a stale caption settings reply cannot overwrite a newer read', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    final stale = Completer<RpcReply>();
    var readCount = 0;
    client.onCall = (action, payload) {
      if (action == 'settings.get' && payload?['section'] == 'captions') {
        readCount++;
        if (readCount == 1) throw _DeferredReply(stale.future);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{'docking': 'top', 'enabled': true},
          },
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _leaveStage(tester);
    await _openStage(tester);
    stale.complete(
      const RpcReply(
        action: 'settings.get',
        ok: true,
        data: <String, dynamic>{
          'settings': <String, dynamic>{'docking': 'bottom', 'enabled': true},
        },
      ),
    );
    await tester.pump();
    await tester.pump();

    expect(
      tester
          .widget<StageScreen>(find.byType(StageScreen))
          .captionStyle
          ?.docking,
      StageCaptionDocking.top,
    );
  });

  testWidgets('late card detail cannot replace active model', (tester) async {
    final client = _CardClient(<Map<String, dynamic>>[
      _card('card-a'),
      _card('card-b'),
    ]);
    addTearDown(client.dispose);
    final lateA = Completer<RpcReply>();
    client.onCall = (action, payload) {
      if (action == 'cards.get' && payload?['id'] == 'card-a') {
        throw _DeferredReply(lateA.future);
      }
      if (action == 'cards.get') {
        final found = client.cards.where((c) => c['id'] == payload?['id']);
        return RpcReply(action: action, ok: true, data: <String, dynamic>{
          'card': found.isEmpty ? null : found.first,
        });
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{
        'cards': client.cards,
        'truncated': false,
      });
    };

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    // The pending model read keeps its progress indicator animating.
    await tester.tap(find.text('Stage'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
    await tester.pump();
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-a',
    );
    expect(
      find.descendant(
        of: find.byType(StageScreen),
        matching: find.byType(CircularProgressIndicator),
      ),
      findsOneWidget,
    );

    await tester.tap(find.byType(DropdownButton<String?>));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
    await tester.tap(find.text('Card card-b').last);
    await tester.pumpAndSettle();
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-b',
    );

    expect(find.text('No display model'), findsOneWidget);
    // A stale response would replace B's placeholder with an asset error.
    lateA.complete(RpcReply(action: 'cards.get', ok: true, data: <String, dynamic>{
      'card': <String, dynamic>{
        ..._card('card-a'),
        'extensions': <String, dynamic>{
          'airi': <String, dynamic>{'vrm': <String, dynamic>{'file': ''}},
        },
      },
    }));
    await tester.pump();
    await tester.pump();

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-b',
    );
    expect(find.text('No display model'), findsOneWidget);
  });

  testWidgets('the scene library is loaded at startup', (tester) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    final payload = jsonEncode(<String, dynamic>{
      'entries': <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 'bg-1',
          'kind': 'tint',
          'tint': 0xFF345678,
          'label': 'Tint',
        },
      ],
      'activeId': 'bg-1',
    });
    File('${temp.path}/scenes.json').writeAsStringSync(payload);

    final loaded = Completer<Object?>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) async {
        final pending = tester.runAsync(store.load);
        await pending;
        loaded.complete();
      },
    );
    await loaded.future;
    await tester.pump();
    await _openStage(tester);
    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(
      stage.background,
      isA<StageBackground>()
          .having(
            (background) => background.kind,
            'kind',
            StageBackgroundKind.tint,
          )
          .having((background) => background.tint, 'tint', 0xFF345678),
    );
  });

  testWidgets('the scene library loads without a directory override', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    File('${temp.path}/scenes.json').writeAsStringSync(
      jsonEncode(<String, dynamic>{
        'entries': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'bg-1',
            'kind': 'tint',
            'tint': 0xFF123456,
            'label': 'Tint',
          },
        ],
        'activeId': 'bg-1',
      }),
    );

    final loaded = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectoryProvider: () async => temp,
      sceneLibraryLoader: (store) async {
        await tester.runAsync(store.load);
        loaded.complete();
      },
    );
    await loaded.future;
    await tester.pump();
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background!.tint,
      0xFF123456,
    );
  });

  testWidgets('a scene lookup failure is surfaced in the stage', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);

    await tester.pumpWidget(
      MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: NavigationShell(
          client: client,
          sceneStorageDirectoryProvider: () async {
            throw const FileSystemException('no application support');
          },
          sceneLibraryLoader: (store) => tester.runAsync(store.load),
        ),
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 1));
    await _openStage(tester);

    expect(find.textContaining('no application support'), findsOneWidget);
  });

  testWidgets('a scene load failure is surfaced in the stage', (tester) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    final loaded = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) async {
        loaded.complete();
        throw const StageSceneException(
          'load-failed',
          'The scene library could not be read (FormatException).',
        );
      },
    );
    await loaded.future;
    await tester.pump();
    await _openStage(tester);

    expect(
      find.textContaining('The scene library could not be read'),
      findsOneWidget,
    );
  });

  testWidgets('changing the injected directory reloads the scene store', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[]);
    addTearDown(client.dispose);
    final other = Directory.systemTemp.createTempSync('stage-scenes-other-');
    addTearDown(() => other.deleteSync(recursive: true));
    for (final entry in <MapEntry<Directory, int>>[
      MapEntry<Directory, int>(temp, 0xFF111111),
      MapEntry<Directory, int>(other, 0xFF222222),
    ]) {
      File('${entry.key.path}/scenes.json').writeAsStringSync(
        jsonEncode(<String, dynamic>{
          'entries': <Map<String, dynamic>>[
            <String, dynamic>{
              'id': 'bg-1',
              'kind': 'tint',
              'tint': entry.value,
              'label': 'Tint',
            },
          ],
          'activeId': 'bg-1',
        }),
      );
    }

    final initialLoaded = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) async {
        await tester.runAsync(store.load);
        initialLoaded.complete();
      },
    );
    await initialLoaded.future;
    await tester.pump();
    await _openStage(tester);
    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background!.tint,
      0xFF111111,
    );

    final switched = Completer<void>();
    await tester.pumpWidget(
      MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: NavigationShell(
          client: client,
          sceneStorageDirectory: other,
          sceneLibraryLoader: (store) async {
            await tester.runAsync(store.load);
            switched.complete();
          },
        ),
      ),
    );
    await switched.future;
    await tester.pump();

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background!.tint,
      0xFF222222,
    );
  });

  testWidgets('settings/cards activeCardId restores the selected card', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[
      _card('card-1'),
      _card('card-2'),
    ]);
    addTearDown(client.dispose);
    client.settingsToLoad = <String, dynamic>{'activeCardId': 'card-2'};

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-2',
    );
  });
  testWidgets('persisted card on page 2 is selected after draining pages', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')])
      ..paginated = true
      ..secondPageCards = <Map<String, dynamic>>[_card('card-2')];
    addTearDown(client.dispose);
    client.settingsToLoad = <String, dynamic>{'activeCardId': 'card-2'};

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).cardId,
      'card-2',
    );
    expect(client.listCalls, greaterThanOrEqualTo(2));
    expect(
      client.listCursors.any(
        (cursor) =>
            cursor is Map &&
            cursor['updatedAt'] == 100 &&
            cursor['rowId'] == 9,
      ),
      isTrue,
    );
  });

  testWidgets('a page-2 cards.list failure reports the card error', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')])
      ..paginated = true
      ..secondPageFails = true;
    addTearDown(client.dispose);

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    final stage = tester.widget<StageScreen>(find.byType(StageScreen));
    expect(stage.cardId, isNull);
    expect(find.textContaining('cards.list page 2 unavailable'), findsOneWidget);
  });

  testWidgets('an empty settings/cards activeCardId means no card', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[_card('card-1')]);
    addTearDown(client.dispose);
    client.settingsToLoad = <String, dynamic>{'activeCardId': ''};

    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);

    expect(tester.widget<StageScreen>(find.byType(StageScreen)).cardId, isNull);
  });

  testWidgets('a persisted card supersedes a previous no-card selection', (
    tester,
  ) async {
    final client = _CardClient([_card('card-1'), _card('card-2')]);
    addTearDown(client.dispose);
    client.settingsToLoad = {'activeCardId': ''};
    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);
    expect(tester.widget<StageScreen>(find.byType(StageScreen)).cardId, isNull);
    await _leaveStage(tester);
    client.settingsToLoad = {'activeCardId': 'card-2'};
    await _openStage(tester);
    expect(tester.widget<StageScreen>(find.byType(StageScreen)).cardId, 'card-2');
  });

  testWidgets('a card document restores its per-card backdrop', (tester) async {
    final store = StageSceneStore(storageDirectory: temp);
    await tester.runAsync(() => store.add(tint: '#654321'));
    final entry = store.entries.last;
    await tester.runAsync(() => store.activate(entry.id, cardId: 'card-1'));
    // The card document, not the client-local activeByCard, is the seed.
    await tester.runAsync(() => store.deactivate(cardId: 'card-1'));
    final client = _CardClient(<Map<String, dynamic>>[
      _cardWithBackground('card-1', entry.id),
    ]);
    addTearDown(client.dispose);

    final loaded = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) async {
        await tester.runAsync(store.load);
        loaded.complete();
      },
    );
    await loaded.future;
    await tester.pumpAndSettle();
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFF654321,
    );
  });

  testWidgets('adding a tint preserves a daemon-only selection without a card write', (
    tester,
  ) async {
    final seed = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => seed.add(tint: '#654321')))!;
    final client = _CardClient([_cardWithBackground('card-1', entry.id)]);
    addTearDown(client.dispose);
    final loaded = Completer<StageSceneStore>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) async {
        await tester.runAsync(store.load);
        loaded.complete(store);
      },
    );
    final store = await loaded.future;
    await _openStage(tester);
    await tester.tap(find.byTooltip('Manage scenes'));
    await tester.pumpAndSettle();
    expect(store.activeForCard('card-1'), entry.id);
    final addTint = find.ancestor(
      of: find.text('Add tint'),
      matching: find.bySubtype<FilledButton>(),
    );
    await tester.tap(addTint);
    // The store writes through to disk before notifying the shell.
    for (var i = 0; i < 40; i++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 10)),
      );
      await tester.pump();
      if (tester.widget<FilledButton>(addTint).onPressed != null) break;
    }
    expect(tester.widget<FilledButton>(addTint).onPressed, isNotNull);
    expect(find.text('Tint #171717'), findsOneWidget);
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(store.activeForCard('card-1'), entry.id);
    expect(client.updateCalls, 0);
    expect(tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint, 0xFF654321);
  });

  testWidgets('a Vue active_state-only card restores its per-card backdrop', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => store.add(tint: '#ABCDEF')))!;
    final client = _CardClient(<Map<String, dynamic>>[
      _cardWithActiveStateBackground('card-1', entry.id),
    ]);
    addTearDown(client.dispose);

    final loaded = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) async {
        await tester.runAsync(store.load);
        loaded.complete();
      },
    );
    await loaded.future;
    await tester.pumpAndSettle();
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFFABCDEF,
    );
  });

  test('card writes read the canonical active_state field', () {
    expect(
      readCardActiveField(
        _cardWithActiveStateBackground('card-1', 'bg-state'),
        'activeBackgroundId',
      ),
      'bg-state',
    );
  });
  test('a card write mirrors modules and active_state', () {
    // ROOT CAUSE: Flutter's card write only updated `modules`, leaving Vue's
    // canonical `active_state` stale in both the root and nested card mirrors.
    final written = withCardActiveField(
      _cardWithMirroredExtensionState('card-1'),
      'activeBackgroundId',
      'bg-from-flutter',
    );
    final rootAiri =
        (written['extensions'] as Map<String, dynamic>)['airi']
            as Map<String, dynamic>;
    final nestedAiri =
        ((written['data'] as Map<String, dynamic>)['extensions']
                as Map<String, dynamic>)['airi']
            as Map<String, dynamic>;
    for (final airi in <Map<String, dynamic>>[rootAiri, nestedAiri]) {
      expect(
        (airi['modules'] as Map<String, dynamic>)['activeBackgroundId'],
        'bg-from-flutter',
      );
      expect(
        (airi['active_state'] as Map<String, dynamic>)['activeBackgroundId'],
        'bg-from-flutter',
      );
    }
    expect(
      (rootAiri['modules'] as Map<String, dynamic>)['displayModelId'],
      'root-model',
    );
    expect(
      (rootAiri['active_state'] as Map<String, dynamic>)['active_expressions'],
      <String, dynamic>{'Happy': 1},
    );
    expect(rootAiri['unrelatedRoot'], 'keep');
    expect(
      ((nestedAiri['modules'] as Map<String, dynamic>)['consciousness']
          as Map<String, dynamic>)['provider'],
      'kept',
    );
    expect((written['data'] as Map<String, dynamic>)['spec'], 'chara_card_v3');
  });
  testWidgets('an unknown card backdrop id leaves local selection alone', (
    tester,
  ) async {
    final client = _CardClient(<Map<String, dynamic>>[
      _cardWithBackground('card-1', 'builtin:does-not-exist'),
    ]);
    addTearDown(client.dispose);
    final store = StageSceneStore(storageDirectory: temp);
    await tester.runAsync(() => store.add(tint: '#123456'));
    await tester.runAsync(
      () => store.activate(store.entries.last.id, cardId: 'card-1'),
    );

    final loaded = Completer<void>();
    await _pumpShell(
      tester,
      client,
      sceneStorageDirectory: temp,
      sceneLibraryLoader: (store) async {
        await tester.runAsync(store.load);
        loaded.complete();
      },
    );
    await loaded.future;
    await tester.pump();
    await _openStage(tester);

    expect(
      tester.widget<StageScreen>(find.byType(StageScreen)).background?.tint,
      0xFF123456,
    );
  });

  testWidgets('choosing another card persists activeCardId', (tester) async {
    final client = _CardClient(<Map<String, dynamic>>[
      _card('card-1'),
      _card('card-2'),
    ]);
    addTearDown(client.dispose);
    final writes = <Map<String, dynamic>>[];
    client.onSet = (section, settings) {
      if (section == 'cards') writes.add(settings);
    };
    await _pumpShell(tester, client, sceneStorageDirectory: temp);
    await _openStage(tester);
    await tester.tap(find.byType(DropdownButton<String?>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Card card-2').last);
    await tester.pumpAndSettle();
    await tester.pump(const Duration(milliseconds: 1));

    expect(
      writes,
      contains(
        allOf(
          containsPair('activeCardId', 'card-2'),
          isA<Map<String, dynamic>>(),
        ),
      ),
    );
  });
}
