// SPDX-License-Identifier: MIT

// Track-A Wave-2 Red->Green regression tests covering 5 confirmed UI seams:
// - A9b: ChatScreen surfaces stream errors (reason == 'error') while keeping
//        reason == 'cancelled' quiet.
// - P1-15: StageScreen hydrates StageControlStripState from settings/control-strip
//          on mount/connect and reloads on settings.changed.
// - A14: DatingScreen discovers active card via settings/cards -> cards.list
//        and guards against calling datingSimGet('') when no character exists.
// - A19-dart: MethodChannelModelBackend rejects textureId <= 0 and
//             NativeModelSurface catches async errors on fire-and-forget sinks.
// - A8-UI: McpConfigScreen Add server (stdio/http) and Delete server actions
//          persist through mcp.config.set.

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/features/dating_sim/dating_screen.dart';
import 'package:anima_control/features/modules/mcp_config_screen.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/model_stage.dart';

import '../support/fakes.dart';
import '../support/mock_daemon_server.dart';

class _EchoResolver extends ModelAssetResolver {
  _EchoResolver() : super(cacheDirectory: Directory.systemTemp);

  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async =>
      ResolvedModelAsset(
        path: model.asset?.value ?? '/tmp/test.vrm',
        source: 'file',
        originalValue: model.asset?.value ?? '/tmp/test.vrm',
        fingerprint: 'tracka',
        byteLength: 3,
      );
}

class _ThrowingSinkBackend extends RecordingModelBackend {
  _ThrowingSinkBackend(super.kind);

  bool failLipSync = false;
  bool failEmotion = false;
  bool failAmbient = false;
  bool failOptions = false;
  bool failDispose = false;

  @override
  Future<void> setLipSync(NativeModelHandle handle, double weight) async {
    if (failLipSync) {
      throw const ModelBackendException('sink-error', 'lipSync failed');
    }
    await super.setLipSync(handle, weight);
  }

  @override
  Future<void> setEmotion(
    NativeModelHandle handle,
    StageExpressionCue cue,
  ) async {
    if (failEmotion) {
      throw const ModelBackendException('sink-error', 'emotion failed');
    }
    await super.setEmotion(handle, cue);
  }

  @override
  Future<void> setAmbientPhase(NativeModelHandle handle, double phase) async {
    if (failAmbient) {
      throw const ModelBackendException('sink-error', 'ambient failed');
    }
    await super.setAmbientPhase(handle, phase);
  }

  @override
  Future<void> setOptions(
    NativeModelHandle handle,
    Map<String, dynamic> options,
  ) async {
    if (failOptions) {
      throw const ModelBackendException('sink-error', 'options failed');
    }
    await super.setOptions(handle, options);
  }

  @override
  Future<void> dispose(NativeModelHandle handle) async {
    if (failDispose) {
      throw const ModelBackendException('sink-error', 'dispose failed');
    }
    await super.dispose(handle);
  }
}

Future<({DaemonClient client, MockDaemonServer server})> _connectMock(
  WidgetTester tester,
) async {
  final result = await tester.runAsync(() => createConnectedMockClient());
  final connected = result!;
  addTearDown(() {
    connected.client.dispose();
    connected.server.dispose();
  });
  return connected;
}

Future<void> _pumpMicrotasks(
  WidgetTester tester, {
  int steps = 6,
  Duration step = const Duration(milliseconds: 20),
}) async {
  await tester.runAsync(
    () => Future<void>.delayed(const Duration(milliseconds: 10)),
  );
  for (var i = 0; i < steps; i++) {
    await tester.pump(step);
  }
}

Future<FakeChatClient> _sentChat(WidgetTester tester) async {
  final client = FakeChatClient();
  addTearDown(client.dispose);
  var turn = 0;
  client.onCall = (action, payload) {
    if (action == 'chat.send') {
      turn++;
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'session_id': 's1',
          'message_id': 'm-$turn',
        },
      );
    }
    if (action == 'cards.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: const <String, dynamic>{'cards': <dynamic>[]},
      );
    }
    if (action == 'sessions.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: const <String, dynamic>{'sessions': <dynamic>[]},
      );
    }
    return RpcReply(action: action, ok: true, data: const <String, dynamic>{});
  };
  await tester.pumpWidget(MaterialApp(home: ChatScreen(client: client)));
  await tester.pumpAndSettle();
  await tester.enterText(find.byType(TextField), 'hi');
  await tester.tap(find.byIcon(Icons.send));
  await tester.pumpAndSettle();
  return client;
}

