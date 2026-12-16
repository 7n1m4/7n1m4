// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for DatingScreen
// (features/dating_sim/dating_screen.dart) wired to MockDaemonServer through a
// real DaemonClient. Covers loading/empty states, seeded state load, choice
// -> generate narrative -> persist round-trip, payload fidelity
// (mood/intimacy/characterId/universeId/context), error handling, and the
// characterId constructor override. No live daemon, no platform UI.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/dating_sim/dating_screen.dart';

import '../support/mock_daemon_server.dart';

const String _kCharId = 'char-hana';
const String _kUniverseId = 'univ-tokyo';

Map<String, dynamic> _datingState({
  String characterId = _kCharId,
  String universeId = _kUniverseId,
  double mood = 0.65,
  double intimacy = 0.4,
  List<String> transcript = const <String>['Evening breeze crosses the rooftop.'],
  String? subtitle,
  List<String> choices = const <String>['Offer her a warm drink', 'Ask about her day'],
}) {
  return <String, dynamic>{
    'characterId': characterId,
    'universeId': universeId,
    'mood': mood,
    'intimacy': intimacy,
    'transcript': transcript,
    if (subtitle != null) 'subtitle': subtitle,
    'choices': choices,
  };
}

Future<({DaemonClient client, MockDaemonServer server})> _connect(
  WidgetTester tester,
) async =>
    (await tester.runAsync(() => createConnectedMockClient()))!;

