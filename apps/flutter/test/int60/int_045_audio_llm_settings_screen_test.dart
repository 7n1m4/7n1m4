// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/settings/audio_llm_settings_screen.dart';

import '../support/mock_daemon_server.dart';

Future<({DaemonClient client, MockDaemonServer server})> _connect(
  WidgetTester tester,
) async {
  final env = (await tester.runAsync(createConnectedMockClient))!;
  return env;
}

Future<void> _pumpScreen(WidgetTester tester, DaemonClient client) async {
  tester.view.physicalSize = const Size(1400, 4200);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: AudioLlmSettingsScreen(client: client)),
    ),
  );
  await tester.pumpAndSettle();
  // MockDaemonServer delivers replies over microtasks; flush the sequential
  // settings.get chain until all fields render.
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 500)));
  await tester.pumpAndSettle();
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 500)));
  await tester.pumpAndSettle();
}

Future<String> _fieldText(WidgetTester tester, String label) async {
  // ListView builds off-screen fields lazily; scroll until this field exists.
  for (var i = 0; i < 40; i++) {
    final matches = <TextField>[];
    try {
      for (final element in find.byType(TextField).evaluate()) {
        final tf = element.widget as TextField?;
        if (tf != null && tf.decoration?.labelText == label) {
          matches.add(tf);
        }
      }
    } on StateError {
      await tester.pumpAndSettle();
      continue;
    }
    if (matches.isNotEmpty) return matches.single.controller!.text;
    // Not built yet: drag the ListView down to reveal more rows.
    await _dragListDown(tester);
  }
  fail('field $label never rendered');
}

Future<void> _dragListDown(WidgetTester tester) async {
  final scrollable = find.byType(Scrollable).first;
  final size = tester.getSize(scrollable);
  await tester.dragFrom(
    Offset(size.width * 0.5, size.height * 0.6),
    Offset(0, -size.height * 0.5),
  );
  await tester.pumpAndSettle();
}

Future<void> _enter(
  WidgetTester tester,
  String label,
  String value,
) async {
  for (var i = 0; i < 40; i++) {
    TextField? found;
    try {
      for (final element in find.byType(TextField).evaluate()) {
        final tf = element.widget as TextField?;
        if (tf != null && tf.decoration?.labelText == label) {
          found = tf;
          break;
        }
      }
    } on StateError {
      await tester.pumpAndSettle();
      continue;
    }
    if (found != null) {
      final controller = found.controller!;
      controller.text = value;
      await tester.pump();
      return;
    }
    await _dragListDown(tester);
  }
  fail('field $label never rendered');
}

Future<void> _reveal(WidgetTester tester, String text) async {
  await tester.scrollUntilVisible(
    find.text(text),
    25,
    scrollable: find.byType(Scrollable).first,
  );
  await tester.pumpAndSettle();
}

Future<void> _tapSave(WidgetTester tester, String label) async {
  final finder = find.widgetWithText(FilledButton, label);
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  tester.widget<FilledButton>(finder).onPressed!();
  await tester.pumpAndSettle();
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 400)));
  await tester.pumpAndSettle();
}

Future<void> _preloadAll(MockDaemonServer server, DaemonClient client) async {
  await client.settingsSet('audio-device', <String, dynamic>{
    'selectedInputDevice': 'USB-Mic-1',
    'selectedOutputDevice': 'Studio-Out',
    'inputEnabled': false,
  });
  await client.settingsSet('local-llm', <String, dynamic>{
    'modelPath': '/models/a.gguf',
    'contextSize': 8192,
    'temperature': 0.7,
    'maxTokens': 1024,
    'gpuLayers': 12,
  });
  await client.settingsSet('consciousness', <String, dynamic>{
    'activeProvider': 'prov-1',
    'activeModel': 'model-1',
    'activeCustomModel': 'custom-1',
  });
}

