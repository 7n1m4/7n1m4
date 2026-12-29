// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:plugin_platform_interface/plugin_platform_interface.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/cards/cards_screen.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/onboarding_flow.dart';
import 'package:anima_control/features/onboarding/step_defs.dart';
import 'package:anima_control/features/onboarding/steps/onboarding_step_view.dart';
import 'package:anima_control/legacy/onboarding/use_starter_card_commit.dart';

import '../support/fakes.dart';

typedef _SettingsWrite = ({String section, Map<String, dynamic> settings});

class _WizardClient extends FakeChatClient {
  _WizardClient(this.draft);

  final Map<String, dynamic> draft;
  final writes = <_SettingsWrite>[];
  final events = <String>[];
  final documents = <Map<String, dynamic>>[];
  final failures = <String>{};
  final providers = <Map<String, dynamic>>[
    {'id': 'anthropic', 'kind': 'open-ai-compatible', 'enabled': true},
    {'id': 'kilo', 'kind': 'open-ai-compatible', 'enabled': true},
  ];
  Object? commitError;
  Completer<CardWriteResult>? commitGate;
  Completer<bool>? preferenceGate;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async => {
    onboardingDraftKey: draft,
  };

  @override
  Future<List<Map<String, dynamic>>> providersList() async => providers;

  @override
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> settings,
  ) async {
    if (section != onboardingSettingsSection) {
      events.add(section);
      writes.add((section: section, settings: settings));
      if (failures.contains(section)) throw StateError('$section unavailable');
      final gate = preferenceGate;
      if (gate != null) return gate.future;
    }
    return true;
  }

  @override
  Future<CardWriteResult> onboardingCommitStarter({
    required String name,
    required Map<String, dynamic> document,
  }) async {
    events.add('commit');
    documents.add(document);
    final error = commitError;
    if (error != null) throw error;
    final gate = commitGate;
    if (gate != null) return gate.future;
    return CardWriteResult(id: 'starter-1', name: name);
  }
}

Map<String, dynamic> _airi(Map<String, dynamic> document) =>
    ((document['data'] as Map<String, dynamic>)['extensions']
            as Map<String, dynamic>)['airi']
        as Map<String, dynamic>;

Future<void> _pumpWizard(
  WidgetTester tester,
  _WizardClient client, {
  required VoidCallback onFinish,
}) async {
  addTearDown(client.dispose);
  tester.view.physicalSize = const Size(1200, 2400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      home: OnboardingFlow(client: client, onFinish: onFinish, onSkip: () {}),
    ),
  );
  await tester.pumpAndSettle();
  for (var i = 0; i < 25; i++) {
    final step = tester.widget<OnboardingStepView>(
      find.byType(OnboardingStepView),
    );
    if (step.spec.id == OnboardingStepId.finale) return;
    final next = find.byTooltip('Next step');
    final target = next.evaluate().isEmpty ? find.text('Stage Finale') : next;
    await tester.ensureVisible(target);
    await tester.tap(target);
    await tester.pumpAndSettle();
  }
  fail('The wizard did not reach its finale');
}

Future<void> _launch(WidgetTester tester) async {
  final launch = find.text('Launch Anima Stage');
  await tester.ensureVisible(launch);
  await tester.tap(launch);
  await tester.pump();
  await tester.pump();
}

class _CardClient extends FakeChatClient {
  static const json =
      '{\n  "name": "ReLU — こんにちは", "spec": "chara_card_v3"\n}\n';
  Object? exportError;
  final exports = <Map<String, dynamic>?>[];

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    final Map<String, dynamic> data;
    switch (action) {
      case 'cards.list':
        data = {
          'cards': [
            {'id': 'card-1', 'name': 'ReLU'},
          ],
          'truncated': false,
        };
      case 'cards.get':
        data = {
          'card': {'name': 'ReLU'},
        };
      case 'cards.metadata':
        data = {'id': 'card-1', 'liked': false, 'bookmarked': false};
      case 'cards.export':
        exports.add(payload);
        if (exportError != null) throw exportError!;
        data = {'json': json};
      default:
        throw StateError('Unexpected RPC $action');
    }
    return RpcReply(action: action, ok: true, data: data);
  }
}

