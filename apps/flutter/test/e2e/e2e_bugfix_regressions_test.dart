// SPDX-License-Identifier: MIT

// Phase-4 Red→Green regression test suite covering all 9 confirmed B3 Flutter
// wire, socket, chat, settings, memory, and MockDaemonServer contract bugs.

import 'dart:async';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/features/memory/memory_screen.dart';
import 'package:anima_control/features/providers/providers_engine.dart';
import 'package:anima_control/features/settings/audio_llm_settings_screen.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/speech_intent_queue.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/mock_daemon_server.dart';

void main() {
  group('Bug 1: discordStatus camelCase hasToken wire contract', () {
    test('DaemonClient.discordStatus decodes camelCase hasToken', () async {
      final env = await createConnectedMockClient();
      final client = env.client;
      addTearDown(client.dispose);

      await client.settingsSet('discord', <String, dynamic>{
        'enabled': true,
        'token': 'MT-secret-bot-token',
      });
      await client.discordStart();

      final status = await client.discordStatus();
      expect(status.running, isTrue);
      expect(status.hasToken, isTrue);
    });
  });

  group('Bug 2: ProviderLifecycle preserves disposed field', () {
    test('providersDisposeInstance decodes disposed=true without breaking load_model', () async {
      final env = await createConnectedMockClient();
      final client = env.client;
      addTearDown(client.dispose);

      final disposed = await client.providersDisposeInstance('kokoro-local');
      expect(disposed.providerId, 'kokoro-local');
      expect(disposed.disposed, isTrue);

      final loaded = await client.providersLoadModel('kokoro-local');
      expect(loaded.loaded, isTrue);
      expect(loaded.disposed, isFalse);
    });
  });

  group('Bug 3: Shared-socket refcounted topic subscriptions', () {
    testWidgets(
      'disposing StageRenderStateBinding keeps token.delta and emotion.tag alive for ChatScreen',
      (tester) async {
        final env = (await tester.runAsync(createConnectedMockClient))!;
        final client = env.client;
        final server = env.server;
        addTearDown(client.dispose);

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: ChatScreen(client: client)),
          ),
        );
        await tester.pump();
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();

        final stageState = StageRenderState();
        addTearDown(stageState.dispose);
        final binding = StageRenderStateBinding(
          client: client,
          state: stageState,
        );
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();

        final disposeFuture = binding.dispose();
        await tester.pump();
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();
        await disposeFuture;

        // Neither token.delta (auto-subscribed/pinned) nor emotion.tag (held by ChatScreen)
        // may be unsubscribed on the wire.
        final unsubCalls = server.recordedCalls
            .where((c) => c.action == 'event.unsubscribe')
            .toList();
        for (final call in unsubCalls) {
          final topics = (call.payload['topics'] as List? ?? const <Object?>[])
              .cast<String>();
          expect(topics, isNot(contains('token.delta')));
          expect(topics, isNot(contains('emotion.tag')));
        }

        // ChatScreen must still receive both emotion.tag and token.delta from the daemon.
        server.emitEvent('emotion.tag', <String, dynamic>{
          'tag': 'happy',
          'kind': 'emotion',
          'intensity': 0.8,
          'actor_id': 'default',
          'seq': 1,
        });
        server.emitEvent('token.delta', <String, dynamic>{
          'session_id': 's-ref',
          'message_id': 'm-ref',
          'delta': 'Still streaming after stage dispose',
          'final': true,
          'seq': 1,
        });
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();
        expect(find.textContaining('Still streaming after stage dispose'), findsOneWidget);
        expect(find.textContaining('happy'), findsOneWidget);
      },
    );

    testWidgets(
      'disposing ChatScreen keeps emotion.tag alive for StageRenderStateBinding',
      (tester) async {
        final env = (await tester.runAsync(createConnectedMockClient))!;
        final client = env.client;
        final server = env.server;
        addTearDown(client.dispose);

        final stageState = StageRenderState();
        addTearDown(stageState.dispose);
        final binding = StageRenderStateBinding(
          client: client,
          state: stageState,
        );
        addTearDown(() => unawaited(binding.dispose()));
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: ChatScreen(client: client)),
          ),
        );
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();

        // Dispose ChatScreen while StageRenderStateBinding remains active.
        await tester.pumpWidget(const MaterialApp(home: Scaffold(body: SizedBox())));
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();

        // emotion.tag must still be subscribed for StageRenderStateBinding.
        server.emitEvent('emotion.tag', <String, dynamic>{
          'tag': 'joy',
          'kind': 'emotion',
          'intensity': 0.9,
          'actor_id': 'default',
          'seq': 2,
        });
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();
        expect(stageState.cue?.tag, 'joy');
      },
    );
  });

  group('Bug 4: ChatScreen accepts default/empty actor_id emotion.tag cues with selected card', () {
    testWidgets(
      'accepts default actor_id cue and ignores foreign card actor_id cue',
      (tester) async {
        final env = (await tester.runAsync(createConnectedMockClient))!;
        final client = env.client;
        final server = env.server;
        addTearDown(client.dispose);

        final cardId = (await tester.runAsync(() async {
          final card = await client.cardsCreate(
            name: 'Hana',
            document: <String, dynamic>{
              'name': 'Hana',
              'description': 'Cheerful companion',
            },
          );
          await client.settingsSet('cards', <String, dynamic>{
            'activeCardId': card.id,
          });
          return card.id;
        }))!;

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: ChatScreen(client: client)),
          ),
        );
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        await tester.pumpAndSettle();
        expect(cardId, isNotEmpty);

        // Foreign specific card cue is ignored.
        server.emitEvent('emotion.tag', <String, dynamic>{
          'tag': 'angry',
          'kind': 'emotion',
          'intensity': 0.9,
          'actor_id': 'some-other-card-id',
          'seq': 1,
        });
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();
        expect(find.textContaining('angry'), findsNothing);

        // Daemon default actor_id cue is accepted even with a card selected.
        server.emitEvent('emotion.tag', <String, dynamic>{
          'tag': 'excited',
          'kind': 'emotion',
          'intensity': 0.85,
          'actor_id': 'default',
          'seq': 2,
        });
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
        await tester.pump();
        expect(find.textContaining('excited'), findsOneWidget);
      },
    );
  });

  group('Bug 5: chat.send toolsEnabled pass-through', () {
    test('ChatComposerController passes toolsEnabled: true on chat.send', () async {
      final env = await createConnectedMockClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final controller = ChatComposerController(client: client)
        ..sessionId = 's-tools';
      addTearDown(controller.dispose);
      controller.input.text = 'check my calendar';

      final messageId = await controller.handleSend();
      expect(messageId, isNotNull);

      final sendCall = server.recordedCalls.lastWhere(
        (c) => c.action == 'chat.send',
      );
      expect(sendCall.payload['toolsEnabled'], isTrue);

      // Direct chatSend supports optional toolsEnabled & sceneHint.
      await client.chatSend(
        sessionId: 's-hint',
        content: 'hello',
        toolsEnabled: false,
        sceneHint: 'Current Scene: Rainy cafe',
      );
      final hintCall = server.recordedCalls.lastWhere(
        (c) => c.action == 'chat.send',
      );
      expect(hintCall.payload['toolsEnabled'], isFalse);
      expect(hintCall.payload['sceneHint'], 'Current Scene: Rainy cafe');
    });
  });

  group('Bug 6: AudioLlmSettingsScreen isolates per-section load failures', () {
    testWidgets(
      'unavailable local-llm section does not abort audio-device or consciousness load',
      (tester) async {
        final env = (await tester.runAsync(createConnectedMockClient))!;
        final client = env.client;
        final server = env.server;
        addTearDown(client.dispose);

        await tester.runAsync(() async {
          await client.settingsSet('audio-device', <String, dynamic>{
            'selectedInputDevice': 'USB-Mic-1',
            'selectedOutputDevice': 'Studio-Out',
            'inputEnabled': true,
          });
          await client.settingsSet('consciousness', <String, dynamic>{
            'activeProvider': 'openai',
            'activeModel': 'gpt-4o',
            'activeCustomModel': '',
          });
        });

        server.overrideHandler('settings.get', (action, payload) {
          final section = payload['section']?.toString() ?? '';
          if (section == 'local-llm') {
            throw const MockRpcFailure(
              'rpc_handler_error',
              'unknown settings section: local-llm',
            );
          }
          // Fall through by invoking default via a second mock or direct map.
          if (section == 'audio-device') {
            return <String, dynamic>{
              'section': section,
              'settings':
                  '{"selectedInputDevice":"USB-Mic-1","selectedOutputDevice":"Studio-Out","inputEnabled":true}',
            };
          }
          return <String, dynamic>{
            'section': section,
            'settings':
                '{"activeProvider":"openai","activeModel":"gpt-4o","activeCustomModel":""}',
          };
        });

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: AudioLlmSettingsScreen(client: client)),
          ),
        );
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        await tester.pumpAndSettle();

        expect(find.text('USB-Mic-1'), findsOneWidget);
        await tester.scrollUntilVisible(
          find.text('gpt-4o'),
          200,
          scrollable: find.byType(Scrollable).first,
        );
        expect(find.text('gpt-4o'), findsOneWidget);
      },
    );
  });

  group('Bug 7: MemoryScreen millisecond createdAt and scope forwarding', () {
    testWidgets(
      'saves STMM createdAt in milliseconds and forwards scope to stmm/echo verbs',
      (tester) async {
        final env = (await tester.runAsync(createConnectedMockClient))!;
        final client = env.client;
        final server = env.server;
        addTearDown(client.dispose);

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: MemoryScreen(client: client)),
          ),
        );
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        await tester.pumpAndSettle();

        // Enter character and universe scope.
        final charField = find.ancestor(
          of: find.textContaining('Character'),
          matching: find.byType(TextField),
        );
        final univField = find.ancestor(
          of: find.textContaining('Universe'),
          matching: find.byType(TextField),
        );
        await tester.enterText(charField.first, 'char-hana');
        await tester.enterText(univField.first, 'univ-tokyo');
        await tester.pump(const Duration(milliseconds: 400));
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        await tester.pumpAndSettle();

        final stmmListCall = server.recordedCalls.lastWhere(
          (c) => c.action == 'stmm.list',
        );
        expect(stmmListCall.payload['character_id'], 'char-hana');
        expect(stmmListCall.payload['universe_id'], 'univ-tokyo');

        final echoListCall = server.recordedCalls.lastWhere(
          (c) => c.action == 'echo.list',
        );
        expect(echoListCall.payload['character_id'], 'char-hana');
        expect(echoListCall.payload['universe_id'], 'univ-tokyo');

        // Enter a manual summary and save -> createdAt must be epoch ms (~1.7e12), not us (~1.7e15).
        final summaryField = find.byKey(const Key('memory-summary-content'));
        final dayField = find.byKey(const Key('memory-summary-day'));
        final saveBtn = find.byKey(const Key('memory-summary-save'));
        await tester.scrollUntilVisible(
          saveBtn,
          120,
          scrollable: find.byType(Scrollable).first,
        );
        await tester.ensureVisible(summaryField);
        await tester.enterText(summaryField, 'Walked by the harbor.');
        await tester.ensureVisible(dayField);
        await tester.enterText(dayField, '2026-12-16');
        await tester.drag(find.byType(Scrollable).first, const Offset(0, -120));
        await tester.pumpAndSettle();
        await tester.tap(saveBtn);
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        await tester.pumpAndSettle();

        final upsertCall = server.recordedCalls.lastWhere(
          (c) => c.action == 'stmm.upsert',
        );
        final blocks = (upsertCall.payload['blocks'] as List)
            .cast<Map<String, dynamic>>();
        final createdAt = blocks.single['createdAt'] as int;
        expect(createdAt, lessThan(10000000000000));
        expect(createdAt, greaterThan(1000000000000));

        // Rebuild short-term memory also forwards active character/universe scope.
        final rebuildBtn = find.byTooltip('Rebuild short-term memory');
        await tester.scrollUntilVisible(
          rebuildBtn,
          -200,
          scrollable: find.byType(Scrollable).first,
        );
        await tester.tap(rebuildBtn);
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
        await tester.pumpAndSettle();

        final rebuildCall = server.recordedCalls.lastWhere(
          (c) => c.action == 'stmm.rebuild',
        );
        expect(rebuildCall.payload['character_id'], 'char-hana');
        expect(rebuildCall.payload['universe_id'], 'univ-tokyo');
      },
    );
  });

  group('Bug 8: Chat Stop cancels active speech playback', () {
    testWidgets('pressing Stop cancels active SpeechIntentQueue playback', (
      tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      // Hold chat.send open briefly without terminal delta so Stop button stays visible.
      server.overrideHandler('chat.send', (action, payload) {
        return <String, dynamic>{
          'sessionId': 's-speech',
          'messageId': 'm-speech',
          'accepted': true,
        };
      });

      var speakCalls = 0;
      AbortHandle? activeAbort;
      final speakingGate = Completer<void>();
      addTearDown(() {
        if (!speakingGate.isCompleted) speakingGate.complete();
      });
      final queue = SpeechIntentQueue(
        sink: (String text, {AbortHandle? abort}) async {
          speakCalls++;
          activeAbort = abort;
          await speakingGate.future;
        },
      );
      final activeIntent = queue.openIntent(text: 'Speaking a long answer...');
      await tester.pump();
      expect(speakCalls, 1);
      expect(activeIntent.canceled, isFalse);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ChatScreen(client: client, speechQueue: queue),
          ),
        ),
      );
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      await tester.pumpAndSettle();

      // Send a message so composer enters active streaming/canStop state.
      final composerField = find.byType(TextField).last;
      await tester.enterText(composerField, 'stop me');
      await tester.pump();
      await tester.tap(find.byTooltip('Send').first);
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      await tester.pump();

      // Tap Stop.
      final stopBtn = find.byTooltip('Stop');
      expect(stopBtn, findsOneWidget);
      await tester.tap(stopBtn);
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      await tester.pumpAndSettle();

      expect(activeIntent.canceled, isTrue);
      expect(activeAbort?.isAborted, isTrue);
    });
  });

  group('Bug 9: MockDaemonServer contract alignment (4 drifts)', () {
    test('empty character_id, airi-vault format, top-level mcp config, mcp.config.get gated', () async {
      // 9a: mcp.config.get must be in gatedActions and denied when allowActions=false.
      expect(MockDaemonServer.gatedActions, contains('mcp.config.get'));
      final deniedEnv = await createConnectedMockClient(allowActions: false);
      addTearDown(deniedEnv.client.dispose);
      await expectLater(
        () => deniedEnv.client.mcpConfigGet(),
        throwsA(
          isA<DaemonClientException>().having(
            (e) => e.code,
            'code',
            'rpc_actions_disabled',
          ),
        ),
      );

      final env = await createConnectedMockClient();
      final client = env.client;
      addTearDown(client.dispose);

      // 9b: empty character_id accepted on echo.list and dating_sim.get.
      expect(await client.echoList(''), isA<List<EchoChipInfo>>());
      expect(await client.datingSimGet(''), isA<String>());

      // 9c: vault archive format is 'airi-vault'.
      final archive = await client.vaultArchiveCollect(const <String>['chats']);
      final inspected = await client.vaultArchiveInspect(archive.archive);
      expect(inspected.format, 'airi-vault');

      // 9d: mcp.config.set / mcp.config.get use top-level {serverName: maskedConfig}.
      expect(
        await client.mcpConfigSet(<String, dynamic>{
          'fs': <String, dynamic>{
            'enabled': true,
            'token': 'top-secret',
            'env': <String, String>{'API_KEY': 'raw'},
          },
        }),
        isTrue,
      );
      final mcpCfg = await client.mcpConfigGet();
      expect(mcpCfg.containsKey('fs'), isTrue);
      final fsCfg = mcpCfg['fs'] as Map<String, dynamic>;
      expect(fsCfg.containsKey('token'), isFalse);
      expect(fsCfg['hasToken'], isTrue);
      expect((fsCfg['env'] as Map)['API_KEY'], '***');
      expect(await client.mcpStatus(), contains('fs'));
    });
  });
}
