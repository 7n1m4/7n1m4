// SPDX-License-Identifier: MIT

// Stateful cross-screen E2E journeys for MCP/ACP live agent flows, Dating Sim
// + Stickers, and Streaming STT / Gemini Live Relay controllers wired directly
// to MockDaemonServer through real DaemonClient.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/dating_sim/dating_screen.dart';
import 'package:anima_control/features/modules/acp_status_screen.dart';
import 'package:anima_control/features/modules/mcp_config_screen.dart';
import 'package:anima_control/features/speech/live_session_controller.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';
import 'package:anima_control/features/stickers/sticker_manager_screen.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/pcm_player.dart';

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

  group('Journey 6 — Streaming STT & Gemini Live Relay Controllers E2E', () {
    test(
      'SttSessionController connects, streams mic PCM chunks, receives interim/final frames, and closes cleanly',
      () async {
        final mic = _FakeMicInput();
        final sttClient = SttSessionClient(client: client);
        final transcripts = <SttTranscriptLine>[];
        final states = <SttSessionState>[];
        final controller = SttSessionController(
          client: sttClient,
          mic: mic,
          onStateChanged: states.add,
          onTranscript: transcripts.add,
        );
        addTearDown(() async {
          await controller.dispose();
          await sttClient.dispose();
        });

        // 1. Start session -> subscribes to stt_session.frame & calls stt_session.connect.
        final state = await controller.start(
          providerId: 'deepgram',
          model: 'nova-2',
          language: 'en',
        );
        await Future<void>.delayed(Duration.zero);

        expect(state, SttSessionState.connected);
        expect(controller.state, SttSessionState.connected);
        expect(controller.micActive, isTrue);
        expect(mic.startCalls, 1);
        final sessionId = sttClient.sessionId!;
        expect(sessionId, startsWith('stt-'));
        expect(sttClient.providerId, 'deepgram');
        expect(sttClient.model, 'nova-2');
        expect(server.subscribedTopics, contains('stt_session.frame'));

        // Connect reply schedules an initial interim frame ('listening...').
        expect(
          transcripts.any(
            (t) =>
                t.kind == SttTranscriptKind.interim &&
                t.text == 'listening...',
          ),
          isTrue,
        );
        expect(controller.interimText, 'listening...');

        // 2. Push a partial interim frame directly from MockDaemonServer.
        final emitted = server.emitEvent('stt_session.frame', <String, dynamic>{
          'sessionId': sessionId,
          'kind': 'interim',
          'text': 'hello mock',
        });
        expect(emitted, isTrue);
        await Future<void>.delayed(Duration.zero);
        expect(controller.interimText, 'hello mock');

        // 3. Emit a mic PCM16 chunk -> controller calls stt_session.send ->
        // MockDaemonServer emits final transcript frame.
        mic.emitPcm(<int>[1, 2, 3, 4, 5, 6, 7, 8]);
        await Future<void>.delayed(const Duration(milliseconds: 20));

        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'stt_session.send' &&
                c.payload['sessionId'] == sessionId &&
                c.payload['audio'] == base64Encode(<int>[1, 2, 3, 4, 5, 6, 7, 8]),
          ),
          isTrue,
        );
        expect(
          transcripts.any(
            (t) =>
                t.kind == SttTranscriptKind.finalLine &&
                t.text == 'hello mock stt',
          ),
          isTrue,
        );
        expect(controller.interimText, '');

        // 4. Stop -> stops mic, calls stt_session.close, unsubscribes, lands in closed.
        await controller.stop();
        expect(controller.state, SttSessionState.closed);
        expect(controller.micActive, isFalse);
        expect(mic.stopCalls, greaterThanOrEqualTo(1));
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'stt_session.close' &&
                c.payload['sessionId'] == sessionId,
          ),
          isTrue,
        );

        // 5. Fail-soft unavailable state when allowActions is disabled.
        server.setAllowActions(false);
        final failedState = await controller.start();
        expect(failedState, SttSessionState.unavailable);
        expect(controller.unavailableReason, isNotNull);
      },
    );

    test(
      'LiveSessionController connects, sends text & mic audio, plays decoded PCM, parses transcripts, and sends audioStreamEnd before close',
      () async {
        final mic = _FakeMicInput();
        final playedWavs = <Uint8List>[];
        final player = PcmPlayer(
          queuedPlay: (wav) async {
            playedWavs.add(wav);
          },
        );
        final liveClient = LiveSessionRelayClient(client: client);
        final transcripts = <LiveTranscriptLine>[];
        final controller = LiveSessionController(
          client: liveClient,
          player: player,
          mic: mic,
          onTranscript: transcripts.add,
        );
        addTearDown(() async {
          await controller.dispose();
          await liveClient.dispose();
        });

        // 1. Connect -> subscribes to live_session.frame & sends setup with AUDIO modality.
        final state = await controller.start();
        await Future<void>.delayed(Duration.zero);

        expect(state, LiveSessionState.connected);
        expect(controller.state, LiveSessionState.connected);
        expect(controller.micActive, isTrue);
        final sessionId = liveClient.sessionId!;
        expect(sessionId, startsWith('live-'));
        expect(server.subscribedTopics, contains('live_session.frame'));

        final connectCall = server.recordedCalls.lastWhere(
          (c) => c.action == 'live_session.connect',
        );
        expect(connectCall.payload['sessionId'], sessionId);
        final setup =
            (connectCall.payload['setup'] as Map<String, dynamic>)['setup']
                as Map<String, dynamic>;
        expect(
          (setup['generationConfig']
              as Map<String, dynamic>)['responseModalities'],
          contains('AUDIO'),
        );

        // 2. Send text turn -> MockDaemonServer responds with live_session.frame
        // containing 24 kHz inlineData PCM -> decoded & routed to PcmPlayer.
        final sent = await controller.sendText('Hello Gemini');
        expect(sent, isTrue);
        await Future<void>.delayed(const Duration(milliseconds: 20));

        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'live_session.send' &&
                c.payload['sessionId'] == sessionId &&
                (c.payload['message'] as String).contains('Hello Gemini'),
          ),
          isTrue,
        );
        expect(playedWavs, isNotEmpty);
        // PcmPlayer wraps decoded PCM in a RIFF/WAVE header.
        expect(utf8.decode(playedWavs.first.sublist(0, 4)), 'RIFF');

        // 3. Emit mic audio chunk -> forwarded as 16 kHz realtimeInput.audio.
        mic.emitPcm(<int>[10, 20, 30, 40]);
        await Future<void>.delayed(const Duration(milliseconds: 20));
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'live_session.send' &&
                (c.payload['message'] as String).contains('audio/pcm;rate=16000'),
          ),
          isTrue,
        );

        // 4. Push live transcript + audio + turnComplete frame from MockDaemonServer.
        final wavCountBefore = playedWavs.length;
        server.emitEvent('live_session.frame', <String, dynamic>{
          'sessionId': sessionId,
          'message': jsonEncode(<String, dynamic>{
            'serverContent': <String, dynamic>{
              'inputTranscription': <String, dynamic>{
                'text': 'What is the weather?',
              },
              'outputTranscription': <String, dynamic>{
                'text': 'Clear skies tonight.',
              },
              'modelTurn': <String, dynamic>{
                'parts': <Map<String, dynamic>>[
                  <String, dynamic>{
                    'inlineData': <String, dynamic>{
                      'mimeType': 'audio/pcm;rate=24000',
                      'data': base64Encode(<int>[4, 5, 6, 7]),
                    },
                  },
                ],
              },
              'turnComplete': true,
            },
          }),
        });
        await Future<void>.delayed(const Duration(milliseconds: 20));

        expect(
          transcripts.any(
            (t) => t.role == 'user' && t.text == 'What is the weather?',
          ),
          isTrue,
        );
        expect(
          transcripts.any(
            (t) => t.role == 'assistant' && t.text == 'Clear skies tonight.',
          ),
          isTrue,
        );
        expect(playedWavs.length, greaterThan(wavCountBefore));

        // 5. Stop -> sends audioStreamEnd BEFORE live_session.close, lands in closed.
        await controller.stop();
        expect(controller.state, LiveSessionState.closed);
        expect(controller.micActive, isFalse);

        final endIndex = server.recordedCalls.indexWhere(
          (c) =>
              c.action == 'live_session.send' &&
              (c.payload['message'] as String).contains('audioStreamEnd'),
        );
        final closeIndex = server.recordedCalls.indexWhere(
          (c) =>
              c.action == 'live_session.close' &&
              c.payload['sessionId'] == sessionId,
        );
        expect(endIndex, greaterThanOrEqualTo(0));
        expect(closeIndex, greaterThan(endIndex));
      },
    );
  });
}
