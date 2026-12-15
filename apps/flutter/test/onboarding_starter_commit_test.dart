// SPDX-License-Identifier: MIT

// StarterCardCommit must issue exactly one daemon write:
// `onboarding.commit_starter`. The daemon owns card+flag atomicity, so a
// failed commit performs no `cards.create` and no `settings.set` fallback.

import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/use_starter_card_commit.dart';

class _FakeTransport implements DaemonTransport {
  final StreamController<String> _messages =
      StreamController<String>.broadcast();
  final StreamController<Object> _errors = StreamController<Object>.broadcast();
  final List<String> sent = <String>[];

  @override
  Stream<String> get messages => _messages.stream;

  @override
  Stream<Object> get errors => _errors.stream;

  @override
  bool get isConnected => true;

  @override
  Future<void> connect(Uri endpoint) async {}

  @override
  void send(String frame) => sent.add(frame);

  @override
  Future<void> close() async {}

  @override
  void dispose() {
    _messages.close();
    _errors.close();
  }

  void receive(String frame) => _messages.add(frame);
}

Future<void> _pump() => Future<void>.delayed(Duration.zero);

const _healthyCore = <String, dynamic>{
  'app': 'anima-daemon',
  'version': '0.1.0',
  'coreAvailable': true,
  'storeAvailable': true,
  'storeHealth': 'ok',
  'protocol': 'airi-channel/1',
  'sessionCount': 0,
  'messageCount': 0,
};

Future<(DaemonClient, _FakeTransport)> _connectedClient() async {
  final fake = _FakeTransport();
  final client = DaemonClient(
    transportFactory: () => fake,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  final connecting = client.connect(const ConnectionSettings(authToken: 'tok'));
  await _pump();
  fake.receive('{"type":"auth","ok":true}');
  await _pump();
  final probe = jsonDecode(fake.sent[1]) as Map<String, dynamic>;
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'core.status',
      'ok': true,
      'data': _healthyCore,
      'id': probe['id'],
    }),
  );
  await connecting;
  fake.sent.clear();
  return (client, fake);
}

Map<String, dynamic> _lastRequest(_FakeTransport fake) =>
    jsonDecode(fake.sent.last) as Map<String, dynamic>;

List<Map<String, dynamic>> _requests(_FakeTransport fake) => fake.sent
    .map((frame) => jsonDecode(frame) as Map<String, dynamic>)
    .where((frame) => frame['type'] == 'rpc')
    .toList();

void _reply(
  _FakeTransport fake,
  Map<String, dynamic> request,
  Object? data, {
  bool ok = true,
}) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': request['action'],
      'ok': ok,
      if (data != null) 'data': data,
      if (!ok)
        'error': <String, dynamic>{
          'code': 'rpc_error',
          'message': 'commit failed',
        },
      'id': request['id'],
    }),
  );
}

void main() {
  test(
    'commit sends exactly one onboarding.commit_starter and no other writes',
    () async {
      final (client, fake) = await _connectedClient();
      addTearDown(client.dispose);

      final draft = OnboardingDraft(<String, dynamic>{
        'personaCardId': 'relu',
        'companionName': 'Aria',
      });
      final pending = StarterCardCommit(client, draft: draft).commit();
      await _pump();

      final requests = _requests(fake);
      expect(requests, hasLength(1));
      expect(requests.single['action'], 'onboarding.commit_starter');
      final payload = requests.single['payload'] as Map<String, dynamic>;
      expect(payload['name'], 'Aria');
      expect(payload['document'], isA<Map<String, dynamic>>());

      _reply(fake, _lastRequest(fake), <String, dynamic>{
        'id': 'card-9',
        'name': 'Aria',
      });
      final result = await pending;
      expect(result.cardId, 'card-9');
      expect(result.name, 'Aria');
      expect(
        _requests(fake).map((request) => request['action']),
        <String>['onboarding.commit_starter'],
        reason: 'no cards.create/settings.set may follow the atomic commit',
      );
    },
  );

  test('failed commit makes no second write attempt', () async {
    final (client, fake) = await _connectedClient();
    addTearDown(client.dispose);

    final draft = OnboardingDraft(<String, dynamic>{
      'personaCardId': 'relu',
      'companionName': 'Aria',
    });
    final pending = StarterCardCommit(client, draft: draft).commit();
    await _pump();
    expect(_lastRequest(fake)['action'], 'onboarding.commit_starter');

    _reply(fake, _lastRequest(fake), null, ok: false);
    await expectLater(pending, throwsA(isA<DaemonClientException>()));
    await _pump();

    expect(
      _requests(fake).map((request) => request['action']),
      <String>['onboarding.commit_starter'],
      reason:
          'a failed atomic commit must not fall back to cards.create + '
          'settings.set, which would strand the completion flag separately',
    );
  });
}