void main() {
  group('A9b — ChatScreen stream error surfacing', () {
    testWidgets(
      'reason=error discards partial bubble and renders user-visible error banner; next send clears it',
      (WidgetTester tester) async {
        final client = await _sentChat(tester);

        client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'Partial'));
        await tester.pump();
        expect(find.text('Partial'), findsOneWidget);

        client.emitEvent(
          tokenDelta(
            messageId: 'm-1',
            delta: '',
            isFinal: true,
            reason: 'error',
          ),
        );
        await tester.pump();

        expect(find.text('Partial'), findsNothing);
        expect(find.byKey(const Key('chat-stream-error')), findsOneWidget);

        // Sending a new turn clears the stream error banner.
        await tester.enterText(find.byType(TextField), 'retry');
        await tester.tap(find.byIcon(Icons.send));
        await tester.pumpAndSettle();
        expect(find.byKey(const Key('chat-stream-error')), findsNothing);
      },
    );

    testWidgets(
      'reason=cancelled discards partial bubble without showing a stream error banner',
      (WidgetTester tester) async {
        final client = await _sentChat(tester);

        client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'Partial'));
        await tester.pump();
        client.emitEvent(
          tokenDelta(
            messageId: 'm-1',
            delta: '',
            isFinal: true,
            reason: 'cancelled',
          ),
        );
        await tester.pump();

        expect(find.text('Partial'), findsNothing);
        expect(find.byKey(const Key('chat-stream-error')), findsNothing);
      },
    );

    testWidgets(
      'buffered pre-ack reason=error frame also surfaces stream error banner',
      (WidgetTester tester) async {
        final sendAck = Completer<RpcReply>();
        final deferredClient = _DeferredSendClient(sendAck);
        addTearDown(deferredClient.dispose);

        await tester.pumpWidget(
          MaterialApp(home: ChatScreen(client: deferredClient)),
        );
        await tester.pumpAndSettle();

        await tester.enterText(find.byType(TextField), 'hi');
        await tester.tap(find.byIcon(Icons.send));
        await tester.pump();

        // Emit error terminal BEFORE chat.send ack arrives.
        deferredClient.emitEvent(
          tokenDelta(
            messageId: 'm-early',
            delta: '',
            isFinal: true,
            reason: 'error',
          ),
        );
        await tester.pump();

        sendAck.complete(
          const RpcReply(
            action: 'chat.send',
            ok: true,
            data: <String, dynamic>{
              'session_id': 's1',
              'message_id': 'm-early',
            },
          ),
        );
        await tester.pumpAndSettle();

        expect(find.byKey(const Key('chat-stream-error')), findsOneWidget);
      },
    );
  });

  group('P1-15 — StageScreen control-strip hydration & live reload', () {
    testWidgets(
      'hydrates StageControlStripState from settings/control-strip on mount and reloads on settings.changed',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);

        await tester.runAsync(() async {
          await client.settingsSet('control-strip', <String, dynamic>{
            'dockedEdge': 'left',
            'collapsed': false,
            'buttons': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'stage', 'enabled': true},
              <String, dynamic>{'id': 'caption', 'enabled': false},
              <String, dynamic>{'id': 'chat', 'enabled': true},
            ],
          });
        });

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: StageScreen(client: client)),
          ),
        );
        await _pumpMicrotasks(tester);

        // Hydrated from daemon: 'chat' is enabled and 'caption' is disabled.
        expect(find.byTooltip('stage'), findsOneWidget);
        expect(find.byTooltip('chat'), findsOneWidget);
        expect(find.byTooltip('caption'), findsNothing);

        // Live settings.changed for 'control-strip' reloads the strip state.
        await tester.runAsync(() async {
          await client.settingsSet('control-strip', <String, dynamic>{
            'dockedEdge': 'right',
            'collapsed': true,
            'buttons': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'stage', 'enabled': true},
              <String, dynamic>{'id': 'caption', 'enabled': true},
            ],
          });
        });
        await _pumpMicrotasks(tester);

        // Collapsed strip hides individual tooltips behind the expand notch.
        expect(find.byTooltip('chat'), findsNothing);
        expect(find.byTooltip('stage'), findsNothing);
        expect(find.byTooltip('Expand stage controls'), findsOneWidget);

        // Disposing removes listeners cleanly without throwing on later events.
        await tester.pumpWidget(const SizedBox.shrink());
        await _pumpMicrotasks(tester, steps: 3);
        server.emitEvent('settings.changed', <String, dynamic>{
          'section': 'control-strip',
        });
        await _pumpMicrotasks(tester, steps: 3);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'caller-injected stripState is not overwritten by daemon control-strip settings',
      (WidgetTester tester) async {
        final (:client, server: _) = await _connectMock(tester);

        await tester.runAsync(() async {
          await client.settingsSet('control-strip', <String, dynamic>{
            'collapsed': true,
            'buttons': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'chat', 'enabled': true},
            ],
          });
        });

        final injected = StageControlStripState(
          enabledButtons: const <String>{'stage'},
          collapsed: false,
        );

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: StageScreen(client: client, stripState: injected),
            ),
          ),
        );
        await _pumpMicrotasks(tester);

        expect(find.byTooltip('stage'), findsOneWidget);
        expect(find.byTooltip('chat'), findsNothing);
      },
    );

    testWidgets(
      'hydration fails soft when settingsGet(control-strip) throws',
      (WidgetTester tester) async {
        final client = FakeChatClient()
          ..emitStatus(DaemonConnectionState.connected);
        addTearDown(client.dispose);
        client.onCall = (action, payload) {
          throw const DaemonClientException(
            kind: DaemonFailureKind.transport,
            message: 'unavailable',
          );
        };

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: StageScreen(client: client)),
          ),
        );
        await _pumpMicrotasks(tester);

        // Falls back cleanly to default buttons without crashing.
        expect(find.byTooltip('stage'), findsOneWidget);
        expect(find.byTooltip('caption'), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'hydrates when client connects after mount and when stripState/client update',
      (WidgetTester tester) async {
        final client1 = FakeChatClient();
        final client2 = FakeChatClient()
          ..emitStatus(DaemonConnectionState.connected);
        addTearDown(client1.dispose);
        addTearDown(client2.dispose);

        client1.settingsToLoad = <String, dynamic>{
          'dockedEdge': 'left',
          'collapsed': false,
          'buttons': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'stage', 'enabled': true},
            <String, dynamic>{'id': 'mic', 'enabled': true},
          ],
        };
        client2.settingsToLoad = <String, dynamic>{
          'dockedEdge': 'top',
          'collapsed': false,
          'buttons': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'actor', 'enabled': true},
          ],
        };

        // Mount disconnected -> defaults only.
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: StageScreen(client: client1)),
          ),
        );
        await _pumpMicrotasks(tester);
        expect(find.byTooltip('mic'), findsNothing);

        // Open 'stage' panel then transition to connected with settings that
        // enable 'mic' and disable 'caption'.
        await tester.tap(find.byTooltip('stage'));
        await tester.pump();
        client1.emitStatus(DaemonConnectionState.connected);
        await _pumpMicrotasks(tester);
        expect(find.byTooltip('mic'), findsOneWidget);
        expect(find.byTooltip('caption'), findsNothing);

        // Swap to client2 -> hydrates client2's control-strip (actor only, closing stage panel).
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: StageScreen(client: client2)),
          ),
        );
        await _pumpMicrotasks(tester);
        expect(find.byTooltip('actor'), findsOneWidget);
        expect(find.byTooltip('stage'), findsNothing);
      },
    );
  });

  group('A14 — DatingScreen empty characterId guard', () {
    testWidgets(
      'does not call datingSimGet("") when no active card or character exists and shows select-character prompt',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);

        // No activeCardId in settings/cards and no cards in cards.list.
        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: client)),
        );
        await _pumpMicrotasks(tester);

        final datingGetCalls = server.recordedCalls
            .where((c) => c.action == 'dating_sim.get')
            .toList();
        expect(datingGetCalls, isEmpty);
        expect(find.textContaining('Select a character'), findsOneWidget);
      },
    );

    testWidgets(
      'discovers active card from settings/cards and loads datingSimGet(activeCardId)',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);

        await tester.runAsync(() async {
          await client.settingsSet('cards', <String, dynamic>{
            'activeCardId': 'card-sakura',
          });
          await client.datingSimSet(
            'card-sakura',
            jsonEncode(<String, dynamic>{
              'characterId': 'card-sakura',
              'transcript': <String>['Sakura smiles under the cherry blossoms.'],
              'subtitle': 'Sakura smiles under the cherry blossoms.',
              'choices': <String>['Say hello'],
            }),
          );
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: client)),
        );
        await _pumpMicrotasks(tester);

        final datingGetCalls = server.recordedCalls
            .where((c) => c.action == 'dating_sim.get')
            .toList();
        expect(datingGetCalls, hasLength(1));
        expect(datingGetCalls.single.payload['character_id'], 'card-sakura');
        expect(
          find.text('Sakura smiles under the cherry blossoms.'),
          findsOneWidget,
        );
      },
    );

    testWidgets(
      'falls back to first card from cards.list when settings/cards has no activeCardId',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);

        late String createdId;
        await tester.runAsync(() async {
          final created = await client.cardsCreate(
            name: 'Ren',
            document: <String, dynamic>{
              'spec': 'chara_card_v3',
              'data': <String, dynamic>{'name': 'Ren'},
            },
          );
          createdId = created.id;
          await client.datingSimSet(
            createdId,
            jsonEncode(<String, dynamic>{
              'characterId': createdId,
              'transcript': <String>['Ren waves from across the cafe.'],
              'subtitle': 'Ren waves from across the cafe.',
              'choices': <String>['Wave back'],
            }),
          );
        });

        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: client)),
        );
        await _pumpMicrotasks(tester);

        final datingGetCalls = server.recordedCalls
            .where((c) => c.action == 'dating_sim.get')
            .toList();
        expect(datingGetCalls, hasLength(1));
        expect(datingGetCalls.single.payload['character_id'], createdId);
        expect(
          find.text('Ren waves from across the cafe.'),
          findsOneWidget,
        );
      },
    );

    testWidgets(
      'uses explicit characterId directly and handles settings/cards failures softly',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectMock(tester);

        await tester.runAsync(() async {
          await client.datingSimSet(
            'explicit-1',
            jsonEncode(<String, dynamic>{
              'characterId': 'explicit-1',
              'transcript': <String>['Explicit greeting.'],
              'subtitle': 'Explicit greeting.',
              'choices': <String>['Reply'],
            }),
          );
        });

        await tester.pumpWidget(
          MaterialApp(
            home: DatingScreen(client: client, characterId: 'explicit-1'),
          ),
        );
        await _pumpMicrotasks(tester);

        expect(find.text('Explicit greeting.'), findsOneWidget);
        expect(
          server.recordedCalls.where((c) => c.action == 'settings.get'),
          isEmpty,
        );

        // When settings.get throws and cards.list throws, fails soft to select prompt.
        final failing = FakeChatClient();
        addTearDown(failing.dispose);
        failing.onCall = (action, payload) {
          throw const DaemonClientException(
            kind: DaemonFailureKind.transport,
            message: 'offline',
          );
        };
        await tester.pumpWidget(
          MaterialApp(home: DatingScreen(client: failing)),
        );
        await _pumpMicrotasks(tester);
        expect(find.textContaining('Select a character'), findsOneWidget);
      },
    );
  });

  group('A19-dart — textureId <= 0 rejection & NativeModelSurface catchError', () {
    const asset = ResolvedModelAsset(
      path: '/models/tracka.vrm',
      source: 'file',
      originalValue: '/models/tracka.vrm',
      fingerprint: 'tracka',
      byteLength: 3,
    );

    test('MethodChannelModelBackend rejects textureId == 0 and negative ids', () async {
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

      for (final badTextureId in <int>[0, -1, -42]) {
        final channel = MethodChannel(
          'org.moeru.airi/anima/model/tracka_bad_$badTextureId',
        );
        messenger.setMockMethodCallHandler(channel, (call) async {
          return <String, dynamic>{
            'handle': 'h-1',
            'textureId': badTextureId,
          };
        });
        addTearDown(() => messenger.setMockMethodCallHandler(channel, null));

        final backend = MethodChannelModelBackend(
          ModelKind.vrm,
          channel.name,
          channel: channel,
        );
        await expectLater(
          backend.load(asset),
          throwsA(
            isA<ModelBackendException>().having(
              (e) => e.code,
              'code',
              'invalid-texture',
            ),
          ),
        );
      }
    });

    testWidgets(
      'NativeModelSurface catches async errors on lipSync, emotion, ambient, setOptions, and dispose',
      (WidgetTester tester) async {
        final client = FakeChatClient();
        addTearDown(client.dispose);
        final backend = _ThrowingSinkBackend(ModelKind.vrm);
        final frames = StreamController<LipSyncRmsData>.broadcast();
        addTearDown(frames.close);
        final render = StageRenderState(actorId: 'a1');
        addTearDown(render.dispose);

        final uncaught = <Object>[];
        await runZonedGuarded(
          () async {
            await tester.pumpWidget(
              MaterialApp(
                home: Scaffold(
                  body: NativeModelSurface(
                    client: client,
                    model: const DisplayModel(
                      kind: ModelKind.vrm,
                      asset: ModelAssetRef(
                        kind: ModelKind.vrm,
                        source: 'file',
                        value: '/tmp/model.vrm',
                      ),
                    ),
                    backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
                      ModelKind.vrm: backend,
                    }),
                    resolver: _EchoResolver(),
                    frames: frames.stream,
                    actorId: 'a1',
                    render: render,
                  ),
                ),
              ),
            );
            for (var i = 0; i < 6; i++) {
              await tester.pump(const Duration(milliseconds: 16));
            }

            backend
              ..failLipSync = true
              ..failEmotion = true
              ..failAmbient = true
              ..failOptions = true
              ..failDispose = true;

            frames.add(
              const LipSyncRmsData(
                actorId: 'a1',
                level: 0.7,
                seq: 1,
                tsMs: 1700000000001,
              ),
            );
            client.emitEvent(
              const GatewayEventFrame(
                topic: EventTopic.emotionTag,
                rawTopic: 'emotion.tag',
                data: <String, dynamic>{
                  'tag': 'happy',
                  'kind': 'emotion',
                  'intensity': 0.9,
                  'actor_id': 'a1',
                  'seq': 1,
                  'ts_ms': 1700000000002,
                },
              ),
            );
            client.emitEvent(
              const GatewayEventFrame(
                topic: EventTopic.settingsChanged,
                rawTopic: 'settings.changed',
                data: <String, dynamic>{'section': 'positioning'},
              ),
            );
            await tester.pump(const Duration(milliseconds: 50));
            await tester.pump(const Duration(milliseconds: 50));

            // Unmount to trigger dispose() while failDispose is true.
            await tester.pumpWidget(const SizedBox.shrink());
            await tester.pump(const Duration(milliseconds: 20));
          },
          (error, stack) {
            uncaught.add(error);
          },
        );

        expect(uncaught, isEmpty);
        expect(tester.takeException(), isNull);
      },
    );
  });

  group('A8-UI — McpConfigScreen Add & Delete server UI', () {
    testWidgets(
      'adds stdio and http servers and deletes a server cleanly via mcp.config.set',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1000, 2000);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        final (:client, :server) = await _connectMock(tester);

        final mcpStore = <String, Map<String, dynamic>>{};
        server.overrideHandler('mcp.config.get', (action, p) {
          return <String, dynamic>{
            for (final e in mcpStore.entries)
              e.key: Map<String, dynamic>.from(e.value),
          };
        });
        server.overrideHandler('mcp.status', (action, p) {
          return <String, dynamic>{
            'servers': mcpStore.keys.toList()..sort(),
          };
        });
        server.overrideHandler('mcp.config.set', (action, p) {
          for (final entry in p.entries) {
            if (entry.value == null) {
              mcpStore.remove(entry.key);
            } else if (entry.value is Map<String, dynamic>) {
              mcpStore[entry.key] = <String, dynamic>{
                ...?mcpStore[entry.key],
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

        expect(
          find.text('No MCP server is configured on the daemon.'),
          findsOneWidget,
        );

        // 1. Add a stdio server.
        await tester.tap(find.byKey(const Key('mcp-add-server')));
        await tester.pumpAndSettle();

        // Validation: empty name shows error and does not call mcp.config.set.
        await tester.tap(find.widgetWithText(FilledButton, 'Add'));
        await tester.pump();
        expect(find.textContaining('required'), findsOneWidget);

        await tester.enterText(
          find.byKey(const Key('mcp-add-name')),
          'local-fs',
        );
        await tester.enterText(
          find.byKey(const Key('mcp-add-target')),
          'npx',
        );
        await tester.tap(find.widgetWithText(FilledButton, 'Add'));
        await tester.pumpAndSettle();

        expect(find.text('local-fs'), findsOneWidget);
        expect(find.text('stdio · npx'), findsOneWidget);

        // 2. Add an http server.
        await tester.tap(find.byKey(const Key('mcp-add-server')));
        await tester.pumpAndSettle();

        await tester.enterText(
          find.byKey(const Key('mcp-add-name')),
          'remote-api',
        );
        await tester.tap(find.byKey(const Key('mcp-add-transport-http')));
        await tester.pump();
        await tester.enterText(
          find.byKey(const Key('mcp-add-target')),
          'https://mcp.example.invalid/sse',
        );
        await tester.tap(find.widgetWithText(FilledButton, 'Add'));
        await tester.pumpAndSettle();

        expect(find.text('remote-api'), findsOneWidget);
        expect(
          find.text('http · https://mcp.example.invalid/sse'),
          findsOneWidget,
        );

        // 3. Delete 'local-fs' -> cancel first (no RPC), then confirm (null patch).
        await tester.tap(find.byKey(const Key('mcp-delete-local-fs')));
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
        await tester.pumpAndSettle();
        expect(find.text('local-fs'), findsOneWidget);

        await tester.tap(find.byKey(const Key('mcp-delete-local-fs')));
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();

        expect(find.text('local-fs'), findsNothing);
        expect(find.text('remote-api'), findsOneWidget);
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'mcp.config.set' &&
                c.payload.containsKey('local-fs') &&
                c.payload['local-fs'] == null,
          ),
          isTrue,
        );

        // 4. Duplicate name and empty target validation + cancel on Add dialog.
        await tester.tap(find.byKey(const Key('mcp-add-server')));
        await tester.pumpAndSettle();
        await tester.enterText(
          find.byKey(const Key('mcp-add-name')),
          'remote-api',
        );
        await tester.tap(find.widgetWithText(FilledButton, 'Add'));
        await tester.pump();
        expect(find.textContaining('already exists'), findsOneWidget);

        await tester.enterText(
          find.byKey(const Key('mcp-add-name')),
          'new-srv',
        );
        await tester.tap(find.widgetWithText(FilledButton, 'Add'));
        await tester.pump();
        expect(find.text('Command is required.'), findsOneWidget);

        await tester.tap(find.byKey(const Key('mcp-add-transport-http')));
        await tester.pump();
        await tester.tap(find.widgetWithText(FilledButton, 'Add'));
        await tester.pump();
        expect(find.text('URL is required.'), findsOneWidget);

        // Switch back to stdio then fail RPC on Add to exercise error path.
        await tester.tap(find.byKey(const Key('mcp-add-transport-stdio')));
        await tester.pump();
        await tester.enterText(find.byKey(const Key('mcp-add-target')), 'uvx');
        server.overrideHandler('mcp.config.set', (action, p) {
          throw const MockRpcFailure('rpc_handler_error', 'denied');
        });
        await tester.tap(find.widgetWithText(FilledButton, 'Add'));
        await tester.pumpAndSettle();
        expect(find.textContaining('denied'), findsNothing);
        expect(find.text('Add MCP server'), findsOneWidget);
        await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
        await tester.pumpAndSettle();

        // 5. Delete failure surfaces safe error on screen.
        await tester.tap(find.byKey(const Key('mcp-delete-remote-api')));
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();
        expect(find.text('remote-api'), findsOneWidget);
      },
    );
  });
}

class _DeferredSendClient extends FakeChatClient {
  _DeferredSendClient(this._sendAck);

  final Completer<RpcReply> _sendAck;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'chat.send') return _sendAck.future;
    if (action == 'cards.list') {
      return const RpcReply(
        action: 'cards.list',
        ok: true,
        data: <String, dynamic>{'cards': <dynamic>[]},
      );
    }
    if (action == 'sessions.list') {
      return const RpcReply(
        action: 'sessions.list',
        ok: true,
        data: <String, dynamic>{'sessions': <dynamic>[]},
      );
    }
    return RpcReply(action: action, ok: true, data: const <String, dynamic>{});
  }
}
