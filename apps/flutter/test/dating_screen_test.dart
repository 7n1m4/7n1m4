// SPDX-License-Identifier: MIT

// The dating screen is a narrative consumer only: get renders daemon state,
// a choice tap sends one bounded-context generate_narrative and persists the
// turn, and an error reply shows unavailable with no invented choices.

import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/dating_sim/dating_screen.dart';

import 'support/fakes.dart';

class _DatingClient extends FakeChatClient {
  _DatingClient() {
    settingsToLoad = const <String, dynamic>{'activeCardId': 'char-1'};
  }

  String stateJson = '';
  Object? getError;
  Object? narrativeError;
  DatingNarrative next = const DatingNarrative(
    subtitle: 'Next scene',
    choices: <String>['Stay', 'Leave'],
    providerId: 'p1',
    model: 'm1',
  );
  final List<Map<String, dynamic>> narrativePayloads = <Map<String, dynamic>>[];
  final List<String> setPayloads = <String>[];
  final List<String> getCharacterIds = <String>[];
  final List<String> setCharacterIds = <String>[];

  @override
  Future<String> datingSimGet(String characterId) async {
    getCharacterIds.add(characterId);
    final e = getError;
    if (e != null) throw e;
    return stateJson;
  }

  @override
  Future<DatingNarrative> datingSimGenerateNarrative({
    String? characterId,
    String? universeId,
    required String context,
    double? mood,
    double? intimacy,
  }) async {
    narrativePayloads.add(<String, dynamic>{
      'characterId': characterId,
      'universeId': universeId,
      'context': context,
      'mood': mood,
      'intimacy': intimacy,
    });
    final e = narrativeError;
    if (e != null) throw e;
    return next;
  }

  @override
  Future<bool> datingSimSet(String characterId, String stateJson) async {
    setCharacterIds.add(characterId);
    setPayloads.add(stateJson);
    return true;
  }
}

Widget _host(DaemonClient client) =>
    MaterialApp(home: DatingScreen(client: client));

