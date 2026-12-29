// SPDX-License-Identifier: MIT

// Stateful cross-screen E2E journeys for MCP/ACP live agent flows, Dating Sim
// + Stickers, and one-shot dictation through the real DaemonClient.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/dating_sim/dating_screen.dart';
import 'package:anima_control/features/modules/acp_status_screen.dart';
import 'package:anima_control/features/modules/mcp_config_screen.dart';
import 'package:anima_control/features/speech/dictation_controller.dart';
import 'package:anima_control/legacy/stickers/sticker_manager_screen.dart';
import 'package:anima_control/speech/mic_input.dart';

import '../support/mock_daemon_server.dart';

/// Minimal valid 1x1 transparent PNG so Image.memory decodes cleanly in preview.
final Uint8List _valid1x1Png = base64Decode(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=',
);

class _FakeMicInput implements MicInput {
  StreamController<MicChunk>? _controller;
  int startCalls = 0;
  int stopCalls = 0;

  @override
  Stream<MicChunk> start() {
    startCalls++;
    final controller = StreamController<MicChunk>.broadcast();
    _controller = controller;
    return controller.stream;
  }

  void emitPcm(List<int> bytes, {int sampleRate = 16000}) {
    _controller?.add(
      MicChunk(pcm16Bytes: Uint8List.fromList(bytes), sampleRate: sampleRate),
    );
  }

  @override
  Future<void> stop() async {
    stopCalls++;
    final c = _controller;
    _controller = null;
    if (c != null && !c.isClosed) {
      await c.close();
    }
  }
}

Future<void> _tapVisible(WidgetTester tester, Finder finder) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.tap(finder);
  await tester.pumpAndSettle();
}

Future<void> _enterVisibleText(
  WidgetTester tester,
  Finder finder,
  String text,
) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.enterText(finder, text);
  await tester.pump();
}

