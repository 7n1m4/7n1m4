// SPDX-License-Identifier: MIT

// Lines 90-92 of home_screen.dart: tapping the "Dating sim" tile pushes
// DatingScreen(client: client). These tests drive that navigation
// end-to-end with fake dating_sim.* RPC replies and verify the pushed
// screen renders the persisted scene, that a choice advances and persists
// the turn, that get/narrative failures render honestly without leaks,
// and that popping returns to Home (which can navigate again).

import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/dating_sim/dating_screen.dart';
import 'package:anima_control/features/home/home_screen.dart';

import '../support/fakes.dart';

const DaemonStatus _connectedStatus = DaemonStatus(
  state: DaemonConnectionState.connected,
  host: 'gateway.local',
  attempt: 1,
  core: CoreStatus(
    app: 'anima',
    version: '1.2.3',
    coreAvailable: true,
    storeAvailable: true,
    storeHealth: 'ok',
    protocol: 'v1',
    sessionCount: 3,
    messageCount: 9,
  ),
);

class _HomeClient extends FakeChatClient {
  _HomeClient(DaemonStatus status) : _status = status {
    onCall = _handle;
  }

  final DaemonStatus _status;
  bool _disposed = false;

  String stateJson = '';
  Object? getError;
  bool narrativeFails = false;
  DatingNarrative next = const DatingNarrative(
    subtitle: 'Next scene',
    choices: <String>['Stay', 'Leave'],
    providerId: 'p1',
    model: 'm1',
  );

  final List<Map<String, dynamic>?> getPayloads =
      <Map<String, dynamic>?>[];
  final List<Map<String, dynamic>?> narrativePayloads =
      <Map<String, dynamic>?>[];
  final List<String> setCharacterIds = <String>[];
  final List<String> setPayloads = <String>[];

  @override
  DaemonStatus get snapshot => _status;

  RpcReply _handle(String action, Map<String, dynamic>? payload) {
    switch (action) {
      case 'settings.get':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': payload?['section'] == 'cards'
                ? const <String, dynamic>{'activeCardId': 'char-1'}
                : const <String, dynamic>{},
          },
        );
      case 'dating_sim.get':
        getPayloads.add(payload);
        final error = getError;
        if (error != null) throw error;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'state_json': stateJson},
        );
      case 'dating_sim.generate_narrative':
        narrativePayloads.add(payload);
        if (narrativeFails) {
          return RpcReply(
            action: action,
            ok: false,
            error: const RpcError(
              code: 'rpc_bad_payload',
              message: 'daemon refused secretly at wss://user:pw@host/x',
            ),
          );
        }
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'subtitle': next.subtitle,
            'choices': next.choices,
            'providerId': next.providerId,
            'model': next.model,
          },
        );
      case 'dating_sim.set':
        setCharacterIds.add(payload?['character_id'] as String);
        setPayloads.add(payload?['state_json'] as String);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'ok': true},
        );
      default:
        throw StateError('unexpected action: $action');
    }
  }

  @override
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    super.dispose();
  }
}

class _DeferredHomeClient extends _HomeClient {
  _DeferredHomeClient(super.status);

  final Completer<String> getCompleter = Completer<String>();
  final List<String> getCharacterIds = <String>[];

  @override
  Future<String> datingSimGet(String characterId) {
    getCharacterIds.add(characterId);
    return getCompleter.future;
  }
}

Future<void> _pumpHome(WidgetTester tester, DaemonClient client) async {
  addTearDown(() => (client as _HomeClient).dispose());
  await tester.pumpWidget(
    MaterialApp(home: Scaffold(body: HomeScreen(client: client))),
  );
  await tester.pump();
}

Future<void> _tapDatingTile(WidgetTester tester) async {
  await tester.ensureVisible(find.widgetWithText(ListTile, 'Dating sim'));
  await tester.pump();
  await tester.tap(find.widgetWithText(ListTile, 'Dating sim'));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 600));
  await tester.pump();
}

Future<void> _popToHome(WidgetTester tester) async {
  await tester.pageBack();
  await tester.pumpAndSettle();
}

String _sceneJson({
  String transcriptLine = 'Opening line',
  List<String> choices = const <String>['Approach', 'Wait'],
}) =>
    jsonEncode(<String, dynamic>{
      'characterId': 'char-1',
      'universeId': 'uni-1',
      'mood': 30,
      'intimacy': 42.5,
      'transcript': <String>[transcriptLine],
      'subtitle': transcriptLine,
      'choices': choices,
    });

