// SPDX-License-Identifier: MIT

// Contract test suite for [MockDaemonServer] + real [DaemonClient].
//
// Verifies:
// 1. Registered WS RPC verbs exercised through DaemonClient, with removed
//    streaming calls rejected directly and through the renderer namespace.
// 2. allowActions=false rejects all gated verbs + 3 H4 secret settings.get
//    sections with `rpc_actions_disabled` while public reads succeed.
// 3. Handshake auth failure, module:authenticate, ping/pong, heartbeat,
//    rpc_bad_payload, rpc_unknown_method, rpc_not_implemented, rpc_bad_topic.
// 4. All 9 wire topics round-trip as fixtures with subscription filtering.
// 5. Stateful cross-verb consistency (cards+outfits, settings+events+masking,
//    chat streaming+ACT cues+history, providers secret stripping, fault hooks).

import 'dart:convert';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_engine.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/mock_daemon_server.dart';

void main() {
  group('MockDaemonServer contract', () {
    test('rejects retired streaming RPCs and protects whole-clip transcription', () async {
      expect(
        MockDaemonServer.gatedActions.every(
          MockDaemonServer.supportedActions.contains,
        ),
        isTrue,
      );
      expect(MockDaemonServer.supportedEventTopics.length, 9);
      expect(MockDaemonServer.secretSettingsSections, <String>{
        'mcp',
        'discord',
        'twitter',
      });

      final env = await createConnectedMockClient(allowActions: false);
      addTearDown(env.client.dispose);
      const payload = <String, dynamic>{
        'sessionId': 'ghost',
        'apiKey': 'private-credential',
      };
      final denied = await env.client.call('stt.transcribe', payload: payload);
      expect(denied.ok, isFalse);
      expect(denied.error?.code, 'rpc_actions_disabled');

      env.server.setAllowActions(true);
      for (final action in const [
        'live_session.connect',
        'live_session.send',
        'live_session.close',
        'stt_session.connect',
        'stt_session.send',
        'stt_session.close',
      ]) {
        final direct = await env.client.call(action, payload: payload);
        expect(direct.ok, isFalse, reason: action);
        expect(direct.error?.code, 'rpc_unknown_method', reason: action);
        expect(direct.error?.message, "unknown rpc method: '$action'");
        final renderer = await env.client.call('renderer.$action', payload: payload);
        expect(renderer.ok, isFalse, reason: 'renderer.$action');
        expect(renderer.error?.code, 'rpc_not_implemented', reason: action);
      }

      final invalid = await env.client.call('stt.transcribe', payload: payload);
      expect(invalid.ok, isFalse);
      expect(invalid.error?.code, 'rpc_handler_error');
      expect(invalid.error?.message, contains('client-supplied credentials'));
      expect(invalid.error?.message, isNot(contains('private-credential')));

      const family = 'openai-compatible-audio-transcription';
      final client = env.client;
      await client.providersSave(<String, dynamic>{
        'id': family,
        'kind': 'open-ai-compatible',
        'baseUrl': 'https://speech.example.invalid/v1',
        'apiKey': 'private-credential',
      });
      final review = await client.call('providers.get_instance', payload: <String, dynamic>{
        'providerId': family,
        'dictationReview': true,
      });
      expect(review.ok, isTrue);
      final revision = (review.data as Map)['updatedAt'] as int;
      expect(revision, greaterThan(0));
      expect(review.data, <String, dynamic>{
        'id': family,
        'instanceId': '',
        'enabled': true,
        'updatedAt': revision,
        'guardedTranscription': true,
      });
      for (final badReview in <Map<String, dynamic>>[
        {'providerId': family, 'dictationReview': 'true'},
        {'providerId': family, 'dictationReview': true, 'instanceId': '*'},
        {'providerId': family, 'dictation_review': true},
      ]) {
        final refused = await client.call('providers.get_instance', payload: badReview);
        expect(refused.ok, isFalse);
        expect(refused.error?.code, 'rpc_handler_error');
      }
      final clip = <String, dynamic>{
        'providerId': family,
        'audio': base64Encode(<int>[1, 0]),
        'sample_rate': 16000,
      };
      final guarded = <String, dynamic>{
        ...clip,
        'expectedProviderId': '$family:*',
        'expectedUpdatedAt': revision,
      };
      for (final bad in <Map<String, dynamic>>[
        {...clip, 'expectedProviderId': '$family:*'},
        {...clip, 'expectedUpdatedAt': revision},
        {...guarded, 'provider_id': family},
        {...guarded, 'expectedUpdatedAt': null},
        {...guarded, 'expectedUpdatedAt': revision.toDouble()},
        {...guarded, 'expectedUpdatedAt': 0},
        {...guarded, 'expectedProviderId': family},
        {...guarded, 'expectedProviderId': '$family:other'},
        {...guarded, 'expectedUpdatedAt': revision + 1},
      ]) {
        final reply = await client.call('stt.transcribe', payload: bad);
        expect(reply.ok, isFalse);
        expect(reply.error?.code, 'rpc_handler_error');
      }
      expect((await client.call('stt.transcribe', payload: guarded)).ok, isTrue);
      // The reviewed default still exists, but the original selector now
      // resolves to a different primary. Neither may receive this clip.
      await client.providersSave(<String, dynamic>{
        'id': family,
        'kind': 'open-ai-compatible',
        'instanceId': 'other',
        'setPrimary': true,
        'baseUrl': 'https://other.example.invalid/v1',
      });
      final moved = await client.call('stt.transcribe', payload: guarded);
      expect(moved.ok, isFalse);
      expect(moved.error?.code, 'rpc_handler_error');
      expect((await client.call('stt.transcribe', payload: clip)).ok, isTrue);
    });
  });

  group('Handshake, control frames & error codes', () {
    test('invalid auth token fails handshake cleanly', () async {
      final server = MockDaemonServer(expectedToken: 'real-secret');
      final client = DaemonClient(
        transportFactory: () => server,
        authTimeout: const Duration(seconds: 1),
        reconnectPolicy: const ReconnectPolicy(maxAttempts: 1),
      );
      addTearDown(client.dispose);

      await client.connect(
        const ConnectionSettings(
          host: '127.0.0.1',
          port: 6121,
          authToken: 'wrong-token',
        ),
      );
      expect(client.snapshot.state, DaemonConnectionState.failed);
      expect(client.snapshot.error?.code, 'invalid_token');
    });

    test('module:authenticate, ping/pong, heartbeat, and rpc_bad_payload', () async {
      final server = MockDaemonServer(expectedToken: 'tok-1');
      addTearDown(server.dispose);

      final received = <Map<String, dynamic>>[];
      final sub = server.messages.listen((frame) {
        received.add(jsonDecode(frame) as Map<String, dynamic>);
      });
      addTearDown(sub.cancel);

      await server.connect(Uri.parse('ws://127.0.0.1:6121/ws'));

      // Pre-auth non-auth frame gets auth_required.
      server.send(jsonEncode(<String, dynamic>{'type': 'ping'}));
      await Future<void>.delayed(Duration.zero);
      expect(received.last['type'], 'error');
      expect((received.last['error'] as Map)['code'], 'auth_required');

      // module:authenticate handshake.
      server.send(encodeModuleAuthFrame('tok-1'));
      await Future<void>.delayed(Duration.zero);
      expect(received.last['type'], 'module:authenticated');
      expect((received.last['data'] as Map)['authenticated'], isTrue);

      // ping -> pong.
      server.send(encodePingFrame());
      await Future<void>.delayed(Duration.zero);
      expect(received.last['type'], 'pong');

      // transport:connection:heartbeat -> pong with heart emoji.
      server.send(
        jsonEncode(<String, dynamic>{
          'type': 'transport:connection:heartbeat',
          'data': <String, dynamic>{'kind': 'ping'},
        }),
      );
      await Future<void>.delayed(Duration.zero);
      expect(received.last['type'], 'transport:connection:heartbeat');
      final hbData = received.last['data'] as Map<String, dynamic>;
      expect(hbData['kind'], 'pong');
      expect(hbData['message'], '💛');
      expect(hbData['at'], isA<int>());

      // Non-object RPC payload -> rpc_bad_payload.
      server.send(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'runtime.ping',
          'payload': <int>[1, 2, 3],
          'id': 99,
        }),
      );
      await Future<void>.delayed(Duration.zero);
      expect(received.last['ok'], isFalse);
      expect(received.last['id'], 99);
      expect((received.last['error'] as Map)['code'], 'rpc_bad_payload');

      // Unknown top-level verb -> rpc_unknown_method.
      server.send(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'nonexistent.verb',
          'id': 100,
        }),
      );
      await Future<void>.delayed(Duration.zero);
      expect(received.last['ok'], isFalse);
      expect((received.last['error'] as Map)['code'], 'rpc_unknown_method');

      // Unregistered renderer.* -> rpc_not_implemented.
      server.send(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'renderer.missing',
          'id': 101,
        }),
      );
      await Future<void>.delayed(Duration.zero);
      expect(received.last['ok'], isFalse);
      expect((received.last['error'] as Map)['code'], 'rpc_not_implemented');
    });

    test('event.subscribe rejects unknown topic with rpc_bad_topic', () async {
      final env = await createConnectedMockClient();
      addTearDown(env.client.dispose);

      final bad = await env.client.call(
        'event.subscribe',
        payload: <String, dynamic>{
          'topics': <String>['not.a.topic'],
        },
      );
      expect(bad.ok, isFalse);
      expect(bad.error?.code, 'rpc_bad_topic');
    });
  });

  group('allowActions gate & H4 secret settings sections', () {
    test('allowActions=false rejects gated verbs and secret sections while public reads pass', () async {
      final env = await createConnectedMockClient(allowActions: false);
      addTearDown(env.client.dispose);

      // Every gated verb must fail with rpc_actions_disabled.
      for (final action in MockDaemonServer.gatedActions) {
        final reply = await env.client.call(
          action,
          payload: const <String, dynamic>{},
        );
        expect(
          reply.ok,
          isFalse,
          reason: '$action must be rejected when allowActions=false',
        );
        expect(
          reply.error?.code,
          'rpc_actions_disabled',
          reason: '$action must return rpc_actions_disabled',
        );
      }

      // H4 secret settings.get sections must also return rpc_actions_disabled.
      for (final section in MockDaemonServer.secretSettingsSections) {
        final reply = await env.client.call(
          'settings.get',
          payload: <String, dynamic>{'section': section},
        );
        expect(reply.ok, isFalse, reason: 'settings.get($section) gated');
        expect(reply.error?.code, 'rpc_actions_disabled');
      }

      // Public reads must still succeed.
      final status = await env.client.probeCoreStatus();
      expect(status.isHealthy, isTrue);
      final rt = await env.client.runtimeStatus();
      expect(rt.protocol, kProtocolId);
      final chatSettings = await env.client.settingsGet('chat');
      expect(chatSettings['streaming'], isTrue);
      expect(await env.client.cardsList(), isEmpty);
      expect(await env.client.providersList(), isNotEmpty);
      expect(await env.client.retrievalStatus(), isTrue);
    });
  });

  group('All 9 EventTopics round-trip with subscription filtering', () {
    test('subscribing, receiving, typed dispatch, and unsubscribing all 9 topics', () async {
      final env = await createConnectedMockClient();
      addTearDown(env.client.dispose);

      final seenTopics = <String>[];
      final detachAll = env.client.onEvent((e) => seenTopics.add(e.rawTopic));
      addTearDown(detachAll);

      final presenceEvents = <PresenceChangedData>[];
      final statusEvents = <StatusChangedData>[];
      final acpPermEvents = <AcpEventData>[];
      addTearDown(env.client.onPresenceChanged(presenceEvents.add));
      addTearDown(env.client.onStatusChanged(statusEvents.add));
      addTearDown(env.client.onAcpPermission(acpPermEvents.add));

      // Subscribe to the 4 non-auto-subscribed topics so all 9 are active.
      final subReply = await env.client.call(
        'event.subscribe',
        payload: <String, dynamic>{
          'topics': <String>[
            EventTopic.lipSyncRms.wireName,
            EventTopic.emotionTag.wireName,
            EventTopic.liveSessionFrame.wireName,
            EventTopic.sttSessionFrame.wireName,
          ],
        },
      );
      expect(subReply.ok, isTrue);
      expect(
        env.server.subscribedTopics,
        containsAll(MockDaemonServer.supportedEventTopics),
      );

      // Inject wire fixtures, including both historical frame formats. Neither
      // historical topic has a session producer in the daemon or the mock.
      final payloads = <String, Map<String, dynamic>>{
        'lip_sync.rms': <String, dynamic>{
          'actor_id': 'char-1',
          'level': 0.42,
        },
        'emotion.tag': <String, dynamic>{
          'actor_id': 'char-1',
          'tag': 'happy',
          'kind': 'emotion',
          'intensity': 0.8,
        },
        'token.delta': <String, dynamic>{
          'session_id': 's1',
          'message_id': 'm1',
          'delta': 'hi',
          'index': 0,
          'final': true,
        },
        'presence.changed': <String, dynamic>{
          'subject': 'user-1',
          'state': 'online',
        },
        'status.changed': <String, dynamic>{
          'core_available': true,
          'store_available': true,
          'store_health': 'ok',
        },
        'settings.changed': <String, dynamic>{'section': 'captions'},
        'live_session.frame': <String, dynamic>{
          'sessionId': 'live-1',
          'message': '{}',
        },
        'stt_session.frame': <String, dynamic>{
          'sessionId': 'stt-1',
          'kind': 'final',
          'text': 'hello',
        },
        'acp.event': <String, dynamic>{
          'kind': 'permission',
          'sessionId': 'acp-1',
          'requestId': 'req-1',
          'toolCall': <String, dynamic>{'kind': 'read', 'toolCallId': 'tc-1'},
          'options': <Map<String, dynamic>>[
            <String, dynamic>{
              'optionId': 'allow-1',
              'name': 'Allow once',
              'kind': 'allow_once',
            },
          ],
        },
      };

      for (final entry in payloads.entries) {
        expect(env.server.emitEvent(entry.key, entry.value), isTrue);
      }
      await Future<void>.delayed(Duration.zero);

      expect(seenTopics.toSet(), MockDaemonServer.supportedEventTopics);
      expect(presenceEvents.length, 1);
      expect(presenceEvents.single.state, 'online');
      expect(statusEvents.length, greaterThanOrEqualTo(1));
      expect(statusEvents.last.storeHealth, 'ok');
      expect(acpPermEvents.length, 1);
      expect(acpPermEvents.single.requestId, 'req-1');

      // Unsubscribe lip_sync.rms and confirm filtered out.
      final unsub = await env.client.call(
        'event.unsubscribe',
        payload: <String, dynamic>{
          'topics': <String>[EventTopic.lipSyncRms.wireName],
        },
      );
      expect(unsub.ok, isTrue);
      seenTopics.clear();
      expect(
        env.server.emitEvent('lip_sync.rms', <String, dynamic>{
          'actor_id': 'char-1',
          'level': 0.9,
        }),
        isFalse,
      );
      await Future<void>.delayed(Duration.zero);
      expect(seenTopics, isEmpty);
    });
  });

  group('DaemonClient RPC contract', () {
    test('exercises all supported verbs through typed wrappers and direct calls', () async {
      final env = await createConnectedMockClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      // 1. Built-ins (6) & core.status (1)
      final ping = await client.call('runtime.ping');
      expect(ping.ok, isTrue);
      expect((ping.data as Map)['pong'], isTrue);

      final rt = await client.runtimeStatus();
      expect(rt.app, 'anima-daemon');
      expect(rt.protocol, kProtocolId);

      final gwCfg = await client.call('gateway.config');
      expect(gwCfg.ok, isTrue);
      expect((gwCfg.data as Map).containsKey('authToken'), isFalse);

      final gwAuth = await client.call('gateway.auth');
      expect(gwAuth.ok, isTrue);
      expect((gwAuth.data as Map)['authenticated'], isTrue);

      final sub = await client.call(
        'event.subscribe',
        payload: <String, dynamic>{
          'topics': <String>['emotion.tag'],
        },
      );
      expect(sub.ok, isTrue);
      final unsub = await client.call(
        'event.unsubscribe',
        payload: <String, dynamic>{
          'topics': <String>['lip_sync.rms'],
        },
      );
      expect(unsub.ok, isTrue);

      final core = await client.probeCoreStatus();
      expect(core.isHealthy, isTrue);

      // 2. Settings / ControlStrip / i18n (4)
      final settingsChanged = <String>[];
      final detachSettings = client.onEvent((e) {
        if (e.topic == EventTopic.settingsChanged) {
          settingsChanged.add((e.data['section'] ?? '').toString());
        }
      });
      addTearDown(detachSettings);

      expect(
        await client.settingsSet('captions', <String, dynamic>{'fontSize': 18}),
        isTrue,
      );
      await Future<void>.delayed(Duration.zero);
      expect(settingsChanged, contains('captions'));
      final captions = await client.settingsGet('captions');
      expect(captions['enabled'], isTrue);
      expect(captions['fontSize'], 18);

      final csVisible = await client.controlStripDispatch(
        'toggle_captions',
        visible: true,
      );
      expect(csVisible, isTrue);

      // i18n.translate is intentionally retired and returns an explicit error.
      final i18nReply = await client.call(
        'i18n.translate',
        payload: <String, dynamic>{'key': 'hello'},
      );
      expect(i18nReply.ok, isFalse);
      expect(i18nReply.error?.code, 'rpc_handler_error');
      expect(i18nReply.error?.message, contains('retired'));

      // 3. Providers & LLM (16)
      final savedId = await client.providersSave(<String, dynamic>{
        'id': 'openai-compatible',
        'instanceId': '*',
        'kind': 'open-ai-compatible',
        'model': 'gpt-4o-mini',
        'baseUrl': 'https://chat.example.invalid/v1',
        'apiKey': 'sk-mock-secret-value',
      });
      expect(savedId, 'openai-compatible');

      final provList = await client.providersList();
      final savedRow = provList.firstWhere((p) => p['id'] == savedId);
      expect((savedRow['config'] as Map).containsKey('apiKey'), isFalse);

      // A named primary must not take over an explicit default selection.
      await client.providersSave(<String, dynamic>{
        'id': savedId,
        'kind': 'open-ai-compatible',
        'instanceId': 'desk',
        'model': 'desk-model',
        'setPrimary': true,
      });
      final deskAccount = await client.providersGetInstance(savedId);
      expect(deskAccount.instanceId, 'desk');
      final inst = await client.providersGetInstance(savedId, instanceId: '*');
      expect(inst.id, savedId);
      expect(inst.instanceId, isEmpty);
      expect(inst.config['model'], 'gpt-4o-mini');
      expect(inst.config.containsKey('apiKey'), isFalse);

      final valid = await client.providersValidate(
        definitionId: savedId,
        instanceId: '*',
        force: true,
      );
      expect(valid.valid, isTrue);
      expect(valid.hasCredentials, isTrue);
      final (family, defaultModels) = await client.providersModels('$savedId:*');
      expect(family, savedId);
      expect(defaultModels, isNotEmpty);

      final (voiceProv, voices) = await client.providersVoices('kokoro-local');
      expect(voiceProv, 'kokoro-local');
      expect(voices, isNotEmpty);

      final caps = await client.providersCapabilities('openai');
      expect(caps.chat, isTrue);

      final loaded = await client.providersLoadModel('kokoro-local');
      expect(loaded.loaded, isTrue);

      final disposed = await client.providersDisposeInstance('kokoro-local');
      expect(disposed.providerId, 'kokoro-local');

      final vdSaved = await client.providersVoiceDesignsSave('kokoro-local', <String, dynamic>{
        'id': 'warm-1',
        'name': 'Warm',
        'designPrompt': 'gentle warm tone',
      });
      expect(vdSaved.id, 'warm-1');
      final vdList = await client.providersVoiceDesignsList('kokoro-local');
      expect(vdList.map((d) => d.id), contains('warm-1'));
      expect(
        await client.providersVoiceDesignsDelete('kokoro-local', 'warm-1'),
        isTrue,
      );

      final catalog = await client.providersCatalog();
      expect(catalog.version, isNotEmpty);
      final registry = await client.providersRegistry();
      expect(registry.providers, isNotEmpty);

      final (modProv, models) = await client.providersModels('openai');
      expect(modProv, 'openai');
      expect(models, isNotEmpty);

      final llmRes = await client.llmComplete(
        messages: const <Map<String, dynamic>>[
          <String, dynamic>{'role': 'user', 'content': 'ping'},
        ],
        responseFormat: 'json',
      );
      expect(llmRes.json, <String, dynamic>{'ok': true});

      final reviewedDelete = <String, dynamic>{
        'expectedProviderId': '$savedId:*',
        'expectedUpdatedAt': inst.updatedAtMs,
      };
      // A pre-guard host requires a plain id and ignores unknown fields. In
      // particular, adding a revision to the old shape would still delete.
      // The list projection omits the default's empty suffix; keep the raw
      // instance IDs from the two account reads for legacy deletion.
      final oldRows = [inst, deskAccount];
      server.overrideHandler('providers.delete', (_, payload) {
        final id = payload['id'] ?? payload['providerId'] ?? payload['provider_id'];
        if (id is! String || id.isEmpty) {
          throw const MockRpcFailure('rpc_handler_error', 'missing id');
        }
        final rawInstance = payload['instanceId'] ?? payload['instance_id'];
        final instance = rawInstance is String ? rawInstance.trim() : null;
        final before = oldRows.length;
        oldRows.removeWhere((row) => row.id == id &&
            (instance == null || row.instanceId == instance));
        return <String, dynamic>{'ok': true, 'deleted': oldRows.length != before};
      });
      final start = server.recordedCalls.length;
      await expectLater(
        client.providersDelete(savedId, instanceId: '*', expectedUpdatedAt: inst.updatedAtMs),
        throwsA(isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'rpc_handler_error')),
      );
      expect(
        server.recordedCalls.skip(start).where((c) => c.action == 'providers.delete').map((c) => c.payload),
        [reviewedDelete],
      );
      expect(oldRows.map((row) => row.instanceId), unorderedEquals(['', 'desk']));
      // The old host looks up '*' literally, not as the empty default suffix.
      final literalStar = <String, dynamic>{
        'id': savedId,
        'instanceId': '*',
        'expectedUpdatedAt': inst.updatedAtMs + 1,
      };
      final miss = await client.call('providers.delete', payload: literalStar);
      expect(miss.ok, isTrue);
      expect((miss.data as Map)['deleted'], isFalse);
      final unsafeLegacyShape = <String, dynamic>{
        'id': savedId,
        'instanceId': 'desk',
        'expectedUpdatedAt': deskAccount.updatedAtMs - 1,
      };
      final unsafe = await client.call('providers.delete', payload: unsafeLegacyShape);
      expect(unsafe.ok, isTrue);
      expect((unsafe.data as Map)['deleted'], isTrue);
      expect(oldRows.single.instanceId, '');
      server.overrideHandler('providers.delete', null);

      for (final malformed in <Map<String, dynamic>>[
        literalStar,
        unsafeLegacyShape,
        {'id': savedId, 'instanceId': '*', 'expectedUpdatedAt': inst.updatedAtMs},
        {'id': savedId, 'expectedUpdatedAt': inst.updatedAtMs},
        {'id': savedId, 'instanceId': '*', 'expected_updated_at': inst.updatedAtMs},
        {'expectedProviderId': '$savedId:*'},
        {'expectedUpdatedAt': inst.updatedAtMs},
        for (final alias in ['id', 'providerId', 'provider_id']) {...reviewedDelete, alias: savedId},
        for (final alias in ['instanceId', 'instance_id']) {...reviewedDelete, alias: '*'},
        {...reviewedDelete, 'extra': true},
        for (final selector in [savedId, '$savedId:', '$savedId: *', '$savedId:$savedId:*', '$savedId:desk'])
          {...reviewedDelete, 'expectedProviderId': selector},
        {...reviewedDelete, 'expectedUpdatedAt': null},
        {...reviewedDelete, 'expectedUpdatedAt': inst.updatedAtMs.toDouble()},
        {...reviewedDelete, 'expectedUpdatedAt': 0},
        {...reviewedDelete, 'expectedUpdatedAt': inst.updatedAtMs + 1},
      ]) {
        final refusal = await client.call('providers.delete', payload: malformed);
        expect(refusal.ok, isFalse);
        expect(refusal.error?.code, 'rpc_handler_error');
      }
      expect(await client.providersDelete(
        savedId,
        instanceId: '*',
        expectedUpdatedAt: inst.updatedAtMs,
      ), isTrue);
      final missing = await client.call('providers.delete', payload: reviewedDelete);
      expect(missing.ok, isFalse);
      expect(missing.error?.code, 'rpc_handler_error');
      await expectLater(
        client.providersModels('$savedId:*'),
        throwsA(isA<DaemonClientException>().having((e) => e.code, 'code', 'rpc_handler_error')),
      );
      await client.providersSave(<String, dynamic>{
        'id': savedId,
        'kind': 'open-ai-compatible',
        'instanceId': '*',
        'model': 'replacement-model',
      });
      await expectLater(
        client.providersDelete(savedId, instanceId: '*', expectedUpdatedAt: inst.updatedAtMs),
        throwsA(isA<DaemonClientException>().having((e) => e.code, 'code', 'rpc_handler_error')),
      );
      final replacement = await client.providersGetInstance(savedId, instanceId: '*');
      expect(replacement.updatedAtMs, greaterThan(inst.updatedAtMs));
      expect(replacement.config['model'], 'replacement-model');
      // Only the first colon separates the family. Deleting desk:mic must
      // not truncate it to the named primary desk or select the default.
      await client.providersSave(<String, dynamic>{
        'id': savedId,
        'kind': 'open-ai-compatible',
        'instanceId': 'desk:mic',
        'model': 'mic-model',
      });
      final mic = await client.providersGetInstance(savedId, instanceId: 'desk:mic');
      expect(await client.providersDelete(
        savedId,
        instanceId: 'desk:mic',
        expectedUpdatedAt: mic.updatedAtMs,
      ), isTrue);
      await expectLater(
        client.providersGetInstance(savedId, instanceId: 'desk:mic'),
        throwsA(isA<DaemonClientException>().having((e) => e.code, 'code', 'rpc_handler_error')),
      );
      final sibling = await client.providersGetInstance(savedId, instanceId: 'desk');
      expect(sibling.config['model'], 'desk-model');
      expect((await client.providersGetInstance(savedId, instanceId: '*')).updatedAtMs, replacement.updatedAtMs);
      expect(await client.providersDelete(savedId), isTrue);

      // 4. Display models / Stickers / Cards (17)
      final dmList = await client.displayModelList();
      expect(dmList.map((m) => m.id), contains('vrm-default'));
      final dm = await client.displayModelResolve('vrm-default');
      expect(dm.format, 'vrm');

      final stPut = await client.stickersPut(
        id: 'st-1',
        name: 'Smile',
        dataB64: base64Encode(const <int>[1, 2, 3, 4]),
      );
      expect(stPut.size, 4);
      expect((await client.stickersList()).map((s) => s.id), contains('st-1'));
      final stGet = await client.stickersGet('st-1');
      expect(stGet.name, 'Smile');
      expect(await client.stickersDelete('st-1'), isTrue);

      final starter = await client.onboardingCommitStarter(
        name: 'Starter Aria',
        document: <String, dynamic>{
          'spec': 'chara_card_v2',
          'data': <String, dynamic>{'name': 'Starter Aria'},
        },
      );
      expect(starter.id, isNotEmpty);

      final created = await client.cardsCreate(
        name: 'Aria',
        document: <String, dynamic>{
          'spec': 'chara_card_v2',
          'data': <String, dynamic>{'name': 'Aria'},
        },
      );
      final cardList = await client.cardsList();
      expect(cardList.map((c) => c['id']), contains(created.id));

      final metaSet = await client.cardsMetadataSet(
        created.id,
        liked: true,
        bookmarked: true,
      );
      expect(metaSet.liked, isTrue);
      final metaGet = await client.cardsMetadata(created.id);
      expect(metaGet.bookmarked, isTrue);

      final appliedOutfits = await client.cardsOutfitsSet(created.id, <Map<String, dynamic>>[
        <String, dynamic>{'id': 'casual', 'name': 'Casual'},
      ]);
      expect(appliedOutfits.single['id'], 'casual');

      final fetchedCard = await client.cardsGet(created.id);
      expect(
        ((fetchedCard!['data'] as Map)['extensions'] as Map)['airi']['outfits'],
        hasLength(1),
      );

      final exported = await client.cardsExport(created.id);
      expect(exported, contains('Aria'));

      final updated = await client.cardsUpdate(
        id: created.id,
        name: 'Aria v2',
        document: <String, dynamic>{
          'spec': 'chara_card_v2',
          'data': <String, dynamic>{'name': 'Aria v2'},
        },
      );
      expect(updated.updated, isTrue);

      final imported = await client.cardsImport(
        card: <String, dynamic>{
          'spec': 'chara_card_v2',
          'data': <String, dynamic>{'name': 'Aria v2'},
        },
      );
      expect(imported.renamed, isTrue);

      expect(await client.cardsDelete(created.id), isTrue);

      // 5. Sessions & Chat (13)
      final sess = await client.sessionsCreate(
        title: 'Journey 1',
        characterId: starter.id,
        universeId: 'u1',
      );
      expect(sess.metadata['characterId'], starter.id);
      expect(await client.sessionsActivate(sess.sessionId), sess.sessionId);
      expect(await client.sessionsUniverseSet(sess.sessionId, 'u2'), 'u2');
      expect(await client.sessionsCharacterSet(sess.sessionId, 'c2'), 'c2');

      final chatDeltas = <GatewayEventFrame>[];
      final chatCues = <GatewayEventFrame>[];
      final detachChat = client.onEvent((e) {
        if (e.topic == EventTopic.tokenDelta) chatDeltas.add(e);
        if (e.topic == EventTopic.emotionTag) chatCues.add(e);
      });
      addTearDown(detachChat);

      final sent = await client.chatSend(
        sessionId: sess.sessionId,
        content: 'Hello Aria!',
      );
      expect(sent.sessionId, sess.sessionId);
      await Future<void>.delayed(Duration.zero);
      expect(chatDeltas.length, greaterThanOrEqualTo(2));
      expect(chatDeltas.last.data['final'], isTrue);
      expect(chatCues, isNotEmpty);
      expect(chatCues.first.data['tag'], 'happy');

      final history = await client.chatHistory(sess.sessionId);
      expect(history.length, 2);

      final autoTitle = await client.sessionsAutoTitle(sess.sessionId);
      expect(autoTitle, 'Hello Aria!');

      expect(await client.cancelChat(sess.sessionId), isTrue);

      final forkedId = await client.sessionsFork(sess.sessionId, atIndex: 1);
      expect(forkedId, isNot(sess.sessionId));
      expect((await client.sessionsList()).length, greaterThanOrEqualTo(2));

      final jsonl = await client.sessionsExport(sess.sessionId);
      expect(jsonl, contains('Hello Aria!'));
      final importRes = await client.sessionsImport(jsonl);
      expect(importRes.status, 'applied');
      expect(await client.sessionsDelete(forkedId), isTrue);

      // 6. Memory (STMM / Journal / Echo / EventLog / Retrieval) (17)
      final upserted = await client.stmmUpsert(<Map<String, dynamic>>[
        <String, dynamic>{
          'id': 'stmm-1',
          'day': '2026-12-16',
          'content': 'Talked about mock daemons.',
          'tokenEstimate': 12,
          'sourceSessionIds': <String>[sess.sessionId],
          'createdAt': 1700000000000,
        },
      ]);
      expect(upserted, 1);
      expect(await client.stmmList(), hasLength(1));
      expect((await client.stmmRebuild()).created, 1);
      expect((await client.stmmRebuildToday()).updated, 1);
      expect(await client.stmmEnsureYesterday(), isTrue);
      expect(await client.stmmDelete('stmm-1'), isTrue);

      final jId = await client.journalAppend(
        'Met Aria on the sunny balcony.',
        characterId: starter.id,
        universeId: 'u2',
      );
      final jHits = await client.journalSearch(
        query: 'balcony',
        characterId: starter.id,
      );
      expect(jHits.map((e) => e['id']), contains(jId));
      expect(await client.journalDelete(jId), isTrue);

      final evApp = await client.eventLogAppend(
        category: 'test',
        type: 'ping',
        source: 'contract',
        textSummary: 'contract event',
      );
      expect(evApp['textSummary'], 'contract event');
      expect(await client.eventLogRecent(), isNotEmpty);
      expect(await client.eventLogClear(), isTrue);

      expect(
        await client.echoUpsert(
          id: 'echo-1',
          characterId: starter.id,
          chipJson: '{"label":"Balcony"}',
        ),
        isTrue,
      );
      expect((await client.echoList(starter.id)).single.id, 'echo-1');
      expect(await client.echoDelete('echo-1'), isTrue);

      expect(await client.retrievalStatus(), isTrue);
      expect(await client.retrievalSearch('balcony'), isEmpty);

      // 7. Speech and whole-clip transcription (2)
      final tts = await client.speechSynthesize(
        providerId: 'kokoro-local',
        text: 'Hello',
      );
      expect(tts['bytes'], greaterThan(0));

      final sttText = await client.sttTranscribe(
        providerId: 'whisper-local',
        audio: base64Encode(const <int>[0, 1, 2, 3]),
        sampleRate: 16000,
      );
      expect(sttText, 'mock transcript');

      // 8. MCP / Discord / ACP (23)
      expect(await client.mcpListServers(), isNotEmpty);
      expect(await client.mcpToolsList(command: 'mock-mcp'), isNotEmpty);
      final mcpCall = await client.mcpToolsCall(
        tool: 'echo',
        arguments: const <String, dynamic>{'x': 1},
        command: 'mock-mcp',
      );
      expect(mcpCall.isError, isFalse);
      expect(
        await client.mcpConfigSet(<String, dynamic>{
          'fs': <String, dynamic>{
            'enabled': true,
            'token': 'secret-mcp-token',
            'env': <String, String>{'API_KEY': 'raw-secret'},
          },
        }),
        isTrue,
      );
      final mcpCfg = await client.mcpConfigGet();
      final fsCfg = mcpCfg['fs'] as Map;
      expect(fsCfg.containsKey('token'), isFalse);
      expect(fsCfg['hasToken'], isTrue);
      expect((fsCfg['env'] as Map)['API_KEY'], '***');
      expect(await client.mcpStatus(), contains('fs'));
      expect(await client.mcpTest(command: 'mock-mcp'), 1);

      expect(await client.discordStart(), isTrue);
      final discordStatus = await client.discordStatus();
      expect(discordStatus.running, isTrue);
      expect(discordStatus.hasToken, isFalse);
      expect(await client.discordStop(), isTrue);

      expect(await client.acpListAgents(), isNotEmpty);
      final acpCreated = await client.acpCreateSession(command: 'mock-acp');
      final acpSid = acpCreated['sessionId'] as String;
      expect(await client.acpListSessions(command: 'mock-acp'), isNotEmpty);

      final acpPerms = <AcpEventData>[];
      addTearDown(client.onAcpPermission(acpPerms.add));
      final acpRun = await client.acpRun(
        command: 'mock-acp',
        prompt: 'inspect repo',
        permissionPolicy: 'prompt',
      );
      expect(acpRun['stopReason'], 'end_turn');
      await Future<void>.delayed(Duration.zero);
      expect(acpPerms, isNotEmpty);
      final ans = await client.acpAnswerPermission(
        requestId: acpPerms.first.requestId!,
        decision: 'allow_once',
      );
      expect(ans.ok, isTrue);

      final acpPrompt = await client.acpPrompt(
        sessionId: acpSid,
        prompt: 'follow up',
      );
      expect(acpPrompt['sessionId'], acpSid);
      expect(await client.acpCancel(sessionId: acpSid), isTrue);
      expect((await client.acpLoadSession(sessionId: acpSid))['sessionId'], acpSid);
      expect((await client.acpResumeSession(sessionId: acpSid))['sessionId'], acpSid);
      expect(
        (await client.acpSetMode(sessionId: acpSid, modeId: 'architect'))['modeId'],
        'architect',
      );
      expect(
        (await client.acpSetConfigOption(
          sessionId: acpSid,
          configId: 'thinking',
          value: true,
        ))['configId'],
        'thinking',
      );
      expect((await client.acpCloseSession(sessionId: acpSid))['acknowledged'], isTrue);
      expect((await client.acpDeleteSession(sessionId: acpSid))['acknowledged'], isTrue);

      // 9. Gaming / Vault / DatingSim / Vision (12)
      final pingRes = await client.gamingPing('127.0.0.1', 34197);
      expect(pingRes.reachable, isTrue);

      final vStatus = await client.vaultStatus();
      expect(vStatus?['available'], isTrue);
      final vPolicy = await client.vaultSecretKeyPolicy();
      expect(vPolicy['substrings'], isNotEmpty);
      final archive = await client.vaultArchiveCollect(const <String>[
        'characters',
        'chats',
      ]);
      expect(archive.bytes, greaterThan(0));
      final inspected = await client.vaultArchiveInspect(archive.archive);
      expect(inspected.includesSecrets, isFalse);
      final applied = await client.vaultArchiveApply(archive.archive);
      expect(applied.applied, containsAll(const <String>['characters', 'chats']));
      final scrub = await client.sessionsMediaScrub(createBackup: true);
      expect(scrub.backupPath, isNotNull);

      expect(
        await client.datingSimSet(starter.id, '{"mood":0.9,"intimacy":0.6}'),
        isTrue,
      );
      expect(await client.datingSimGet(starter.id), contains('0.9'));
      final evalRes = await client.datingSimEvaluate(<String, dynamic>{
        'text': 'hello',
      });
      expect(evalRes['mood'], isA<num>());
      final narrative = await client.datingSimGenerateNarrative(
        characterId: starter.id,
        context: 'Balcony at sunset',
        mood: 0.9,
      );
      expect(narrative.choices, isNotEmpty);

      final vision = await client.visionDescribe(
        imageB64: base64Encode(const <int>[0x89, 0x50, 0x4E, 0x47]),
        mimeType: 'image/png',
      );
      expect(vision.caption, isNotEmpty);

      final exercised = server.recordedCalls.map((c) => c.action).toSet();
      expect(exercised, MockDaemonServer.supportedActions);
    });
  });

  group('Fault injection hooks & settings masking', () {
    test('failNext, overrideHandler, simulateDisconnect, and H4 secret masking', () async {
      final env = await createConnectedMockClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      // H4 secret projection on settings.set -> settings.get for discord & twitter.
      await client.settingsSet('discord', <String, dynamic>{
        'enabled': true,
        'token': 'MT-secret-bot-token',
      });
      final discordSettings = await client.settingsGet('discord');
      expect(discordSettings.containsKey('token'), isFalse);
      expect(discordSettings['hasToken'], isTrue);

      await client.settingsSet('twitter', <String, dynamic>{
        'enabled': true,
        'apiKey': 'tw-secret-key',
      });
      final twitterSettings = await client.settingsGet('twitter');
      expect(twitterSettings.containsKey('apiKey'), isFalse);
      expect(twitterSettings['hasCredentials'], isTrue);

      // failNext injects a one-shot RPC error, then recovers.
      server.failNext('cards.list', 'rpc_handler_timeout', 'simulated timeout');
      await expectLater(
        () => client.cardsList(),
        throwsA(
          isA<DaemonClientException>().having(
            (e) => e.code,
            'code',
            'rpc_handler_timeout',
          ),
        ),
      );
      expect(await client.cardsList(), isEmpty);

      // overrideHandler replaces a verb's reply cleanly.
      server.overrideHandler(
        'discord.status',
        (_, __) => <String, dynamic>{'running': true, 'hasToken': true},
      );
      final ds = await client.discordStatus();
      expect(ds.running, isTrue);
      expect(ds.hasToken, isTrue);
      server.overrideHandler('discord.status', null);

      // simulateDisconnect transitions client out of connected.
      final states = <DaemonConnectionState>[];
      addTearDown(client.statusStream.listen((s) => states.add(s.state)).cancel);
      server.simulateDisconnect();
      await Future<void>.delayed(Duration.zero);
      expect(states, contains(DaemonConnectionState.reconnecting));
    });
  });
}
