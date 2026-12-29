// SPDX-License-Identifier: MIT

// Widget tests for the providers engine spine UI (V-01..V-04, V-08):
// per-instance detail shows only the secret-redacted config keys, validate
// surfaces a secret-free verdict, voices/designs render from the daemon,
// client-side engines show "runs on device" (never a fake loaded state),
// and the catalog browses daemon-owned rows.

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_screen.dart';

import 'support/fakes.dart';

class _RecordingProviderClient extends FakeChatClient {
  final List<({String action, Map<String, dynamic>? payload})> calls =
      <({String action, Map<String, dynamic>? payload})>[];
  RpcReply Function(String action, Map<String, dynamic>? payload) handler = (
    action,
    payload,
  ) => RpcReply(action: action, ok: true, data: <String, dynamic>{});

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));
    return handler(action, payload);
  }
}

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);
RpcReply _err(String action, String message) => RpcReply(
  action: action,
  ok: false,
  error: RpcError(code: 'rpc_bad_payload', message: message),
);

Map<String, dynamic> _seeded() => <String, dynamic>{
  'id': 'p-openai',
  'kind': 'open-ai-compatible',
  'model': 'gpt',
  'baseUrl': 'https://api.openai.com/v1',
  'enabled': true,
};

RpcReply _engineOk(String action) {
  switch (action) {
    case 'providers.list':
      return _ok(action, <String, dynamic>{
        'providers': [_seeded()],
      });
    case 'providers.get_instance':
      return _ok(action, <String, dynamic>{
        'id': 'p-openai',
        'kind': 'open-ai-compatible',
        'config': <String, dynamic>{
          'model': 'gpt',
          'baseUrl': 'https://api.openai.com/v1',
          // A buggy daemon echo must still never reach the tree.
          'apiKey': 'sk-LEAKED',
          'token': 'tok-LEAKED',
        },
        'enabled': true,
        'updatedAt': 1700000000000,
        'instanceId': '',
        'label': '',
        'isPrimary': true,
      });
    case 'providers.capabilities':
      return _ok(action, <String, dynamic>{
        'providerId': 'p-openai',
        'label': 'OpenAI',
        'category': 'chat',
        'tasks': <String>['chat'],
        'chat': true,
        'speechSynthesize': true,
        'requiresApiKey': true,
      });
    case 'providers.voices':
      return _ok(action, <String, dynamic>{
        'provider': 'p-openai',
        'voices': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'v-aria',
            'name': 'Aria',
            'provider': 'p-openai',
            'gender': 'female',
            'languages': <Map<String, dynamic>>[
              <String, dynamic>{'code': 'en-US', 'title': 'English'},
            ],
          },
        ],
      });
    case 'providers.voice_designs.list':
      return _ok(action, <String, dynamic>{
        'designs': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'ming-design-1',
            'name': 'Warm host',
            'designPrompt': 'a warm radio voice',
          },
        ],
      });
    case 'providers.validate':
      return _ok(action, <String, dynamic>{
        'valid': true,
        'reason': '',
        'hasCredentials': true,
        'cached': false,
      });
    case 'providers.load_model':
      return _ok(action, <String, dynamic>{
        'providerId': 'p-openai',
        'loaded': false,
        'note': 'p-openai runs as a client-side on-device adapter',
      });
    case 'providers.dispose_instance':
      return _ok(action, <String, dynamic>{
        'providerId': 'p-openai',
        'loaded': false,
        'note': 'p-openai is client-side; dispose it in the renderer',
      });
    case 'providers.catalog':
      return _ok(action, <String, dynamic>{
        'version': '2026.11.07',
        'generatedAt': '2026-11-07',
        'tier': 'monthly',
        'counts': <String, dynamic>{'platforms': 1, 'models': 1},
        'platforms': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'openai',
            'name': 'OpenAI',
            'platform': 'openai',
          },
        ],
        'models': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'gpt-x',
            'modelId': 'gpt-x',
            'platform': 'openai',
          },
        ],
        'quirks': <dynamic>[],
        'embeddings': <dynamic>[],
        'transcriptionModels': <dynamic>[],
        'videoModels': <dynamic>[],
        'searchEngines': <dynamic>[],
        'decisionModels': <dynamic>[],
      });
    case 'providers.registry':
      return _ok(action, <String, dynamic>{
        'version': 1,
        'providers': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'openai',
            'label': 'OpenAI',
            'category': 'chat',
            'kind': 'open-ai-compatible',
            'baseUrl': 'https://api.openai.com/v1',
            'compat': <String, dynamic>{'chat': true, 'note': 'standard wire'},
            'credentials': <Map<String, dynamic>>[
              <String, dynamic>{
                'key': 'api_key',
                'label': 'API Key',
                'secret': true,
                'required': true,
              },
            ],
          },
          <String, dynamic>{
            'id': 'elevenlabs',
            'label': 'ElevenLabs',
            'category': 'speech',
            'kind': 'ElevenLabsNative',
            'baseUrl': 'https://api.elevenlabs.io/v1/',
            'defaultModel': 'eleven_multilingual_v2',
            'requiresApiKey': true,
            'compat': <String, dynamic>{'chat': false},
          },
          <String, dynamic>{
            'id': 'whisper-local',
            'label': 'Whisper (Local)',
            'category': 'transcription',
            'baseUrl': null,
            'compat': <String, dynamic>{'chat': false},
          },
        ],
      });
    default:
      return _ok(action, <String, dynamic>{'ok': true, 'id': 'p1'});
  }
}