void main() {
  testWidgets('get renders subtitle, choices and persisted mood/intimacy', (
    tester,
  ) async {
    final client = _DatingClient()
      ..stateJson = jsonEncode(<String, dynamic>{
        'characterId': 'char-1',
        'universeId': 'uni-1',
        'mood': 30,
        'intimacy': 42,
        'transcript': <String>['Opening line'],
        'subtitle': 'Opening line',
        'choices': <String>['Approach', 'Wait'],
      });

    await tester.pumpWidget(_host(client));
    await tester.pump();

    expect(find.text('Opening line'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Approach'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Wait'), findsOneWidget);
    expect(client.narrativePayloads, isEmpty);
  });

  testWidgets('choice tap sends bounded context, renders next turn, persists', (
    tester,
  ) async {
    final client = _DatingClient()
      ..stateJson = jsonEncode(<String, dynamic>{
        'characterId': 'char-1',
        'mood': 30,
        'intimacy': 42.5,
        'transcript': <String>['Opening line'],
        'subtitle': 'Opening line',
        'choices': <String>['Approach'],
      });

    await tester.pumpWidget(_host(client));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Approach'));
    await tester.pump();
    await tester.pump();

    expect(client.narrativePayloads, hasLength(1));
    final sent = client.narrativePayloads.single;
    expect(sent['characterId'], 'char-1');
    expect(sent['mood'], 30.0);
    expect(sent['intimacy'], 42.5);
    expect((sent['context'] as String).contains('Approach'), isTrue);
    expect(
      utf8.encode(sent['context'] as String).length,
      lessThanOrEqualTo(8192),
    );

    expect(find.text('Next scene'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Stay'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Leave'), findsOneWidget);

    expect(client.setCharacterIds, <String>['char-1']);
    expect(client.setPayloads, hasLength(1));
    final persisted =
        jsonDecode(client.setPayloads.single) as Map<String, dynamic>;
    expect(persisted['subtitle'], 'Next scene');
    expect(persisted['transcript'], contains('Approach'));
  });

  testWidgets('successive choices retain mood and history', (tester) async {
    final client = _DatingClient()
      ..stateJson = jsonEncode(<String, dynamic>{
        'characterId': 'char-1',
        'mood': 30,
        'intimacy': 42.5,
        'transcript': <String>['Opening line'],
        'subtitle': 'Opening line',
        'choices': <String>['Approach'],
      });

    await tester.pumpWidget(_host(client));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Approach'));
    await tester.pump();
    await tester.pump();
    client.next = const DatingNarrative(
      subtitle: 'Third scene',
      choices: <String>['Wave'],
      providerId: 'p1',
      model: 'm1',
    );
    await tester.tap(find.widgetWithText(FilledButton, 'Stay'));
    await tester.pump();
    await tester.pump();

    expect(client.narrativePayloads, hasLength(2));
    final second = client.narrativePayloads[1];
    expect(second['mood'], 30.0);
    expect(second['intimacy'], 42.5);
    expect(
      second['context'],
      'Opening line\nApproach\nNext scene\nStay',
    );
    expect(find.text('Third scene'), findsOneWidget);
    final persisted =
        jsonDecode(client.setPayloads.last) as Map<String, dynamic>;
    expect(persisted['mood'], 30.0);
    expect(persisted['transcript'], <String>[
      'Opening line',
      'Approach',
      'Next scene',
      'Stay',
      'Third scene',
    ]);
  });

  testWidgets('nonfinite mood beside valid intimacy drops mood only', (
    tester,
  ) async {
    final client = _DatingClient()
      ..stateJson =
          '{"characterId":"char-1","mood":1e999,"intimacy":42.5,'
          '"transcript":["Opening line"],"subtitle":"Opening line",'
          '"choices":["Approach"]}';

    await tester.pumpWidget(_host(client));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Approach'));
    await tester.pump();
    await tester.pump();

    expect(client.narrativePayloads, hasLength(1));
    final sent = client.narrativePayloads.single;
    expect(sent['mood'], isNull);
    expect(sent['intimacy'], 42.5);
    final persisted =
        jsonDecode(client.setPayloads.single) as Map<String, dynamic>;
    expect(persisted.containsKey('mood'), isFalse);
    expect(persisted['intimacy'], 42.5);
  });

  testWidgets('context stays within 8 KiB by truncating the oldest turns', (
    tester,
  ) async {
    final long = List<String>.generate(40, (i) => 'line-$i ${'x' * 300}');
    final client = _DatingClient()
      ..stateJson = jsonEncode(<String, dynamic>{
        'transcript': long,
        'choices': <String>['Go'],
      });

    await tester.pumpWidget(_host(client));
    await tester.pump();
    await tester.scrollUntilVisible(find.text('Go'), 200);
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Go'));
    await tester.pump();
    await tester.pump();

    final context = client.narrativePayloads.single['context'] as String;
    expect(utf8.encode(context).length, lessThanOrEqualTo(8192));
    expect(context.contains('line-0 '), isFalse);
    expect(context.contains('line-39'), isTrue);
  });

  testWidgets(
    'narrative error shows unavailable without crash or fake choices',
    (tester) async {
      final client = _DatingClient()
        ..stateJson = jsonEncode(<String, dynamic>{
          'transcript': <String>['Opening line'],
          'choices': <String>['Approach'],
        })
        ..narrativeError = const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          code: 'rpc_bad_payload',
          message: 'daemon refused secretly',
        );

      await tester.pumpWidget(_host(client));
      await tester.pump();
      await tester.tap(find.widgetWithText(FilledButton, 'Approach'));
      await tester.pump();
      await tester.pump();

      expect(find.textContaining('Narrative unavailable'), findsOneWidget);
      expect(find.textContaining('daemon refused secretly'), findsNothing);
      expect(find.text('Next scene'), findsNothing);
      expect(find.widgetWithText(FilledButton, 'Stay'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('empty and failed state render honest empty, no choices', (
    tester,
  ) async {
    final empty = _DatingClient();
    await tester.pumpWidget(_host(empty));
    await tester.pump();
    expect(find.textContaining('No dating sim transcript yet'), findsOneWidget);
    expect(find.byType(FilledButton), findsNothing);

    final failed = _DatingClient()
      ..getError = const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: 'down',
      );
    await tester.pumpWidget(_host(failed));
    await tester.pump();
    expect(find.textContaining('No dating sim transcript yet'), findsOneWidget);
    expect(find.byType(FilledButton), findsNothing);
  });

  testWidgets('wrapper sends pinned payload and decodes pinned reply', (
    tester,
  ) async {
    final client = FakeChatClient();
    late Map<String, dynamic>? payload;
    client.onCall = (action, p) {
      payload = p;
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'subtitle': 'S',
          'choices': <String>['a'],
          'providerId': 'p1',
          'model': 'm1',
        },
      );
    };

    final reply = await client.datingSimGenerateNarrative(
      characterId: 'c1',
      context: 'ctx',
      mood: 30,
      intimacy: 1.5,
    );

    expect(payload, <String, dynamic>{
      'context': 'ctx',
      'characterId': 'c1',
      'mood': 30.0,
      'intimacy': 1.5,
    });
    expect(reply.subtitle, 'S');
    expect(reply.providerId, 'p1');
    expect(reply.model, 'm1');
  });
}