class _SavePicker extends FilePickerPlatform with MockPlatformInterfaceMixin {
  Uri? result;
  Object? error;
  String? fileName;
  Uint8List? bytes;
  String? mimeType;
  int calls = 0;

  @override
  Future<Uri?> saveFile({
    required String fileName,
    required Uint8List bytes,
    required String mimeType,
    String? dialogTitle,
    String? initialDirectory,
    Function(FilePickerStatus)? onFileSaving,
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    calls++;
    this.fileName = fileName;
    this.bytes = bytes;
    this.mimeType = mimeType;
    if (error != null) throw error!;
    return result;
  }
}

Future<void> _pumpCards(
  WidgetTester tester,
  _CardClient client,
  _SavePicker picker, {
  Future<String?> Function(String, String)? exportSaver,
}) async {
  addTearDown(client.dispose);
  final previous = FilePickerPlatform.instance;
  FilePickerPlatform.instance = picker;
  addTearDown(() => FilePickerPlatform.instance = previous);
  tester.view.physicalSize = const Size(1200, 2400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      home: CardsScreen(
        client: client,
        initialCardId: 'card-1',
        exportSaver: exportSaver,
      ),
    ),
  );
  await tester.pumpAndSettle();
}

Future<void> _export(WidgetTester tester) async {
  final button = find.widgetWithText(OutlinedButton, 'Export');
  await tester.scrollUntilVisible(
    button,
    500,
    scrollable: find
        .descendant(
          of: find.byType(ListView),
          matching: find.byType(Scrollable),
        )
        .first,
  );
  await tester.tap(button);
  await tester.pumpAndSettle();
  final scrollable = tester.state<ScrollableState>(
    find
        .descendant(
          of: find.byType(ListView),
          matching: find.byType(Scrollable),
        )
        .first,
  );
  scrollable.position.jumpTo(0);
  await tester.pumpAndSettle();
}