void main() {
  late DaemonClient client;
  late MockDaemonServer server;

  setUp(() async {
    final connected = await createConnectedMockClient();
    client = connected.client;
    server = connected.server;
  });

  tearDown(() {
    client.dispose();
    server.dispose();
  });

  group('Journey 4 — MCP & ACP Live Agent Flow', () {
    testWidgets(
      'McpConfigScreen renders masked secrets, tests connection, lists/calls tools, and queries registry',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        // Mirror Rust daemon's top-level `{serverName: maskedConfig}` shape for
        // `mcp.config.get`/`mcp.config.set`/`mcp.status` (MockDaemonServer wraps
        // under `servers`), while keeping raw secrets server-side only.
        final mcpServers = <String, Map<String, dynamic>>{
          'filesystem': <String, dynamic>{
            'transport': 'stdio',
            'command': 'npx',
            'args': <String>['-y', '@modelcontextprotocol/server-filesystem'],
            'enabled': true,
            'token': 'sk-live-mcp-secret-999',
            'env': <String, dynamic>{'API_SECRET': 'env-secret-value-42'},
          },
        };

        Map<String, dynamic> projectMasked() {
          return <String, dynamic>{
            for (final entry in mcpServers.entries)
              entry.key: <String, dynamic>{
                for (final kv in entry.value.entries)
                  if (kv.key == 'token')
                    'hasToken': (kv.value ?? '').toString().isNotEmpty
                  else if (kv.key == 'env' && kv.value is Map)
                    'env': <String, String>{
                      for (final k in (kv.value as Map).keys)
                        k.toString(): '***',
                    }
                  else
                    kv.key: kv.value,
              },
          };
        }

        server.overrideHandler('mcp.config.get', (action, p) => projectMasked());
        server.overrideHandler('mcp.status', (action, p) {
          final enabled = mcpServers.entries
              .where((e) => e.value['enabled'] != false)
              .map((e) => e.key)
              .toList(growable: false);
          return <String, dynamic>{'servers': enabled};
        });
        server.overrideHandler('mcp.config.set', (action, p) {
          for (final entry in p.entries) {
            if (entry.value is Map<String, dynamic>) {
              final existing =
                  mcpServers[entry.key] ?? <String, dynamic>{};
              mcpServers[entry.key] = <String, dynamic>{
                ...existing,
                ...(entry.value as Map<String, dynamic>),
              };
            }
          }
          return <String, dynamic>{'ok': true};
        });

        await tester.pumpWidget(
          MaterialApp(home: McpConfigScreen(client: client)),
        );
        await tester.pumpAndSettle();

        // 1. Server card renders masked secrets and NEVER exposes raw values.
        expect(find.text('filesystem'), findsOneWidget);
        expect(find.text('enabled'), findsOneWidget);
        expect(find.text('stdio · npx'), findsOneWidget);
        expect(find.text('Config (secrets masked)'), findsOneWidget);
        expect(find.text('hasToken: true'), findsOneWidget);
        expect(find.textContaining('***'), findsOneWidget);
        expect(find.textContaining('sk-live-mcp-secret-999'), findsNothing);
        expect(find.textContaining('env-secret-value-42'), findsNothing);

        // 2. Open Tools dialog -> mcp.tools_list -> Test -> mcp.test -> Call tool -> mcp.tools_call.
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Tools'),
        );
        expect(find.text('filesystem tools'), findsOneWidget);
        expect(find.text('echo'), findsOneWidget);
        expect(find.text('Echoes input text'), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'mcp.tools_list'),
          isTrue,
        );

        await tester.tap(find.widgetWithText(OutlinedButton, 'Test'));
        await tester.pumpAndSettle();
        expect(find.text('OK · 1 tool(s)'), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'mcp.test'),
          isTrue,
        );

        await tester.tap(find.byIcon(Icons.play_arrow));
        await tester.pumpAndSettle();
        expect(find.text('Call echo'), findsOneWidget);
        await tester.enterText(
          find.descendant(
            of: find.byType(AlertDialog).last,
            matching: find.byType(TextField),
          ),
          '{"msg":"hello"}',
        );
        await tester.tap(find.widgetWithText(FilledButton, 'Call'));
        await tester.pumpAndSettle();
        expect(
          find.text('Result: mock:echo({"msg":"hello"})'),
          findsOneWidget,
        );
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'mcp.tools_call' &&
                c.payload['tool'] == 'echo' &&
                (c.payload['arguments'] as Map<String, dynamic>)['msg'] ==
                    'hello',
          ),
          isTrue,
        );

        await tester.tap(find.widgetWithText(FilledButton, 'Close'));
        await tester.pumpAndSettle();

        // 3. Registry search -> mcp.list_servers.
        await _tapVisible(tester, find.widgetWithText(TextButton, 'Search'));
        expect(find.textContaining('Mock MCP filesystem server'), findsOneWidget);
      },
    );

    testWidgets(
      'AcpStatusScreen runs agent, receives live acp.event permissions, approves/rejects, prompts & closes session',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await tester.pumpAndSettle();

        // 1. Registered agents loaded from acp.list_agents.
        expect(find.text('mock-agent'), findsOneWidget);

        // 2. Run agent with default 'prompt' ("Ask me") policy -> triggers
        // live `acp.event` permission request from MockDaemonServer.
        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'Agent command'),
          'mock-acp-bin',
        );
        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'Prompt'),
          'Inspect repository layout',
        );
        await _tapVisible(tester, find.widgetWithText(FilledButton, 'Run'));

        expect(
          find.text('mock-acp-reply:Inspect repository layout'),
          findsOneWidget,
        );
        expect(find.text('Pending permissions (1)'), findsOneWidget);

        // Approve the live permission request via acp.answer_permission (allow_once).
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Allow once'),
        );
        expect(find.text('Pending permissions (1)'), findsNothing);
        expect(find.text('Allowed Tool call once.'), findsOneWidget);
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'acp.answer_permission' &&
                c.payload['decision'] == 'allow_once',
          ),
          isTrue,
        );

        // 3. Create live session -> prompt session -> reject second permission -> close session.
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Create session'),
        );
        final createCalls = server.recordedCalls
            .where((c) => c.action == 'acp.create_session')
            .toList();
        expect(createCalls, isNotEmpty);

        // Read the auto-populated session id from the Session id text field.
        final sessionField = tester.widget<TextField>(
          find.widgetWithText(TextField, 'Session id'),
        );
        final sessionId = sessionField.controller!.text;
        expect(sessionId, startsWith('acp-'));

        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'Prompt'),
          'Write build report',
        );
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Prompt session'),
        );
        expect(
          find.text('mock-acp-reply:Write build report'),
          findsOneWidget,
        );
        expect(find.text('Pending permissions (1)'), findsOneWidget);

        // Reject via acp.answer_permission.
        await _tapVisible(tester, find.widgetWithText(TextButton, 'Reject'));
        expect(find.text('Pending permissions (1)'), findsNothing);
        expect(find.text('Rejected Tool call.'), findsOneWidget);
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'acp.answer_permission' &&
                c.payload['decision'] == 'reject',
          ),
          isTrue,
        );

        // Close session via acp.close_session.
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Close session'),
        );
        expect(find.text('Closed $sessionId.'), findsOneWidget);
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'acp.close_session' &&
                c.payload['session_id'] == sessionId,
          ),
          isTrue,
        );
      },
    );
  });

  group('Journey 5 — Dating Sim + Stickers', () {
    testWidgets(
      'DatingScreen loads state, chooses option, generates narrative, and persists mood/intimacy',
      (WidgetTester tester) async {
        await tester.runAsync(() async {
          await client.settingsSet('cards', <String, dynamic>{
            'activeCardId': 'char-hana',
          });
        });
        final datingStates = <String, String>{
          'char-hana': jsonEncode(<String, dynamic>{
            'characterId': 'char-hana',
            'universeId': 'univ-tokyo',
            'mood': 0.65,
            'intimacy': 0.4,
            'transcript': <String>['Evening breeze crosses the rooftop.'],
            'subtitle': 'Hana looks toward the skyline.',
            'choices': <String>['Offer her a warm drink', 'Ask about her day'],
          }),
        };
        server.overrideHandler('dating_sim.get', (action, p) {
          final charId = (p['character_id'] ?? '').toString().trim();
          return <String, dynamic>{'state_json': datingStates[charId] ?? ''};
        });
        server.overrideHandler('dating_sim.set', (action, p) {
          final charId = (p['character_id'] ?? '').toString().trim();
          final stateJson = (p['state_json'] ?? '').toString();
          if (charId.isEmpty) {
            throw const MockRpcFailure('rpc_handler_error', 'missing character_id');
          }
          datingStates[charId] = stateJson;
          return <String, dynamic>{'ok': true};
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: client)),
        );
        await tester.pumpAndSettle();

        // 1. Seeded state loaded & rendered.
        expect(
          find.text('Evening breeze crosses the rooftop.'),
          findsOneWidget,
        );
        expect(find.text('Hana looks toward the skyline.'), findsOneWidget);
        expect(
          find.widgetWithText(FilledButton, 'Offer her a warm drink'),
          findsOneWidget,
        );

        // 2. Pick a choice -> generates narrative & persists state under char-hana.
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

        // Verify generate_narrative carried mood/intimacy/characterId/context.
        final genCall = server.recordedCalls.lastWhere(
          (c) => c.action == 'dating_sim.generate_narrative',
        );
        expect(genCall.payload['characterId'], 'char-hana');
        expect(genCall.payload['universeId'], 'univ-tokyo');
        expect(genCall.payload['mood'], 0.65);
        expect(genCall.payload['intimacy'], 0.4);
        expect(
          genCall.payload['context'],
          contains('Offer her a warm drink'),
        );

        // Verify persisted state in daemon store preserves mood/intimacy & new turn.
        expect(datingStates.containsKey('char-hana'), isTrue);
        final persisted =
            jsonDecode(datingStates['char-hana']!) as Map<String, dynamic>;
        expect(persisted['mood'], 0.65);
        expect(persisted['intimacy'], 0.4);
        expect(
          persisted['subtitle'],
          'Sunlight catches the edge of the balcony.',
        );
        expect(
          persisted['transcript'],
          containsAll(<String>[
            'Evening breeze crosses the rooftop.',
            'Offer her a warm drink',
            'Sunlight catches the edge of the balcony.',
          ]),
        );
      },
    );

    testWidgets(
      'StickerManagerScreen lists, puts, previews, and deletes stickers backed by MockDaemonServer',
      (WidgetTester tester) async {
        await tester.pumpWidget(
          MaterialApp(
            home: StickerManagerScreen(
              client: client,
              pickStickerFile: () async =>
                  (name: 'Happy Wave.png', bytes: _valid1x1Png),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // 1. Empty initial list from stickers.list.
        expect(find.text('No stickers yet.'), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'stickers.list'),
          isTrue,
        );

        // 2. Add sticker -> stickers.put -> rendered in list & stored on daemon.
        await tester.enterText(
          find.byKey(const Key('sticker-id-field')),
          'happy-wave',
        );
        await tester.enterText(
          find.byKey(const Key('sticker-name-field')),
          'Happy Wave',
        );
        await tester.tap(find.byKey(const Key('stickers-add')));
        await tester.pumpAndSettle();

        expect(find.text('Sticker saved.'), findsOneWidget);
        expect(find.byKey(const ValueKey<String>('sticker-happy-wave')), findsOneWidget);
        expect(
          find.text('happy-wave · ${_valid1x1Png.length} bytes'),
          findsOneWidget,
        );
        expect((await client.stickersList()).map((s) => s.id), <String>['happy-wave']);

        // 3. Tap sticker -> stickers.get -> preview dialog opens.
        await tester.tap(find.byKey(const ValueKey<String>('sticker-happy-wave')));
        await tester.pumpAndSettle();
        expect(
          server.recordedCalls.any(
            (c) => c.action == 'stickers.get' && c.payload['id'] == 'happy-wave',
          ),
          isTrue,
        );
        expect(find.byType(AlertDialog), findsOneWidget);
        await tester.tap(find.widgetWithText(TextButton, 'Close'));
        await tester.pumpAndSettle();

        // 4. Delete sticker -> confirm dialog -> stickers.delete -> empty again.
        await tester.tap(
          find.byKey(const ValueKey<String>('sticker-delete-happy-wave')),
        );
        await tester.pumpAndSettle();
        expect(find.text('Delete sticker?'), findsOneWidget);
        await tester.tap(find.byKey(const Key('sticker-delete-confirm')));
        await tester.pumpAndSettle();

        expect(find.text('Sticker deleted.'), findsOneWidget);
        expect(find.text('No stickers yet.'), findsOneWidget);
        expect(await client.stickersList(), isEmpty);
      },
    );
  });

  group('Journey 6 — One-shot dictation', () {
    test(
      'submits exact PCM to the saved provider only after consent and finish',
      () async {
        TestWidgetsFlutterBinding.ensureInitialized();
        const provider = 'openai-compatible-audio-transcription';
        await client.providersSave(<String, dynamic>{
          'id': provider,
          'instanceId': 'desk',
          'setPrimary': true,
          'kind': 'open-ai-compatible',
          'baseUrl': 'https://voice.example.invalid/v1',
          'apiKey': 'mock-transcription-key',
        });
        final account = (await client.providersList()).singleWhere((row) => row['id'] == provider);
        final revision = account['updatedAt'] as int;
        await client.settingsSet('audio-device', <String, dynamic>{
          'inputEnabled': true,
          'selectedInputDevice': '',
        });
        final saved = Completer<void>();
        final detach = client.onEvent((event) {
          if (event.topic == EventTopic.settingsChanged &&
              event.data['section'] == 'hearing') {
            saved.complete();
          }
        });
        await client.settingsSet('hearing', <String, dynamic>{
          'activeProvider': provider,
          'activeModel': 'whisper-1',
          'detectionMode': 'manual',
        });
        await saved.future;
        detach();

        final mic = _FakeMicInput();
        final transcripts = <String>[];
        final phases = <DictationPhase>[];
        late final DictationController controller;
        controller = DictationController(
          client: client,
          mic: mic,
          onChanged: () => phases.add(controller.phase),
        );
        addTearDown(controller.dispose);
        final submissions = server.recordedCalls.where((c) => c.action == 'stt.transcribe');

        await controller.request(transcripts.add);
        expect(controller.phase, DictationPhase.consent);
        expect(mic.startCalls, 0);
        final review = server.recordedCalls.singleWhere((c) => c.action == 'providers.get_instance');
        expect(review.payload, <String, dynamic>{'providerId': provider, 'dictationReview': true});
        controller.allow();
        expect(mic.startCalls, 1);
        expect(controller.phase, DictationPhase.opening);
        mic.emitPcm(<int>[1, 2, 3, 4]);
        mic.emitPcm(<int>[5, 6, 7, 8]);
        await Future<void>.delayed(Duration.zero);
        expect(controller.recording, isTrue);
        expect(submissions, isEmpty);
        expect(transcripts, isEmpty);

        await controller.finish();
        expect(mic.stopCalls, 1);
        expect(submissions.single.payload, <String, dynamic>{
          'audio': base64Encode(<int>[1, 2, 3, 4, 5, 6, 7, 8]),
          'sample_rate': 16000,
          'providerId': provider,
          'expectedProviderId': '$provider:desk',
          'expectedUpdatedAt': revision,
          'model': 'whisper-1',
        });
        expect(transcripts, <String>['mock transcript']);
        expect(phases, containsAllInOrder(<DictationPhase>[
          DictationPhase.recording,
          DictationPhase.transcribing,
          DictationPhase.idle,
        ]));

        // A second take needs its own grant. A denied upload must not deliver
        // a transcript or leave the microphone running.
        server.setAllowActions(false);
        await controller.request(transcripts.add);
        expect(controller.phase, DictationPhase.consent);
        expect(mic.startCalls, 1);
        controller.allow();
        mic.emitPcm(<int>[9, 10]);
        await Future<void>.delayed(Duration.zero);
        await controller.finish();
        expect(controller.phase, DictationPhase.idle);
        expect(controller.error, contains('actions are disabled'));
        expect(mic.stopCalls, 2);
        expect(transcripts, <String>['mock transcript']);

        // An older host may return the right row while ignoring the review
        // request. Without the marker, it cannot enforce a grant on Finish.
        server.setAllowActions(true);
        server.overrideHandler('providers.get_instance', (_, __) => <String, dynamic>{
          'id': provider,
          'instanceId': 'desk',
          'enabled': true,
          'updatedAt': revision,
        });
        await controller.request(transcripts.add);
        controller.allow();
        expect(controller.phase, DictationPhase.idle);
        expect(controller.error, contains('update the host'));
        expect(mic.startCalls, 2);
        expect(submissions, hasLength(2));
        server.overrideHandler('providers.get_instance', null);

        // A change after consent cannot silently retarget recorded speech.
        await controller.request(transcripts.add);
        expect(controller.phase, DictationPhase.consent);
        controller.allow();
        mic.emitPcm(<int>[11, 12]);
        await Future<void>.delayed(Duration.zero);
        expect(controller.recording, isTrue);
        await client.providersSave(<String, dynamic>{
          'id': provider,
          'instanceId': 'desk',
          'baseUrl': 'https://replacement.example.invalid/v1',
        });
        await controller.finish();
        expect(mic.stopCalls, 3);
        expect(controller.phase, DictationPhase.idle);
        expect(controller.error, contains('Review the account'));
        expect(controller.error, isNot(contains('Account review unavailable.')));
        expect(transcripts, <String>['mock transcript']);
      },
    );
  });
}
