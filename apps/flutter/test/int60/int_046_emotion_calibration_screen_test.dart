// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for [EmotionCalibrationScreen]
// backed by [MockDaemonServer] through a real [DaemonClient].

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/settings/emotion_calibration_screen.dart';

import '../support/mock_daemon_server.dart';

const String _kCardsSection = 'cards';

Map<String, dynamic> _emoCardDocument({
  String modelId = 'preset-live2d-2',
  Map<String, dynamic>? mappings,
  String? directives,
}) {
  return <String, dynamic>{
    'spec': 'chara_card_v2',
    'data': <String, dynamic>{'name': 'Emotion Test Card'},
    'extensions': <String, dynamic>{
      'airi': <String, dynamic>{
        'displayModelId': modelId,
        'emotionMappings': mappings ?? <String, dynamic>{},
        'acting': <String, dynamic>{
          'modelExpressionPrompt': directives ?? 'Default directives.',
        },
      },
    },
  };
}

Future<void> _pumpScreen(
  WidgetTester tester,
  DaemonClient client,
  MockDaemonServer server, {
  bool activeCard = true,
}) async {
  tester.view.physicalSize = const Size(1400, 4200);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);

  if (activeCard) {
    final result = await client.cardsCreate(
      name: 'Emotion Test Card',
      document: _emoCardDocument(),
    );
    await client.settingsSet(_kCardsSection, <String, dynamic>{
      'activeCardId': result.id,
    });
  }

  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: EmotionCalibrationScreen(client: client),
      ),
    ),
  );
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
  await tester.pumpAndSettle();
}

Future<void> _enterSlot(
  WidgetTester tester,
  String slotId,
  String value,
) async {
  final finder = find.byKey(ValueKey<String>('emotion-slot-$slotId'));
  await tester.ensureVisible(finder);
  await tester.enterText(finder, value);
  await tester.pump();
}

String _slotText(WidgetTester tester, String slotId) {
  return tester
      .widget<TextField>(
        find.byKey(ValueKey<String>('emotion-slot-$slotId')).first,
      )
      .controller!
      .text;
}

void main() {
  group('EmotionCalibrationScreen rendering', () {
    testWidgets('renders all six calibration slots and controls', (
      tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      addTearDown(client.dispose);

      await _pumpScreen(tester, client, env.server);

      expect(find.text('Emotion Calibration'), findsOneWidget);
      expect(find.text('😊 Smile'), findsOneWidget);
      expect(find.text('😳 Blush'), findsOneWidget);
      expect(find.text('😠 Pout'), findsOneWidget);
      expect(find.text('😲 Surprise'), findsOneWidget);
      expect(find.text('😉 Wink'), findsOneWidget);
      expect(find.text('🙈 Shy'), findsOneWidget);
      expect(find.byKey(const Key('emotion-directives')), findsOneWidget);
      expect(find.byKey(const Key('emotion-calibration-save')), findsOneWidget);
      expect(find.text('Model: preset-live2d-2'), findsOneWidget);
    });

    testWidgets('shows "No active card selected" when no card is active', (
      tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      addTearDown(client.dispose);

      await _pumpScreen(tester, client, env.server, activeCard: false);

      expect(find.text('No active card selected.'), findsOneWidget);
      expect(find.byKey(const Key('emotion-directives')), findsNothing);
      expect(find.byKey(const Key('emotion-calibration-save')), findsNothing);
    });
  });

  group('EmotionCalibrationScreen editing', () {
    testWidgets('editing a mapping value updates the slot controller', (
      tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      addTearDown(client.dispose);

      await _pumpScreen(tester, client, env.server);

      await _enterSlot(tester, 'smile', 'Joyful');
      expect(_slotText(tester, 'smile'), 'Joyful');
      // Other slots keep their seeded preset values.
      expect(_slotText(tester, 'blush'), 'exp_02');
    });

    testWidgets('editing acting directives updates the directives controller', (
      tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      addTearDown(client.dispose);

      await _pumpScreen(tester, client, env.server);

      final directives = find.byKey(const Key('emotion-directives'));
      await tester.ensureVisible(directives);
      await tester.enterText(directives, 'Express with intensity.');
      await tester.pump();

      expect(
        tester.widget<TextField>(directives).controller!.text,
        'Express with intensity.',
      );
    });
  });

  group('EmotionCalibrationScreen save roundtrip', () {
    testWidgets('saving writes emotionMappings, model id and directives',
      (tester) async {
        final env = (await tester.runAsync(createConnectedMockClient))!;
        final client = env.client;
        final server = env.server;
        addTearDown(client.dispose);

        await _pumpScreen(tester, client, env.server);

        await _enterSlot(tester, 'smile', 'Joyful');
        await _enterSlot(tester, 'shy', 'Timid');

        final directives = find.byKey(const Key('emotion-directives'));
        await tester.ensureVisible(directives);
        await tester.enterText(directives, 'Custom acting note.');
        await tester.pump();

        final save = find.byKey(const Key('emotion-calibration-save'));
        await tester.ensureVisible(save);
        await tester.tap(save);
        await tester.pumpAndSettle();

        expect(find.text('Emotion calibration saved.'), findsOneWidget);

        final updateCalls = server.recordedCalls
            .where((c) => c.action == 'cards.update')
            .toList();
        expect(updateCalls, isNotEmpty);
        final document = updateCalls.last.payload['document']
            as Map<String, dynamic>;
        final extensions = document['extensions'] as Map<String, dynamic>;
        final airi = extensions['airi'] as Map<String, dynamic>;
        final acting = airi['acting'] as Map<String, dynamic>;
        final mappings = acting['emotionMappings'] as Map<String, dynamic>;
        expect(mappings['smile'], 'Joyful');
        expect(mappings['shy'], 'Timid');
        expect(acting['emotionCalibrationModelId'], 'preset-live2d-2');
        expect(acting['modelExpressionPrompt'], 'Custom acting note.');
      },
    );

    testWidgets('applying the built-in preset resets slot values', (
      tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      addTearDown(client.dispose);

      await _pumpScreen(tester, client, env.server);

      await _enterSlot(tester, 'smile', 'CustomSmile');
      expect(_slotText(tester, 'smile'), 'CustomSmile');

      final preset = find.widgetWithText(TextButton, 'Apply built-in preset');
      await tester.ensureVisible(preset);
      await tester.tap(preset);
      await tester.pumpAndSettle();

      expect(_slotText(tester, 'smile'), 'exp_01');
      expect(_slotText(tester, 'blush'), 'exp_02');
      expect(find.text('Applied the built-in preset for preset-live2d-2.'),
          findsOneWidget);
    });
  });

  group('EmotionCalibrationScreen error display', () {
    testWidgets('load failure shows the connection error', (
      tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      server.failNext(
        'settings.get',
        'rpc_handler_error',
        'boom',
      );

      await _pumpScreen(tester, client, env.server);

      expect(find.byKey(const Key('emotion-calibration-error')), findsOneWidget);
    });

    testWidgets('saving with no active card shows no save controls', (
      tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      addTearDown(client.dispose);

      await _pumpScreen(tester, client, env.server, activeCard: false);

      expect(find.text('No active card selected.'), findsOneWidget);
      expect(find.byKey(const Key('emotion-calibration-save')), findsNothing);
    });
  });
}
