// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/legacy/settings/audio_llm_settings_screen.dart';

import '../support/fakes.dart';

class _Client extends FakeChatClient {
  Map<String, Map<String, dynamic>> sections =
      <String, Map<String, dynamic>>{
        'audio-device': <String, dynamic>{
          'selectedInputDevice': 'mic-1',
          'selectedOutputDevice': 'spk-1',
          'inputEnabled': false,
          'unknownAudio': 'keep-audio',
        },
        'local-llm': <String, dynamic>{
          'modelPath': '/models/a.gguf',
          'contextSize': 8192,
          'temperature': 0.7,
          'maxTokens': 1024,
          'gpuLayers': 12,
          'unknownLlm': 'keep-llm',
        },
        'consciousness': <String, dynamic>{
          'activeProvider': 'prov-1',
          'activeModel': 'model-1',
          'activeCustomModel': 'custom-1',
          'unknownConscious': 'keep-conscious',
        },
      };

  Object? Function(String section)? getError;
  Object? Function(String section)? setError;
  bool setResult = true;
  Completer<void>? getGate;
  Completer<void>? setGate;
  final List<String> getCalls = <String>[];
  final List<(String, Map<String, dynamic>)> setCalls =
      <(String, Map<String, dynamic>)>[];

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    getCalls.add(section);
    final gate = getGate;
    if (gate != null) await gate.future;
    final error = getError?.call(section);
    if (error != null) throw error;
    return Map<String, dynamic>.from(
      sections[section] ?? <String, dynamic>{},
    );
  }

  @override
  Future<bool> settingsSet(String section, Map<String, dynamic> settings) async {
    setCalls.add((section, Map<String, dynamic>.from(settings)));
    final gate = setGate;
    if (gate != null) await gate.future;
    final error = setError?.call(section);
    if (error != null) throw error;
    return setResult;
  }
}