Future<_RecordingProviderClient> _pumpEngine(WidgetTester tester) async {
  final client = _RecordingProviderClient();
  addTearDown(client.dispose);
  client.handler = (action, _) => _engineOk(action);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: ProvidersScreen(client: client)),
    ),
  );
  await tester.pumpAndSettle();
  return client;
}

Future<void> reveal(
  WidgetTester tester,
  Finder finder, {
  Offset dragOffset = const Offset(0, -400),
}) async {
  final scroll = find.byType(Scrollable).first;
  for (var i = 0; i < 40 && finder.evaluate().isEmpty; i++) {
    await tester.drag(scroll, dragOffset);
    await tester.pumpAndSettle();
  }
}

Future<void> tapKey(WidgetTester tester, Key key) async {
  final finder = find.byKey(key);
  await reveal(tester, finder);
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.tap(finder);
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('detail renders redacted config keys and never secrets', (
    tester,
  ) async {
    final client = await _pumpEngine(tester);
    await tapKey(tester, const Key('detail-p-openai'));

    expect(
      client.calls.any((c) => c.action == 'providers.get_instance'),
      isTrue,
    );
    expect(
      client.calls.singleWhere((c) => c.action == 'providers.get_instance').payload,
      {'providerId': 'p-openai', 'instanceId': '*'},
    );
    expect(client.calls.any((c) => c.action == 'providers.voices'), isTrue);
    expect(
      client.calls.any((c) => c.action == 'providers.capabilities'),
      isTrue,
    );
    expect(
      client.calls.any((c) => c.action == 'providers.voice_designs.list'),
      isTrue,
    );
    final keys = find.textContaining('config keys:');
    await reveal(tester, keys, dragOffset: const Offset(0, 400));
    expect(find.text('config keys: baseUrl, model'), findsOneWidget);
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('tok-LEAKED'), findsNothing);
    expect(find.text('Aria'), findsWidgets);
    expect(find.text('Warm host'), findsWidgets);
    expect(find.textContaining('speech admitted'), findsWidgets);
  });

  testWidgets('disabling a provider closes the old enabled detail', (tester) async {
    final client = await _pumpEngine(tester);
    await tapKey(tester, const Key('detail-p-openai'));
    expect(find.text('open-ai-compatible · enabled · primary'), findsOneWidget);
    client.handler = (action, payload) {
      if (action == 'providers.list') {
        return _ok(action, <String, dynamic>{
          'providers': [{..._seeded(), 'enabled': false}],
        });
      }
      if (action == 'providers.save') return _ok(action, {'id': 'p-openai'});
      return _engineOk(action);
    };
    tester.widget<TextButton>(find.widgetWithText(TextButton, 'Disable')).onPressed!();
    await tester.pumpAndSettle();
    expect(find.widgetWithText(TextButton, 'Enable'), findsOneWidget);
    expect(find.text('open-ai-compatible · enabled · primary'), findsNothing);
  });

  testWidgets(
    'reopening a disabled provider restores its own detail after another',
    (tester) async {
      final client = await _pumpEngine(tester);
      await tapKey(tester, const Key('detail-p-openai'));
      expect(find.text('open-ai-compatible · enabled · primary'), findsOneWidget);
      client.handler = (action, payload) {
        if (action == 'providers.list') {
          return _ok(action, <String, dynamic>{
            'providers': [
              {..._seeded(), 'enabled': false},
              <String, dynamic>{
                'id': 'p-other',
                'kind': 'local-server',
                'model': 'other-model',
                'baseUrl': 'https://other.example/v1',
                'enabled': true,
              },
            ],
          });
        }
        if (action == 'providers.save') {
          return _ok(action, {'id': 'p-openai'});
        }
        if (action == 'providers.get_instance') {
          final providerId = payload?['providerId'];
          if (providerId == 'p-other') {
            return _ok(action, <String, dynamic>{
              'id': 'p-other',
              'kind': 'local-server',
              'config': <String, dynamic>{'model': 'other-model'},
              'enabled': true,
              'updatedAt': 1700000000000,
              'instanceId': '',
              'label': '',
              'isPrimary': false,
            });
          }
          return _ok(action, <String, dynamic>{
            'id': 'p-openai',
            'kind': 'open-ai-compatible',
            'config': <String, dynamic>{
              'model': 'gpt',
              'baseUrl': 'https://api.openai.com/v1',
              'apiKey': 'sk-LEAKED',
            },
            'enabled': false,
            'updatedAt': 1700000000000,
            'instanceId': '',
            'label': '',
            'isPrimary': true,
          });
        }
        return _engineOk(action);
      };

      // Disable A; the reload shows A disabled alongside B.
      tester
          .widget<TextButton>(find.widgetWithText(TextButton, 'Disable'))
          .onPressed!();
      await tester.pumpAndSettle();
      expect(find.widgetWithText(TextButton, 'Enable'), findsOneWidget);

      // Open B's detail first.
      await tapKey(tester, const Key('detail-p-other'));
      expect(find.text('local-server · enabled'), findsOneWidget);
      expect(find.text('instance p-other'), findsOneWidget);

      // Reopening the disabled A restores A's fields, marked disabled.
      await reveal(
        tester,
        find.byKey(const Key('detail-p-openai')),
        dragOffset: const Offset(0, 400),
      );
      await tapKey(tester, const Key('detail-p-openai'));
      expect(
        client.calls
            .where((call) => call.action == 'providers.get_instance')
            .map((call) => call.payload?['providerId']),
        ['p-openai', 'p-other', 'p-openai'],
      );
      expect(
        find.text('open-ai-compatible · disabled · primary'),
        findsOneWidget,
      );
      expect(find.text('instance p-openai'), findsOneWidget);
      expect(find.text('local-server · enabled'), findsNothing);
      expect(find.text('instance p-other'), findsNothing);
      final keys = find.text('config keys: baseUrl, model');
      await reveal(tester, keys, dragOffset: const Offset(0, 400));
      expect(keys, findsOneWidget);
      expect(find.textContaining('sk-LEAKED'), findsNothing);
    },
  );

  testWidgets('validate surfaces verdict and sanitizes RPC errors', (
    tester,
  ) async {
    final client = await _pumpEngine(tester);
    await tapKey(tester, const Key('validate-p-openai'));
    expect(
      client.calls.singleWhere((c) => c.action == 'providers.validate').payload,
      {'definitionId': 'p-openai', 'instanceId': '*'},
    );
    await reveal(
      tester,
      find.text('Validation: valid'),
      dragOffset: const Offset(0, 400),
    );
    expect(find.text('Validation: valid'), findsOneWidget);

    client.handler = (action, _) => action == 'providers.validate'
        ? _err(action, 'probe failed key sk-LEAKED at /etc/anima.toml')
        : _engineOk(action);
    await tapKey(tester, const Key('validate-p-openai'));
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('/etc/anima'), findsNothing);
    await reveal(
      tester,
      find.text('The daemon could not complete the request.'),
      dragOffset: const Offset(0, 400),
    );
    expect(
      find.text('The daemon could not complete the request.'),
      findsWidgets,
    );
  });

  testWidgets('invalid validation redacts nested config secret in reason', (
    tester,
  ) async {
    final client = await _pumpEngine(tester);
    client.handler = (action, _) => action == 'providers.validate'
        ? _ok(action, <String, dynamic>{
            'valid': false,
            'reason':
                'bad config {"nested":{"apiKey":"sk-NESTEDLEAK"}} rejected',
            'hasCredentials': true,
            'cached': false,
          })
        : _engineOk(action);
    await tapKey(tester, const Key('validate-p-openai'));
    expect(find.textContaining('sk-NESTEDLEAK'), findsNothing);
    await reveal(
      tester,
      find.textContaining('Validation: invalid'),
      dragOffset: const Offset(0, 400),
    );
    expect(find.textContaining('Validation: invalid'), findsOneWidget);
    expect(find.textContaining('[redacted]'), findsOneWidget);
    expect(find.textContaining('sk-NESTEDLEAK'), findsNothing);
  });

  testWidgets('client-side engine shows runs-on-device, never loaded', (
    tester,
  ) async {
    await _pumpEngine(tester);
    await tapKey(tester, const Key('load-p-openai'));
    await reveal(
      tester,
      find.text('Engine: Runs on device'),
      dragOffset: const Offset(0, 400),
    );
    expect(find.text('Engine: Runs on device'), findsOneWidget);
    expect(find.text('Engine: loaded'), findsNothing);
    expect(find.textContaining('client-side on-device adapter'), findsWidgets);

    await tapKey(tester, const Key('dispose-p-openai'));
    expect(find.textContaining('dispose it in the renderer'), findsWidgets);
  });

  testWidgets('empty voices answer shows an honest empty state', (
    tester,
  ) async {
    final client = await _pumpEngine(tester);
    client.handler = (action, _) => action == 'providers.voices'
        ? _ok(action, <String, dynamic>{
            'provider': 'p-openai',
            'voices': <dynamic>[],
          })
        : _engineOk(action);
    await tapKey(tester, const Key('detail-p-openai'));
    await reveal(
      tester,
      find.text('No voices for this provider'),
      dragOffset: const Offset(0, 400),
    );
    expect(find.text('No voices for this provider'), findsOneWidget);
  });

  testWidgets('voice design save and delete round-trip', (tester) async {
    final client = await _pumpEngine(tester);
    final storedDesigns = <Map<String, dynamic>>[
      <String, dynamic>{
        'id': 'ming-design-1',
        'name': 'Warm host',
        'designPrompt': 'a warm radio voice',
      },
    ];
    client.handler = (action, payload) {
      if (action == 'providers.voice_designs.list') {
        return _ok(action, <String, dynamic>{'designs': storedDesigns});
      }
      if (action == 'providers.voice_designs.save') {
        final design = payload!['design'] as Map<String, dynamic>;
        storedDesigns.add(design);
        return _ok(action, <String, dynamic>{'ok': true, 'design': design});
      }
      if (action == 'providers.voice_designs.delete') {
        storedDesigns.removeWhere((d) => d['id'] == payload!['id']);
        return _ok(action, <String, dynamic>{'ok': true, 'deleted': true});
      }
      return _engineOk(action);
    };
    await tapKey(tester, const Key('new-design-p-openai'));
    await tester.enterText(find.widgetWithText(TextField, 'Name'), 'Sunny');
    await tester.enterText(
      find.widgetWithText(TextField, 'Design prompt'),
      'a sunny morning voice',
    );
    await tester.tap(find.text('Save design'));
    await tester.pumpAndSettle();

    final saveCall = client.calls.firstWhere(
      (c) => c.action == 'providers.voice_designs.save',
    );
    final design = saveCall.payload!['design'] as Map<String, dynamic>;
    expect(design['name'], 'Sunny');
    expect(design['designPrompt'], 'a sunny morning voice');
    expect(design['id'] as String, startsWith('ming-design-'));

    // The saved design is listed with a delete affordance.
    await tapKey(tester, const Key('detail-p-openai'));
    final saved = find.text('Sunny');
    await reveal(tester, saved, dragOffset: const Offset(0, -400));
    expect(saved, findsWidgets);
    final deleteBtn = find.byKey(Key('delete-design-${design['id']}'));
    await reveal(tester, deleteBtn);
    await tester.ensureVisible(deleteBtn);
    await tester.pumpAndSettle();
    await tester.tap(deleteBtn);
    await tester.pumpAndSettle();
    expect(
      client.calls.any((c) => c.action == 'providers.voice_designs.delete'),
      isTrue,
    );
  });

  testWidgets('catalog browsing renders daemon rows', (tester) async {
    final client = await _pumpEngine(tester);
    final browse = find.widgetWithText(OutlinedButton, 'Browse catalog');
    await reveal(tester, browse);
    await tester.ensureVisible(browse);
    await tester.pumpAndSettle();
    await tester.tap(browse);
    await tester.pumpAndSettle();

    expect(client.calls.any((c) => c.action == 'providers.catalog'), isTrue);
    expect(find.text('Catalog 2026.11.07'), findsWidgets);
    expect(find.text('OpenAI'), findsWidgets);
    expect(find.text('gpt-x'), findsWidgets);
  });

  testWidgets('registry picker fetches on demand and prefills the form', (
    tester,
  ) async {
    final client = await _pumpEngine(tester);

    // No registry fetch on boot and nothing fabricated before the picker runs.
    expect(client.calls.any((c) => c.action == 'providers.registry'), isFalse);
    expect(find.text('Choose a definition'), findsNothing);

    final browse = find.widgetWithText(OutlinedButton, 'Browse definitions');
    await reveal(tester, browse);
    await tester.ensureVisible(browse);
    await tester.pumpAndSettle();
    await tester.tap(browse);
    await tester.pumpAndSettle();
    expect(client.calls.any((c) => c.action == 'providers.registry'), isTrue);

    final picker = find.widgetWithText(
      DropdownButtonFormField<String>,
      'Definition',
    );
    await reveal(tester, picker);
    await tester.ensureVisible(picker);
    await tester.pumpAndSettle();
    await tester.tap(picker);
    await tester.pumpAndSettle();
    expect(find.text('OpenAI'), findsWidgets);
    // Speech and transcription rows are not add-instance definitions.
    expect(find.text('ElevenLabs'), findsNothing);
    expect(find.text('Whisper (Local)'), findsNothing);
    await tester.tap(find.text('OpenAI').last);
    await tester.pumpAndSettle();

    expect(find.text('Credentials: API Key'), findsOneWidget);
    expect(
      tester
          .widget<TextField>(find.widgetWithText(TextField, 'Provider ID'))
          .controller!
          .text,
      'openai',
    );
    expect(
      tester
          .widget<TextField>(find.widgetWithText(TextField, 'Base URL'))
          .controller!
          .text,
      'https://api.openai.com/v1',
    );

    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();
    final saveCall = client.calls.firstWhere(
      (c) => c.action == 'providers.save',
    );
    expect(saveCall.payload!['kind'], 'open-ai-compatible');
    expect(saveCall.payload!['id'], 'openai');
  });

  testWidgets('registry picker surfaces a sanitized error and recovers', (
    tester,
  ) async {
    final client = await _pumpEngine(tester);
    client.handler = (action, _) => action == 'providers.registry'
        ? _err(action, 'registry failed key sk-LEAKED at /etc/anima.toml')
        : _engineOk(action);

    final browse = find.widgetWithText(OutlinedButton, 'Browse definitions');
    await reveal(tester, browse);
    await tester.ensureVisible(browse);
    await tester.pumpAndSettle();
    await tester.tap(browse);
    await tester.pumpAndSettle();

    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('/etc/anima'), findsNothing);
    final error = find.text('The daemon could not complete the request.');
    await reveal(tester, error, dragOffset: const Offset(0, 400));
    expect(error, findsOneWidget);
    expect(find.text('Choose a definition'), findsNothing);

    // A later fetch recovers the picker with the daemon's definitions.
    client.handler = (action, _) => _engineOk(action);
    await tester.ensureVisible(browse);
    await tester.pumpAndSettle();
    await tester.tap(browse);
    await tester.pumpAndSettle();
    final picker = find.widgetWithText(
      DropdownButtonFormField<String>,
      'Definition',
    );
    await reveal(tester, picker);
    expect(picker, findsOneWidget);
  });
}
