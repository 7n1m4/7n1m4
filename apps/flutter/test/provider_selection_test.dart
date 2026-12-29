// SPDX-License-Identifier: MIT

// Provider selection parity: the screen reads and writes the daemon-owned
// `settings/chat-provider` section through settings.get/settings.set. The
// client holds only transient UI state; no selection is stored locally.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_screen.dart';

import 'support/fakes.dart';

class _SelectionClient extends FakeChatClient {
  final List<({String action, Map<String, dynamic>? payload})> calls =
      <({String action, Map<String, dynamic>? payload})>[];
  late final RpcReply Function(String action, Map<String, dynamic>? payload) handler;
  Map<String, dynamic>? saved;
  Completer<RpcReply>? heldOpenAi;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));
    if (action == 'providers.models' &&
        payload?['providerId'] == 'p-openai' && heldOpenAi != null) {
      return heldOpenAi!.future;
    }
    return handler(action, payload);
  }

  @override
  Future<bool> settingsSet(String section, Map<String, dynamic> settings) async {
    calls.add((
      action: 'settings.set',
      payload: <String, dynamic>{'section': section, 'settings': settings},
    ));
    saved?.addAll(<String, dynamic>{'section': section, ...settings});
    final reply = handler('settings.set', <String, dynamic>{
      'section': section,
      'settings': settings,
    });
    final data = reply.data;
    return reply.ok && data is Map<String, dynamic> && data['ok'] == true;
  }

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    calls.add((action: 'settings.get', payload: <String, dynamic>{'section': section}));
    final reply = handler('settings.get', <String, dynamic>{'section': section});
    final data = reply.data;
    if (data is Map<String, dynamic> && data['settings'] is Map<String, dynamic>) {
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
      payload: <String, dynamic>{
        'id': id,
        'name': name,
        'document': document,
      },
    ));
    final reply = handler(
      'cards.update',
      <String, dynamic>{'id': id, 'name': name, 'document': document},
    );
    if (!reply.ok) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'cards.update failed',
      );
    }
    return CardWriteResult(id: id, name: name ?? '', updated: true);
  }
}

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);

Future<_SelectionClient> _pump(
  tester, {
  required Map<String, dynamic> active,
  List<Map<String, dynamic>>? providers,
  String? rejectedFamily,
  Map<String, dynamic>? saved,
  Map<String, dynamic>? cardDocument,
  String? activeCardId,
  bool failCardsUpdate = false,
}) async {
  final client = _SelectionClient();
  client.saved = saved;
  addTearDown(client.dispose);
  client.handler = (action, payload) {
    if (action == 'providers.list') {
      return _ok(action, <String, dynamic>{
        'providers': providers ?? <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'retired',
            'kind': 'anthropic',
            'enabled': true,
            'instanceId': 'old',
            'isPrimary': true,
          },
          <String, dynamic>{
            'id': 'retired',
            'kind': 'local-server',
            'enabled': true,
          },
          <String, dynamic>{
            'id': 'Gemini',
            'kind': 'open-ai-compatible',
            'enabled': true,
          },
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
      final isCards = payload?['section'] == 'cards';
      return _ok(action, <String, dynamic>{
        'section': payload?['section'],
        'settings': isCards
            ? <String, dynamic>{'activeCardId': activeCardId ?? ''}
            : active,
      });
    }
    if (action == 'settings.set') {
      if (rejectedFamily != null &&
          payload?['settings']['activeProvider'] == rejectedFamily) {
        return _ok(action, <String, dynamic>{'ok': false});
      }
      saved?.addAll(payload ?? const <String, dynamic>{});
      return _ok(action, <String, dynamic>{'ok': true});
    }
    if (action == 'cards.get') {
      return _ok(action, <String, dynamic>{
        'card': payload?['id'] == activeCardId ? cardDocument : null,
      });
    }
    if (action == 'cards.update') {
      if (failCardsUpdate) {
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(code: 'boom', message: 'cards.update failed'),
        );
      }
      return _ok(action, <String, dynamic>{'updated': true});
    }
    if (action == 'providers.models') {
      if (rejectedFamily != null && payload?['providerId'] == rejectedFamily) {
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(code: 'rpc_bad_payload', message: 'provider unavailable'),
        );
      }
      return _ok(action, <String, dynamic>{
        'providerId': payload?['providerId'],
        'models': <Map<String, dynamic>>[
          <String, dynamic>{'id': 'picked-model'},
        ],
      });
    }
    return _ok(action, <String, dynamic>{});
  };
  await tester.pumpWidget(
    MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
  );
  await tester.pumpAndSettle();
  return client;
}