void main() {
  Finder field(String label) => find.ancestor(
        of: find.text(label),
        matching: find.byType(TextField),
      );

  String fieldText(WidgetTester tester, String label) =>
      tester.widget<TextField>(field(label)).controller!.text;

  Future<_Client> pumpLoaded(
    WidgetTester tester,
    _Client client, {
    bool settle = true,
  }) async {
    tester.view.physicalSize = const Size(1400, 4200);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(home: AudioLlmSettingsScreen(client: client)),
    );
    if (settle) {
      await tester.pumpAndSettle();
    } else {
      await tester.pump();
    }
    return client;
  }

  Future<void> enter(
    WidgetTester tester,
    String label,
    String value,
  ) async {
    final finder = field(label);
    await tester.ensureVisible(finder);
    await tester.pumpAndSettle();
    await tester.enterText(finder, value);
    await tester.pump();
  }

  Future<void> tapSave(WidgetTester tester, String label) async {
    final finder = find.widgetWithText(FilledButton, label);
    await tester.ensureVisible(finder);
    await tester.pumpAndSettle();
    tester.widget<FilledButton>(finder).onPressed!();
    await tester.pumpAndSettle();
  }

  Future<void> scrollToText(WidgetTester tester, String text) async {
    await tester.ensureVisible(find.text(text));
    await tester.pumpAndSettle();
  }

  group('loading', () {
    testWidgets('loads all three sections in order and fills every field', (
      tester,
    ) async {
      final client = await pumpLoaded(tester, _Client());

      expect(find.text('Audio & LLM'), findsOneWidget);
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(client.getCalls, <String>[
        'audio-device',
        'local-llm',
        'consciousness',
      ]);
      expect(fieldText(tester, 'Input device ID'), 'mic-1');
      expect(fieldText(tester, 'Output device ID'), 'spk-1');
      expect(fieldText(tester, 'GGUF model path'), '/models/a.gguf');
      expect(fieldText(tester, 'Context size'), '8192');
      expect(fieldText(tester, 'Temperature'), '0.7');
      expect(fieldText(tester, 'Max tokens'), '1024');
      expect(fieldText(tester, 'GPU layers'), '12');
      expect(fieldText(tester, 'Active provider ID'), 'prov-1');
      expect(fieldText(tester, 'Active model ID'), 'model-1');
      expect(fieldText(tester, 'Custom model name'), 'custom-1');
      await scrollToText(tester, 'Microphone input enabled');
      expect(
        tester.widget<Switch>(find.byType(Switch)).value,
        isFalse,
        reason: 'inputEnabled=false from daemon switches mic off',
      );
      expect(find.text('Retry'), findsNothing);
      expect(client.setCalls, isEmpty);
    });

    testWidgets('empty sections leave blank fields and mic enabled by default', (
      tester,
    ) async {
      final client = _Client()
        ..sections = <String, Map<String, dynamic>>{};
      await pumpLoaded(tester, client);

      expect(fieldText(tester, 'Input device ID'), '');
      expect(fieldText(tester, 'Output device ID'), '');
      expect(fieldText(tester, 'Context size'), '');
      expect(fieldText(tester, 'Active provider ID'), '');
      await scrollToText(tester, 'Microphone input enabled');
      expect(tester.widget<Switch>(find.byType(Switch)).value, isTrue);
    });

    testWidgets('daemon load failure shows safe error and Retry', (tester) async {
      final client = _Client()
        ..getError = (_) => const DaemonClientException(
              kind: DaemonFailureKind.timeout,
              message: 'dial secret-token=hunter2',
            );
      await pumpLoaded(tester, client);

      expect(find.text('Retry'), findsOneWidget);
      await scrollToText(
        tester,
        'The daemon did not respond in time. Please retry.',
      );
      expect(
        find.text('The daemon did not respond in time. Please retry.'),
        findsWidgets,
      );
      expect(find.textContaining('hunter2'), findsNothing);
      expect(fieldText(tester, 'Input device ID'), '');
      expect(client.getCalls, <String>[
        'audio-device',
        'local-llm',
        'consciousness',
      ]);
    });

    testWidgets('non-daemon load failure shows generic load error', (
      tester,
    ) async {
      final client = _Client()..getError = (_) => StateError('boom');
      await pumpLoaded(tester, client);

      await scrollToText(tester, 'Settings could not be loaded.');
      expect(find.text('Settings could not be loaded.'), findsWidgets);
      expect(find.text('Retry'), findsOneWidget);

      client.getError = null;
      client.sections['audio-device']!
        ..['selectedInputDevice'] = 'private-mic'
        ..['inputEnabled'] = 'false';
      await tapSave(tester, 'Retry');
      expect(find.text('Settings could not be loaded.'), findsOneWidget);
      expect(find.text('Retry'), findsNothing);
      expect(fieldText(tester, 'Input device ID'), isEmpty);
      expect(fieldText(tester, 'GGUF model path'), '/models/a.gguf');
      await tapSave(tester, 'Save audio device');
      expect(find.text('Settings not loaded yet.'), findsOneWidget);
      expect(client.setCalls, isEmpty);
      await tapSave(tester, 'Save local LLM');
      expect(client.setCalls.single.$1, 'local-llm');
    });

    testWidgets('partial load isolates failed section and fills siblings', (
      tester,
    ) async {
      final client = _Client()
        ..getError = (section) => section == 'local-llm'
            ? const DaemonClientException(
                kind: DaemonFailureKind.timeout,
                message: 'slow',
              )
            : null;
      await pumpLoaded(tester, client);

      expect(client.getCalls, <String>[
        'audio-device',
        'local-llm',
        'consciousness',
      ]);
      expect(fieldText(tester, 'Input device ID'), 'mic-1');
      expect(fieldText(tester, 'GGUF model path'), '');
      expect(fieldText(tester, 'Active provider ID'), 'prov-1');
      expect(find.text('Retry'), findsNothing);
      await scrollToText(
        tester,
        'The daemon did not respond in time. Please retry.',
      );
      expect(
        find.text('The daemon did not respond in time. Please retry.'),
        findsWidgets,
      );
    });

    testWidgets('Retry reloads and fills fields after a failure', (
      tester,
    ) async {
      var fail = true;
      final client = _Client()
        ..getError = (_) => fail
            ? const DaemonClientException(
                kind: DaemonFailureKind.transport,
                message: 'down',
              )
            : null;
      await pumpLoaded(tester, client);
      expect(find.text('Retry'), findsOneWidget);

      fail = false;
      final retry = find.widgetWithText(FilledButton, 'Retry');
      await tester.ensureVisible(retry);
      await tester.pumpAndSettle();
      tester.widget<FilledButton>(retry).onPressed!();
      await tester.pumpAndSettle();

      expect(fieldText(tester, 'Input device ID'), 'mic-1');
      expect(fieldText(tester, 'GGUF model path'), '/models/a.gguf');
      expect(find.text('Retry'), findsNothing);
      expect(client.getCalls, <String>[
        'audio-device',
        'local-llm',
        'consciousness',
        'audio-device',
        'local-llm',
        'consciousness',
      ]);
    });

    testWidgets('busy initial load shows spinner only, then fields', (
      tester,
    ) async {
      final gate = Completer<void>();
      final client = _Client()..getGate = gate;
      await pumpLoaded(tester, client, settle: false);

      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(find.text('Audio device'), findsNothing);

      client.getGate = null;
      gate.complete();
      await tester.pumpAndSettle();

      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(fieldText(tester, 'Input device ID'), 'mic-1');
    });

    testWidgets('unmount during load ignores late completion', (tester) async {
      final gate = Completer<void>();
      final client = _Client()..getGate = gate;
      await pumpLoaded(tester, client, settle: false);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      await tester.pumpWidget(const SizedBox.shrink());
      client.getGate = null;
      gate.complete();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(tester.takeException(), isNull);
      expect(client.getCalls, <String>['audio-device']);
      expect(client.setCalls, isEmpty);
    });

    testWidgets('saving before any successful load reports not loaded', (
      tester,
    ) async {
      final client = _Client()
        ..getError = (_) => StateError('down');
      await pumpLoaded(tester, client);

      await tapSave(tester, 'Save audio device');
      await scrollToText(tester, 'Settings not loaded yet.');
      expect(find.text('Settings not loaded yet.'), findsWidgets);
      expect(client.setCalls, isEmpty);
    });
  });

  group('audio save', () {
    testWidgets('trims fields, persists switch, preserves unknown keys', (
      tester,
    ) async {
      final client = await pumpLoaded(tester, _Client());
      await enter(tester, 'Input device ID', '  mic-2  ');
      await enter(tester, 'Output device ID', '  spk-2 ');
      await scrollToText(tester, 'Microphone input enabled');
      await tester.tap(find.byType(Switch));
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(find.byType(Switch)).value, isTrue);
      expect(client.setCalls, isEmpty, reason: 'edits alone must not save');

      await tapSave(tester, 'Save audio device');

      expect(client.setCalls, hasLength(1));
      expect(client.setCalls.single.$1, 'audio-device');
      expect(client.setCalls.single.$2, <String, dynamic>{
        'selectedInputDevice': 'mic-2',
        'selectedOutputDevice': 'spk-2',
        'inputEnabled': true,
        'unknownAudio': 'keep-audio',
      });
      await scrollToText(tester, 'audio-device settings saved.');
      expect(find.text('audio-device settings saved.'), findsWidgets);
    });

    testWidgets('switch off is persisted when toggled from on', (tester) async {
      final client = _Client();
      client.sections['audio-device']!['inputEnabled'] = true;
      await pumpLoaded(tester, client);
      await scrollToText(tester, 'Microphone input enabled');
      expect(tester.widget<Switch>(find.byType(Switch)).value, isTrue);

      await tester.tap(find.byType(Switch));
      await tester.pumpAndSettle();
      await tapSave(tester, 'Save audio device');

      expect(client.setCalls.single.$2['inputEnabled'], isFalse);
      expect(client.setCalls.single.$2['selectedInputDevice'], 'mic-1');
    });
  });

  group('local LLM save and validation', () {
    testWidgets('parses typed numeric values and preserves unknown keys', (
      tester,
    ) async {
      final client = await pumpLoaded(tester, _Client());
      await enter(tester, 'GGUF model path', '  /models/b.gguf ');
      await enter(tester, 'Context size', '16384');
      await enter(tester, 'Temperature', '0.25');
      await enter(tester, 'Max tokens', '2048');
      await enter(tester, 'GPU layers', '0');

      await tapSave(tester, 'Save local LLM');

      expect(client.setCalls.single.$1, 'local-llm');
      expect(client.setCalls.single.$2, <String, dynamic>{
        'modelPath': '/models/b.gguf',
        'contextSize': 16384,
        'temperature': 0.25,
        'maxTokens': 2048,
        'gpuLayers': 0,
        'unknownLlm': 'keep-llm',
      });
      await scrollToText(tester, 'local-llm settings saved.');
      expect(find.text('local-llm settings saved.'), findsWidgets);
    });

    testWidgets('blank numeric fields keep loaded draft values', (tester) async {
      final client = await pumpLoaded(tester, _Client());
      await enter(tester, 'Context size', '');
      await enter(tester, 'Temperature', '');

      await tapSave(tester, 'Save local LLM');

      final payload = client.setCalls.single.$2;
      expect(payload['contextSize'], 8192);
      expect(payload['temperature'], 0.7);
      expect(payload['maxTokens'], 1024);
      expect(payload['gpuLayers'], 12);
    });

    testWidgets('non-integer context blocks save, then correction succeeds', (
      tester,
    ) async {
      final client = await pumpLoaded(tester, _Client());
      await enter(tester, 'Context size', 'eight-k');
      await enter(tester, 'Temperature', 'not-a-number');

      await tapSave(tester, 'Save local LLM');

      expect(client.setCalls, isEmpty);
      await scrollToText(tester, 'Context size must be an integer.');
      expect(find.text('Context size must be an integer.'), findsWidgets);
      expect(
        tester.widget<FilledButton>(
          find.widgetWithText(FilledButton, 'Save local LLM'),
        ).onPressed,
        isNotNull,
        reason: 'busy must clear after validation failure',
      );

      await enter(tester, 'Context size', '4096');
      await enter(tester, 'Temperature', '0.5');
      await tapSave(tester, 'Save local LLM');
      expect(client.setCalls.single.$2['contextSize'], 4096);
      expect(client.setCalls.single.$2['temperature'], 0.5);
    });

    testWidgets('non-number temperature blocks save', (tester) async {
      final client = await pumpLoaded(tester, _Client());
      await enter(tester, 'Temperature', 'warm');

      await tapSave(tester, 'Save local LLM');

      expect(client.setCalls, isEmpty);
      await scrollToText(tester, 'Temperature must be a number.');
      expect(find.text('Temperature must be a number.'), findsWidgets);

      for (final invalid in ['NaN', 'Infinity', '1e999']) {
        await enter(tester, 'Temperature', invalid);
        await tapSave(tester, 'Save local LLM');
        expect(client.setCalls, isEmpty, reason: invalid);
        expect(find.text('Temperature must be a number.'), findsOneWidget);
      }
      await enter(tester, 'Temperature', '0.5');
      await tapSave(tester, 'Save local LLM');
      expect(client.setCalls.single.$2['temperature'], 0.5);
      expect(find.text('Temperature must be a number.'), findsNothing);
    });

    testWidgets('non-integer max tokens blocks save', (tester) async {
      final client = await pumpLoaded(tester, _Client());
      await enter(tester, 'Max tokens', '2.5');

      await tapSave(tester, 'Save local LLM');

      expect(client.setCalls, isEmpty);
      await scrollToText(tester, 'Max tokens must be an integer.');
      expect(find.text('Max tokens must be an integer.'), findsWidgets);
    });

    testWidgets('non-integer GPU layers blocks save', (tester) async {
      final client = await pumpLoaded(tester, _Client());
      await enter(tester, 'GPU layers', 'many');

      await tapSave(tester, 'Save local LLM');

      expect(client.setCalls, isEmpty);
      await scrollToText(tester, 'GPU layers must be an integer.');
      expect(find.text('GPU layers must be an integer.'), findsWidgets);
    });
  });

  group('consciousness save', () {
    testWidgets('trims provider/model fields and preserves unknown keys', (
      tester,
    ) async {
      final client = _Client();
      client.sections['consciousness']!['activeProvider'] = 'anthropic:old';
      await pumpLoaded(tester, client);
      await enter(tester, 'Active model ID', 'changed');
      await tapSave(tester, 'Save consciousness');
      expect(client.setCalls.single.$2.containsKey('activeProvider'), isFalse);
      expect(client.setCalls.single.$2['activeModel'], 'changed');
      expect(client.setCalls.single.$2['activeCustomModel'], isEmpty);
      expect(client.setCalls.single.$2['unknownConscious'], 'keep-conscious');
      expect(fieldText(tester, 'Active provider ID'), 'anthropic:old');
      expect(fieldText(tester, 'Custom model name'), isEmpty);
      client.setCalls.clear();
      await enter(tester, 'Active provider ID', 'openai:openai:team:eu');
      await tapSave(tester, 'Save consciousness');
      expect(client.setCalls, isEmpty);
      expect(find.text('Choose a local or OpenAI-compatible provider.'), findsOneWidget);
      await enter(tester, 'Active provider ID', '  prov-2:team:eu ');
      await enter(tester, 'Active model ID', ' model-2  ');
      await enter(tester, 'Custom model name', ' custom-2 ');

      await tapSave(tester, 'Save consciousness');

      expect(client.setCalls.single.$1, 'consciousness');
      expect(client.setCalls.single.$2, <String, dynamic>{
        'activeProvider': 'prov-2:team:eu',
        'activeModel': 'model-2',
        'activeCustomModel': 'custom-2',
        'unknownConscious': 'keep-conscious',
      });
      await scrollToText(tester, 'consciousness settings saved.');
      expect(find.text('consciousness settings saved.'), findsWidgets);
    });
  });

  group('save failures and busy state', () {
    testWidgets('daemon rejection shows could-not-save error', (tester) async {
      final client = await pumpLoaded(tester, _Client()..setResult = false);
      await enter(tester, 'Active model ID', 'model-2');

      await tapSave(tester, 'Save consciousness');

      expect(client.setCalls, hasLength(1));
      expect(fieldText(tester, 'Custom model name'), 'custom-1');
      await scrollToText(tester, 'Could not save consciousness settings.');
      expect(
        find.text('Could not save consciousness settings.'),
        findsWidgets,
      );
      expect(
        tester.widget<TextField>(field('Active model ID')).enabled,
        isTrue,
      );
    });

    testWidgets('daemon exception on save shows safe connection error', (
      tester,
    ) async {
      await pumpLoaded(
        tester,
        _Client()
          ..setError = (_) => const DaemonClientException(
                kind: DaemonFailureKind.timeout,
                message: 'secret=abc',
              ),
      );
      await tapSave(tester, 'Save audio device');

      await scrollToText(
        tester,
        'The daemon did not respond in time. Please retry.',
      );
      expect(
        find.text('The daemon did not respond in time. Please retry.'),
        findsWidgets,
      );
      expect(find.textContaining('secret=abc'), findsNothing);
      expect(
        tester.widget<TextField>(field('Input device ID')).enabled,
        isTrue,
      );
    });

    testWidgets('non-daemon exception on save shows generic save error', (
      tester,
    ) async {
      await pumpLoaded(
        tester,
        _Client()..setError = (_) => StateError('nope'),
      );
      await tapSave(tester, 'Save local LLM');

      await scrollToText(tester, 'Settings could not be saved.');
      expect(find.text('Settings could not be saved.'), findsWidgets);
    });

    testWidgets('busy during save disables fields, switch and buttons', (
      tester,
    ) async {
      final gate = Completer<void>();
      final client = await pumpLoaded(tester, _Client()..setGate = gate);
      await enter(tester, 'Input device ID', 'mic-9');

      final saveFinder = find.widgetWithText(FilledButton, 'Save audio device');
      await tester.ensureVisible(saveFinder);
      await tester.pumpAndSettle();
      tester.widget<FilledButton>(saveFinder).onPressed!();
      await tester.pump();

      expect(client.setCalls, hasLength(1));
      expect(tester.widget<FilledButton>(saveFinder).onPressed, isNull);
      expect(
        tester.widget<TextField>(field('Input device ID')).enabled,
        isFalse,
      );
      expect(
        tester.widget<TextField>(field('GGUF model path')).enabled,
        isFalse,
      );
      await scrollToText(tester, 'Microphone input enabled');
      await tester.pump();
      expect(
        tester.widget<SwitchListTile>(find.byType(SwitchListTile)).onChanged,
        isNull,
      );

      client.setGate = null;
      gate.complete();
      await tester.pumpAndSettle();

      expect(tester.widget<FilledButton>(saveFinder).onPressed, isNotNull);
      expect(
        tester.widget<TextField>(field('Input device ID')).enabled,
        isTrue,
      );
      await scrollToText(tester, 'audio-device settings saved.');
      expect(find.text('audio-device settings saved.'), findsWidgets);
    });

    testWidgets('unmount during save ignores late completion', (tester) async {
      final gate = Completer<void>();
      final client = await pumpLoaded(tester, _Client()..setGate = gate);

      final saveFinder = find.widgetWithText(FilledButton, 'Save audio device');
      await tester.ensureVisible(saveFinder);
      await tester.pumpAndSettle();
      tester.widget<FilledButton>(saveFinder).onPressed!();
      await tester.pump();
      expect(client.setCalls, hasLength(1));

      await tester.pumpWidget(const SizedBox.shrink());
      client.setGate = null;
      gate.complete();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(tester.takeException(), isNull);
    });
  });
}
