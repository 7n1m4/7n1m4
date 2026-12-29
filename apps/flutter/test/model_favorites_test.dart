// SPDX-License-Identifier: MIT

// Model favorites parity: the providers screen loads/saves/deletes entries in
// the daemon-owned `settings/model-favorites` section through
// settingsGet/settingsSet. Records stay opaque (serverWebSearch/options are
// preserved verbatim); deletes tombstone both `provider::model` and legacy
// `provider:model` keys. A malformed or failed daemon leg is fail-soft: the
// screen lists empty instead of error-spamming, and a failed save surfaces an
// error without crashing the screen.

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_screen.dart';

import 'support/fakes.dart';

class _FavoritesClient extends FakeChatClient {
  final List<({String action, Map<String, dynamic>? payload})> calls =
      <({String action, Map<String, dynamic>? payload})>[];
  late final RpcReply Function(String action, Map<String, dynamic>? payload)
  handler;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));
    return handler(action, payload);
  }

  @override
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> settings,
  ) async {
    calls.add((
      action: 'settings.set',
      payload: <String, dynamic>{'section': section, 'settings': settings},
    ));
    final reply = handler('settings.set', <String, dynamic>{
      'section': section,
      'settings': settings,
    });
    final data = reply.data;
    return reply.ok && data is Map<String, dynamic> && data['ok'] == true;
  }

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    calls.add((
      action: 'settings.get',
      payload: <String, dynamic>{'section': section},
    ));
    final reply = handler('settings.get', <String, dynamic>{
      'section': section,
    });
    final data = reply.data;
    if (data is Map<String, dynamic> &&
        data['settings'] is Map<String, dynamic>) {
      return data['settings'] as Map<String, dynamic>;
    }
    return <String, dynamic>{};
  }

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    calls.add((action: 'cards.get', payload: <String, dynamic>{'id': id}));
    final reply = handler('cards.get', <String, dynamic>{'id': id});
    final data = reply.data;
    if (data is Map<String, dynamic> && data['card'] is Map<String, dynamic>) {
      return data['card'] as Map<String, dynamic>;
    }
    return null;
  }

  @override
  Future<CardWriteResult> cardsUpdate({
    required String id,
    required String? name,
    required Map<String, dynamic> document,
  }) async {
    calls.add((
      action: 'cards.update',
      payload: <String, dynamic>{'id': id, 'name': name, 'document': document},
    ));
    return CardWriteResult(id: id, name: name ?? '', updated: true);
  }
}

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);

Future<_FavoritesClient> _pump(
  WidgetTester tester, {
  required Map<String, dynamic> active,
  Map<String, dynamic>? favoritesBlob,
  bool failFavoritesWrite = false,
  bool throwOnFavoritesGet = false,
}) async {
  final client = _FavoritesClient();
  addTearDown(client.dispose);
  client.handler = (action, payload) {
    if (action == 'providers.list') {
      return _ok(action, <String, dynamic>{
        'providers': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'p-openai',
            'kind': 'open-ai-compatible',
            'model': 'gpt',
            'enabled': true,
          },
          <String, dynamic>{
            'id': 'p-router',
            'kind': 'open-ai-compatible',
            'model': 'claude',
            'enabled': true,
          },
        ],
      });
    }
    if (action == 'settings.get') {
      final section = payload?['section'];
      if (section == 'model-favorites' && throwOnFavoritesGet) {
        throw const DaemonClientException(
          kind: DaemonFailureKind.notConnected,
          message: 'favorites unavailable',
        );
      }
      return _ok(action, <String, dynamic>{
        'section': section,
        'settings': section == 'model-favorites'
            ? (favoritesBlob ?? const <String, dynamic>{})
            : section == 'cards'
            ? const <String, dynamic>{'activeCardId': ''}
            : active,
      });
    }
    if (action == 'settings.set') {
      if (payload?['section'] == 'model-favorites' && failFavoritesWrite) {
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(
            code: 'boom',
            message: 'favorites write failed',
          ),
        );
      }
      return _ok(action, <String, dynamic>{'ok': true});
    }
    if (action == 'providers.models') {
      return _ok(action, <String, dynamic>{
        'providerId': payload?['providerId'],
        'models': <Map<String, dynamic>>[
          <String, dynamic>{'id': 'picked-model'},
        ],
      });
    }
    return _ok(action, <String, dynamic>{});
  };
  tester.view.physicalSize = const Size(1200, 2400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: ProvidersScreen(client: client)),
    ),
  );
  await tester.pumpAndSettle();
  return client;
}

Map<String, dynamic> _favWrite(_FavoritesClient client) =>
    client.calls
            .lastWhere(
              (c) =>
                  c.action == 'settings.set' &&
                  c.payload?['section'] == 'model-favorites',
            )
            .payload!['settings']!
        as Map<String, dynamic>;