void main() {
  group('P2-6 onboarding preferences', () {
    test(
      'preference patches preserve aliases and omit absent or invalid choices',
      () {
        expect(OnboardingDraft().preferenceSettings, isEmpty);
        final legacy = OnboardingDraft({
          'language': 'ja',
          'ttsProvider': 'elevenlabs:old',
          'ttsModel': 'old-voice-model',
          'ttsVoiceId': 'old-voice',
          'sttProvider': 'browser',
          'hearingProvider': 'whisper-local',
          'sttModel': 'old-model',
        });
        expect(legacy.preferenceSettings, {
          'general': {'language': 'ja'},
        });
        expect(legacy.ttsProvider, 'elevenlabs:old');
        expect(legacy.sttProvider, 'browser');
        expect(
          OnboardingDraft({
            'themeMode': 42,
            'language': false,
            'ttsProvider': '  ',
            'speechProvider': ' pocket-tts-local ',
            'ttsModel': ' q4 ',
            'ttsVoiceId': ' aria ',
            'sttProvider': '',
            'hearingProvider': ' openai-audio-transcription ',
            'sttModel': ' tiny ',
          }).preferenceSettings,
          {
            'speech': {
              'activeProvider': 'pocket-tts-local',
              'activeModel': 'q4',
              'voice': 'aria',
            },
            'hearing': {
              'activeProvider': 'openai-audio-transcription',
              'activeModel': 'tiny',
              'activeCustomModel': '',
            },
          },
        );
      },
    );

    test(
      'native provider fallback and unknown pacing use the canonical rules',
      () {
        final client = FakeChatClient();
        addTearDown(client.dispose);
        final document = StarterCardCommit(
          client,
          draft: OnboardingDraft({
            'pacingPreset': 'unknown',
            'experienceArchetype': 'quiet',
          }),
          nativePlatform: true,
          availableProviders: const ['kilo'],
        ).buildDocument();
        expect(
          (_airi(document)['generation'] as Map)['provider'],
          'apple-core-ai',
        );
        expect(_airi(document)['acting'], {
          'pacing': {'enabled': false, 'pacingProfile': 'balanced'},
        });
      },
    );

    for (final preset in {
      'snappy': 'snappy',
      'balanced': 'balanced',
      'deep': 'deep_cot',
    }.entries) {
      test(
        'starter card persists ${preset.key} using the card pacing schema',
        () {
          final client = FakeChatClient();
          addTearDown(client.dispose);
          final document = StarterCardCommit(
            client,
            draft: OnboardingDraft({'pacingPreset': preset.key}),
          ).buildDocument();
          expect(_airi(document)['acting'], {
            'pacing': {'enabled': true, 'pacingProfile': preset.value},
          });
        },
      );
    }

    testWidgets(
      'finish applies every selected preference after the atomic card commit',
      (tester) async {
        final client = _WizardClient({
          'themeMode': 'dark',
          'language': 'ja',
          'pacingPreset': 'deep',
          'ttsProvider': 'pocket-tts-local',
          'ttsModel': 'pocket-model',
          'ttsVoiceId': 'aria',
          'sttProvider': 'whisper-local',
          'sttModel': 'whisper-tiny',
        });
        var finished = 0;
        await _pumpWizard(tester, client, onFinish: () => finished++);
        await _launch(tester);
        expect(client.events, [
          'commit',
          'theme',
          'general',
          'speech',
          'hearing',
        ]);
        expect(
          {for (final write in client.writes) write.section: write.settings},
          {
            'theme': {'dark': true},
            'general': {'language': 'ja'},
            'speech': {
              'activeProvider': 'pocket-tts-local',
              'activeModel': 'pocket-model',
              'voice': 'aria',
            },
            'hearing': {
              'activeProvider': 'whisper-local',
              'activeModel': 'whisper-tiny',
            },
          },
        );
        expect(
          (_airi(client.documents.single)['generation'] as Map)['provider'],
          'kilo',
          reason: 'the initial provider rule must use registered providers, not hardcode openai',
        );
        expect(finished, 1);

        await tester.pumpWidget(const SizedBox.shrink());
        final audio = OnboardingDraft({
          'sttProvider': 'whisper-local',
          'sttModel': '/private/models/whisper.bin',
          'ttsProvider': 'kokoro-local',
          'ttsModel': 'q4',
          'ttsVoiceId': 'af_bella',
        });
        for (final (id, label) in [
          (OnboardingStepId.hearing, 'OpenAI transcription (cloud)'),
          (OnboardingStepId.speech, 'OpenAI speech (cloud)'),
        ]) {
          await tester.pumpWidget(MaterialApp(
            home: Scaffold(
              body: OnboardingStepView(
                key: ValueKey(id),
                spec: onboardingStepSpecs.firstWhere((step) => step.id == id),
                draft: audio,
                onNext: () {},
              ),
            ),
          ));
          await tester.tap(find.text(label));
          await tester.pumpAndSettle();
        }
        expect(audio.preferenceSettings, {
          'hearing': {
            'activeProvider': 'openai-audio-transcription',
            'activeModel': 'whisper-1',
            'activeCustomModel': '',
          },
          'speech': {
            'activeProvider': 'openai-audio-speech',
            'activeModel': 'tts-1',
            'voice': 'alloy',
          },
        });
      },
    );

    testWidgets(
      'a failed preference section still applies the others and finishes',
      (tester) async {
        final client = _WizardClient({
          'themeMode': 'light',
          'language': 'en',
          'ttsProvider': 'kokoro-local',
          'sttProvider': 'openai-audio-transcription',
        })..failures.add('speech');
        var finished = 0;
        await _pumpWizard(tester, client, onFinish: () => finished++);
        await _launch(tester);
        expect(client.events, [
          'commit',
          'theme',
          'general',
          'speech',
          'hearing',
        ]);
        expect(client.writes.first.settings, {'dark': false});
        expect(finished, 1);
        expect(
          find.text('Could not create your companion. Please try again.'),
          findsNothing,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'system theme and empty preferences do not overwrite daemon settings',
      (tester) async {
        final client = _WizardClient({
          'themeMode': 'system',
          'language': ' ',
          'ttsProvider': '',
          'ttsModel': '',
          'ttsVoiceId': '',
          'sttProvider': '',
          'sttModel': '',
        });
        var finished = 0;
        await _pumpWizard(tester, client, onFinish: () => finished++);
        await _launch(tester);
        expect(client.writes, isEmpty);
        expect(finished, 1);
      },
    );

    testWidgets('preference completion after disposal never calls onFinish', (tester) async {
      final client = _WizardClient({'themeMode': 'dark'})
        ..preferenceGate = Completer<bool>();
      var finished = 0;
      await _pumpWizard(tester, client, onFinish: () => finished++);
      await _launch(tester);
      expect(client.events, ['commit', 'theme']);
      await tester.pumpWidget(const SizedBox.shrink());
      client.preferenceGate!.complete(true);
      await tester.pump();
      expect(finished, 0);
      expect(tester.takeException(), isNull);
    });

    testWidgets('a failed atomic commit never applies preferences', (
      tester,
    ) async {
      final client = _WizardClient({
        'themeMode': 'dark',
        'language': 'ja',
        'ttsProvider': 'kokoro-local',
      })..commitError = StateError('transaction rejected');
      var finished = 0;
      await _pumpWizard(tester, client, onFinish: () => finished++);
      await _launch(tester);
      expect(client.events, ['commit']);
      expect(client.writes, isEmpty);
      expect(finished, 0);
      expect(
        find.text('Could not create your companion. Please try again.'),
        findsOneWidget,
      );
    });
  });

  group('P2-8 JSON card export', () {
    testWidgets(
      'an injected saver writes the unmodified JSON and returns its saved path',
      (tester) async {
        final picker = _SavePicker();
        final directory = Directory.systemTemp.createTempSync(
          'p2-card-export-',
        );
        addTearDown(() => directory.deleteSync(recursive: true));
        final file = File('${directory.path}/companion.json');
        String? name;
        await _pumpCards(
          tester,
          _CardClient(),
          picker,
          exportSaver: (fileName, json) async {
            name = fileName;
            file.writeAsStringSync(json);
            return file.path;
          },
        );
        await _export(tester);
        expect(name, 'card-1.json');
        expect(file.readAsBytesSync(), utf8.encode(_CardClient.json));
        expect(picker.calls, 0);
        expect(find.textContaining(file.path), findsOneWidget);
      },
    );

    testWidgets(
      'the native saver receives exact UTF-8 JSON bytes and reports the saved location',
      (tester) async {
        final client = _CardClient();
        final picker = _SavePicker()..result = Uri.file('/tmp/card-1.json');
        await _pumpCards(tester, client, picker);
        await _export(tester);
        expect(client.exports, [
          {'id': 'card-1'},
        ]);
        expect(picker.calls, 1);
        expect(picker.fileName, 'card-1.json');
        expect(picker.mimeType, 'application/json');
        expect(picker.bytes, utf8.encode(_CardClient.json));
        expect(find.textContaining('/tmp/card-1.json'), findsOneWidget);
      },
    );

    testWidgets(
      'canceling the save dialog has no error or bogus saved status',
      (tester) async {
        final picker = _SavePicker();
        await _pumpCards(tester, _CardClient(), picker);
        await _export(tester);
        expect(picker.calls, 1);
        expect(find.textContaining('Exported card'), findsNothing);
        expect(find.textContaining('Could not save'), findsNothing);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets('a save failure is shown without claiming success', (
      tester,
    ) async {
      final picker = _SavePicker()..error = StateError('disk full');
      await _pumpCards(tester, _CardClient(), picker);
      await _export(tester);
      expect(
        find.textContaining('Could not save the exported card'),
        findsOneWidget,
      );
      expect(find.textContaining('disk full'), findsOneWidget);
      expect(find.textContaining('Exported card'), findsNothing);
      expect(tester.takeException(), isNull);
    });

    testWidgets(
      'an export RPC failure is shown and never opens the save dialog',
      (tester) async {
        final client = _CardClient()
          ..exportError = const DaemonClientException(
            kind: DaemonFailureKind.rpc,
            message: 'Export denied',
          );
        final picker = _SavePicker();
        await _pumpCards(tester, client, picker);
        await _export(tester);
        expect(picker.calls, 0);
        expect(find.text('Export denied'), findsOneWidget);
        expect(find.textContaining('Exported card'), findsNothing);
      },
    );
  });
}