void main() {
  group('DatingScreen — empty / loading states', () {
    testWidgets(
      'shows select-character prompt when no card is configured',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: connected.client)),
        );
        await tester.pumpAndSettle();

        expect(find.text('Select a character card to begin.'), findsOneWidget);
        expect(
          find.text(
            'No active character is selected for the dating sim yet.',
          ),
          findsOneWidget,
        );
        expect(find.byType(CircularProgressIndicator), findsNothing);
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );

    testWidgets(
      'shows no-transcript prompt when character resolved but state has no turns',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        connected.server.overrideHandler('dating_sim.get', (action, p) {
          return <String, dynamic>{
            'state_json': jsonEncode(<String, dynamic>{
              'characterId': _kCharId,
              'universeId': _kUniverseId,
              'mood': 0.5,
              'intimacy': 0.2,
            }),
          };
        });
        await tester.runAsync(() async {
          await connected.client.settingsSet('cards', <String, dynamic>{
            'activeCardId': _kCharId,
          });
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: connected.client)),
        );
        await tester.pumpAndSettle();

        expect(find.text('No dating sim transcript yet.'), findsOneWidget);
        expect(find.text('Start a scene from chat to begin here.'), findsOneWidget);
        expect(find.byType(CircularProgressIndicator), findsNothing);
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );

    testWidgets(
      'dating_sim.get failure fail-softs to empty transcript state',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        connected.server.failNext(
          'dating_sim.get',
          'rpc_handler_error',
          'db gone',
        );
        await tester.runAsync(() async {
          await connected.client.settingsSet('cards', <String, dynamic>{
            'activeCardId': _kCharId,
          });
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: connected.client)),
        );
        await tester.pumpAndSettle();

        expect(find.text('No dating sim transcript yet.'), findsOneWidget);
        expect(find.text('Narrative unavailable:'), findsNothing);
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );
  });

  group('DatingScreen — seeded state and choice flow', () {
    testWidgets(
      'loads seeded state and renders transcript, subtitle, and choice buttons',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        connected.server.overrideHandler('dating_sim.get', (action, p) {
          return <String, dynamic>{
            'state_json': jsonEncode(_datingState()),
          };
        });
        await tester.runAsync(() async {
          await connected.client.settingsSet('cards', <String, dynamic>{
            'activeCardId': _kCharId,
          });
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: connected.client)),
        );
        await tester.pumpAndSettle();

        expect(find.text('Evening breeze crosses the rooftop.'), findsOneWidget);
        expect(find.text('Hana looks toward the skyline.'), findsNothing);
        expect(
          find.widgetWithText(FilledButton, 'Offer her a warm drink'),
          findsOneWidget,
        );
        expect(
          find.widgetWithText(FilledButton, 'Ask about her day'),
          findsOneWidget,
        );
        expect(find.text('Narrative unavailable:'), findsNothing);
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );

    testWidgets(
      'subtitle from state is rendered when present',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        connected.server.overrideHandler('dating_sim.get', (action, p) {
          return <String, dynamic>{
            'state_json': jsonEncode(
              _datingState(subtitle: 'Hana looks toward the skyline.'),
            ),
          };
        });
        await tester.runAsync(() async {
          await connected.client.settingsSet('cards', <String, dynamic>{
            'activeCardId': _kCharId,
          });
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: connected.client)),
        );
        await tester.pumpAndSettle();

        expect(find.text('Hana looks toward the skyline.'), findsOneWidget);
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );

    testWidgets(
      'choosing a option calls generate_narrative with mood/intimacy/characterId/universeId/context, renders next turn, and persists',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        connected.server.overrideHandler('dating_sim.get', (action, p) {
          return <String, dynamic>{
            'state_json': jsonEncode(_datingState()),
          };
        });
        await tester.runAsync(() async {
          await connected.client.settingsSet('cards', <String, dynamic>{
            'activeCardId': _kCharId,
          });
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: connected.client)),
        );
        await tester.pumpAndSettle();

        await tester.tap(
          find.widgetWithText(FilledButton, 'Offer her a warm drink'),
        );
        await tester.pumpAndSettle();

        expect(
          find.text('Sunlight catches the edge of the balcony.'),
          findsOneWidget,
        );
        expect(
          find.widgetWithText(FilledButton, 'Smile warmly'),
          findsOneWidget,
        );
        expect(
          find.widgetWithText(FilledButton, 'Ask about the view'),
          findsOneWidget,
        );

        final genCall = connected.server.recordedCalls.lastWhere(
          (c) => c.action == 'dating_sim.generate_narrative',
        );
        expect(genCall.payload['characterId'], _kCharId);
        expect(genCall.payload['universeId'], _kUniverseId);
        expect(genCall.payload['mood'], 0.65);
        expect(genCall.payload['intimacy'], 0.4);
        expect(
          genCall.payload['context'],
          contains('Offer her a warm drink'),
        );

        final setCall = connected.server.recordedCalls.where(
          (c) => c.action == 'dating_sim.set',
        ).last;
        final persisted =
            jsonDecode(setCall.payload['state_json']) as Map<String, dynamic>;
        expect(persisted['mood'], 0.65);
        expect(persisted['intimacy'], 0.4);
        expect(persisted['subtitle'], 'Sunlight catches the edge of the balcony.');
        expect(
          persisted['transcript'],
          containsAll(<String>[
            'Evening breeze crosses the rooftop.',
            'Offer her a warm drink',
            'Sunlight catches the edge of the balcony.',
          ]),
        );
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );

    testWidgets(
      'generate_narrative failure shows unavailable and clears busy',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        connected.server.overrideHandler('dating_sim.get', (action, p) {
          return <String, dynamic>{
            'state_json': jsonEncode(_datingState()),
          };
        });
        connected.server.failNext(
          'dating_sim.generate_narrative',
          'rpc_handler_error',
          'provider down',
        );
        await tester.runAsync(() async {
          await connected.client.settingsSet('cards', <String, dynamic>{
            'activeCardId': _kCharId,
          });
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: connected.client)),
        );
        await tester.pumpAndSettle();

        await tester.tap(
          find.widgetWithText(FilledButton, 'Offer her a warm drink'),
        );
        await tester.pumpAndSettle();

        expect(find.textContaining('Narrative unavailable:'), findsOneWidget);
        expect(find.byType(CircularProgressIndicator), findsNothing);
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );
  });

  group('DatingScreen — characterId override', () {
    testWidgets(
      'constructor characterId bypasses settings/cards resolution',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        connected.server.overrideHandler('dating_sim.get', (action, p) {
          expect((p['character_id'] ?? '').toString(), _kCharId);
          return <String, dynamic>{
            'state_json': jsonEncode(_datingState()),
          };
        });

        await tester.pumpWidget(
          MaterialApp(
            home: DatingScreen(client: connected.client, characterId: _kCharId),
          ),
        );
        await tester.pumpAndSettle();

        expect(find.text('Evening breeze crosses the rooftop.'), findsOneWidget);
        final getCalls = connected.server.recordedCalls.where(
          (c) => c.action == 'dating_sim.get',
        );
        expect(getCalls.isNotEmpty, isTrue);
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );

    testWidgets(
      'empty characterId falls back to settings/cards resolution',
      (WidgetTester tester) async {
        final connected = await _connect(tester);
        connected.server.overrideHandler('dating_sim.get', (action, p) {
          return <String, dynamic>{
            'state_json': jsonEncode(_datingState()),
          };
        });
        await tester.runAsync(() async {
          await connected.client.settingsSet('cards', <String, dynamic>{
            'activeCardId': _kCharId,
          });
        });

        await tester.pumpWidget(
          MaterialApp(
            home: DatingScreen(client: connected.client, characterId: ''),
          ),
        );
        await tester.pumpAndSettle();

        expect(find.text('Evening breeze crosses the rooftop.'), findsOneWidget);
        await tester.runAsync(() async {
          connected.client.dispose();
        });
        connected.server.dispose();
      },
    );
  });
}
