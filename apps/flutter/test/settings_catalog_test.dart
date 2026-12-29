// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/legacy/settings/settings_catalog.dart';
import 'package:anima_control/features/settings/settings_screen.dart';

import 'support/fakes.dart';

class _HydrationClient extends FakeChatClient {
  _HydrationClient({required this.runtimeData, required this.failProviders, this.throwOnCall = false});

  final Map<String, dynamic> runtimeData;
  final bool failProviders;
  final bool throwOnCall;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (throwOnCall) throw const DaemonClientException(kind: DaemonFailureKind.notConnected, message: 'offline');
    if (action == 'providers.list') {
      if (failProviders) {
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(code: 'unavailable', message: 'providers unavailable'),
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'providers': <Map<String, dynamic>>[
            <String, dynamic>{
              'id': 'openai',
              'kind': 'open-ai-compatible',
              'model': 'gpt-test',
              'baseUrl': 'https://example.invalid',
              'enabled': true,
              'updatedAt': 1,
            },
          ],
        },
      );
    }
    if (action == 'runtime.status') {
      return RpcReply(action: action, ok: true, data: runtimeData);
    }
    return super.call(action, payload: payload);
  }
}

void main() {
  test('curated topology matches the canonical root-to-area ordering', () {
    expect(
      settingsCatalogTopology.orderedChildren('hub').map((node) => node.id).toList(),
      <String>[
        'area-card',
        'area-models',
        'area-memory',
        'area-modules',
        'area-providers',
        'area-sessions',
        'area-data',
        'area-system',
        'area-stage',
      ],
    );
    expect(resolveSettingsPath(settingsCatalogTopology, 'missing'), <String>['hub']);
    expect(resolveSettingsPath(settingsCatalogTopology, 'sys-general'), <String>['hub', 'area-system', 'sys-general']);
    expect(settingsCatalogTopology.orderedChildren('area-modules').map((node) => node.label).toList(), isNot(contains('Artistry (Deprecated)')));
  });

  test('nested category keeps visible siblings ordered and excludes hidden destination', () {
    final children = settingsCatalogTopology.orderedChildren('area-modules').toList();
    expect(children.map((node) => node.id).toList(), <String>['mod-audio-llm', 'mod-dating-sim']);
    expect(children.map((node) => node.label).toList(), <String>['Audio & LLM', 'Dating Sim']);
    expect(children.every((node) => node.visible), isTrue);
    final hidden = settingsCatalogTopology.nodesById['mod-artistry']!;
    expect(hidden.visible, isFalse);
    expect(children.map((node) => node.id), isNot(contains('mod-artistry')));
  });

  test('topology nodes carry curated search keywords', () {
    expect(settingsCatalogTopology.nodesById['area-card']!.keywords, contains('persona'));
    expect(settingsCatalogTopology.nodesById['sys-connection']!.keywords, contains('websocket'));
  });

  testWidgets('catalog-driven hub renders all visible top-level areas', (tester) async {
    tester.view.physicalSize = const Size(1200, 2400);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final client = FakeChatClient();
    addTearDown(client.dispose);

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: SettingsScreen(client: client, onOpenConnections: () {})),
    ));
    await tester.pumpAndSettle();

    final visible = settingsCatalogTopology.orderedChildren('hub').where((n) => n.visible).toList();
    expect(visible.map((n) => n.label), containsAll(<String>['AIRI Card Editor','System Preferences','Sessions']));
    for (final node in visible.take(7)) {
      expect(find.byWidgetPredicate((w) => w is Text && w.data == node.label, skipOffstage: false), findsOneWidget);
    }
    expect(find.text('Artistry (Deprecated)'), findsNothing);
  });

  testWidgets('provider-backed settings hydrate from daemon reads and fall back cleanly', (tester) async {
    tester.view.physicalSize = const Size(1200, 2400);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final connected = _HydrationClient(
      runtimeData: <String, dynamic>{
        'app': 'anima-daemon',
        'version': 'test-version',
        'pid': 42,
        'uptimeSeconds': 9,
        'protocol': 'test-protocol',
      },
      failProviders: false,
    );
    addTearDown(connected.dispose);

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: SettingsScreen(client: connected, onOpenConnections: () {})),
    ));
    await tester.pumpAndSettle();

    expect(find.text('Runtime: anima-daemon test-version'), findsOneWidget);
    expect(find.text('Providers: 1 enabled'), findsOneWidget);

    await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));

    final disconnected = _HydrationClient(
      runtimeData: const <String, dynamic>{},
      throwOnCall: true,
      failProviders: true,
    );
    addTearDown(disconnected.dispose);

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: SettingsScreen(client: disconnected, onOpenConnections: () {})),
    ));
    await tester.pumpAndSettle();

    expect(find.text('Runtime: unavailable'), findsOneWidget);
    expect(find.text('Providers: unavailable'), findsOneWidget);
    expect(find.text('Settings').first, findsOneWidget);
    expect(find.text('AIRI Card Editor'), findsOneWidget);
  });
}