void main() {
  testWidgets('tile shows title, subtitle and icons before navigation',
      (tester) async {
    final client = _HomeClient(_connectedStatus);

    await _pumpHome(tester, client);

    expect(find.byType(HomeScreen), findsOneWidget);
    expect(find.text('Daemon health'), findsOneWidget);
    expect(find.text('anima 1.2.3'), findsOneWidget);
    expect(find.text('gateway.local'), findsOneWidget);

    final tile = find.widgetWithText(ListTile, 'Dating sim');
    expect(tile, findsOneWidget);
    expect(find.text('dating sim'), findsNothing);
    expect(
      find.descendant(
        of: tile,
        matching: find.text('Continue the current scene'),
      ),
      findsOneWidget,
    );
    expect(
      find.descendant(of: tile, matching: find.byIcon(Icons.favorite_outline)),
      findsOneWidget,
    );
    expect(
      find.descendant(of: tile, matching: find.byIcon(Icons.chevron_right)),
      findsOneWidget,
    );
    expect(
      tester.widget<ListTile>(tile).onTap,
      isNotNull,
      reason: 'the tile must be tappable to push DatingScreen',
    );
    expect(client.getPayloads, isEmpty,
        reason: 'no dating RPC before the tile is tapped');
  });

  testWidgets(
      'tapping the tile pushes DatingScreen with the same client, '
      'renders persisted scene, and back returns to Home', (tester) async {
    final client = _HomeClient(_connectedStatus)..stateJson = _sceneJson();

    await _pumpHome(tester, client);
    await _tapDatingTile(tester);

    expect(find.byType(DatingScreen), findsOneWidget);
    expect(
      tester.widget<DatingScreen>(find.byType(DatingScreen)).client,
      same(client),
    );
    // Home is now offstage underneath the pushed route.
    expect(find.byType(HomeScreen), findsNothing);
    expect(find.byType(HomeScreen, skipOffstage: false), findsOneWidget);

    expect(client.getPayloads, hasLength(1));
    expect(
      client.getPayloads.single,
      <String, dynamic>{'character_id': 'char-1'},
    );
    expect(find.text('Opening line'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Approach'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Wait'), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(find.textContaining('Loading dating sim state'), findsNothing);
    expect(client.narrativePayloads, isEmpty);
    expect(tester.takeException(), isNull);

    await _popToHome(tester);

    expect(find.byType(DatingScreen), findsNothing);
    expect(find.byType(HomeScreen), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Dating sim'), findsOneWidget);
    expect(find.text('anima 1.2.3'), findsOneWidget);
  });

  testWidgets('choice on the pushed screen generates the next turn '
      'and persists it', (tester) async {
    final client = _HomeClient(_connectedStatus)..stateJson = _sceneJson();

    await _pumpHome(tester, client);
    await _tapDatingTile(tester);
    expect(find.widgetWithText(FilledButton, 'Approach'), findsOneWidget);

    await tester.tap(find.widgetWithText(FilledButton, 'Approach'));
    await tester.pumpAndSettle();

    expect(client.narrativePayloads, hasLength(1));
    final sent = client.narrativePayloads.single!;
    expect(sent['characterId'], 'char-1');
    expect(sent['universeId'], 'uni-1');
    expect(sent['mood'], 30.0);
    expect(sent['intimacy'], 42.5);
    expect((sent['context'] as String).contains('Opening line'), isTrue);
    expect((sent['context'] as String).contains('Approach'), isTrue);

    expect(find.text('Next scene'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Stay'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Leave'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Approach'), findsNothing);

    expect(client.setCharacterIds, <String>['char-1']);
    expect(client.setPayloads, hasLength(1));
    final persisted =
        jsonDecode(client.setPayloads.single) as Map<String, dynamic>;
    expect(persisted['subtitle'], 'Next scene');
    expect(persisted['choices'], <String>['Stay', 'Leave']);
    expect(persisted['mood'], 30.0);
    expect(persisted['intimacy'], 42.5);
    expect(
      persisted['transcript'],
      <String>['Opening line', 'Approach', 'Next scene'],
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets('empty dating state pushed from Home renders honestly',
      (tester) async {
    final client = _HomeClient(_connectedStatus);

    await _pumpHome(tester, client);
    await _tapDatingTile(tester);

    expect(find.byType(DatingScreen), findsOneWidget);
    expect(
      find.text('No dating sim transcript yet.'),
      findsOneWidget,
    );
    expect(
      find.text('Start a scene from chat to begin here.'),
      findsOneWidget,
    );
    expect(find.byType(FilledButton), findsNothing);
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(tester.takeException(), isNull);

    await _popToHome(tester);
    expect(find.byType(HomeScreen), findsOneWidget);
  });

  testWidgets('failed dating_sim.get pushed from Home renders the empty '
      'state without leaking the error', (tester) async {
    final client = _HomeClient(_connectedStatus)
      ..getError = const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: 'down secretly token=abc123',
      );

    await _pumpHome(tester, client);
    await _tapDatingTile(tester);

    expect(find.byType(DatingScreen), findsOneWidget);
    expect(find.text('No dating sim transcript yet.'), findsOneWidget);
    expect(find.byType(FilledButton), findsNothing);
    expect(find.textContaining('token=abc123'), findsNothing);
    expect(find.textContaining('DaemonClientException'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('narrative error reply on the pushed screen shows '
      'unavailable, no invented choices, and never leaks the secret',
      (tester) async {
    final client = _HomeClient(_connectedStatus)
      ..stateJson = _sceneJson(choices: const <String>['Approach'])
      ..narrativeFails = true;

    await _pumpHome(tester, client);
    await _tapDatingTile(tester);
    await tester.tap(find.widgetWithText(FilledButton, 'Approach'));
    await tester.pumpAndSettle();

    expect(client.narrativePayloads, hasLength(1));
    expect(find.textContaining('Narrative unavailable'), findsOneWidget);
    expect(find.textContaining('daemon refused secretly'), findsNothing);
    expect(find.textContaining('token=abc123'), findsNothing);
    expect(find.textContaining('user:pw@host'), findsNothing);
    expect(find.text('Next scene'), findsNothing);
    expect(find.widgetWithText(FilledButton, 'Stay'), findsNothing);
    expect(find.widgetWithText(FilledButton, 'Leave'), findsNothing);
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(tester.takeException(), isNull);

    // The tapped choice is still persisted fail-soft after the error.
    expect(client.setPayloads, hasLength(1));
    final persisted =
        jsonDecode(client.setPayloads.single) as Map<String, dynamic>;
    expect(persisted['transcript'], contains('Approach'));
  });

  testWidgets('push shows loading state while dating_sim.get is pending, '
      'then renders the scene', (tester) async {
    final client = _DeferredHomeClient(_connectedStatus);

    await _pumpHome(tester, client);
    await tester.ensureVisible(find.widgetWithText(ListTile, 'Dating sim'));
    await tester.pump();
    await tester.tap(find.widgetWithText(ListTile, 'Dating sim'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 350));
    await tester.pump();

    expect(find.byType(DatingScreen), findsOneWidget);
    expect(client.getCharacterIds, <String>['char-1']);
    expect(
      find.descendant(
        of: find.byType(DatingScreen),
        matching: find.byType(CircularProgressIndicator),
      ),
      findsOneWidget,
    );
    expect(find.text('Loading dating sim state...'), findsOneWidget);
    expect(find.text('Opening line'), findsNothing);

    client.getCompleter.complete(_sceneJson());
    await tester.pump();
    await tester.pump();

    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(find.textContaining('Loading dating sim state'), findsNothing);
    expect(find.text('Opening line'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Approach'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('tile can be tapped again after popping back, and the '
      'second push reflects the updated daemon state', (tester) async {
    final client = _HomeClient(_connectedStatus)..stateJson = _sceneJson();

    await _pumpHome(tester, client);
    await _tapDatingTile(tester);
    expect(find.text('Opening line'), findsOneWidget);
    expect(client.getPayloads, hasLength(1));

    await _popToHome(tester);
    expect(find.byType(HomeScreen), findsOneWidget);

    client.stateJson = _sceneJson(
      transcriptLine: 'Second opening',
      choices: const <String>['Wave'],
    );
    await _tapDatingTile(tester);

    expect(find.byType(DatingScreen), findsOneWidget);
    expect(
      tester.widget<DatingScreen>(find.byType(DatingScreen)).client,
      same(client),
    );
    expect(client.getPayloads, hasLength(2));
    expect(find.text('Second opening'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Wave'), findsOneWidget);
    expect(find.text('Opening line'), findsNothing);
    expect(tester.takeException(), isNull);

    await _popToHome(tester);
    expect(find.byType(HomeScreen), findsOneWidget);
    expect(find.byType(DatingScreen), findsNothing);
  });
}