void main() {
  group('AudioLlmSettingsScreen (MockDaemonServer)', () {
    testWidgets('loads initial daemon settings and fills every field', (
      tester,
    ) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      await _preloadAll(env.server, env.client);

      await _pumpScreen(tester, env.client);

      expect(find.text('Audio & LLM'), findsOneWidget);
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text('Retry'), findsNothing);
      expect(await _fieldText(tester, 'Input device ID'), 'USB-Mic-1');
      expect(await _fieldText(tester, 'Output device ID'), 'Studio-Out');
      expect(
        tester.widget<Switch>(find.byType(Switch)).value,
        isFalse,
        reason: 'inputEnabled=false from daemon switches mic off',
      );
      expect(await _fieldText(tester, 'GGUF model path'), '/models/a.gguf');
      expect(await _fieldText(tester, 'Context size'), '8192');
      expect(await _fieldText(tester, 'Temperature'), '0.7');
      expect(await _fieldText(tester, 'Max tokens'), '1024');
      expect(await _fieldText(tester, 'GPU layers'), '12');
      expect(await _fieldText(tester, 'Active provider ID'), 'prov-1');
      expect(await _fieldText(tester, 'Active model ID'), 'model-1');
      expect(await _fieldText(tester, 'Custom model name'), 'custom-1');
      expect(
        env.server.recordedCalls.where((c) => c.action == 'settings.get'),
        hasLength(3),
      );
    });

    testWidgets('toggling mic and saving audio device persists via settings.set', (
      tester,
    ) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      await env.client.settingsSet('audio-device', <String, dynamic>{
        'selectedInputDevice': 'USB-Mic-1',
        'selectedOutputDevice': 'Studio-Out',
        'inputEnabled': true,
      });
      await _pumpScreen(tester, env.client);
      expect(tester.widget<Switch>(find.byType(Switch)).value, isTrue);

      await tester.tap(find.byType(Switch));
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(find.byType(Switch)).value, isFalse);

      await _tapSave(tester, 'Save audio device');

      final setCalls = env.server.recordedCalls
          .where((c) => c.action == 'settings.set' && c.payload['section'] == 'audio-device')
          .toList();
      expect(setCalls, isNotEmpty);
      final settings = setCalls.last.payload['settings'] as Map<String, dynamic>;
      expect(settings['selectedInputDevice'], 'USB-Mic-1');
      expect(settings['selectedOutputDevice'], 'Studio-Out');
      expect(settings['inputEnabled'], isFalse);

      await _reveal(tester, 'audio-device settings saved.');
      expect(find.text('audio-device settings saved.'), findsOneWidget);
    });

    testWidgets('local LLM typed numeric save parses and persists types', (
      tester,
    ) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      await env.client.settingsSet('local-llm', <String, dynamic>{
        'modelPath': '/models/a.gguf',
      });
      await _pumpScreen(tester, env.client);

      await _enter(tester, 'GGUF model path', '  /models/b.gguf ');
      await _enter(tester, 'Context size', '16384');
      await _enter(tester, 'Temperature', '0.25');
      await _enter(tester, 'Max tokens', '2048');
      await _enter(tester, 'GPU layers', '0');

      await _tapSave(tester, 'Save local LLM');

      final setCalls = env.server.recordedCalls
          .where((c) => c.action == 'settings.set' && c.payload['section'] == 'local-llm')
          .toList();
      expect(setCalls, isNotEmpty);
      final settings = setCalls.last.payload['settings'] as Map<String, dynamic>;
      expect(settings['modelPath'], '/models/b.gguf');
      expect(settings['contextSize'], 16384);
      expect(settings['temperature'], 0.25);
      expect(settings['maxTokens'], 2048);
      expect(settings['gpuLayers'], 0);

      await _reveal(tester, 'local-llm settings saved.');
      expect(find.text('local-llm settings saved.'), findsOneWidget);
    });

    testWidgets('blank numeric fields keep loaded draft values', (
      tester,
    ) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      await env.client.settingsSet('local-llm', <String, dynamic>{
        'modelPath': '/models/a.gguf',
        'contextSize': 8192,
        'temperature': 0.7,
        'maxTokens': 1024,
        'gpuLayers': 12,
      });
      await _pumpScreen(tester, env.client);

      await _enter(tester, 'Context size', '');
      await _enter(tester, 'Temperature', '');
      await _enter(tester, 'Max tokens', '');
      await _enter(tester, 'GPU layers', '');

      await _tapSave(tester, 'Save local LLM');

      final setCalls = env.server.recordedCalls
          .where((c) => c.action == 'settings.set' && c.payload['section'] == 'local-llm')
          .toList();
      expect(setCalls, isNotEmpty);
      final settings = setCalls.last.payload['settings'] as Map<String, dynamic>;
      expect(settings['contextSize'], 8192);
      expect(settings['temperature'], 0.7);
      expect(settings['maxTokens'], 1024);
      expect(settings['gpuLayers'], 12);
    });

    testWidgets('consciousness save persists provider, model, custom', (
      tester,
    ) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      await env.client.settingsSet('consciousness', <String, dynamic>{
        'activeProvider': 'prov-1',
        'activeModel': 'model-1',
        'activeCustomModel': 'custom-1',
      });
      await _pumpScreen(tester, env.client);

      await _enter(tester, 'Active provider ID', '  ollama  ');
      await _enter(tester, 'Active model ID', '  llama3  ');
      await _enter(tester, 'Custom model name', '  my-llama  ');

      await _tapSave(tester, 'Save consciousness');

      final setCalls = env.server.recordedCalls
          .where((c) => c.action == 'settings.set' && c.payload['section'] == 'consciousness')
          .toList();
      expect(setCalls, isNotEmpty);
      final settings = setCalls.last.payload['settings'] as Map<String, dynamic>;
      expect(settings['activeProvider'], 'ollama');
      expect(settings['activeModel'], 'llama3');
      expect(settings['activeCustomModel'], 'my-llama');

      await _reveal(tester, 'consciousness settings saved.');
      expect(find.text('consciousness settings saved.'), findsOneWidget);
    });

    testWidgets('settings.set error surfaces safe error text', (
      tester,
    ) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      await env.client.settingsSet('audio-device', <String, dynamic>{
        'selectedInputDevice': 'USB-Mic-1',
        'selectedOutputDevice': 'Studio-Out',
        'inputEnabled': true,
      });
      env.server.failNext(
        'settings.set',
        'rpc_handler_error',
        'write failed',
      );
      await _pumpScreen(tester, env.client);

      await _tapSave(tester, 'Save audio device');

      expect(find.text('Retry'), findsNothing);
      await _reveal(
        tester,
        'Connection failed. Check the daemon and retry.',
      );
      expect(
        find.text('Connection failed. Check the daemon and retry.'),
        findsOneWidget,
      );
    });

    testWidgets('empty sections leave blank fields with mic on by default', (
      tester,
    ) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      await _pumpScreen(tester, env.client);

      expect(await _fieldText(tester, 'Input device ID'), '');
      expect(await _fieldText(tester, 'Output device ID'), '');
      expect(await _fieldText(tester, 'GGUF model path'), '');
      expect(await _fieldText(tester, 'Context size'), '');
      expect(await _fieldText(tester, 'Active provider ID'), 'openai');
      expect(await _fieldText(tester, 'Active model ID'), 'gpt-4o');
      expect(await _fieldText(tester, 'Custom model name'), '');
      expect(tester.widget<Switch>(find.byType(Switch)).value, isTrue);
      expect(find.text('Retry'), findsNothing);
      expect(
        env.server.recordedCalls.where((c) => c.action == 'settings.set'),
        isEmpty,
      );
    });

    testWidgets('load failure shows Retry and recovers on retry', (
      tester,
    ) async {
      final env = await _connect(tester);
      addTearDown(env.client.dispose);
      await env.client.settingsSet('audio-device', <String, dynamic>{
        'selectedInputDevice': 'USB-Mic-1',
        'selectedOutputDevice': 'Studio-Out',
        'inputEnabled': false,
      });

      env.server.overrideHandler('settings.get', (action, payload) {
        throw const MockRpcFailure('rpc_handler_error', 'down');
      });
      await _pumpScreen(tester, env.client);
      expect(find.text('Retry'), findsOneWidget);

      env.server.overrideHandler('settings.get', null);
      final retry = find.widgetWithText(FilledButton, 'Retry');
      tester.widget<FilledButton>(retry).onPressed!();
      await tester.pumpAndSettle();
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 400)));
      await tester.pumpAndSettle();

      expect(find.text('Retry'), findsNothing);
      expect(await _fieldText(tester, 'Input device ID'), 'USB-Mic-1');
      expect(
        env.server.recordedCalls.where((c) => c.action == 'settings.get'),
        hasLength(6),
        reason: '3 on initial load + 3 on retry',
      );
    });
  });
}
