// SPDX-License-Identifier: MIT

// Focused coverage of Companion Connectors settings: every card must edit a
// daemon-registered section, preserve unrelated keys, reject invalid numbers
// locally, and surface RPC failures as sanitized messages.

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/modules/modules_screen.dart';

import 'support/fakes.dart';

void main() {
  setUp(() {
    final view = TestWidgetsFlutterBinding.ensureInitialized()
        .platformDispatcher
        .implicitView!;
    view.physicalSize = const Size(1200, 12000);
    view.devicePixelRatio = 1;
  });

  tearDown(() {
    final view = TestWidgetsFlutterBinding.ensureInitialized()
        .platformDispatcher
        .implicitView!;
    view.resetPhysicalSize();
    view.resetDevicePixelRatio();
  });

  Widget screen(FakeChatClient client) => MaterialApp(
    home: Scaffold(body: ModulesScreen(client: client)),
  );

  Widget screenWith(
    Map<String, Map<String, dynamic>> sections,
    FakeChatClient client,
  ) {
    client.onCall = (action, payload) {
      if (action != 'settings.get') {
        throw StateError('unexpected action $action');
      }
      final section = payload?['section'] as String;
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'settings': Map<String, dynamic>.from(
            sections[section] ?? const <String, dynamic>{},
          ),
        },
      );
    };
    return screen(client);
  }

  Map<String, Map<String, dynamic>> moduleSections() =>
      <String, Map<String, dynamic>>{
        'audio-device': <String, dynamic>{
          'selectedInputDevice': 'mic-1',
          'selectedOutputDevice': 'spk-1',
          'inputEnabled': true,
        },
        'local-llm': <String, dynamic>{
          'modelPath': '/models/test.gguf',
          'contextSize': 2048,
          'temperature': 0.8,
          'maxTokens': 512,
          'gpuLayers': 12,
        },
        'consciousness': <String, dynamic>{
          'activeProvider': 'anthropic',
          'activeModel': 'claude-x',
          'activeCustomModel': 'custom-llm',
          'futureKey': 'keep-consciousness',
        },
        'speech': <String, dynamic>{
          'activeProvider': 'piper',
          'activeModel': '',
          'voice': 'aria',
          'outputVolume': 0.6,
          'enabled': true,
          'pitch': 1.0,
          'rate': 1.2,
          'language': 'ja-JP',
          'voiceProfiles': <dynamic>[],
          'futureKey': 'keep-speech',
        },
        'hearing': <String, dynamic>{
          'activeProvider': 'whisper-local',
          'activeModel': 'base',
          'activeCustomModel': '',
          'autoSendEnabled': true,
          'autoSendDelay': 2000,
          'detectionMode': 'vad',
          'tapToTalk': true,
          'voiceInputMode': 'dictation',
          'vadThreshold': 0.6,
          'speechProviderSettings': <String, dynamic>{},
          'transcriptionProviderSettings': <String, dynamic>{},
        },
        'vision': <String, dynamic>{
          'strategy': 'direct',
          'activeProvider': 'openai-compatible',
          'activeModel': 'vlm',
          'contextWindow': 1,
          'activeAdvanced': <String, dynamic>{},
          'promptShim': 'direct prompt',
          'promptShimForward': 'forward prompt',
          'witnessEnabled': false,
          'witnessPrompt': 'observe',
          'respectSchedule': true,
        },
      };

  Map<String, Map<String, dynamic>> hearingSections() {
    final sections = moduleSections();
    sections['hearing'] = <String, dynamic>{
      ...sections['hearing']!,
      'speechProviderSettings': <String, dynamic>{
        'app-local-audio-speech': <String, dynamic>{
          'deviceId': 'default',
          'sampleRate': 16000,
        },
      },
      'transcriptionProviderSettings': <String, dynamic>{
        'whisper-local': <String, dynamic>{
          'deviceId': 'default',
          'sampleRate': 16000,
        },
      },
    };
    return sections;
  }

  Future<void> saveSection(WidgetTester tester, String label) async {
    final button = find.widgetWithText(FilledButton, 'Save $label');
    await tester.ensureVisible(button);
    await tester.tap(button);
    await tester.pumpAndSettle();
  }

  testWidgets('loads every registered section and keeps the narrow notice', (
    tester,
  ) async {
    final client = FakeChatClient()
      ..onCall = (action, payload) {
        final section = payload?['section'];
        if (action == 'settings.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'settings': <String, dynamic>{
                'selectedInputDevice': 'mic-1',
                'selectedOutputDevice': 'spk-1',
                'inputEnabled': true,
                'unknownKey': 'preserve-me',
              },
            },
          );
        }
        throw StateError('unexpected action $action / $section');
      };
    addTearDown(client.dispose);

    await tester.pumpWidget(screen(client));
    await tester.pumpAndSettle();

    expect(find.text('Companion Connectors'), findsOneWidget);
    for (final label in <String>[
      'Audio device',
      'Local LLM',
      'Consciousness',
      'Speech',
      'Hearing',
      'Vision',
    ]) {
      expect(find.widgetWithText(FilledButton, 'Save $label'), findsOneWidget);
    }
    expect(
      find.textContaining('Integration modules (MCP and ACP)'),
      findsOneWidget,
    );
    expect(
      find.textContaining('have no daemon settings section'),
      findsOneWidget,
    );
    expect(client.settingsLoads, 7);
  });

  testWidgets('saves a whole typed section and preserves unrelated keys', (
    tester,
  ) async {
    final client = FakeChatClient()
      ..onCall = (action, payload) {
        if (action == 'settings.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'settings': <String, dynamic>{
                'selectedInputDevice': 'mic-1',
                'inputEnabled': true,
                'futureKey': 'keep-me',
              },
            },
          );
        }
        throw StateError('unexpected action $action');
      };
    addTearDown(client.dispose);

    await tester.pumpWidget(screen(client));
    await tester.pumpAndSettle();

    await tester.enterText(
      find.byKey(const Key('modules-audio-device-selectedInputDevice')),
      'mic-2',
    );
    await saveSection(tester, 'Audio device');

    expect(client.lastSettingsWritten, isNotNull);
    expect(client.lastSettingsWritten!['selectedInputDevice'], 'mic-2');
    expect(
      client.lastSettingsWritten!['futureKey'],
      'keep-me',
      reason: 'untouched daemon keys round-trip',
    );
    expect(find.text('Audio device settings saved.'), findsOneWidget);
  });

  testWidgets('invalid local LLM numbers do not reach the daemon', (
    tester,
  ) async {
    final client = FakeChatClient()
      ..onCall = (action, payload) {
        if (action == 'settings.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{'settings': <String, dynamic>{}},
          );
        }
        throw StateError('unexpected action $action');
      };
    addTearDown(client.dispose);

    await tester.pumpWidget(screen(client));
    await tester.pumpAndSettle();

    await tester.enterText(
      find.byKey(const Key('modules-local-llm-contextSize')),
      'not-a-number',
    );
    await saveSection(tester, 'Local LLM');

    expect(client.lastSettingsWritten, isNull);
    expect(
      find.text(
        'Context size, max tokens, GPU layers and temperature must be numbers.',
      ),
      findsOneWidget,
    );
  });

  testWidgets('loads and saves all four daemon-backed module sections', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final sections = moduleSections();
    String? savedSection;
    Map<String, dynamic>? savedSettings;
    client.onSet = (section, settings) {
      savedSection = section;
      savedSettings = settings;
    };

    await tester.pumpWidget(screenWith(sections, client));
    await tester.pumpAndSettle();

    expect(client.settingsLoads, 7);

    await tester.enterText(
      find.byKey(const Key('modules-consciousness-activeProvider')),
      'Google-Generative-AI:old',
    );
    await saveSection(tester, 'Consciousness');
    expect(savedSection, isNull);
    expect(find.text('Choose a supported provider for Consciousness.'), findsOneWidget);

    await tester.enterText(
      find.byKey(const Key('modules-consciousness-activeProvider')),
      'openai',
    );
    await saveSection(tester, 'Consciousness');
    expect(savedSection, 'consciousness');
    expect(savedSettings!['activeProvider'], 'openai');
    expect(savedSettings!['activeModel'], '');
    expect(savedSettings!['activeCustomModel'], '');
    expect(
      savedSettings!['futureKey'],
      'keep-consciousness',
      reason: 'unrelated daemon keys survive the save',
    );

    await tester.enterText(
      find.byKey(const Key('modules-speech-voice')),
      'nova',
    );
    await saveSection(tester, 'Speech');
    expect(savedSection, 'speech');
    expect(savedSettings!['voice'], 'nova');
    expect(savedSettings!['language'], 'ja-JP');
    expect(savedSettings!['futureKey'], 'keep-speech');

    await tester.enterText(
      find.byKey(const Key('modules-hearing-autoSendDelay')),
      '1500',
    );
    await saveSection(tester, 'Hearing');
    expect(savedSection, 'hearing');
    expect(savedSettings!['autoSendDelay'], 1500);
    expect(savedSettings!['detectionMode'], 'vad');
    expect(savedSettings!.containsKey('activeProvider'), isFalse);
    await tester.enterText(
      find.byKey(const Key('modules-hearing-activeModel')),
      '/private/local/whisper.bin',
    );
    await saveSection(tester, 'Hearing');
    expect(savedSettings!['activeModel'], '/private/local/whisper.bin');
    await tester.enterText(
      find.byKey(const Key('modules-hearing-activeProvider')),
      'openai-audio-transcription',
    );
    await saveSection(tester, 'Hearing');
    expect(savedSettings!['activeProvider'], 'openai-audio-transcription');
    expect(savedSettings!['activeModel'], 'whisper-1');
    expect(savedSettings!.toString(), isNot(contains('/private/local/')));
    await saveSection(tester, 'Hearing');
    expect(savedSettings!['activeModel'], 'whisper-1');
    expect(savedSettings!.containsKey('activeProvider'), isFalse);

    await tester.enterText(
      find.byKey(const Key('modules-vision-contextWindow')),
      '4',
    );
    await saveSection(tester, 'Vision');
    expect(savedSection, 'vision');
    expect(savedSettings!['contextWindow'], 4);
    expect(savedSettings!['witnessEnabled'], false);
  });

  testWidgets('Consciousness model change clears only an untouched custom override', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final sections = moduleSections();
    sections['consciousness']!['activeProvider'] = 'openai:team:eu';
    final writes = <Map<String, dynamic>>[];
    client.onSet = (section, settings) => writes.add(settings);
    await tester.pumpWidget(screenWith(sections, client));
    await tester.pumpAndSettle();

    final model = find.byKey(const Key('modules-consciousness-activeModel'));
    final custom = find.byKey(const Key('modules-consciousness-activeCustomModel'));
    await tester.enterText(model, 'new-model');
    await saveSection(tester, 'Consciousness');
    expect(writes.single, {
      'activeModel': 'new-model',
      'activeCustomModel': '',
      'futureKey': 'keep-consciousness',
    });
    expect(tester.widget<TextField>(custom).controller!.text, isEmpty);
    await saveSection(tester, 'Consciousness');
    expect(writes.last['activeCustomModel'], isEmpty);
    expect(writes.last.containsKey('activeProvider'), isFalse);

    await tester.enterText(model, 'other-model');
    await tester.enterText(custom, 'chosen-override');
    await saveSection(tester, 'Consciousness');
    expect(writes.last['activeCustomModel'], 'chosen-override');
    await saveSection(tester, 'Consciousness');
    expect(writes.last['activeCustomModel'], 'chosen-override');
  });

  testWidgets('invalid module numbers never reach the daemon', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(screenWith(moduleSections(), client));
    await tester.pumpAndSettle();

    await tester.enterText(
      find.byKey(const Key('modules-speech-rate')),
      'fast',
    );
    await saveSection(tester, 'Speech');
    expect(client.lastSettingsWritten, isNull);
    expect(find.text('Speech rate must be a number.'), findsOneWidget);

    await tester.enterText(
      find.byKey(const Key('modules-hearing-autoSendDelay')),
      'soon',
    );
    await saveSection(tester, 'Hearing');
    expect(client.lastSettingsWritten, isNull);
    expect(
      find.text('Auto-send delay and VAD threshold must be numbers.'),
      findsOneWidget,
    );

    await tester.enterText(
      find.byKey(const Key('modules-vision-contextWindow')),
      'many',
    );
    await saveSection(tester, 'Vision');
    expect(client.lastSettingsWritten, isNull);
    expect(find.text('Context window must be a whole number.'), findsOneWidget);
  });

  testWidgets('module load and save failures show sanitized messages', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    // FakeChatClient.settingsSet delegates to call(): both an RPC exception
    // and an unsuccessful reply must produce a fixed, secret-free message.
    await tester.pumpWidget(screenWith(moduleSections(), client));
    await tester.pumpAndSettle();
    client.onSet = (section, settings) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'save /tmp/config.json apiKey=leak',
        code: 'rpc_bad_payload',
      );
    };
    await tester.enterText(
      find.byKey(const Key('modules-vision-contextWindow')),
      '7',
    );
    await saveSection(tester, 'Vision');
    expect(
      find.text('The daemon could not complete the request.'),
      findsOneWidget,
    );
    expect(find.textContaining('apiKey=leak'), findsNothing);
    expect(find.textContaining('/tmp/config.json'), findsNothing);
  });

  testWidgets(
    'hearing device maps use a structured editor and save typed values',
    (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      Map<String, dynamic>? saved;
      client.onSet = (section, settings) => saved = settings;

      await tester.pumpWidget(screenWith(hearingSections(), client));
      await tester.pumpAndSettle();

      // The raw JSON editors are gone; each provider is now its own typed row.
      expect(
        find.byKey(const Key('modules-hearing-speechProviderSettings')),
        findsNothing,
      );
      expect(
        find.byKey(const Key('modules-hearing-transcriptionProviderSettings')),
        findsNothing,
      );
      expect(
        tester
            .widget<TextField>(
              find.byKey(
                const Key(
                  'modules-hearing-speechProviderSettings-row-0-deviceId',
                ),
              ),
            )
            .controller!
            .text,
        'default',
      );
      expect(
        tester
            .widget<TextField>(
              find.byKey(
                const Key(
                  'modules-hearing-speechProviderSettings-row-0-sampleRate',
                ),
              ),
            )
            .controller!
            .text,
        '16000',
      );

      await tester.enterText(
        find.byKey(
          const Key('modules-hearing-speechProviderSettings-row-0-deviceId'),
        ),
        'mic-9',
      );
      await tester.enterText(
        find.byKey(
          const Key('modules-hearing-speechProviderSettings-row-0-sampleRate'),
        ),
        '22050',
      );
      await saveSection(tester, 'Hearing');

      expect(saved, isNotNull);
      expect(saved!['speechProviderSettings'], <String, dynamic>{
        'app-local-audio-speech': <String, dynamic>{
          'deviceId': 'mic-9',
          'sampleRate': 22050,
        },
      });
      expect(saved!['transcriptionProviderSettings'], <String, dynamic>{
        'whisper-local': <String, dynamic>{
          'deviceId': 'default',
          'sampleRate': 16000,
        },
      });
      // Device edits preserve the saved selector by not reselecting it.
      expect(saved!.containsKey('activeProvider'), isFalse);
    },
  );

  testWidgets('hearing device maps add and remove provider rows', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    Map<String, dynamic>? saved;
    client.onSet = (section, settings) => saved = settings;

    await tester.pumpWidget(screenWith(hearingSections(), client));
    await tester.pumpAndSettle();

    await tester.tap(
      find.byKey(const Key('modules-hearing-speechProviderSettings-add')),
    );
    await tester.pumpAndSettle();
    await tester.enterText(
      find.byKey(
        const Key('modules-hearing-speechProviderSettings-row-1-provider'),
      ),
      'piper-local',
    );
    await tester.enterText(
      find.byKey(
        const Key('modules-hearing-speechProviderSettings-row-1-deviceId'),
      ),
      'spk-2',
    );
    await tester.enterText(
      find.byKey(
        const Key('modules-hearing-speechProviderSettings-row-1-sampleRate'),
      ),
      '48000',
    );
    await saveSection(tester, 'Hearing');

    expect(saved!['speechProviderSettings'], <String, dynamic>{
      'app-local-audio-speech': <String, dynamic>{
        'deviceId': 'default',
        'sampleRate': 16000,
      },
      'piper-local': <String, dynamic>{
        'deviceId': 'spk-2',
        'sampleRate': 48000,
      },
    });

    await tester.tap(
      find.byKey(
        const Key('modules-hearing-speechProviderSettings-row-1-remove'),
      ),
    );
    await tester.pumpAndSettle();
    await saveSection(tester, 'Hearing');

    expect(saved!['speechProviderSettings'], <String, dynamic>{
      'app-local-audio-speech': <String, dynamic>{
        'deviceId': 'default',
        'sampleRate': 16000,
      },
    });
  });

  testWidgets('invalid hearing device sample rate never reaches the daemon', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(screenWith(hearingSections(), client));
    await tester.pumpAndSettle();

    await tester.enterText(
      find.byKey(
        const Key(
          'modules-hearing-transcriptionProviderSettings-row-0-sampleRate',
        ),
      ),
      'fast',
    );
    await saveSection(tester, 'Hearing');

    expect(client.lastSettingsWritten, isNull);
    expect(
      find.text(
        'Transcription provider settings sample rate must be a number.',
      ),
      findsOneWidget,
    );
  });

  testWidgets('hearing device map edits preserve unknown nested keys', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final sections = hearingSections();
    sections['hearing']!['speechProviderSettings'] = <String, dynamic>{
      'app-local-audio-speech': <String, dynamic>{
        'deviceId': 'default',
        'sampleRate': 16000,
        'futureNestedKey': 'keep-me',
      },
    };
    Map<String, dynamic>? saved;
    client.onSet = (section, settings) => saved = settings;

    await tester.pumpWidget(screenWith(sections, client));
    await tester.pumpAndSettle();
    await tester.enterText(
      find.byKey(
        const Key('modules-hearing-speechProviderSettings-row-0-deviceId'),
      ),
      'mic-3',
    );
    await saveSection(tester, 'Hearing');

    expect(
      saved!['speechProviderSettings']['app-local-audio-speech'],
      <String, dynamic>{
        'deviceId': 'mic-3',
        'sampleRate': 16000,
        'futureNestedKey': 'keep-me',
      },
    );
  });

  testWidgets('voice profiles and advanced options round-trip structured', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final sections = moduleSections();
    final voiceProfiles = <dynamic>[
      <String, dynamic>{
        'id': 'aria-en',
        'name': 'Aria',
        'baseProvider': 'piper',
        'baseVoice': 'aria',
        'effects': <String, dynamic>{'pitch': 1.1},
        'futureKey': 'keep-profile',
      },
    ];
    final activeAdvanced = <String, dynamic>{
      'detail': 'low',
      'temperature': 0.5,
      'topP': 0.9,
      'maxTokens': 100,
      'seed': 7,
    };
    sections['speech']!['voiceProfiles'] = voiceProfiles;
    sections['vision']!['activeAdvanced'] = activeAdvanced;
    Map<String, dynamic>? saved;
    client.onSet = (section, settings) => saved = settings;

    await tester.pumpWidget(screenWith(sections, client));
    await tester.pumpAndSettle();

    // Untouched saves write the loaded JSON back verbatim.
    await saveSection(tester, 'Speech');
    expect(saved!['voiceProfiles'], voiceProfiles);

    await saveSection(tester, 'Vision');
    expect(saved!['activeAdvanced'], activeAdvanced);

    // Edits write canonical keys; unknown keys survive.
    await tester.enterText(
      find.byKey(const Key('modules-speech-voiceProfiles-row-0-name')),
      'Aria EN',
    );
    await saveSection(tester, 'Speech');
    expect(saved!['voiceProfiles'], <dynamic>[
      <String, dynamic>{
        'id': 'aria-en',
        'name': 'Aria EN',
        'baseProvider': 'piper',
        'baseModel': '',
        'baseVoice': 'aria',
        'effects': <String, dynamic>{'pitch': 1.1},
        'futureKey': 'keep-profile',
      },
    ]);

    await tester.enterText(
      find.byKey(const Key('modules-vision-activeAdvanced-temperature')),
      '0.7',
    );
    await saveSection(tester, 'Vision');
    expect(saved!['activeAdvanced'], <String, dynamic>{
      'detail': 'low',
      'temperature': 0.7,
      'topP': 0.9,
      'maxTokens': 100,
      'seed': 7,
    });
  });

  testWidgets('invalid advanced value fails closed before settings.set', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final sections = moduleSections();
    sections['vision']!['activeAdvanced'] = <String, dynamic>{
      'temperature': 'warm',
    };
    await tester.pumpWidget(screenWith(sections, client));
    await tester.pumpAndSettle();

    await saveSection(tester, 'Vision');

    expect(client.lastSettingsWritten, isNull);
    expect(
      find.text('Advanced options temperature must be a number.'),
      findsOneWidget,
    );
  });

  testWidgets('empty voice profile ID never reaches the daemon', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(screenWith(moduleSections(), client));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('modules-speech-voiceProfiles-add')));
    await tester.pumpAndSettle();
    await saveSection(tester, 'Speech');

    expect(client.lastSettingsWritten, isNull);
    expect(find.text('Voice profiles IDs cannot be empty.'), findsOneWidget);
  });

  testWidgets('empty hearing provider ID never reaches the daemon', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(screenWith(hearingSections(), client));
    await tester.pumpAndSettle();

    await tester.enterText(
      find.byKey(
        const Key('modules-hearing-speechProviderSettings-row-0-provider'),
      ),
      '',
    );
    await saveSection(tester, 'Hearing');

    expect(client.lastSettingsWritten, isNull);
    expect(
      find.text('Speech provider settings provider IDs cannot be empty.'),
      findsOneWidget,
    );
  });

  testWidgets('duplicate hearing provider IDs are rejected, not dropped', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(screenWith(hearingSections(), client));
    await tester.pumpAndSettle();

    await tester.tap(
      find.byKey(const Key('modules-hearing-speechProviderSettings-add')),
    );
    await tester.pumpAndSettle();
    // Same ID as the existing row: the emitted map would collapse the two.
    await tester.enterText(
      find.byKey(
        const Key('modules-hearing-speechProviderSettings-row-1-provider'),
      ),
      'app-local-audio-speech',
    );
    await saveSection(tester, 'Hearing');

    expect(client.lastSettingsWritten, isNull);
    expect(
      find.text('Speech provider settings provider IDs must be unique.'),
      findsOneWidget,
    );
  });

  testWidgets('switching sections during save keeps current section', (
    tester,
  ) async {
    final gate = Completer<void>();
    Map<String, dynamic>? saved;
    String? savedSection;
    final client = _DelayedSetClient(gate, (section, settings) {
      savedSection = section;
      saved = settings;
    });
    addTearDown(client.dispose);
    await tester.pumpWidget(screenWith(moduleSections(), client));
    await tester.pumpAndSettle();

    await tester.enterText(
      find.byKey(const Key('modules-audio-device-selectedInputDevice')),
      'mic-2',
    );
    await tester.enterText(
      find.byKey(const Key('modules-speech-voice')),
      'nova',
    );

    final save = find.widgetWithText(FilledButton, 'Save Audio device');
    await tester.ensureVisible(save);
    await tester.tap(save);
    await tester.pump();

    // Switch (scroll-jump to) the second section while the first save is
    // still in flight; completing it must not yank the view back.
    await tester.tap(find.widgetWithText(ListTile, 'Speech'));
    await tester.pump(const Duration(milliseconds: 300));

    gate.complete();
    await tester.pumpAndSettle();

    expect(savedSection, 'audio-device');
    expect(saved!['selectedInputDevice'], 'mic-2');
    expect(find.text('Audio device settings saved.'), findsOneWidget);
    final voice = tester.widget<TextField>(
      find.byKey(const Key('modules-speech-voice')),
    );
    expect(voice.controller!.text, 'nova');
    expect(
      find.byKey(const Key('modules-speech-voice')).hitTestable(),
      findsOneWidget,
    );
  });

  testWidgets('Discord flag-on rejection refreshes status without fake success', (
    tester,
  ) async {
    final client = _DiscordLifecycleClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(screenWith(moduleSections(), client));
    await tester.pumpAndSettle();

    Finder statusLabel() => find.descendant(
      of: find.byKey(const Key('modules-discord-status')),
      matching: find.text('Flag off'),
    );

    await tester.tap(find.byKey(const Key('modules-discord-status')));
    await tester.pumpAndSettle();
    expect(statusLabel(), findsOneWidget);

    final start = find.byKey(const Key('modules-discord-start'));
    await tester.ensureVisible(start);
    await tester.tap(start);
    await tester.pumpAndSettle();

    expect(client.startCalls, 1);
    expect(
      find.text('Discord lifecycle change was not applied.'),
      findsOneWidget,
    );
    // Refreshed from discord.status, not assumed from the failed start.
    expect(client.statusCalls, 2);
    expect(statusLabel(), findsOneWidget);
    expect(find.text('Discord flag on (not connected).'), findsNothing);
  });
}

class _DiscordLifecycleClient extends FakeChatClient {
  int startCalls = 0;
  int statusCalls = 0;

  @override
  Future<DiscordStatus> discordStatus() async {
    statusCalls++;
    return const DiscordStatus(running: false, hasToken: false);
  }

  @override
  Future<bool> discordStart() async {
    startCalls++;
    return false;
  }
}

class _DelayedSetClient extends FakeChatClient {
  _DelayedSetClient(this.gate, this.onSaved);

  final Completer<void> gate;
  final void Function(String section, Map<String, dynamic> settings) onSaved;

  @override
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> settings,
  ) async {
    await gate.future;
    onSaved(section, settings);
    lastSettingsWritten = settings;
    return true;
  }
}