void main() {
  testWidgets('saved active provider/model is read from the daemon', (tester) async {
    final client = await _pump(
      tester,
      active: <String, dynamic>{
        'activeProvider': 'p-router',
        'activeModel': 'claude-3',
      },
    );
    final read = client.calls.firstWhere((c) => c.action == 'settings.get');
    expect(read.payload, <String, dynamic>{'section': 'chat-provider'});
    expect(find.text('Active chat provider'), findsOneWidget);
    expect(find.text('p-router'), findsWidgets);
    expect(find.text('claude-3'), findsOneWidget);

    for (final provider in ['retired', 'Gemini', 'p-router:missing', 'p-router:', 'p-router:p-router:work']) {
      await tester.pumpWidget(const SizedBox.shrink());
      final stale = await _pump(
        tester,
        active: {'activeProvider': provider, 'activeModel': 'claude-3'},
      );
      expect(find.text('$provider (unavailable)'), findsWidgets);
      expect(stale.calls.where((c) => c.action == 'providers.models'), isEmpty);
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Use for chat')).onPressed,
        isNull,
      );
      expect(stale.calls.where((c) => c.action == 'settings.set'), isEmpty);
    }
  });

  testWidgets('Use for chat writes the selection through settings.set', (tester) async {
    final saved = <String, dynamic>{};
    final client = await _pump(
      tester,
      active: const <String, dynamic>{},
      saved: saved,
    );

    // Invoke the screen's actual dropdown and button callbacks: overlay hit
    // testing is unreliable for off-screen widgets in the headless tester.
    // The definition dropdown is absent (registry empty), so the provider
    // dropdown is the first mounted one; pick by item value, not position.
    DropdownButtonFormField<String> providerDropdown() =>
        tester.widgetList<DropdownButtonFormField<String>>(
          find.byType(DropdownButtonFormField<String>),
        ).firstWhere(
          (d) => d.decoration.labelText == 'Provider for chat',
        );
    providerDropdown().onChanged!('p-router');
    await tester.pumpAndSettle();
    final button = tester.widget<FilledButton>(
      find.widgetWithText(FilledButton, 'Use for chat'),
    );
    button.onPressed!();
    await tester.pumpAndSettle();

    final write = client.calls.lastWhere((c) => c.action == 'settings.set');
    expect(write.payload!['section'], 'chat-provider');
    final settings = write.payload!['settings'] as Map<String, dynamic>;
    expect(settings['activeProvider'], 'p-router');
    expect(saved['section'], 'chat-provider');
  });

  DropdownButton<String> providerMenu(WidgetTester tester) {
    final field = tester
        .widgetList<DropdownButtonFormField<String>>(
          find.byType(DropdownButtonFormField<String>),
        )
        .singleWhere((d) => d.decoration.labelText == 'Provider for chat');
    return tester.widget<DropdownButton<String>>(
      find.descendant(
        of: find.byWidget(field),
        matching: find.byType(DropdownButton<String>),
      ),
    );
  }

  testWidgets('a failed bare family needs an explicit default choice', (tester) async {
    // providers.list omits the retired primary, not the usable default or sibling.
    const row = {'id': 'openai', 'kind': 'open-ai-compatible', 'enabled': true};
    final client = await _pump(
      tester,
      active: {'activeProvider': 'openai', 'activeModel': 'old'},
      providers: [row, {...row, 'instanceId': 'work'}],
      rejectedFamily: 'openai',
    );
    Iterable<dynamic> probes() => client.calls
        .where((call) => call.action == 'providers.models')
        .map((call) => call.payload?['providerId']);
    final use = find.widgetWithText(FilledButton, 'Use for chat');
    expect(probes(), ['openai']);
    expect(providerMenu(tester).value, 'openai');
    expect(find.text('The daemon could not complete the request.'), findsOneWidget);
    expect(client.calls.where((call) => call.action == 'settings.set'), isEmpty);
    tester.widget<FilledButton>(use).onPressed!();
    await tester.pumpAndSettle();
    expect(find.text('Could not save the active chat provider.'), findsOneWidget);
    expect(find.textContaining('Chat provider:'), findsNothing);
    expect(client.calls.where((call) => call.action == 'cards.update'), isEmpty);

    final menu = providerMenu(tester);
    expect(menu.items!.where((item) => item.enabled).map((item) => item.value),
        containsAll(['openai:*', 'openai:work']));
    menu.onChanged!('openai:*');
    await tester.pumpAndSettle();
    expect(probes(), ['openai', 'openai:*']);
    expect(find.text('The daemon could not complete the request.'), findsNothing);
    tester.widget<FilledButton>(use).onPressed!();
    await tester.pumpAndSettle();
    expect(client.calls.where((call) => call.action == 'settings.set')
        .map((call) => call.payload?['settings']), [
      {'activeProvider': 'openai', 'activeModel': 'old'},
      {'activeProvider': 'openai:*', 'activeModel': ''},
    ]);
    expect(find.text('Chat provider: openai:*'), findsOneWidget);
  });

  testWidgets('chat keeps an exact colon-qualified instance without repeating its family', (
    tester,
  ) async {
    const row = {'id': 'openai', 'kind': 'open-ai-compatible', 'enabled': true};
    final client = await _pump(
      tester,
      active: {'activeProvider': 'openai:team:eu', 'activeModel': 'chosen'},
      providers: [
        {...row, 'instanceId': 'team:eu'},
        {...row, 'instanceId': 'team'},
        {...row, 'instanceId': 'openai:team:eu'},
        {...row, 'instanceId': '*'},
        {...row, 'id': 'Gemini', 'instanceId': 'team:eu'},
      ],
    );
    final menu = providerMenu(tester);
    expect(menu.value, 'openai:team:eu');
    expect(menu.items!.map((item) => item.value),
        unorderedEquals([null, 'openai:team:eu', 'openai:team']));
    expect(client.calls.where((call) => call.action == 'providers.models').single.payload,
        {'providerId': 'openai:team:eu'});
    tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Use for chat'))
        .onPressed!();
    await tester.pumpAndSettle();
    final write = client.calls.singleWhere((call) => call.action == 'settings.set');
    expect(write.payload!['settings'], {
      'activeProvider': 'openai:team:eu',
      'activeModel': 'chosen',
    });
  });

  testWidgets('model dropdown for the active provider comes from providers.models',
      (tester) async {
    final client = await _pump(
      tester,
      active: <String, dynamic>{'activeProvider': 'p-openai', 'activeModel': 'picked-model'},
    );
    final modelsCall = client.calls.firstWhere((c) => c.action == 'providers.models');
    expect(modelsCall.payload, <String, dynamic>{'providerId': 'p-openai'});
    expect(find.text('picked-model'), findsWidgets);
  });

  testWidgets('saved active model unavailable from providers.models stays selectable', (
    tester,
  ) async {
    await _pump(
      tester,
      active: <String, dynamic>{
        'activeProvider': 'p-router',
        'activeModel': 'claude-3',
      },
    );

    final modelField = tester
        .widgetList<DropdownButtonFormField<String>>(
          find.byType(DropdownButtonFormField<String>),
        )
        .firstWhere((d) => d.decoration.labelText == 'Model for chat');
    final dropdown = tester.widget<DropdownButton<String>>(
      find.descendant(
        of: find.byWidget(modelField),
        matching: find.byType(DropdownButton<String>),
      ),
    );
    expect(dropdown.value, 'claude-3');
    expect(
      dropdown.items!.map((item) => item.value),
      [null, 'claude-3', 'picked-model'],
    );
  });

  testWidgets('provider switch refreshes selected model from new provider', (
    tester,
  ) async {
    final client = await _pump(tester, active: const <String, dynamic>{});
    client.heldOpenAi = Completer<RpcReply>()
      ..complete(_ok('providers.models', <String, dynamic>{
        'providerId': 'p-openai',
        'models': <Map<String, dynamic>>[
          <String, dynamic>{'id': 'model-a'},
        ],
      }));
    DropdownButtonFormField<String> field(String label) => tester
        .widgetList<DropdownButtonFormField<String>>(
          find.byType(DropdownButtonFormField<String>),
        )
        .firstWhere((d) => d.decoration.labelText == label);

    DropdownButton<String> modelDropdown() => tester.widget<DropdownButton<String>>(
      find.descendant(
        of: find.byWidget(field('Model for chat')),
        matching: find.byType(DropdownButton<String>),
      ),
    );
    field('Provider for chat').onChanged!('p-openai');
    await tester.pumpAndSettle();
    expect(modelDropdown().items!.map((item) => item.value), [null, 'model-a']);
    field('Model for chat').onChanged!('model-a');
    await tester.pump();
    expect(modelDropdown().value, 'model-a');

    field('Provider for chat').onChanged!('p-router');
    await tester.pumpAndSettle();

    expect(
      client.calls
          .where((c) => c.action == 'providers.models')
          .map((c) => c.payload?['providerId']),
      containsAllInOrder(<String>['p-openai', 'p-router']),
    );
    final models = modelDropdown();
    expect(models.value, isNull);
    expect(models.items!.map((item) => item.value), [null, 'picked-model']);
    field('Model for chat').onChanged!('picked-model');
    await tester.pumpAndSettle();
    expect(modelDropdown().value, 'picked-model');
  });

  testWidgets('a late model failure cannot replace the selected provider result', (
    tester,
  ) async {
    final client = await _pump(tester, active: {});
    final held = client.heldOpenAi = Completer<RpcReply>();
    DropdownButtonFormField<String> field(String label) => tester
        .widgetList<DropdownButtonFormField<String>>(
          find.byType(DropdownButtonFormField<String>),
        )
        .firstWhere((d) => d.decoration.labelText == label);
    field('Provider for chat').onChanged!('p-openai');
    await tester.pump();
    field('Provider for chat').onChanged!('p-router');
    await tester.pumpAndSettle();
    held.complete(const RpcReply(
      action: 'providers.models',
      ok: false,
      error: RpcError(code: 'rpc_bad_payload', message: 'failed'),
    ));
    await tester.pumpAndSettle();
    expect(find.text('The daemon could not complete the request.'), findsNothing);
    final models = find.ancestor(
      of: find.text('Model for chat'),
      matching: find.byType(DropdownButtonFormField<String>),
    );
    await Scrollable.ensureVisible(tester.element(models), alignment: 0.5);
    await tester.pumpAndSettle();
    await tester.tap(models);
    await tester.pumpAndSettle();
    expect(find.text('picked-model'), findsWidgets);
  });

  Future<_SelectionClient> pickAndSave(
    WidgetTester tester, {
    Map<String, dynamic>? cardDocument,
    String? activeCardId,
    bool failCardsUpdate = false,
  }) async {
    final client = await _pump(
      tester,
      active: const <String, dynamic>{},
      cardDocument: cardDocument,
      activeCardId: activeCardId,
      failCardsUpdate: failCardsUpdate,
    );
    tester
        .widgetList<DropdownButtonFormField<String>>(
          find.byType(DropdownButtonFormField<String>),
        )
        .firstWhere((d) => d.decoration.labelText == 'Provider for chat')
        .onChanged!('p-router');
    await tester.pumpAndSettle();
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Use for chat'))
        .onPressed!();
    await tester.pumpAndSettle();
    return client;
  }

  testWidgets(
      'Use for chat also stamps modules.consciousness on the active card',
      (tester) async {
    final client = await pickAndSave(
      tester,
      activeCardId: 'card-1',
      cardDocument: <String, dynamic>{
        'name': 'Mira',
        'extensions': <String, dynamic>{
          'airi': <String, dynamic>{
            'modules': <String, dynamic>{
              'displayModelId': 'vrm-1',
              'consciousness': <String, dynamic>{
                'provider': 'old',
                'model': 'old-model',
                'moduleConfigs': <String, dynamic>{'temperature': 0.7},
              },
            },
          },
        },
      },
    );

    final settingsWrite = client.calls
        .lastWhere((c) => c.action == 'settings.set');
    expect(settingsWrite.payload!['section'], 'chat-provider');
    expect(
      (settingsWrite.payload!['settings']
          as Map<String, dynamic>)['activeProvider'],
      'p-router',
    );

    final cardWrite = client.calls
        .lastWhere((c) => c.action == 'cards.update');
    expect(cardWrite.payload!['id'], 'card-1');
    expect(cardWrite.payload!['name'], isNull);
    final doc = cardWrite.payload!['document'] as Map<String, dynamic>;
    expect(doc['name'], 'Mira');
    final modules = (((doc['extensions'] as Map<String, dynamic>)['airi']
        as Map<String, dynamic>)['modules'] as Map<String, dynamic>);
    expect(modules['displayModelId'], 'vrm-1');
    final consciousness = modules['consciousness'] as Map<String, dynamic>;
    expect(consciousness['provider'], 'p-router');
    expect(consciousness['model'], '');
    expect(
      consciousness['moduleConfigs'],
      <String, dynamic>{'temperature': 0.7},
    );
    expect(find.textContaining('Chat provider: p-router'), findsOneWidget);
  });

  testWidgets('card write failure is fail-soft: settings save still succeeds',
      (tester) async {
    final client = await pickAndSave(
      tester,
      activeCardId: 'card-1',
      failCardsUpdate: true,
      cardDocument: <String, dynamic>{'name': 'Mira'},
    );

    expect(
      client.calls.any((c) => c.action == 'settings.set'),
      isTrue,
    );
    expect(
      client.calls.any((c) => c.action == 'cards.update'),
      isTrue,
    );
    expect(find.textContaining('Chat provider: p-router'), findsOneWidget);
    expect(find.text('Could not save the active chat provider.'), findsNothing);
  });
}