void main() {
  testWidgets('load renders the favorites list from the daemon section', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      active: const <String, dynamic>{},
      favoritesBlob: <String, dynamic>{
        'favorites': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'fav-1',
            'name': 'OpenAI (gpt-4o)',
            'provider': 'p-openai',
            'model': 'gpt-4o',
            'serverWebSearch': true,
            'options': <String, dynamic>{'temperature': 0.7},
          },
        ],
        'deletedKeys': <String>[],
      },
    );
    expect(
      client.calls.any(
        (c) =>
            c.action == 'settings.get' &&
            c.payload?['section'] == 'model-favorites',
      ),
      isTrue,
    );
    expect(find.text('Favorite models'), findsOneWidget);
    expect(find.text('OpenAI (gpt-4o)'), findsOneWidget);
    expect(find.text('p-openai · gpt-4o'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('malformed favorites payload is fail-soft empty', (tester) async {
    await _pump(
      tester,
      active: const <String, dynamic>{},
      favoritesBlob: <String, dynamic>{
        'favorites': 'not-a-list',
        'deletedKeys': 42,
      },
    );
    expect(find.text('No favorite models yet'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('daemon failure reading favorites does not crash the screen', (
    tester,
  ) async {
    await _pump(
      tester,
      active: const <String, dynamic>{},
      throwOnFavoritesGet: true,
    );
    expect(find.text('Favorite models'), findsOneWidget);
    expect(find.text('No favorite models yet'), findsOneWidget);
    // The providers list still rendered despite the failed favorites leg.
    expect(find.text('Active chat provider'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('save current selection writes the expected favorite payload', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      active: <String, dynamic>{
        'activeProvider': 'p-router',
        'activeModel': 'claude-3',
      },
      favoritesBlob: <String, dynamic>{
        'favorites': <Map<String, dynamic>>[],
        'deletedKeys': <String>[
          'p-router::claude-3',
          'p-router:claude-3',
        ],
      },
    );
    final button = tester.widget<OutlinedButton>(
      find.byKey(const Key('save-current-favorite')),
    );
    button.onPressed!();
    await tester.pumpAndSettle();

    final settings = _favWrite(client);
    final favorites = settings['favorites']! as List<dynamic>;
    expect(favorites, hasLength(1));
    final record = favorites.single as Map<String, dynamic>;
    expect(record['provider'], 'p-router');
    expect(record['model'], 'claude-3');
    // TS shape: "<Provider> (<model>)" with the model short name after '/'.
    expect(record['name'], 'p-router (claude-3)');
    expect(record['id'], isNotEmpty);
    // Saving re-favorites the pair: its tombstones are dropped.
    expect(settings['deletedKeys'], isEmpty);
    expect(find.textContaining('Favorite saved: p-router'), findsOneWidget);
  });

  testWidgets('saving an existing favorite preserves opaque fields verbatim', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      active: <String, dynamic>{
        'activeProvider': 'p-openai',
        'activeModel': 'gpt-4o',
      },
      favoritesBlob: <String, dynamic>{
        'favorites': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'fav-1',
            'name': 'Custom name',
            'provider': 'p-openai',
            'model': 'gpt-4o',
            'serverWebSearch': true,
            'options': <String, dynamic>{'temperature': 0.5},
          },
        ],
        'deletedKeys': <String>[],
      },
    );
    tester
        .widget<OutlinedButton>(find.byKey(const Key('save-current-favorite')))
        .onPressed!();
    await tester.pumpAndSettle();

    final favorites = _favWrite(client)['favorites']! as List<dynamic>;
    expect(favorites, hasLength(1));
    final record = favorites.single as Map<String, dynamic>;
    expect(record['id'], 'fav-1');
    expect(record['serverWebSearch'], isTrue);
    expect(record['options'], <String, dynamic>{'temperature': 0.5});
  });

  testWidgets('delete writes tombstones in both forms, deduped', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      active: const <String, dynamic>{},
      favoritesBlob: <String, dynamic>{
        'favorites': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'fav-1',
            'name': 'OpenAI (gpt-4o)',
            'provider': 'p-openai',
            'model': 'gpt-4o',
          },
        ],
        // One tombstone form already present: delete must not duplicate it.
        'deletedKeys': <String>['p-openai::gpt-4o'],
      },
    );
    final deleteButton = tester.widget<TextButton>(
      find.byKey(const Key('delete-favorite-fav-1')),
    );
    deleteButton.onPressed!();
    await tester.pumpAndSettle();

    final settings = _favWrite(client);
    expect(settings['favorites'], isEmpty);
    expect(
      settings['deletedKeys'],
      containsAll(<String>['p-openai::gpt-4o', 'p-openai:gpt-4o']),
    );
    expect(
      (settings['deletedKeys']! as List<dynamic>).where(
        (key) => key == 'p-openai::gpt-4o',
      ),
      hasLength(1),
    );
    expect(find.text('No favorite models yet'), findsOneWidget);
  });

  testWidgets('daemon failure on save surfaces an error and keeps the screen', (
    tester,
  ) async {
    await _pump(
      tester,
      active: <String, dynamic>{
        'activeProvider': 'p-router',
        'activeModel': 'claude-3',
      },
      failFavoritesWrite: true,
    );
    tester
        .widget<OutlinedButton>(find.byKey(const Key('save-current-favorite')))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(find.text('Could not save the favorite.'), findsOneWidget);
    expect(find.text('Favorite models'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('tapping a favorite stages it for Use for chat', (tester) async {
    final client = await _pump(
      tester,
      active: const <String, dynamic>{},
      favoritesBlob: <String, dynamic>{
        'favorites': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'fav-1',
            'name': 'Router (claude-3)',
            'provider': 'p-router',
            'model': 'claude-3',
          },
        ],
        'deletedKeys': <String>[],
      },
    );
    await tester.tap(find.byKey(const Key('favorite-fav-1')));
    await tester.pumpAndSettle();
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Use for chat'))
        .onPressed!();
    await tester.pumpAndSettle();

    final selectionWrite = client.calls.lastWhere(
      (c) =>
          c.action == 'settings.set' &&
          c.payload?['section'] == 'chat-provider',
    );
    final settings =
        selectionWrite.payload!['settings']! as Map<String, dynamic>;
    expect(settings['activeProvider'], 'p-router');
    expect(settings['activeModel'], 'claude-3');
    expect(find.textContaining('Chat provider: p-router'), findsOneWidget);
  });

  testWidgets('removing one favorite preserves the other after reload', (
    tester,
  ) async {
    final firstClient = await _pump(
      tester,
      active: const <String, dynamic>{},
      favoritesBlob: <String, dynamic>{
        'favorites': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'fav-a',
            'name': 'OpenAI (gpt-4o)',
            'provider': 'p-openai',
            'model': 'gpt-4o',
          },
          <String, dynamic>{
            'id': 'fav-b',
            'name': 'Router (claude-3)',
            'provider': 'p-router:missing',
            'model': 'claude-3',
          },
        ],
        'deletedKeys': <String>[],
      },
    );
    tester
        .widget<TextButton>(find.byKey(const Key('delete-favorite-fav-a')))
        .onPressed!();
    await tester.pumpAndSettle();

    // Capture the persisted blob the delete wrote (this is the "daemon" state
    // the reload below reads back).
    final persisted = _favWrite(firstClient);
    final remaining = persisted['favorites']! as List<dynamic>;
    expect(remaining, hasLength(1));
    expect(
      (remaining.single as Map<String, dynamic>)['id'],
      'fav-b',
    );
    expect(persisted['deletedKeys'], contains('p-openai::gpt-4o'));
    expect(remaining.single['provider'], 'p-router:missing');
    final stale = tester.widget<ListTile>(find.byKey(const Key('favorite-fav-b')));
    expect(stale.onTap, isNull);
    expect(firstClient.calls.where((c) => c.action == 'providers.models'), isEmpty);
    expect(find.text('Router (claude-3)'), findsOneWidget);
    expect(find.text('OpenAI (gpt-4o)'), findsNothing);

    // Reload: pump a fresh screen seeded with the persisted blob.
    await _pump(
      tester,
      active: const <String, dynamic>{},
      favoritesBlob: persisted,
    );
    expect(find.text('Router (claude-3)'), findsOneWidget);
    expect(find.text('p-router:missing · claude-3'), findsOneWidget);
    expect(find.text('OpenAI (gpt-4o)'), findsNothing);
    expect(find.text('p-openai · gpt-4o'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('saving same favorite again after reload does not duplicate', (
    tester,
  ) async {
    final active = <String, dynamic>{
      'activeProvider': 'p-openai',
      'activeModel': 'gpt-4o',
    };
    final firstClient = await _pump(
      tester,
      active: active,
      favoritesBlob: <String, dynamic>{
        'favorites': <Map<String, dynamic>>[],
        'deletedKeys': <String>[],
      },
    );
    tester
        .widget<OutlinedButton>(find.byKey(const Key('save-current-favorite')))
        .onPressed!();
    await tester.pumpAndSettle();

    // Reload seeded with the blob the first save persisted, then save again.
    await tester.pumpWidget(const SizedBox.shrink());
    final secondClient = await _pump(
      tester,
      active: active,
      favoritesBlob: _favWrite(firstClient),
    );
    tester
        .widget<OutlinedButton>(find.byKey(const Key('save-current-favorite')))
        .onPressed!();
    await tester.pumpAndSettle();

    final favorites =
        _favWrite(secondClient)['favorites']! as List<dynamic>;
    expect(favorites, hasLength(1));
  });
}
